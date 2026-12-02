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

    fn set_session_id(&self, sid: String) {
        if is_valid_header_value(&sid) {
            let mut st = self
                .session
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.session_id = Some(sid);
            st.needs_reinit = false;
        }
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
    /// `notifications/initialized`) without clearing the live session state
    /// until the full handshake succeeds, then atomically publish it and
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

        // Step 1: Send fresh `initialize` privately (no session / protocol headers, no shared mutation).
        let reply = match self.post_raw(&init_body, None, None, &[], Some(HANDSHAKE_TIMEOUT)) {
            Ok(r) if r.status == 200 => r,
            _ => {
                self.session
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .needs_reinit = true;
                return false;
            }
        };
        let candidate_sid = reply
            .session_id
            .clone()
            .filter(|s| is_valid_header_value(s));
        let mut candidate_version: Option<String> = None;
        let mut got_init_result = false;
        let read_res = messages_until(
            reply,
            init_id.as_ref(),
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
            self.session
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .needs_reinit = true;
            return false;
        }

        // Step 2: Send `notifications/initialized` using ONLY the private candidate session,
        // and verify HTTP 2xx before publishing.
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
            Some(HANDSHAKE_TIMEOUT),
        ) {
            Ok(notif_reply) if (200..300).contains(&notif_reply.status) => {
                // Only drain finite non-SSE bodies so an open stream can't stall recovery.
                if !notif_reply.event_stream {
                    let _ = messages(notif_reply, |_| {});
                }
                true
            }
            _ => false,
        };
        if !notif_ok {
            self.session
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .needs_reinit = true;
            return false;
        }

        // Step 3: Atomically publish the validated replacement session.
        let mut st = self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.session_id = candidate_sid;
        st.protocol_version = candidate_version;
        st.needs_reinit = false;
        true
    }

    /// POST `body` using the current published session headers.
    fn post(&self, body: &str, extra: &[(&str, String)]) -> std::io::Result<Reply> {
        self.post_with_timeout(body, extra, None)
    }

    fn post_with_timeout(
        &self,
        body: &str,
        extra: &[(&str, String)],
        read_timeout: Option<Duration>,
    ) -> std::io::Result<Reply> {
        let snap = self.session_snapshot();
        let has_session_override = extra
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("mcp-session-id"));
        let has_version_override = extra
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("mcp-protocol-version"));
        let sid = (!has_session_override)
            .then_some(snap.session_id.as_deref())
            .flatten();
        let ver = (!has_version_override)
            .then_some(snap.protocol_version.as_deref())
            .flatten();
        let reply = self.post_raw(body, sid, ver, extra, read_timeout)?;
        if let Some(ref new_sid) = reply.session_id {
            self.set_session_id(new_sid.clone());
        }
        Ok(reply)
    }

    fn post_raw(
        &self,
        body: &str,
        session_id: Option<&str>,
        protocol_version: Option<&str>,
        extra: &[(&str, String)],
        read_timeout: Option<Duration>,
    ) -> std::io::Result<Reply> {
        let addr = (self.host.as_str(), self.port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| std::io::Error::other("could not resolve loopback MCP endpoint"))?;
        let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        if let Some(timeout) = read_timeout {
            let _ = stream.set_read_timeout(Some(timeout));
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
        stream.write_all(head.as_bytes())?;
        stream.write_all(body.as_bytes())?;
        stream.flush()?;
        read_reply(stream)
    }
}

struct Reply {
    status: u16,
    event_stream: bool,
    session_id: Option<String>,
    body: Box<dyn BufRead + Send>,
}

