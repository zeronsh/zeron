//! `mcp-proxy`: Zeron's MCP tools on stdio for an agent that only speaks
//! stdio MCP, forwarded to the engine's own HTTP endpoint ([`crate::http`]).
//!
//! It is what an agent's run starts in place of a whole `zeron mcp` server:
//! no async runtime, no engine client, no state beyond the calls in flight —
//! std only, a thread per call — so it stays a couple of MB resident. Each
//! line from the agent is POSTed on its own connection with the run's token
//! (`ZERON_MCP_TOKEN`) to `ZERON_MCP_URL`; whatever comes back (one JSON
//! object, or an SSE stream of progress and then the response) is written
//! back as lines. Once the agent has initialized, a `subscriptions/listen`
//! stream brings tool-list changes, as the stdio server sent them.
//!
//! A call the endpoint can't take (the engine restarted and the run's token
//! went with it) is answered with an error, never left hanging.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

/// The modern revision the change stream is opened with.
const LISTEN_VERSION: &str = "2026-07-28";
/// Connect timeout for loopback MCP HTTP requests.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Write timeout so a stalled socket cannot wedge a worker thread forever.
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// Handshake read timeout for `initialize` and `notifications/initialized`.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum length for negotiated HTTP header values (`Mcp-Session-Id`, `MCP-Protocol-Version`).
const MAX_HEADER_VALUE_LEN: usize = 256;
/// Maximum byte length of a single HTTP status/header line.
const MAX_HEADER_LINE_BYTES: usize = 16 * 1024;
/// Maximum aggregate byte length of HTTP status + header lines.
const MAX_HEADER_TOTAL_BYTES: usize = 64 * 1024;
/// Maximum byte length of a chunk-size framing line.
const MAX_CHUNK_LINE_BYTES: usize = 4 * 1024;
/// Maximum byte length of a non-SSE JSON response body or single SSE event/line.
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

/// Reject control characters, CR/LF, NUL, or empty/oversized strings before
/// interpolating a server-supplied value into a raw HTTP/1.1 header.
fn is_valid_header_value(val: &str) -> bool {
    !val.is_empty()
        && val.len() <= MAX_HEADER_VALUE_LEN
        && val.bytes().all(|b| (0x21..=0x7E).contains(&b))
}

#[derive(Clone, Default)]
struct SessionSnapshot {
    session_id: Option<String>,
    protocol_version: Option<String>,
    /// Monotonic generation incremented whenever a session is established or
    /// replaced, so a late response from an older generation cannot roll back
    /// `session_id`.
    generation: u64,
    /// True once a live session returned 404 and recovery has not yet succeeded,
    /// so later calls still attempt recovery instead of wedging without a session id.
    needs_reinit: bool,
}

#[derive(Clone)]
struct Endpoint {
    host: String,
    port: u16,
    path: String,
    token: String,
    session: Arc<Mutex<SessionSnapshot>>,
    init_body: Arc<Mutex<Option<String>>>,
    initialized_body: Arc<Mutex<Option<String>>>,
    reinit_lock: Arc<Mutex<()>>,
}

fn read_token_from_env() -> anyhow::Result<String> {
    if let Ok(path) = std::env::var(zeron_proto::McpServer::TOKEN_FILE_ENV)
        && !path.trim().is_empty()
    {
        let raw = std::fs::read_to_string(path.trim()).map_err(|err| {
            anyhow::anyhow!(
                "could not read {} ({path}): {err}",
                zeron_proto::McpServer::TOKEN_FILE_ENV
            )
        })?;
        let token = raw.trim().to_owned();
        if !token.is_empty() {
            return Ok(token);
        }
    }
    std::env::var(zeron_proto::McpServer::TOKEN_ENV)
        .map_err(|_| anyhow::anyhow!("{} is not set", zeron_proto::McpServer::TOKEN_ENV))
}

impl Endpoint {
    fn from_env() -> anyhow::Result<Self> {
        let url = std::env::var(zeron_proto::McpServer::URL_ENV)
            .map_err(|_| anyhow::anyhow!("{} is not set", zeron_proto::McpServer::URL_ENV))?;
        let token = read_token_from_env()?;
        Self::parse(&url, token)
    }

    /// `http://host:port/path` — loopback only.
    fn parse(url: &str, token: String) -> anyhow::Result<Self> {
        let rest = url
            .strip_prefix("http://")
            .ok_or_else(|| anyhow::anyhow!("not an http:// URL: {url}"))?;
        let (authority, path) = match rest.find('/') {
            Some(slash) => (&rest[..slash], &rest[slash..]),
            None => (rest, "/"),
        };
        let (host, port) = authority
            .rsplit_once(':')
            .ok_or_else(|| anyhow::anyhow!("no port in {url}"))?;
        if host != "127.0.0.1" && host != "localhost" {
            anyhow::bail!("refusing a non-loopback MCP endpoint: {url}");
        }
        Ok(Self {
            host: host.to_owned(),
            port: port.parse()?,
            path: path.to_owned(),
            token,
            session: Arc::new(Mutex::new(SessionSnapshot::default())),
            init_body: Arc::new(Mutex::new(None)),
            initialized_body: Arc::new(Mutex::new(None)),
            reinit_lock: Arc::new(Mutex::new(())),
        })
    }

    /// Only Zeron's own `/mcp` endpoint serves 2026 `subscriptions/listen`.
    fn should_listen_for_changes(&self) -> bool {
        self.path == "/mcp"
    }

    fn session_snapshot(&self) -> SessionSnapshot {
        self.session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn current_session_id(&self) -> Option<String> {
        self.session_snapshot().session_id
    }

    fn set_session_id_if_gen(&self, sid: String, expected_gen: u64, is_initialize: bool) {
        if is_valid_header_value(&sid) {
            let mut st = self
                .session
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if st.generation == expected_gen && (is_initialize || !st.needs_reinit) {
                st.session_id = Some(sid);
                if is_initialize {
                    st.needs_reinit = false;
                }
            }
        }
    }

    fn mark_needs_reinit(&self) {
        self.session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .needs_reinit = true;
    }

    fn set_protocol_version(&self, version: String) {
        if is_valid_header_value(&version) {
            self.session
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .protocol_version = Some(version);
        }
    }

    fn remember_init(&self, body: &str) {
        *self
            .init_body
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(body.to_owned());
    }

    fn remember_initialized(&self, body: &str) {
        *self
            .initialized_body
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(body.to_owned());
    }

    /// Build a replacement session privately (`initialize` + validated
    /// `notifications/initialized`) under one absolute handshake deadline
    /// without clearing the live session state until the full handshake
    /// succeeds, then atomically publish it with a bumped generation and
    /// release `reinit_lock` before callers retry.
    fn recover_expired_session(&self, expired_sid: Option<&str>) -> bool {
        let _guard = self
            .reinit_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let snap = self.session_snapshot();
        if !snap.needs_reinit && snap.session_id.as_deref() != expired_sid {
            // Another worker already recovered and published a fresh session.
            return snap.session_id.is_some();
        }
        let init_body = self
            .init_body
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(init_body) = init_body else {
            return false;
        };
        let init_id = serde_json::from_str::<Value>(&init_body)
            .ok()
            .and_then(|v| v.get("id").cloned());
        let deadline = std::time::Instant::now() + HANDSHAKE_TIMEOUT;

        // Step 1: Send fresh `initialize` privately (no session / protocol headers, no shared mutation).
        let reply = match self.post_raw(&init_body, None, None, &[], Some(deadline)) {
            Ok(r) if r.status == 200 => r,
            _ => {
                self.mark_needs_reinit();
                return false;
            }
        };
        let candidate_sid = reply
            .session_id
            .clone()
            .filter(|s| is_valid_header_value(s));
        let mut candidate_version: Option<String> = None;
        let mut got_init_result = false;
        let read_res = messages_until_deadline(
            reply,
            init_id.as_ref(),
            Some(deadline),
            |msg| {
                let matches = init_id
                    .as_ref()
                    .is_none_or(|exp| msg.get("id") == Some(exp))
                    && msg.get("method").is_none();
                if matches && let Some(res) = msg.get("result") {
                    got_init_result = true;
                    if let Some(v) = res.get("protocolVersion").and_then(Value::as_str)
                        && is_valid_header_value(v)
                    {
                        candidate_version = Some(v.to_owned());
                    }
                }
            },
        );
        if read_res.is_err() || !got_init_result {
            self.mark_needs_reinit();
            return false;
        }

        // Step 2: Send `notifications/initialized` using ONLY the private candidate session,
        // under the SAME absolute handshake deadline, and verify HTTP 2xx before publishing.
        let initialized_body = self
            .initialized_body
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .unwrap_or_else(|| r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_owned());
        let notif_ok = match self.post_raw(
            &initialized_body,
            candidate_sid.as_deref(),
            candidate_version.as_deref(),
            &[],
            Some(deadline),
        ) {
            Ok(notif_reply) if (200..300).contains(&notif_reply.status) => {
                // Validate the notification response body through its framing
                // boundary (including `text/event-stream` replies with declared
                // Content-Length or chunked framing) before publishing readiness.
                messages_until_deadline(notif_reply, None, Some(deadline), |_| {}).is_ok()
            }
            _ => false,
        };
        if !notif_ok {
            self.mark_needs_reinit();
            return false;
        }

        // Step 3: Atomically publish the validated replacement session with a
        // bumped generation so slower in-flight responses from the expired
        // session cannot overwrite it.
        let mut st = self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.session_id = candidate_sid;
        st.protocol_version = candidate_version;
        st.generation = st.generation.wrapping_add(1);
        st.needs_reinit = false;
        true
    }

    /// POST `body` using the current published session headers.
    fn post(&self, body: &str, extra: &[(&str, String)]) -> std::io::Result<Reply> {
        self.post_with_deadline(body, extra, None, false)
    }

    fn post_with_deadline(
        &self,
        body: &str,
        extra: &[(&str, String)],
        deadline: Option<std::time::Instant>,
        is_initialize: bool,
    ) -> std::io::Result<Reply> {
        let snap = self.session_snapshot();
        let has_session_override = extra
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("mcp-session-id"));
        let has_version_override = extra
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("mcp-protocol-version"));
        let sid = (!has_session_override && !is_initialize)
            .then_some(snap.session_id.as_deref())
            .flatten();
        let ver = (!has_version_override && !is_initialize)
            .then_some(snap.protocol_version.as_deref())
            .flatten();
        let reply = self.post_raw(body, sid, ver, extra, deadline)?;
        if let Some(ref new_sid) = reply.session_id {
            self.set_session_id_if_gen(new_sid.clone(), snap.generation, is_initialize);
        }
        Ok(reply)
    }

    fn post_raw(
        &self,
        body: &str,
        session_id: Option<&str>,
        protocol_version: Option<&str>,
        extra: &[(&str, String)],
        deadline: Option<std::time::Instant>,
    ) -> std::io::Result<Reply> {
        let connect_timeout = match deadline {
            Some(dl) => {
                let rem = remaining_until(dl)?;
                rem.min(CONNECT_TIMEOUT)
            }
            None => CONNECT_TIMEOUT,
        };
        let addr = (self.host.as_str(), self.port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| std::io::Error::other("could not resolve loopback MCP endpoint"))?;
        let stream = TcpStream::connect_timeout(&addr, connect_timeout)?;
        let _ = stream.set_nodelay(true);
        let write_timeout = match deadline {
            Some(dl) => remaining_until(dl)?.min(WRITE_TIMEOUT),
            None => WRITE_TIMEOUT,
        };
        let _ = stream.set_write_timeout(Some(write_timeout));
        if let Some(dl) = deadline {
            let _ = stream.set_read_timeout(Some(remaining_until(dl)?));
        }
        let mut head = format!(
            "POST {} HTTP/1.1\r\nHost: {}:{}\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
             Content-Length: {}\r\nConnection: close\r\n",
            self.path,
            self.host,
            self.port,
            self.token,
            body.len()
        );
        if let Some(sid) = session_id.filter(|v| is_valid_header_value(v)) {
            head.push_str(&format!("Mcp-Session-Id: {sid}\r\n"));
        }
        if let Some(version) = protocol_version.filter(|v| is_valid_header_value(v)) {
            head.push_str(&format!("MCP-Protocol-Version: {version}\r\n"));
        }
        for (name, value) in extra {
            if is_valid_header_value(name) && is_valid_header_value(value) {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
        }
        head.push_str("\r\n");
        let mut io = DeadlineStream { stream, deadline };
        io.write_all(head.as_bytes())?;
        io.write_all(body.as_bytes())?;
        io.flush()?;
        read_reply(io)
    }
}

/// A `TcpStream` wrapper that refreshes read/write timeouts against an
/// absolute deadline before EVERY underlying syscall so trickled or
/// fragmented headers, chunk framing, or partial lines cannot outlast the
/// handshake deadline.
struct DeadlineStream {
    stream: TcpStream,
    deadline: Option<std::time::Instant>,
}

impl Read for DeadlineStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(dl) = self.deadline {
            let rem = remaining_until(dl)?;
            let _ = self.stream.set_read_timeout(Some(rem));
        }
        self.stream.read(buf)
    }
}

impl Write for DeadlineStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(dl) = self.deadline {
            let rem = remaining_until(dl)?.min(WRITE_TIMEOUT);
            let _ = self.stream.set_write_timeout(Some(rem));
        }
        self.stream.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(dl) = self.deadline {
            let rem = remaining_until(dl)?.min(WRITE_TIMEOUT);
            let _ = self.stream.set_write_timeout(Some(rem));
        }
        self.stream.flush()
    }
}