fn read_reply(stream: TcpStream) -> std::io::Result<Reply> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let status = line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| std::io::Error::other(format!("bad status line: {line:?}")))?;
    let mut length: Option<u64> = None;
    let mut chunked = false;
    let mut event_stream = false;
    let mut session_id: Option<String> = None;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let header = line.trim_end();
        if header.is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().ok(),
            "transfer-encoding" => chunked = value.eq_ignore_ascii_case("chunked"),
            "content-type" => {
                event_stream = value.to_ascii_lowercase().starts_with("text/event-stream")
            }
            "mcp-session-id" if !value.is_empty() => session_id = Some(value.to_owned()),
            _ => {}
        }
    }
    let body: Box<dyn BufRead + Send> = if chunked {
        Box::new(BufReader::new(Chunked { inner: reader, left: 0, done: false }))
    } else if let Some(length) = length {
        Box::new(BufReader::new(reader.take(length)))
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

/// A `Transfer-Encoding: chunked` body, decoded.
struct Chunked<R> {
    inner: R,
    left: usize,
    done: bool,
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.done {
            return Ok(0);
        }
        if self.left == 0 {
            let mut size = String::new();
            // The CRLF ending the previous chunk, then the size line.
            loop {
                size.clear();
                if self.inner.read_line(&mut size)? == 0 {
                    self.done = true;
                    return Ok(0);
                }
                if !size.trim().is_empty() {
                    break;
                }
            }
            let hex = size.trim().split(';').next().unwrap_or("0");
            self.left = usize::from_str_radix(hex, 16)
                .map_err(|_| std::io::Error::other(format!("bad chunk size: {size:?}")))?;
            if self.left == 0 {
                self.done = true;
                return Ok(0);
            }
        }
        let want = buf.len().min(self.left);
        let read = self.inner.read(&mut buf[..want])?;
        if read == 0 {
            self.done = true;
        }
        self.left -= read;
        Ok(read)
    }
}

/// Every JSON-RPC message in a reply, in order, to `each`.
fn messages(reply: Reply, each: impl FnMut(Value)) -> std::io::Result<()> {
    messages_until(reply, None, each)
}

/// Like [`messages`], but when `stop_on_id` is `Some(id)` stops reading an SSE
/// stream as soon as the JSON-RPC response matching `id` (with no `method`) is
/// delivered — so an upstream that leaves its `initialize` SSE stream open
/// cannot stall the proxy's stdin loop.
fn messages_until(
    reply: Reply,
    stop_on_id: Option<&Value>,
    mut each: impl FnMut(Value),
) -> std::io::Result<()> {
    let mut body = reply.body;
    if !reply.event_stream {
        let mut text = String::new();
        body.read_to_string(&mut text)?;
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
        line.clear();
        if body.read_line(&mut line)? == 0 {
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
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
        }
    }
}

type Out = Arc<Mutex<std::io::Stdout>>;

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
    let mut answered = false;
    let is_initialize = method == "initialize";
    let read_timeout = is_initialize.then_some(HANDSHAKE_TIMEOUT);
    let stop_on_id = is_initialize.then_some(&id);

    // If a prior recovery failed, recover before issuing this request.
    let snap = endpoint.session_snapshot();
    if !is_initialize && snap.needs_reinit {
        let _ = endpoint.recover_expired_session(snap.session_id.as_deref());
    }

    let sent_session = endpoint.current_session_id();
    let mut send_once = || -> std::io::Result<u16> {
        let reply = endpoint.post_with_timeout(line, &[], read_timeout)?;
        let status = reply.status;
        if status == 404 && !is_initialize && (sent_session.is_some() || endpoint.session_snapshot().needs_reinit) {
            return Ok(status);
        }
        messages_until(reply, stop_on_id, |message| {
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
    let out: Out = Arc::new(Mutex::new(std::io::stdout()));
    let mut listening = false;
    let stdin = std::io::stdin();
    let mut line = String::new();
    let mut input = stdin.lock();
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
                    // Run `initialize` synchronously so the negotiated session id
                    // and protocol version are captured before any subsequent
                    // notification or `tools/list` runs.
                    endpoint.remember_init(&body);
                    forward_request(&endpoint, &out, id, &method, &body);
                } else {
                    let out = out.clone();
                    std::thread::spawn(move || forward_request(&endpoint, &out, id, &method, &body));
                }
            }
            (None, Some(method)) => {
                if method == "notifications/initialized" {
                    endpoint.remember_initialized(&body);
                    // Send `notifications/initialized` synchronously under a
                    // bounded handshake timeout before accepting the next stdin
                    // line (`tools/list`), and never wait for EOF on an open SSE
                    // stream so stdin cannot stall.
                    if let Ok(reply) = endpoint.post_with_timeout(&body, &[], Some(HANDSHAKE_TIMEOUT))
                        && !reply.event_stream
                    {
                        let _ = messages(reply, |_| {});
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
        let reader = BufReader::new(Chunked {
            inner: BufReader::new(std::io::Cursor::new(wire.into_bytes())),
            left: 0,
            done: false,
        });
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
        let out: Out = Arc::new(Mutex::new(std::io::stdout()));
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
}