/// Read one `\n`-terminated UTF-8 line capped at `max_bytes`.
fn read_bounded_line<R: BufRead + ?Sized>(
    reader: &mut R,
    out: &mut String,
    max_bytes: usize,
) -> std::io::Result<usize> {
    out.clear();
    let mut bytes = Vec::new();
    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            break;
        }
        if let Some(nl) = avail.iter().position(|&b| b == b'\n') {
            let take = nl + 1;
            if bytes.len().saturating_add(take) > max_bytes {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("HTTP/SSE line exceeded {max_bytes} byte limit"),
                ));
            }
            bytes.extend_from_slice(&avail[..take]);
            reader.consume(take);
            break;
        }
        let n = avail.len();
        if bytes.len().saturating_add(n) > max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("HTTP/SSE line exceeded {max_bytes} byte limit"),
            ));
        }
        bytes.extend_from_slice(avail);
        reader.consume(n);
    }
    let len = bytes.len();
    *out = String::from_utf8(bytes)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(len)
}

fn remaining_until(deadline: std::time::Instant) -> std::io::Result<Duration> {
    let rem = deadline.saturating_duration_since(std::time::Instant::now());
    if rem.is_zero() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "MCP handshake deadline exceeded",
        ));
    }
    Ok(rem)
}

struct Reply {
    status: u16,
    event_stream: bool,
    session_id: Option<String>,
    body: Box<dyn BufRead + Send>,
}

/// Parse an HTTP/1.x status line strictly per RFC 9112 §4:
/// `status-line = ("HTTP/1.0" / "HTTP/1.1") SP 3DIGIT SP [ *( HTAB / SP / VCHAR / obs-text ) ]`
/// Rejects malformed versions, non-SP delimiters (including missing trailing
/// SP when the reason phrase is empty), non-3-digit codes, stray CR, or
/// garbage tokens that could otherwise spoof a 2xx handshake reply.
fn parse_http1_status_line(raw_line: &str) -> std::io::Result<u16> {
    let trimmed = raw_line
        .strip_suffix('\n')
        .map(|s| s.strip_suffix('\r').unwrap_or(s))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "truncated HTTP response status line",
            )
        })?;
    let rest = trimmed
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| trimmed.strip_prefix("HTTP/1.0 "))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("malformed HTTP/1.x status line: {raw_line:?}"),
            )
        })?;
    let bytes = rest.as_bytes();
    if bytes.len() < 3 || !bytes[..3].iter().all(u8::is_ascii_digit) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("malformed HTTP status code: {raw_line:?}"),
        ));
    }
    let status: u16 = ((bytes[0] - b'0') as u16) * 100
        + ((bytes[1] - b'0') as u16) * 10
        + ((bytes[2] - b'0') as u16);
    if !(100..=599).contains(&status) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("HTTP status code out of range: {status}"),
        ));
    }
    // RFC 9112 §4 requires SP after the 3-digit status-code even when the
    // optional reason-phrase is empty.
    if bytes.len() < 4 || bytes[3] != b' ' {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("missing or malformed delimiter after HTTP status code: {raw_line:?}"),
        ));
    }
    // RFC 9112 §4 reason-phrase = 1*( HTAB / SP / VCHAR / obs-text )
    if !bytes[4..]
        .iter()
        .all(|&b| b == b'\t' || b == b' ' || (0x21..=0x7e).contains(&b) || b >= 0x80)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid character in HTTP reason phrase: {raw_line:?}"),
        ));
    }
    Ok(status)
}

fn read_reply<R: Read + Send + 'static>(stream: R) -> std::io::Result<Reply> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut header_total = read_bounded_line(&mut reader, &mut line, MAX_HEADER_LINE_BYTES)?;
    if header_total == 0 || !line.ends_with('\n') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "truncated HTTP response status line",
        ));
    }
    let status = parse_http1_status_line(&line)?;
    let mut length: Option<u64> = None;
    let mut chunked = false;
    let mut event_stream = false;
    let mut session_id: Option<String> = None;
    loop {
        let n = read_bounded_line(&mut reader, &mut line, MAX_HEADER_LINE_BYTES)?;
        if n == 0 || !line.ends_with('\n') {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "truncated HTTP response headers before terminating empty line",
            ));
        }
        header_total = header_total.saturating_add(n);
        if header_total > MAX_HEADER_TOTAL_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("HTTP response headers exceeded {MAX_HEADER_TOTAL_BYTES} byte limit"),
            ));
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            break;
        }
        let Some((raw_name, raw_value)) = header.split_once(':') else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "malformed HTTP response header missing ':'",
            ));
        };
        if raw_name.is_empty() || !raw_name.bytes().all(is_valid_rfc9110_tchar) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "malformed HTTP response header name",
            ));
        }
        let value = raw_value.trim();
        match raw_name.to_ascii_lowercase().as_str() {
            "content-length" => {
                let mut parsed_any = false;
                for part in value.split(',') {
                    let token = part.trim();
                    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!("invalid Content-Length header: {value:?}"),
                        ));
                    }
                    let parsed = token.parse::<u64>().map_err(|_| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!("invalid Content-Length header: {value:?}"),
                        )
                    })?;
                    if let Some(prev) = length
                        && prev != parsed
                    {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "conflicting Content-Length headers",
                        ));
                    }
                    length = Some(parsed);
                    parsed_any = true;
                }
                if !parsed_any {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "empty Content-Length header",
                    ));
                }
            }
            "transfer-encoding" => {
                let codings: Vec<&str> = value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                if codings.len() != 1
                    || !codings[0].eq_ignore_ascii_case("chunked")
                    || chunked
                {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("unsupported or duplicate Transfer-Encoding header: {value:?}"),
                    ));
                }
                chunked = true;
            }
            "content-type" => {
                event_stream = value.to_ascii_lowercase().starts_with("text/event-stream")
            }
            "mcp-session-id" if !value.is_empty() => session_id = Some(value.to_owned()),
            _ => {}
        }
    }
    if chunked && length.is_some() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "conflicting Transfer-Encoding and Content-Length headers",
        ));
    }
    let body: Box<dyn BufRead + Send> = if chunked {
        Box::new(BufReader::new(Chunked::new(reader)))
    } else if let Some(length) = length {
        Box::new(BufReader::new(ExactLength {
            inner: reader,
            remaining: length,
        }))
    } else {
        Box::new(reader)
    };
    Ok(Reply {
        status,
        event_stream,
        session_id,
        body,
    })
}

/// A `Content-Length`-delimited body that returns `UnexpectedEof` if the peer
/// closes early before sending all declared bytes.
struct ExactLength<R> {
    inner: R,
    remaining: u64,
}

impl<R: Read> Read for ExactLength<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.remaining == 0 || buf.is_empty() {
            return Ok(0);
        }
        let want = (buf.len() as u64).min(self.remaining) as usize;
        let n = self.inner.read(&mut buf[..want])?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                format!(
                    "truncated HTTP response body ({} bytes remaining)",
                    self.remaining
                ),
            ));
        }
        self.remaining -= n as u64;
        Ok(n)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkState {
    ReadSize,
    ReadData(usize),
    ReadDataCrlf,
    Done,
}

/// A `Transfer-Encoding: chunked` body, decoded strictly through chunk lengths,
/// chunk-data CRLF delimiters, terminating `0\r\n` chunk, and RFC 9110 trailers.
struct Chunked<R> {
    inner: R,
    state: ChunkState,
}

impl<R> Chunked<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            state: ChunkState::ReadSize,
        }
    }
}

fn is_valid_rfc9110_tchar(b: u8) -> bool {
    matches!(
        b,
        b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.'
            | b'^' | b'_' | b'`' | b'|' | b'~'
            | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z'
    )
}

fn is_valid_trailer_field_line(line: &str) -> bool {
    let Some((name, value)) = line.split_once(':') else {
        return false;
    };
    if name.is_empty() || !name.bytes().all(is_valid_rfc9110_tchar) {
        return false;
    }
    value
        .bytes()
        .all(|b| b == b'\t' || (0x20..=0x7E).contains(&b))
}

fn consume_chunked_trailers<R: BufRead>(reader: &mut R) -> std::io::Result<()> {
    let mut line = String::new();
    let mut total = 0usize;
    loop {
        let n = read_bounded_line(reader, &mut line, MAX_HEADER_LINE_BYTES)?;
        if n == 0 || !line.ends_with('\n') {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "truncated HTTP chunked trailers before terminating empty line",
            ));
        }
        total = total.saturating_add(n);
        if total > MAX_HEADER_TOTAL_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("HTTP chunked trailers exceeded {MAX_HEADER_TOTAL_BYTES} byte limit"),
            ));
        }
        let Some(without_crlf) = line.strip_suffix("\r\n") else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HTTP chunked trailer line missing CRLF delimiter",
            ));
        };
        if without_crlf.is_empty() {
            return Ok(());
        }
        if !is_valid_trailer_field_line(without_crlf) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "malformed HTTP chunked trailer header line",
            ));
        }
    }
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            match self.state {
                ChunkState::Done => return Ok(0),
                ChunkState::ReadDataCrlf => {
                    let mut crlf = [0u8; 2];
                    let mut got = 0;
                    while got < 2 {
                        let n = self.inner.read(&mut crlf[got..])?;
                        if n == 0 {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::UnexpectedEof,
                                "truncated HTTP chunked body before chunk CRLF delimiter",
                            ));
                        }
                        got += n;
                    }
                    if crlf != *b"\r\n" {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "malformed HTTP chunk delimiter (expected CRLF)",
                        ));
                    }
                    self.state = ChunkState::ReadSize;
                }
                ChunkState::ReadSize => {
                    let mut size = String::new();
                    let n = read_bounded_line(&mut self.inner, &mut size, MAX_CHUNK_LINE_BYTES)?;
                    if n == 0 || !size.ends_with('\n') {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "truncated HTTP chunked response before terminating chunk",
                        ));
                    }
                    let Some(line) = size.strip_suffix("\r\n") else {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "HTTP chunk size line missing CRLF delimiter",
                        ));
                    };
                    let hex = line.split(';').next().unwrap_or("").trim();
                    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!("bad chunk size: {size:?}"),
                        ));
                    }
                    let chunk_len = usize::from_str_radix(hex, 16).map_err(|_| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!("bad chunk size: {size:?}"),
                        )
                    })?;
                    if chunk_len == 0 {
                        consume_chunked_trailers(&mut self.inner)?;
                        self.state = ChunkState::Done;
                        return Ok(0);
                    }
                    self.state = ChunkState::ReadData(chunk_len);
                }
                ChunkState::ReadData(left) => {
                    let want = buf.len().min(left);
                    let read = self.inner.read(&mut buf[..want])?;
                    if read == 0 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            format!("truncated HTTP chunked body ({left} bytes remaining in chunk)"),
                        ));
                    }
                    self.state = if left == read {
                        ChunkState::ReadDataCrlf
                    } else {
                        ChunkState::ReadData(left - read)
                    };
                    return Ok(read);
                }
            }
        }
    }
}

/// Every JSON-RPC message in a reply, in order, to `each`.
fn messages(reply: Reply, each: impl FnMut(Value)) -> std::io::Result<()> {
    messages_until_deadline(reply, None, None, each)
}

/// Like [`messages`], but:
/// - when `stop_on_id` is `Some(id)`, stops reading an SSE stream as soon as
///   the JSON-RPC response matching `id` (with no `method`) is delivered;
/// - when `deadline` is `Some(dl)`, enforces `dl` across every read (via the
///   underlying [`DeadlineStream`] and loop checks) so fragmented lines or
///   periodic SSE keep-alives cannot extend the handshake past its deadline.
fn messages_until_deadline(
    reply: Reply,
    stop_on_id: Option<&Value>,
    deadline: Option<std::time::Instant>,
    mut each: impl FnMut(Value),
) -> std::io::Result<()> {
    let mut body = reply.body;
    if !reply.event_stream {
        // Accumulate raw bytes up to `MAX_BODY_BYTES` before UTF-8 decoding so
        // multi-byte Unicode sequences split across 4 KiB read boundaries are
        // never corrupted or rejected.
        let mut bytes = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            if let Some(dl) = deadline {
                let _ = remaining_until(dl)?;
            }
            let n = body.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if bytes.len().saturating_add(n) > MAX_BODY_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("JSON response body exceeded {MAX_BODY_BYTES} byte limit"),
                ));
            }
            bytes.extend_from_slice(&buf[..n]);
        }
        let text = std::str::from_utf8(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        if let Ok(message) = serde_json::from_str::<Value>(text.trim()) {
            each(message);
        }
        return Ok(());
    }
    // SSE: `data:` lines make an event; a blank line ends it; `:` lines are
    // comments (keep-alives).
    let mut data = String::new();
    let mut line = String::new();
    loop {
        if let Some(dl) = deadline {
            let _ = remaining_until(dl)?;
        }
        if read_bounded_line(&mut *body, &mut line, MAX_BODY_BYTES)? == 0 {
            if !data.is_empty()
                && let Ok(message) = serde_json::from_str::<Value>(&data)
            {
                each(message);
            }
            return Ok(());
        }
        let text = line.trim_end_matches(['\r', '\n']);
        if text.is_empty() {
            if !data.is_empty() {
                if let Ok(message) = serde_json::from_str::<Value>(&data) {
                    let is_match = stop_on_id.is_some_and(|exp| {
                        message.get("id") == Some(exp) && message.get("method").is_none()
                    });
                    each(message);
                    if is_match {
                        return Ok(());
                    }
                }
                data.clear();
            }
        } else if let Some(value) = text.strip_prefix("data:") {
            let fragment = value.strip_prefix(' ').unwrap_or(value);
            if data.len().saturating_add(fragment.len()).saturating_add(1) > MAX_BODY_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("SSE event exceeded {MAX_BODY_BYTES} byte limit"),
                ));
            }
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(fragment);
        }
    }
}

type Out = Arc<Mutex<Box<dyn Write + Send>>>;

fn write_line(out: &Out, message: &Value) {
    let mut out = out.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = writeln!(out, "{message}");
    let _ = out.flush();
}

fn failure(id: Value, message: String) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32603, "message": message } })
}

/// Forward one request; its reply (or an error) goes to `out`.
/// On HTTP 404 when a tracked `Mcp-Session-Id` expired (or after an earlier
/// recovery failure), transparently builds a replacement session privately,
/// publishes it, and retries once.
fn forward_request(endpoint: &Endpoint, out: &Out, id: Value, method: &str, line: &str) {
    let _ = forward_request_with_deadline(endpoint, out, id, method, line, None);
}

fn forward_request_with_deadline(
    endpoint: &Endpoint,
    out: &Out,
    id: Value,
    method: &str,
    line: &str,
    deadline: Option<std::time::Instant>,
) -> bool {
    let mut answered = false;
    let mut succeeded = false;
    let is_initialize = method == "initialize";
    let effective_deadline = deadline.or_else(|| {
        is_initialize.then(|| std::time::Instant::now() + HANDSHAKE_TIMEOUT)
    });
    let stop_on_id = is_initialize.then_some(&id);

    // If a prior recovery failed, recover before issuing this request.
    let snap = endpoint.session_snapshot();
    if !is_initialize && snap.needs_reinit {
        let _ = endpoint.recover_expired_session(snap.session_id.as_deref());
    }

    let sent_session = endpoint.current_session_id();
    let mut send_once = || -> std::io::Result<u16> {
        let reply = endpoint.post_with_deadline(line, &[], effective_deadline, is_initialize)?;
        let status = reply.status;
        if status == 404 && !is_initialize && (sent_session.is_some() || endpoint.session_snapshot().needs_reinit) {
            return Ok(status);
        }
        messages_until_deadline(reply, stop_on_id, effective_deadline, |message| {
            if is_initialize
                && let Some(version) = message
                    .get("result")
                    .and_then(|r| r.get("protocolVersion"))
                    .and_then(Value::as_str)
            {
                endpoint.set_protocol_version(version.to_owned());
            }
            if message.get("id") == Some(&id) && message.get("method").is_none() {
                answered = true;
                succeeded = (200..300).contains(&status) && message.get("result").is_some();
            }
            write_line(out, &message);
        })?;
        Ok(status)
    };

    let mut result = send_once();
    if let Ok(404) = result
        && !is_initialize
        && (sent_session.is_some() || endpoint.session_snapshot().needs_reinit)
        && endpoint.recover_expired_session(sent_session.as_deref())
    {
        result = endpoint.post(line, &[]).and_then(|reply| {
            let status = reply.status;
            messages(reply, |message| {
                if message.get("id") == Some(&id) && message.get("method").is_none() {
                    answered = true;
                    succeeded = (200..300).contains(&status) && message.get("result").is_some();
                }
                write_line(out, &message);
            })
            .map(|()| status)
        });
    }

    if !answered {
        let why = match result {
            Ok(401) => "the Zeron engine no longer knows this agent's run (it restarted?)".to_owned(),
            Ok(status) => format!("the Zeron engine answered HTTP {status}"),
            Err(err) => format!("the Zeron engine can't be reached: {err}"),
        };
        write_line(out, &failure(id, why));
    }
    succeeded
}

/// Tool-list changes, while the agent runs: a `subscriptions/listen`
/// stream, reopened when it drops, until the endpoint refuses the token.
fn listen_for_changes(endpoint: Endpoint, out: Out) {
    let body = json!({
        "jsonrpc": "2.0",
        "id": "zeron-proxy-listen",
        "method": "subscriptions/listen",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": LISTEN_VERSION,
                "io.modelcontextprotocol/clientInfo": { "name": "zeron-mcp-proxy", "version": env!("CARGO_PKG_VERSION") },
                "io.modelcontextprotocol/clientCapabilities": {},
            },
            "notifications": { "toolsListChanged": true },
        },
    })
    .to_string();
    let headers = [
        ("MCP-Protocol-Version", LISTEN_VERSION.to_owned()),
        ("Mcp-Method", "subscriptions/listen".to_owned()),
    ];
    let mut backoff = Duration::from_secs(1);
    loop {
        match endpoint.post(&body, &headers) {
            Ok(reply) if reply.status == 200 => {
                backoff = Duration::from_secs(1);
                let _ = messages(reply, |message| {
                    if message.get("method").and_then(Value::as_str)
                        == Some("notifications/tools/list_changed")
                    {
                        // As the stdio server sent it: no subscription tag.
                        write_line(
                            &out,
                            &json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" }),
                        );
                    }
                });
            }
            // The run is over (or never was): nothing more will change.
            Ok(reply) if reply.status == 401 || reply.status == 403 => return,
            _ => {}
        }
        std::thread::sleep(backoff);
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// Run until stdin closes.
pub fn run() -> anyhow::Result<()> {
    let endpoint = Endpoint::from_env()?;
    let out: Out = Arc::new(Mutex::new(Box::new(std::io::stdout())));
    let stdin = std::io::stdin();
    run_stdio(endpoint, stdin.lock(), out, HANDSHAKE_TIMEOUT)
}

fn run_stdio<R: BufRead>(
    endpoint: Endpoint,
    mut input: R,
    out: Out,
    handshake_timeout: Duration,
) -> anyhow::Result<()> {
    let mut listening = false;
    let mut handshake_deadline: Option<std::time::Instant> = None;
    let mut line = String::new();
    loop {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err.into()),
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(text) else {
            write_line(
                &out,
                &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "parse error" } }),
            );
            continue;
        };
        let method = message.get("method").and_then(Value::as_str).map(str::to_owned);
        let id = message.get("id").cloned();
        let endpoint = endpoint.clone();
        let body = text.to_owned();
        match (id, method) {
            (Some(id), Some(method)) => {
                if method == "initialize" {
                    // Run `initialize` synchronously under ONE absolute handshake
                    // deadline carried through `notifications/initialized` so the
                    // negotiated session id and protocol version are captured
                    // before any subsequent notification or `tools/list` runs.
                    let dl = std::time::Instant::now() + handshake_timeout;
                    handshake_deadline = Some(dl);
                    endpoint.remember_init(&body);
                    let ok = forward_request_with_deadline(
                        &endpoint,
                        &out,
                        id,
                        &method,
                        &body,
                        Some(dl),
                    );
                    if !ok {
                        endpoint.mark_needs_reinit();
                    }
                } else {
                    let out = out.clone();
                    std::thread::spawn(move || forward_request(&endpoint, &out, id, &method, &body));
                }
            }
            (None, Some(method)) => {
                if method == "notifications/initialized" {
                    endpoint.remember_initialized(&body);
                    let dl = handshake_deadline
                        .take()
                        .unwrap_or_else(|| std::time::Instant::now() + handshake_timeout);
                    // Send `notifications/initialized` synchronously under the same
                    // absolute handshake deadline and REQUIRE HTTP 2xx (and clean
                    // finite body completion) before entering the ready state or
                    // starting the change listener.
                    let notif_res = endpoint.post_with_deadline(&body, &[], Some(dl), false);
                    let handshake_err = match notif_res {
                        Ok(reply) if (200..300).contains(&reply.status) => {
                            // Always validate the response body through its
                            // framing boundary (even when labeled
                            // `text/event-stream`) before declaring readiness.
                            messages_until_deadline(reply, None, Some(dl), |_| {})
                                .err()
                                .map(|e| format!("reading notifications/initialized body: {e}"))
                        }
                        Ok(reply) => Some(format!(
                            "notifications/initialized rejected with HTTP {}",
                            reply.status
                        )),
                        Err(err) => Some(format!("notifications/initialized failed: {err}")),
                    };
                    if let Some(reason) = handshake_err {
                        endpoint.mark_needs_reinit();
                        anyhow::bail!("MCP handshake failed: {reason}");
                    }
                    if !listening && endpoint.should_listen_for_changes() {
                        listening = true;
                        let out = out.clone();
                        let listen = endpoint.clone();
                        std::thread::spawn(move || listen_for_changes(listen, out));
                    }
                } else {
                    // Cancels and the like: the endpoint answers 202.
                    std::thread::spawn(move || {
                        let _ = endpoint.post(&body, &[]).map(|reply| messages(reply, |_| {}));
                    });
                }
            }
            // A response to a server request: the endpoint sends none.
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_loopback_http_endpoint_is_taken() {
        let ok = Endpoint::parse("http://127.0.0.1:4321/mcp", "t".into()).unwrap();
        assert_eq!((ok.host.as_str(), ok.port, ok.path.as_str()), ("127.0.0.1", 4321, "/mcp"));
        assert!(ok.should_listen_for_changes());
        let external = Endpoint::parse("http://127.0.0.1:4321/mcp/server/linear", "t".into()).unwrap();
        assert!(!external.should_listen_for_changes());
        assert!(Endpoint::parse("http://example.com:80/mcp", "t".into()).is_err());
        assert!(Endpoint::parse("https://127.0.0.1:1/mcp", "t".into()).is_err());
    }

    #[test]
    fn chunked_sse_decodes_into_messages_in_order() {
        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\n: keep-alive\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n\n";
        let mut wire = String::new();
        for piece in [&sse[..10], &sse[10..70], &sse[70..]] {
            wire.push_str(&format!("{:x}\r\n{piece}\r\n", piece.len()));
        }
        wire.push_str("0\r\n\r\n");
        let reader = BufReader::new(Chunked::new(BufReader::new(std::io::Cursor::new(
            wire.into_bytes(),
        ))));
        let mut seen = Vec::new();
        messages(
            Reply {
                status: 200,
                event_stream: true,
                session_id: None,
                body: Box::new(reader),
            },
            |message| seen.push(message),
        )
        .unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0]["method"], "notifications/progress");
        assert_eq!(seen[1]["id"], 1);
    }

    #[test]
    fn captures_and_forwards_mcp_session_id_across_posts() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_sessions = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
        let recorded = seen_sessions.clone();
        let server = std::thread::spawn(move || {
            let reply_sessions = [Some("sess-1"), None, Some("sess-2"), None];
            for reply_sid in reply_sessions {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let mut content_length = 0usize;
                let mut incoming_sid = None;
                // Request line
                reader.read_line(&mut line).unwrap();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 {
                        break;
                    }
                    let header = line.trim_end();
                    if header.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = header.split_once(':') {
                        let k = k.trim().to_ascii_lowercase();
                        let v = v.trim();
                        if k == "content-length" {
                            content_length = v.parse().unwrap_or(0);
                        } else if k == "mcp-session-id" {
                            incoming_sid = Some(v.to_owned());
                        }
                    }
                }
                let mut body_buf = vec![0u8; content_length];
                if content_length > 0 {
                    reader.read_exact(&mut body_buf).unwrap();
                }
                recorded.lock().unwrap().push(incoming_sid);

                let resp_body = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
                let mut resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
                    resp_body.len()
                );
                if let Some(sid) = reply_sid {
                    resp.push_str(&format!("Mcp-Session-Id: {sid}\r\n"));
                }
                resp.push_str("\r\n");
                resp.push_str(resp_body);
                stream.write_all(resp.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
        });

        let endpoint = Endpoint::parse(
            &format!("http://127.0.0.1:{port}/mcp/server/linear"),
            "tok".into(),
        )
        .unwrap();
        // Cloned endpoints share the tracked session id, as spawned threads do.
        let cloned = endpoint.clone();

        let r1 = endpoint.post(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#, &[]).unwrap();
        assert_eq!(r1.status, 200);
        assert_eq!(r1.session_id.as_deref(), Some("sess-1"));

        let r2 = cloned.post(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#, &[]).unwrap();
        assert_eq!(r2.status, 200);

        let r3 = endpoint.post(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call"}"#, &[]).unwrap();
        assert_eq!(r3.status, 200);
        assert_eq!(r3.session_id.as_deref(), Some("sess-2"));

        let r4 = cloned.post(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call"}"#, &[]).unwrap();
        assert_eq!(r4.status, 200);

        server.join().unwrap();
        assert_eq!(
            *seen_sessions.lock().unwrap(),
            vec![
                None,
                Some("sess-1".to_owned()),
                Some("sess-1".to_owned()),
                Some("sess-2".to_owned()),
            ]
        );
    }

    #[test]
    fn recovers_from_404_expired_session_and_forwards_protocol_version() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::<(String, Option<String>, Option<String>)>::new()));
        let recorded = seen.clone();
        let server = std::thread::spawn(move || {
            // 1. initial initialize -> sess-old + protocolVersion 2025-06-18
            // 2. tools/call with sess-old -> 404 Session Expired
            // 3. replay initialize (no session id) -> sess-new
            // 4. replay notifications/initialized with sess-new -> 202
            // 5. retry tools/call with sess-new + MCP-Protocol-Version -> 200 OK
            for step in 0..5 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let mut content_length = 0usize;
                let mut sid = None;
                let mut proto = None;
                reader.read_line(&mut line).unwrap();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 {
                        break;
                    }
                    let header = line.trim_end();
                    if header.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = header.split_once(':') {
                        let k = k.trim().to_ascii_lowercase();
                        let v = v.trim();
                        match k.as_str() {
                            "content-length" => content_length = v.parse().unwrap_or(0),
                            "mcp-session-id" => sid = Some(v.to_owned()),
                            "mcp-protocol-version" => proto = Some(v.to_owned()),
                            _ => {}
                        }
                    }
                }
                let mut body_buf = vec![0u8; content_length];
                if content_length > 0 {
                    reader.read_exact(&mut body_buf).unwrap();
                }
                let msg: Value = serde_json::from_slice(&body_buf).unwrap();
                let method = msg["method"].as_str().unwrap_or("").to_owned();
                recorded.lock().unwrap().push((method, sid, proto));

                let (status_line, reply_sid, body) = match step {
                    0 => (
                        "200 OK",
                        Some("sess-old"),
                        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}"#,
                    ),
                    1 => ("404 Not Found", None, r#"{"error":"session expired"}"#),
                    2 => (
                        "200 OK",
                        Some("sess-new"),
                        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}"#,
                    ),
                    3 => ("202 Accepted", None, ""),
                    _ => (
                        "200 OK",
                        None,
                        r#"{"jsonrpc":"2.0","id":2,"result":{"ok":true}}"#,
                    ),
                };
                let mut resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
                    body.len()
                );
                if let Some(s) = reply_sid {
                    resp.push_str(&format!("Mcp-Session-Id: {s}\r\n"));
                }
                resp.push_str("\r\n");
                resp.push_str(body);
                stream.write_all(resp.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
        });

        let endpoint = Endpoint::parse(
            &format!("http://127.0.0.1:{port}/mcp/server/linear"),
            "tok".into(),
        )
        .unwrap();
        let out: Out = Arc::new(Mutex::new(Box::new(Vec::<u8>::new())));
        let init_line = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#;
        endpoint.remember_init(init_line);
        forward_request(&endpoint, &out, json!(1), "initialize", init_line);

        let call_line = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"ping"}}"#;
        forward_request(&endpoint, &out, json!(2), "tools/call", call_line);

        server.join().unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                ("initialize".into(), None, None),
                ("tools/call".into(), Some("sess-old".into()), Some("2025-06-18".into())),
                ("initialize".into(), None, None),
                ("notifications/initialized".into(), Some("sess-new".into()), Some("2025-06-18".into())),
                ("tools/call".into(), Some("sess-new".into()), Some("2025-06-18".into())),
            ]
        );
    }

    #[test]
    fn late_response_from_older_generation_cannot_rollback_session_id() {
        let endpoint = Endpoint::parse("http://127.0.0.1:4321/mcp/server/linear", "tok".into()).unwrap();
        endpoint.set_session_id_if_gen("sess-A".into(), 0, true);
        assert_eq!(endpoint.current_session_id().as_deref(), Some("sess-A"));
        // Simulate a 404 recovery publishing sess-B at generation 1.
        {
            let mut st = endpoint.session.lock().unwrap();
            st.session_id = Some("sess-B".into());
            st.generation = 1;
            st.needs_reinit = false;
        }
        // A slower response that started in generation 0 echoing sess-A MUST NOT overwrite sess-B.
        endpoint.set_session_id_if_gen("sess-A".into(), 0, false);
        assert_eq!(endpoint.current_session_id().as_deref(), Some("sess-B"));
    }

    #[test]
    fn initial_handshake_rejects_non_2xx_initialized_and_enforces_deadline_across_keepalives() {
        // Case 1: notifications/initialized returns 500 -> proxy refuses ready state & returns error.
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_methods = Arc::new(Mutex::new(Vec::<String>::new()));
        let recorded = seen_methods.clone();
        let srv = std::thread::spawn(move || {
            for step in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let mut len = 0usize;
                reader.read_line(&mut line).unwrap();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 {
                        break;
                    }
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.trim().eq_ignore_ascii_case("content-length")
                    {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; len];
                if len > 0 {
                    reader.read_exact(&mut body).unwrap();
                }
                let msg: Value = serde_json::from_slice(&body).unwrap();
                recorded
                    .lock()
                    .unwrap()
                    .push(msg["method"].as_str().unwrap_or("").to_owned());
                let resp = if step == 0 {
                    let b = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}"#;
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: s1\r\nContent-Length: {}\r\n\r\n{b}", b.len())
                } else {
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n".to_owned()
                };
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });
        let ep = Endpoint::parse(&format!("http://127.0.0.1:{port}/mcp/server/linear"), "tok".into()).unwrap();
        let stdin_payload = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n"
        );
        let out: Out = Arc::new(Mutex::new(Box::new(Vec::<u8>::new())));
        let err = run_stdio(ep, std::io::Cursor::new(stdin_payload), out, Duration::from_secs(5))
            .unwrap_err();
        assert!(err.to_string().contains("500"), "{err}");
        srv.join().unwrap();
        assert_eq!(
            *seen_methods.lock().unwrap(),
            vec!["initialize".to_owned(), "notifications/initialized".to_owned()],
            "tools/list must never be forwarded after notifications/initialized fails"
        );

        // Case 2: periodic SSE keepalives during initialize cannot extend past the single deadline.
        let listener2 = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port2 = listener2.local_addr().unwrap().port();
        let srv2 = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener2.accept() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 {
                    if line.trim().is_empty() {
                        break;
                    }
                    line.clear();
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                );
                for _ in 0..20 {
                    if stream.write_all(b": keep-alive\n\n").is_err() {
                        break;
                    }
                    let _ = stream.flush();
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        });
        let ep2 = Endpoint::parse(&format!("http://127.0.0.1:{port2}/mcp/server/linear"), "tok".into()).unwrap();
        let out_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        struct SharedVec(Arc<Mutex<Vec<u8>>>);
        impl Write for SharedVec {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let out2: Out = Arc::new(Mutex::new(Box::new(SharedVec(out_buf.clone()))));
        let started = std::time::Instant::now();
        let ok = forward_request_with_deadline(
            &ep2,
            &out2,
            json!(1),
            "initialize",
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            Some(started + Duration::from_millis(250)),
        );
        assert!(!ok, "keepalive-only initialize must fail at deadline");
        assert!(
            started.elapsed() < Duration::from_millis(900),
            "periodic keepalives must not extend handshake deadline (took {:?})",
            started.elapsed()
        );
        let written = String::from_utf8(out_buf.lock().unwrap().clone()).unwrap();
        assert!(written.contains("\"error\""), "{written}");
        let _ = srv2.join();
    }

    #[test]
    fn json_reply_preserves_multibyte_unicode_split_across_4kib_boundary() {
        // Place a 2-byte UTF-8 character (`é` = 0xC3 0xA9) and a 4-byte emoji
        // (`🚀` = 0xF0 0x9F 0x9A 0x80) right across byte 4096 so a naive
        // per-chunk `from_utf8` fails while whole-body decoding succeeds.
        let prefix = "a".repeat(4070);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "result": { "text": format!("{prefix}é🚀done") }
        })
        .to_string();
        assert!(payload.len() > 4096);
        let mut seen = Vec::new();
        messages(
            Reply {
                status: 200,
                event_stream: false,
                session_id: None,
                body: Box::new(BufReader::new(std::io::Cursor::new(payload.into_bytes()))),
            },
            |m| seen.push(m),
        )
        .unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0]["id"], 7);
        assert!(seen[0]["result"]["text"].as_str().unwrap().ends_with("é🚀done"));
    }

    #[test]
    fn fragmented_partial_line_and_oversized_header_respect_deadline_and_caps() {
        // Case 1: Server trickles 1 byte every 40ms with no newline -> must hit
        // the 250ms absolute handshake deadline promptly instead of outlasting it.
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 {
                    if line.trim().is_empty() {
                        break;
                    }
                    line.clear();
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: ",
                );
                for _ in 0..30 {
                    if stream.write_all(b"a").is_err() {
                        break;
                    }
                    let _ = stream.flush();
                    std::thread::sleep(Duration::from_millis(40));
                }
            }
        });
        let ep = Endpoint::parse(&format!("http://127.0.0.1:{port}/mcp/server/linear"), "tok".into()).unwrap();
        let out: Out = Arc::new(Mutex::new(Box::new(Vec::<u8>::new())));
        let started = std::time::Instant::now();
        let ok = forward_request_with_deadline(
            &ep,
            &out,
            json!(1),
            "initialize",
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            Some(started + Duration::from_millis(250)),
        );
        assert!(!ok, "trickled partial SSE line must fail at deadline");
        assert!(
            started.elapsed() < Duration::from_millis(900),
            "trickled partial line outlasted handshake deadline: {:?}",
            started.elapsed()
        );
        let _ = srv.join();

        // Case 2: Oversized single HTTP header line (> 16 KiB) is rejected.
        let huge_header = format!(
            "HTTP/1.1 200 OK\r\nX-Huge: {}\r\n\r\n",
            "x".repeat(MAX_HEADER_LINE_BYTES + 100)
        );
        assert!(read_reply(std::io::Cursor::new(huge_header.into_bytes())).is_err());
    }

    /// Finding #19 (Round 4): truncated HTTP response headers, truncated
    /// `Content-Length` bodies, and truncated/malformed chunked framing (including
    /// missing terminating chunk or trailers) MUST return `UnexpectedEof` /
    /// `InvalidData` rather than cleanly completing an initialized handshake.
    #[test]
    fn truncated_http_headers_and_chunked_bodies_fail_with_unexpected_eof() {
        // 1. Truncated status line or headers without terminating empty line.
        for bad in [
            "HTTP/1.1 200 OK",
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n",
            "HTTP/1.1 202 Accepted\r\nX-Foo: bar",
        ] {
            let err = read_reply(std::io::Cursor::new(bad.as_bytes().to_vec()))
                .err()
                .expect("truncated header must fail");
            assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof, "{bad:?}");
        }

        // 2. Truncated Content-Length body.
        let trunc_cl = b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\nshort".to_vec();
        let reply = read_reply(std::io::Cursor::new(trunc_cl)).unwrap();
        let err = messages(reply, |_| {}).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);

        // 3. Truncated chunked bodies: missing terminating `0\r\n\r\n`, mid-chunk EOF,
        //    missing chunk CRLF, and truncated trailers.
        for bad_chunked in [
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX-Trailer: ok\r\n",
        ] {
            let reply = read_reply(std::io::Cursor::new(bad_chunked.as_bytes().to_vec())).unwrap();
            let err = messages(reply, |_| {}).unwrap_err();
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::UnexpectedEof,
                "truncated chunked must return UnexpectedEof: {bad_chunked:?}"
            );
        }

        // 4. Malformed chunk framing (bare LF, bad chunk delimiter, invalid trailer).
        for malformed in [
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\n\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}XX0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nNotAHeader\r\n\r\n",
        ] {
            let reply = read_reply(std::io::Cursor::new(malformed.as_bytes().to_vec())).unwrap();
            let err = messages(reply, |_| {}).unwrap_err();
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::InvalidData,
                "malformed chunked must return InvalidData: {malformed:?}"
            );
        }

        // 5. Valid chunked JSON reply with valid trailer succeeds cleanly.
        let valid = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n25\r\n{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n\r\n0\r\nX-Check: ok\r\n\r\n";
        let reply = read_reply(std::io::Cursor::new(valid.as_bytes().to_vec())).unwrap();
        let mut seen = Vec::new();
        messages(reply, |m| seen.push(m)).unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0]["id"], 1);

        // 6. Finding #8 (Round 5): invalid/conflicting framing headers MUST be rejected.
        for bad_headers in [
            "HTTP/1.1 200 OK\r\nContent-Length: abc\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: -5\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 10\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 5, 10\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nBrokenHeaderWithoutColon\r\n\r\n",
            // Finding #10 (Round 6): strict HTTP/1.x status-line grammar.
            "GARBAGE 200 OK\r\nContent-Length: 0\r\n\r\n",
            "HTTP/2 200 OK\r\nContent-Length: 0\r\n\r\n",
            " HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1\t200 OK\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 0200 OK\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 +200 OK\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 20 OK\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 999 OK\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200OK\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 202\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\rExtra\r\nContent-Length: 0\r\n\r\n",
        ] {
            let err = read_reply(std::io::Cursor::new(bad_headers.as_bytes().to_vec()))
                .err()
                .expect("invalid/conflicting framing header must fail");
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::InvalidData,
                "expected InvalidData for {bad_headers:?}"
            );
        }
        // Valid HTTP/1.0 and empty-reason HTTP/1.1 (with required trailing SP) status lines parse cleanly.
        for valid in [
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 202 \r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.0 200 OK\r\nContent-Length: 0\r\n\r\n",
        ] {
            let reply = read_reply(std::io::Cursor::new(valid.as_bytes().to_vec())).unwrap();
            assert!((200..300).contains(&reply.status));
        }

        // 7. Finding #8 (Round 5): public startup path (`run_stdio`) MUST reject
        //    a truncated finite `notifications/initialized` response even when
        //    labeled `Content-Type: text/event-stream`.
        for notif_wire in [
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 32\r\n\r\ndata: partial",
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n",
        ] {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let seen_methods = Arc::new(Mutex::new(Vec::<String>::new()));
            let recorded = seen_methods.clone();
            let wire = notif_wire.to_owned();
            let srv = std::thread::spawn(move || {
                for step in 0..2 {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    let mut len = 0usize;
                    reader.read_line(&mut line).unwrap();
                    loop {
                        line.clear();
                        reader.read_line(&mut line).unwrap();
                        if line.trim().is_empty() {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            len = v.trim().parse().unwrap_or(0);
                        }
                    }
                    let mut body = vec![0u8; len];
                    reader.read_exact(&mut body).unwrap();
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    recorded.lock().unwrap().push(
                        parsed
                            .get("method")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                    );
                    let resp = if step == 0 {
                        let b = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: s1\r\nContent-Length: {}\r\n\r\n{b}",
                            b.len()
                        )
                    } else {
                        wire.clone()
                    };
                    stream.write_all(resp.as_bytes()).unwrap();
                }
            });
            let ep = Endpoint::parse(
                &format!("http://127.0.0.1:{port}/mcp/server/linear"),
                "tok".into(),
            )
            .unwrap();
            let stdin_payload = concat!(
                "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
                "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
                "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n"
            );
            let out: Out = Arc::new(Mutex::new(Box::new(Vec::<u8>::new())));
            let err = run_stdio(
                ep,
                std::io::Cursor::new(stdin_payload),
                out,
                Duration::from_secs(5),
            )
            .unwrap_err();
            assert!(
                err.to_string().contains("MCP handshake failed"),
                "truncated SSE initialized must fail handshake: {err}"
            );
            srv.join().unwrap();
            assert_eq!(
                *seen_methods.lock().unwrap(),
                vec![
                    "initialize".to_owned(),
                    "notifications/initialized".to_owned()
                ],
                "tools/list must never be forwarded after truncated SSE initialized"
            );
        }
    }
}
