//! Fast-path, std-only stateless CLI for coding agents (`zeron mcp …` and
//! `zeron tool …`).
//!
//! Invoked at the top of `main()` before clap, tokio, or engine initialization
//! (just like [`crate::proxy`]): ~2 ms startup, ~2 MB transient RSS, zero
//! persistent child processes. Every invocation authenticates to the engine's
//! loopback [`crate::http::McpHttpServer`] using the run-scoped `ZERON_MCP_URL`
//! and `ZERON_MCP_TOKEN_FILE` (`0600` file, deleted and revoked when the run
//! ends) so calls automatically act as the calling chat.

use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde_json::{Value, json};

use crate::pool::{
    PooledCallResult, PooledServerInfo, PooledToolSchema, PooledToolSummary, summarize_description,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// `wait_for_turn` / long tool calls may legitimately run up to an hour.
const READ_TIMEOUT: Duration = Duration::from_secs(3700);
/// Hard memory cap on HTTP responses read by the stateless CLI.
const MAX_CLI_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
/// Hard byte cap on HTTP status line + headers.
const MAX_CLI_HEADER_BYTES: usize = 64 * 1024;
/// Hard byte cap on aggregate HTTP chunked trailer lines.
const MAX_CLI_TRAILER_BYTES: usize = 64 * 1024;
/// Hard byte cap on any single HTTP header or chunk-size line.
const MAX_CLI_LINE_BYTES: usize = 16 * 1024;
const SUMMARY_MAX_CHARS: usize = 140;

fn next_rpc_id() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("cli-{}-{nanos}-{seq}", std::process::id())
}

const MCP_USAGE: &str = "\
Usage:
  zeron mcp servers [--json]
  zeron mcp tools [<server>] [--search <query>] [--refresh] [--json]
  zeron mcp schema <server> <tool> [--json]
  zeron mcp call <server> <tool> [<json_args>] [--stdin] [--json]";

const TOOL_USAGE: &str = "\
Usage:
  zeron tool list [--search <query>] [--json]
  zeron tool schema <name> [--json]
  zeron tool call <name> [<json_args>] [--stdin] [--json]";

/// Check process argv and handle fast-path agent CLI commands before clap or
/// tokio initializes. Uses `args_os()` so unrelated invocations carrying
/// non-UTF-8 paths never panic; returns `None` for every non-fast-path command
/// so the regular CLI (including `zeron mcp` stdio server and `zeron mcp
/// list|add|…` admin commands) runs untouched.
pub fn try_fast_path() -> Option<anyhow::Result<()>> {
    let mut os_args = std::env::args_os().skip(1);
    let first = os_args.next()?;
    let first_str = first.to_str()?;
    match first_str {
        "tool" => {
            let collected = match collect_utf8_args(os_args) {
                Ok(v) => v,
                Err(err) => return Some(Err(err)),
            };
            if wants_help(&collected) {
                return None;
            }
            Some(run_tool_command(&collected))
        }
        "mcp" => {
            let second = os_args.next()?;
            let sub = second.to_str()?;
            if !matches!(sub, "servers" | "tools" | "schema" | "call") {
                return None;
            }
            let mut collected = vec![sub.to_owned()];
            match collect_utf8_args(os_args) {
                Ok(rest) => collected.extend(rest),
                Err(err) => return Some(Err(err)),
            }
            if wants_help(&collected) {
                return None;
            }
            Some(run_mcp_command(&collected))
        }
        _ => None,
    }
}

fn collect_utf8_args(
    iter: impl Iterator<Item = std::ffi::OsString>,
) -> anyhow::Result<Vec<String>> {
    let mut out = Vec::new();
    for raw in iter {
        match raw.into_string() {
            Ok(s) => out.push(s),
            Err(bad) => anyhow::bail!(
                "argument is not valid UTF-8: {}",
                bad.to_string_lossy()
            ),
        }
    }
    Ok(out)
}

fn wants_help(args: &[String]) -> bool {
    if args.is_empty() || args[0] == "help" {
        return true;
    }
    for arg in args {
        if arg == "--" {
            return false;
        }
        if arg == "-h" || arg == "--help" {
            return true;
        }
    }
    false
}

/// Entrypoint for `zeron mcp servers|tools|schema|call …` (also callable from
/// clap dispatch if routed through a wrapper binary).
pub fn run_mcp_command(args: &[String]) -> anyhow::Result<()> {
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    if wants_help(args) {
        writeln!(stdout, "{MCP_USAGE}")?;
        return Ok(());
    }
    let endpoint = ClientEndpoint::from_env()?;
    exec_mcp(&endpoint, args, None, &mut stdout, &mut stderr)
}

/// Entrypoint for `zeron tool list|schema|call …`.
pub fn run_tool_command(args: &[String]) -> anyhow::Result<()> {
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    if wants_help(args) {
        writeln!(stdout, "{TOOL_USAGE}")?;
        return Ok(());
    }
    let endpoint = ClientEndpoint::from_env()?;
    exec_tool(&endpoint, args, None, &mut stdout, &mut stderr)
}

#[derive(Clone)]
struct ClientEndpoint {
    host: String,
    port: u16,
    mcp_path: String,
    token: String,
    #[cfg(unix)]
    socket: Option<std::path::PathBuf>,
}

impl std::fmt::Debug for ClientEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("ClientEndpoint");
        s.field("origin", &format!("{}:{}", self.host, self.port))
            .field("token", &"[REDACTED]");
        #[cfg(unix)]
        s.field("has_socket", &self.socket.is_some());
        s.finish()
    }
}

impl ClientEndpoint {
    fn from_env() -> anyhow::Result<Self> {
        if let Ok(path) = std::env::var(zeron_proto::McpServer::RUN_FILE_ENV)
            && !path.trim().is_empty()
        {
            return Self::from_run_file(path.trim());
        }
        let url = std::env::var(zeron_proto::McpServer::URL_ENV).map_err(|_| {
            anyhow::anyhow!(
                "neither {} nor {} is set — run this from a Zeron agent session (or use `zeron mcp list` to manage configured servers)",
                zeron_proto::McpServer::RUN_FILE_ENV,
                zeron_proto::McpServer::URL_ENV,
            )
        })?;
        let token = read_token_from_env()?;
        Self::parse(&url, token)
    }

    fn from_run_file(path: &str) -> anyhow::Result<Self> {
        let raw = std::fs::read_to_string(path).map_err(|err| {
            anyhow::anyhow!(
                "could not read {} ({path}): {err}",
                zeron_proto::McpServer::RUN_FILE_ENV
            )
        })?;
        let val: Value = serde_json::from_str(raw.trim()).map_err(|err| {
            anyhow::anyhow!(
                "invalid JSON in {} ({path}): {err}",
                zeron_proto::McpServer::RUN_FILE_ENV
            )
        })?;
        let url = val
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!("{} missing `url`", zeron_proto::McpServer::RUN_FILE_ENV)
            })?;
        let token = val
            .get("token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!("{} missing `token`", zeron_proto::McpServer::RUN_FILE_ENV)
            })?;
        let mut ep = Self::parse(url, token.to_owned())?;
        #[cfg(unix)]
        {
            ep.socket = val
                .get("socket")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(std::path::PathBuf::from);
        }
        Ok(ep)
    }

    fn parse(url: &str, token: String) -> anyhow::Result<Self> {
        let rest = url
            .trim()
            .strip_prefix("http://")
            .ok_or_else(|| anyhow::anyhow!("MCP endpoint URL must start with http://"))?;
        let (authority, path) = match rest.find('/') {
            Some(slash) => (&rest[..slash], &rest[slash..]),
            None => (rest, "/mcp"),
        };
        // Strip any query string from authority when there is no `/` before `?`.
        let authority = authority.split('?').next().unwrap_or(authority);
        let (host, port) = authority
            .rsplit_once(':')
            .ok_or_else(|| anyhow::anyhow!("MCP endpoint URL is missing a port"))?;
        if host != "127.0.0.1" && host != "localhost" && host != "[::1]" {
            anyhow::bail!("refusing non-loopback MCP endpoint");
        }
        let port: u16 = port
            .parse()
            .map_err(|_| anyhow::anyhow!("MCP endpoint URL has an invalid port"))?;
        let mcp_path = if path.is_empty() || path == "/" {
            "/mcp".to_owned()
        } else {
            path.to_owned()
        };
        Ok(Self {
            host: host.to_owned(),
            port,
            mcp_path,
            token,
            #[cfg(unix)]
            socket: None,
        })
    }

    fn request(&self, method: &str, path: &str, body: Option<&str>) -> anyhow::Result<(u16, Value)> {
        self.request_expecting_id(method, path, body, None)
    }

    fn request_expecting_id(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
        expected_id: Option<&Value>,
    ) -> anyhow::Result<(u16, Value)> {
        let payload = body.unwrap_or("");
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}:{}\r\nAuthorization: Bearer {}\r\nAccept: application/json\r\nX-Zeron-Cli: 1\r\nConnection: close\r\n",
            self.host, self.port, self.token
        );
        if body.is_some() {
            head.push_str("Content-Type: application/json\r\n");
            head.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        }
        head.push_str("\r\n");

        #[cfg(unix)]
        if let Some(ref sock_path) = self.socket {
            let mut stream = std::os::unix::net::UnixStream::connect(sock_path).map_err(|e| {
                anyhow::anyhow!("could not connect to Zeron local MCP socket: {e}")
            })?;
            let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
            let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
            stream.write_all(head.as_bytes())?;
            if !payload.is_empty() {
                stream.write_all(payload.as_bytes())?;
            }
            stream.flush()?;
            return read_http_response_value(stream, expected_id);
        }

        let connect_host = self.host.trim_matches(['[', ']']);
        let addr = (connect_host, self.port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| anyhow::anyhow!("could not resolve loopback MCP endpoint"))?;
        let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
            .map_err(|e| anyhow::anyhow!("could not connect to Zeron MCP endpoint: {e}"))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        let _ = stream.set_read_timeout(Some(READ_TIMEOUT));

        stream.write_all(head.as_bytes())?;
        if !payload.is_empty() {
            stream.write_all(payload.as_bytes())?;
        }
        stream.flush()?;

        read_http_response_value(stream, expected_id)
    }
}

/// Incremental SSE event parser that feeds arbitrary decoded byte chunks,
/// handles both `\r\n` and `\n` line endings, and returns the matching
/// JSON-RPC response immediately without waiting for stream EOF.
struct SseStreamMatcher<'a> {
    expected_id: Option<&'a Value>,
    line_buf: Vec<u8>,
    data: String,
    fallback: Option<Value>,
    total_bytes: usize,
}

impl<'a> SseStreamMatcher<'a> {
    fn new(expected_id: Option<&'a Value>) -> Self {
        Self {
            expected_id,
            line_buf: Vec::new(),
            data: String::new(),
            fallback: None,
            total_bytes: 0,
        }
    }

    fn dispatch_event(&mut self) -> anyhow::Result<Option<Value>> {
        if self.data.is_empty() {
            return Ok(None);
        }
        let payload = std::mem::take(&mut self.data);
        let val: Value = serde_json::from_str(&payload)
            .map_err(|err| anyhow::anyhow!("malformed JSON in SSE event: {err}"))?;
        if val.get("method").is_some() {
            return Ok(None);
        }
        if let Some(exp) = self.expected_id {
            if val.get("id") == Some(exp) {
                return Ok(Some(val));
            }
            return Ok(None);
        }
        self.fallback = Some(val);
        Ok(None)
    }

    fn feed_line(&mut self, raw_line: &[u8]) -> anyhow::Result<Option<Value>> {
        let line_str = std::str::from_utf8(raw_line)
            .map_err(|e| anyhow::anyhow!("SSE stream is not valid UTF-8: {e}"))?;
        let line = line_str.strip_suffix('\r').unwrap_or(line_str);
        if line.is_empty() {
            return self.dispatch_event();
        }
        if line.starts_with(':') {
            return Ok(None);
        }
        if let Some(rest) = line.strip_prefix("data:") {
            if !self.data.is_empty() {
                self.data.push('\n');
            }
            self.data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        }
        Ok(None)
    }

    fn push(&mut self, bytes: &[u8]) -> anyhow::Result<Option<Value>> {
        self.total_bytes = self.total_bytes.saturating_add(bytes.len());
        if self.total_bytes > MAX_CLI_RESPONSE_BYTES {
            anyhow::bail!("HTTP response exceeded {MAX_CLI_RESPONSE_BYTES} byte limit");
        }
        let mut slice = bytes;
        while let Some(nl) = slice.iter().position(|&b| b == b'\n') {
            self.line_buf.extend_from_slice(&slice[..nl]);
            let line = std::mem::take(&mut self.line_buf);
            if let Some(found) = self.feed_line(&line)? {
                return Ok(Some(found));
            }
            slice = &slice[nl + 1..];
        }
        if !slice.is_empty() {
            self.line_buf.extend_from_slice(slice);
        }
        Ok(None)
    }

    fn finish(mut self) -> anyhow::Result<Option<Value>> {
        if !self.line_buf.is_empty() {
            let tail = std::mem::take(&mut self.line_buf);
            if let Some(found) = self.feed_line(&tail)? {
                return Ok(Some(found));
            }
        }
        if let Some(found) = self.dispatch_event()? {
            return Ok(Some(found));
        }
        Ok(self.fallback)
    }
}

fn decode_http_payload(
    status: u16,
    is_sse: bool,
    raw: &str,
    expected_id: Option<&Value>,
) -> anyhow::Result<Value> {
    if is_sse {
        let parsed = parse_sse_response(raw, expected_id)?;
        if let Some(msg) = parsed {
            return Ok(msg);
        }
        if (200..300).contains(&status) {
            anyhow::bail!("SSE stream ended without a matching JSON-RPC response");
        }
        return Ok(json!({ "error": raw.trim() }));
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        if (200..300).contains(&status) && status != 204 && status != 202 {
            anyhow::bail!("empty JSON response on HTTP {status}");
        }
        return Ok(Value::Null);
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(val) => {
            if let Some(exp) = expected_id
                && (200..300).contains(&status)
                && val.get("id") != Some(exp)
            {
                anyhow::bail!(
                    "JSON-RPC response id mismatch (expected {exp}, got {:?})",
                    val.get("id")
                );
            }
            Ok(val)
        }
        Err(err) => {
            if (200..300).contains(&status) {
                anyhow::bail!("invalid JSON response on HTTP {status}: {err}");
            }
            Ok(json!({ "error": trimmed }))
        }
    }
}

/// Incremental SSE event parser handling both `\r\n` and `\n` line endings and
/// selecting the JSON-RPC response matching `expected_id` (or last valid
/// response object when `expected_id` is `None`).
fn parse_sse_response(raw: &str, expected_id: Option<&Value>) -> anyhow::Result<Option<Value>> {
    let mut data = String::new();
    let mut fallback: Option<Value> = None;

    let mut dispatch = |buf: &mut String| -> anyhow::Result<Option<Value>> {
        if buf.is_empty() {
            return Ok(None);
        }
        let payload = std::mem::take(buf);
        let val: Value = serde_json::from_str(&payload)
            .map_err(|err| anyhow::anyhow!("malformed JSON in SSE event: {err}"))?;
        if val.get("method").is_some() {
            // Server notification (e.g. progress): skip.
            return Ok(None);
        }
        if let Some(exp) = expected_id {
            if val.get("id") == Some(exp) {
                return Ok(Some(val));
            }
            return Ok(None);
        }
        fallback = Some(val);
        Ok(None)
    };

    for raw_line in raw.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            if let Some(found) = dispatch(&mut data)? {
                return Ok(Some(found));
            }
        } else if line.starts_with(':') {
            // Keep-alive comment.
        } else if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    if let Some(found) = dispatch(&mut data)? {
        return Ok(Some(found));
    }
    Ok(fallback)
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
    if let Ok(token) = std::env::var(zeron_proto::McpServer::TOKEN_ENV) {
        let token = token.trim().to_owned();
        if !token.is_empty() {
            return Ok(token);
        }
    }
    anyhow::bail!(
        "neither {} nor {} is set",
        zeron_proto::McpServer::TOKEN_FILE_ENV,
        zeron_proto::McpServer::TOKEN_ENV
    );
}

/// Read one `\n`-terminated line up to `max_bytes` from `reader`. Returns
/// `Ok(None)` on clean EOF at the start of a line, or an error if the line
/// exceeds `max_bytes` or is invalid UTF-8.
fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> anyhow::Result<Option<String>> {
    let mut bytes = Vec::new();
    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            if bytes.is_empty() {
                return Ok(None);
            }
            return String::from_utf8(bytes)
                .map(Some)
                .map_err(|e| anyhow::anyhow!("invalid UTF-8 in HTTP header/chunk line: {e}"));
        }
        if let Some(nl) = avail.iter().position(|&b| b == b'\n') {
            let take = nl + 1;
            if bytes.len().saturating_add(take) > max_bytes {
                anyhow::bail!("HTTP line exceeded {max_bytes} byte limit");
            }
            bytes.extend_from_slice(&avail[..take]);
            reader.consume(take);
            return String::from_utf8(bytes)
                .map(Some)
                .map_err(|e| anyhow::anyhow!("invalid UTF-8 in HTTP header/chunk line: {e}"));
        }
        let n = avail.len();
        if bytes.len().saturating_add(n) > max_bytes {
            anyhow::bail!("HTTP line exceeded {max_bytes} byte limit");
        }
        bytes.extend_from_slice(avail);
        reader.consume(n);
    }
}

fn is_http_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.'
                | b'^' | b'_' | b'`' | b'|' | b'~'
        )
}

fn is_valid_trailer_field_line(line: &str) -> bool {
    let Some((name, value)) = line.split_once(':') else {
        return false;
    };
    if name.is_empty() || !name.bytes().all(is_http_tchar) {
        return false;
    }
    value
        .bytes()
        .all(|b| b == b'\t' || (0x20..=0x7E).contains(&b) || b >= 0x80)
}

fn consume_chunked_trailers<R: BufRead>(reader: &mut R) -> anyhow::Result<()> {
    let mut trailer_bytes = 0usize;
    loop {
        let Some(trailer) = read_bounded_line(reader, MAX_CLI_LINE_BYTES)? else {
            anyhow::bail!("truncated HTTP chunked trailers before terminating empty line");
        };
        trailer_bytes = trailer_bytes.saturating_add(trailer.len());
        if trailer_bytes > MAX_CLI_TRAILER_BYTES {
            anyhow::bail!("HTTP chunked trailers exceeded {MAX_CLI_TRAILER_BYTES} byte limit");
        }
        if !trailer.ends_with("\r\n") {
            anyhow::bail!("invalid HTTP chunked trailer line ending (expected CRLF)");
        }
        let content = &trailer[..trailer.len() - 2];
        if content.is_empty() {
            return Ok(());
        }
        if !is_valid_trailer_field_line(content) {
            anyhow::bail!("malformed HTTP chunked trailer field line");
        }
    }
}

fn read_http_response_headers<R: BufRead>(
    reader: &mut R,
) -> anyhow::Result<(u16, Option<usize>, bool, bool)> {
    let mut header_bytes = 0usize;
    let status_line = read_bounded_line(reader, MAX_CLI_LINE_BYTES)?
        .ok_or_else(|| anyhow::anyhow!("connection closed before HTTP status line"))?;
    header_bytes += status_line.len();
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse::<u16>().ok())
        .ok_or_else(|| anyhow::anyhow!("malformed HTTP status line: {status_line:?}"))?;

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    let mut is_sse = false;
    let mut ended_headers = false;
    loop {
        let Some(line) = read_bounded_line(reader, MAX_CLI_LINE_BYTES)? else {
            break;
        };
        header_bytes = header_bytes.saturating_add(line.len());
        if header_bytes > MAX_CLI_HEADER_BYTES {
            anyhow::bail!("HTTP response headers exceeded {MAX_CLI_HEADER_BYTES} byte limit");
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            ended_headers = true;
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "content-length" => {
                    let parsed = value.parse::<usize>().map_err(|_| {
                        anyhow::anyhow!("invalid Content-Length header: {value:?}")
                    })?;
                    if let Some(prev) = content_length
                        && prev != parsed
                    {
                        anyhow::bail!("conflicting Content-Length headers");
                    }
                    content_length = Some(parsed);
                }
                "transfer-encoding" => chunked = value.to_ascii_lowercase().contains("chunked"),
                "content-type" => {
                    is_sse = value.to_ascii_lowercase().starts_with("text/event-stream");
                }
                _ => {}
            }
        }
    }
    if !ended_headers {
        anyhow::bail!("connection closed before end of HTTP headers");
    }
    Ok((status, content_length, chunked, is_sse))
}

fn read_http_response_value<R: Read>(
    stream: R,
    expected_id: Option<&Value>,
) -> anyhow::Result<(u16, Value)> {
    let mut reader = BufReader::new(stream);
    let (status, content_length, chunked, is_sse) = read_http_response_headers(&mut reader)?;

    // For successful SSE streams, feed decoded bytes incrementally into the
    // event matcher so a complete JSON-RPC reply returns immediately even if
    // the server keeps the SSE stream open.
    if is_sse && (200..300).contains(&status) {
        let mut matcher = SseStreamMatcher::new(expected_id);
        if chunked {
            let mut buf = [0u8; 4096];
            loop {
                let size_line = read_bounded_line(&mut reader, MAX_CLI_LINE_BYTES)?.ok_or_else(
                    || anyhow::anyhow!("truncated chunked HTTP response before terminating chunk"),
                )?;
                if !size_line.ends_with("\r\n") {
                    anyhow::bail!("invalid HTTP chunk-size line ending (expected CRLF)");
                }
                let hex = size_line[..size_line.len() - 2]
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim();
                if hex.is_empty() {
                    anyhow::bail!("malformed empty HTTP chunk-size line");
                }
                let size = usize::from_str_radix(hex, 16)
                    .map_err(|_| anyhow::anyhow!("invalid HTTP chunk size: {size_line:?}"))?;
                if size == 0 {
                    consume_chunked_trailers(&mut reader)?;
                    break;
                }
                // Stream bounded slices from the current chunk directly into the
                // SSE matcher so a matching event returns immediately without
                // waiting for the rest of a large or slow chunk.
                let mut remaining = size;
                while remaining > 0 {
                    let want = remaining.min(buf.len());
                    let n = reader.read(&mut buf[..want])?;
                    if n == 0 {
                        anyhow::bail!("truncated HTTP chunk payload");
                    }
                    remaining -= n;
                    if let Some(found) = matcher.push(&buf[..n])? {
                        return Ok((status, found));
                    }
                }
                let mut crlf = [0u8; 2];
                reader
                    .read_exact(&mut crlf)
                    .map_err(|e| anyhow::anyhow!("truncated HTTP chunk terminator: {e}"))?;
                if crlf != *b"\r\n" {
                    anyhow::bail!("invalid HTTP chunk terminator (expected CRLF)");
                }
            }
        } else if let Some(len) = content_length {
            if len > MAX_CLI_RESPONSE_BYTES {
                anyhow::bail!("HTTP response exceeded {MAX_CLI_RESPONSE_BYTES} byte limit");
            }
            let mut remaining = len;
            let mut buf = [0u8; 4096];
            while remaining > 0 {
                let want = remaining.min(buf.len());
                let n = reader.read(&mut buf[..want])?;
                if n == 0 {
                    anyhow::bail!("truncated HTTP response body (expected {len} bytes)");
                }
                remaining -= n;
                if let Some(found) = matcher.push(&buf[..n])? {
                    return Ok((status, found));
                }
            }
        } else {
            let mut buf = [0u8; 4096];
            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                if let Some(found) = matcher.push(&buf[..n])? {
                    return Ok((status, found));
                }
            }
        }
        if let Some(found) = matcher.finish()? {
            return Ok((status, found));
        }
        anyhow::bail!("SSE stream ended without a matching JSON-RPC response");
    }

    let body = read_http_body_after_headers(&mut reader, content_length, chunked)?;
    let value = decode_http_payload(status, is_sse, &body, expected_id)?;
    Ok((status, value))
}

#[cfg(test)]
fn read_http_response<R: Read>(stream: R) -> anyhow::Result<(u16, bool, String)> {
    let mut reader = BufReader::new(stream);
    let (status, content_length, chunked, is_sse) = read_http_response_headers(&mut reader)?;
    let body = read_http_body_after_headers(&mut reader, content_length, chunked)?;
    Ok((status, is_sse, body))
}

fn read_http_body_after_headers<R: BufRead>(
    reader: &mut R,
    content_length: Option<usize>,
    chunked: bool,
) -> anyhow::Result<String> {
    if chunked {
        let mut decoded = Vec::new();
        loop {
            let size_line = read_bounded_line(reader, MAX_CLI_LINE_BYTES)?.ok_or_else(
                || anyhow::anyhow!("truncated chunked HTTP response before terminating chunk"),
            )?;
            if !size_line.ends_with("\r\n") {
                anyhow::bail!("invalid HTTP chunk-size line ending (expected CRLF)");
            }
            let hex = size_line[..size_line.len() - 2]
                .split(';')
                .next()
                .unwrap_or("")
                .trim();
            if hex.is_empty() {
                anyhow::bail!("malformed empty HTTP chunk-size line");
            }
            let size = usize::from_str_radix(hex, 16)
                .map_err(|_| anyhow::anyhow!("invalid HTTP chunk size: {size_line:?}"))?;
            if size == 0 {
                consume_chunked_trailers(reader)?;
                break;
            }
            if decoded.len().saturating_add(size) > MAX_CLI_RESPONSE_BYTES {
                anyhow::bail!("HTTP response exceeded {MAX_CLI_RESPONSE_BYTES} byte limit");
            }
            let start = decoded.len();
            decoded.resize(start + size, 0);
            reader
                .read_exact(&mut decoded[start..])
                .map_err(|e| anyhow::anyhow!("truncated HTTP chunk payload: {e}"))?;
            let mut crlf = [0u8; 2];
            reader
                .read_exact(&mut crlf)
                .map_err(|e| anyhow::anyhow!("truncated HTTP chunk terminator: {e}"))?;
            if crlf != *b"\r\n" {
                anyhow::bail!("invalid HTTP chunk terminator (expected CRLF)");
            }
        }
        String::from_utf8(decoded)
            .map_err(|e| anyhow::anyhow!("HTTP chunked body is not valid UTF-8: {e}"))
    } else if let Some(len) = content_length {
        if len > MAX_CLI_RESPONSE_BYTES {
            anyhow::bail!("HTTP response exceeded {MAX_CLI_RESPONSE_BYTES} byte limit");
        }
        let mut raw = vec![0u8; len];
        reader
            .read_exact(&mut raw)
            .map_err(|e| anyhow::anyhow!("truncated HTTP response body (expected {len} bytes): {e}"))?;
        String::from_utf8(raw)
            .map_err(|e| anyhow::anyhow!("HTTP response body is not valid UTF-8: {e}"))
    } else {
        let mut raw = Vec::new();
        reader
            .take((MAX_CLI_RESPONSE_BYTES as u64) + 1)
            .read_to_end(&mut raw)?;
        if raw.len() > MAX_CLI_RESPONSE_BYTES {
            anyhow::bail!("HTTP response exceeded {MAX_CLI_RESPONSE_BYTES} byte limit");
        }
        String::from_utf8(raw)
            .map_err(|e| anyhow::anyhow!("HTTP response body is not valid UTF-8: {e}"))
    }
}

fn check_http_status(status: u16, value: &Value) -> anyhow::Result<()> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    if status == 401 {
        anyhow::bail!(
            "unauthorized (HTTP 401): this run's MCP token expired or the Zeron engine restarted"
        );
    }
    let msg = value
        .get("error")
        .and_then(|e| {
            e.as_str()
                .or_else(|| e.get("message").and_then(Value::as_str))
        })
        .unwrap_or("request failed");
    anyhow::bail!("HTTP {status}: {msg}");
}

fn exec_mcp(
    endpoint: &ClientEndpoint,
    args: &[String],
    stdin_override: Option<&str>,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> anyhow::Result<()> {
    let Some(sub) = args.first().map(String::as_str) else {
        writeln!(out, "{MCP_USAGE}")?;
        return Ok(());
    };
    let rest = &args[1..];
    if matches!(sub, "-h" | "--help" | "help")
        || rest.iter().any(|a| matches!(a.as_str(), "-h" | "--help"))
    {
        writeln!(out, "{MCP_USAGE}")?;
        return Ok(());
    }

    match sub {
        "servers" => {
            let as_json = rest.iter().any(|a| a == "--json");
            let (status, val) = endpoint.request("GET", "/mcp/pool/servers", None)?;
            check_http_status(status, &val)?;
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(&val)?)?;
                return Ok(());
            }
            let servers: Vec<PooledServerInfo> = val
                .get("servers")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            if servers.is_empty() {
                writeln!(out, "No MCP servers configured in Zeron.")?;
                return Ok(());
            }
            for s in servers {
                let tools_note = s
                    .tool_count
                    .map(|n| format!(", {n} tools"))
                    .unwrap_or_default();
                let acct = s
                    .account
                    .as_deref()
                    .filter(|a| !a.is_empty())
                    .map(|a| format!(" [{a}]"))
                    .unwrap_or_default();
                let err_note = s
                    .error
                    .as_deref()
                    .filter(|e| !e.is_empty())
                    .map(|e| format!(" — error: {e}"))
                    .unwrap_or_default();
                writeln!(
                    out,
                    "{} ({}, {}{}) — {}{}{}",
                    s.agent_name, s.status, s.transport, tools_note, s.name, acct, err_note
                )?;
            }
            Ok(())
        }
        "tools" => {
            let mut server: Option<String> = None;
            let mut search: Option<String> = None;
            let mut refresh = false;
            let mut as_json = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => as_json = true,
                    "--refresh" => refresh = true,
                    "--search" | "-s" => {
                        i += 1;
                        let q = rest
                            .get(i)
                            .ok_or_else(|| anyhow::anyhow!("--search requires a value"))?;
                        search = Some(q.clone());
                    }
                    other if other.starts_with("--search=") => {
                        search = Some(other["--search=".len()..].to_owned());
                    }
                    other if other.starts_with('-') => {
                        anyhow::bail!("unknown option for `zeron mcp tools`: {other}");
                    }
                    pos => {
                        if server.is_some() {
                            anyhow::bail!("unexpected extra argument: {pos}");
                        }
                        server = Some(pos.to_owned());
                    }
                }
                i += 1;
            }
            let body = json!({
                "server": server,
                "search": search,
                "refresh": refresh,
            })
            .to_string();
            let (status, val) = endpoint.request("POST", "/mcp/pool/tools", Some(&body))?;
            check_http_status(status, &val)?;
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(&val)?)?;
                return Ok(());
            }
            let tools: Vec<PooledToolSummary> = val
                .get("tools")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            if tools.is_empty() {
                writeln!(out, "No matching MCP tools found.")?;
                return Ok(());
            }
            for t in tools {
                if t.description.is_empty() {
                    writeln!(out, "{}\t{}", t.server, t.name)?;
                } else {
                    writeln!(out, "{}\t{}\t{}", t.server, t.name, t.description)?;
                }
            }
            Ok(())
        }
        "schema" => {
            let mut positionals: Vec<&str> = Vec::new();
            let mut as_json = false;
            for arg in rest {
                match arg.as_str() {
                    "--json" => as_json = true,
                    other if other.starts_with('-') => {
                        anyhow::bail!("unknown option for `zeron mcp schema`: {other}");
                    }
                    pos => positionals.push(pos),
                }
            }
            if positionals.len() != 2 {
                anyhow::bail!("usage: zeron mcp schema <server> <tool> [--json]");
            }
            let body = json!({ "server": positionals[0], "tool": positionals[1] }).to_string();
            let (status, val) = endpoint.request("POST", "/mcp/pool/schema", Some(&body))?;
            check_http_status(status, &val)?;
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(&val)?)?;
                return Ok(());
            }
            let schema: PooledToolSchema = serde_json::from_value(val)?;
            writeln!(out, "{} / {}", schema.server, schema.name)?;
            if !schema.description.is_empty() {
                writeln!(out, "{}", schema.description)?;
            }
            writeln!(
                out,
                "\ninputSchema:\n{}",
                serde_json::to_string_pretty(&schema.input_schema)?
            )?;
            Ok(())
        }
        "call" => {
            let mut positionals: Vec<&str> = Vec::new();
            let mut as_json = false;
            let mut use_stdin = false;
            for arg in rest {
                match arg.as_str() {
                    "--json" => as_json = true,
                    "--stdin" => use_stdin = true,
                    other if other.starts_with('-') => {
                        anyhow::bail!("unknown option for `zeron mcp call`: {other}");
                    }
                    pos => positionals.push(pos),
                }
            }
            if positionals.len() < 2 || positionals.len() > 3 {
                anyhow::bail!("usage: zeron mcp call <server> <tool> [<json_args>] [--stdin] [--json]");
            }
            let arguments = parse_call_arguments(positionals.get(2).copied(), use_stdin, stdin_override)?;
            let body = json!({
                "server": positionals[0],
                "tool": positionals[1],
                "arguments": arguments,
            })
            .to_string();
            let (status, val) = endpoint.request("POST", "/mcp/pool/call", Some(&body))?;
            check_http_status(status, &val)?;
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(&val)?)?;
                if val.get("isError").and_then(Value::as_bool).unwrap_or(false) {
                    anyhow::bail!("tool returned an error");
                }
                return Ok(());
            }
            let result: PooledCallResult = serde_json::from_value(val)?;
            write_call_result(&result.content, result.structured_content.as_ref(), result.is_error, out, err_out)
        }
        other => anyhow::bail!("unknown `zeron mcp` subcommand: {other}\n{MCP_USAGE}"),
    }
}

fn exec_tool(
    endpoint: &ClientEndpoint,
    args: &[String],
    stdin_override: Option<&str>,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> anyhow::Result<()> {
    let Some(sub) = args.first().map(String::as_str) else {
        writeln!(out, "{TOOL_USAGE}")?;
        return Ok(());
    };
    let rest = &args[1..];
    if matches!(sub, "-h" | "--help" | "help")
        || rest.iter().any(|a| matches!(a.as_str(), "-h" | "--help"))
    {
        writeln!(out, "{TOOL_USAGE}")?;
        return Ok(());
    }

    match sub {
        "list" => {
            let mut search: Option<String> = None;
            let mut as_json = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => as_json = true,
                    "--search" | "-s" => {
                        i += 1;
                        let q = rest
                            .get(i)
                            .ok_or_else(|| anyhow::anyhow!("--search requires a value"))?;
                        search = Some(q.clone());
                    }
                    other if other.starts_with("--search=") => {
                        search = Some(other["--search=".len()..].to_owned());
                    }
                    other => anyhow::bail!("unknown option for `zeron tool list`: {other}"),
                }
                i += 1;
            }
            let req_id = Value::String(next_rpc_id());
            let rpc_body = json!({
                "jsonrpc": "2.0",
                "id": &req_id,
                "method": "tools/list",
                "params": {},
            })
            .to_string();
            let (status, val) = endpoint.request_expecting_id(
                "POST",
                &endpoint.mcp_path,
                Some(&rpc_body),
                Some(&req_id),
            )?;
            check_http_status(status, &val)?;
            let result = extract_rpc_result(&val)?;
            let needle = search
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase);
            let mut filtered: Vec<Value> = Vec::new();
            for tool in result
                .get("tools")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
                let desc = tool.get("description").and_then(Value::as_str).unwrap_or("");
                if let Some(ref q) = needle
                    && !name.to_ascii_lowercase().contains(q)
                    && !desc.to_ascii_lowercase().contains(q)
                {
                    continue;
                }
                filtered.push(tool.clone());
            }
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(&json!({ "tools": filtered }))?)?;
                return Ok(());
            }
            if filtered.is_empty() {
                writeln!(out, "No matching Zeron tools found.")?;
                return Ok(());
            }
            for tool in filtered {
                let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
                let desc = tool.get("description").and_then(Value::as_str).unwrap_or("");
                let summary = summarize_description(desc, SUMMARY_MAX_CHARS);
                if summary.is_empty() {
                    writeln!(out, "{name}")?;
                } else {
                    writeln!(out, "{name}\t{summary}")?;
                }
            }
            Ok(())
        }
        "schema" => {
            let mut target: Option<&str> = None;
            let mut as_json = false;
            for arg in rest {
                match arg.as_str() {
                    "--json" => as_json = true,
                    other if other.starts_with('-') => {
                        anyhow::bail!("unknown option for `zeron tool schema`: {other}");
                    }
                    pos => {
                        if target.is_some() {
                            anyhow::bail!("unexpected extra argument: {pos}");
                        }
                        target = Some(pos);
                    }
                }
            }
            let name = target.ok_or_else(|| anyhow::anyhow!("usage: zeron tool schema <name> [--json]"))?;
            let req_id = Value::String(next_rpc_id());
            let rpc_body = json!({
                "jsonrpc": "2.0",
                "id": &req_id,
                "method": "tools/list",
                "params": {},
            })
            .to_string();
            let (status, val) = endpoint.request_expecting_id(
                "POST",
                &endpoint.mcp_path,
                Some(&rpc_body),
                Some(&req_id),
            )?;
            check_http_status(status, &val)?;
            let result = extract_rpc_result(&val)?;
            let tools = result
                .get("tools")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let found = tools
                .iter()
                .find(|t| t.get("name").and_then(Value::as_str) == Some(name))
                .or_else(|| {
                    tools.iter().find(|t| {
                        t.get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|n| n.eq_ignore_ascii_case(name))
                    })
                })
                .ok_or_else(|| anyhow::anyhow!("Zeron tool '{name}' not found"))?;
            let enriched = crate::tools::enrich_tool_schema(found.clone());
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(&enriched)?)?;
                return Ok(());
            }
            let tool_name = enriched.get("name").and_then(Value::as_str).unwrap_or(name);
            let desc = enriched.get("description").and_then(Value::as_str).unwrap_or("");
            writeln!(out, "{tool_name}")?;
            if !desc.is_empty() {
                writeln!(out, "{desc}")?;
            }
            if let Some(schema) = enriched.get("inputSchema") {
                writeln!(out, "\ninputSchema:\n{}", serde_json::to_string_pretty(schema)?)?;
            }
            if let Some(guide) = enriched.get("guide").and_then(Value::as_str) {
                writeln!(out, "\n{guide}")?;
            }
            Ok(())
        }
        "call" => {
            let mut positionals: Vec<&str> = Vec::new();
            let mut as_json = false;
            let mut use_stdin = false;
            for arg in rest {
                match arg.as_str() {
                    "--json" => as_json = true,
                    "--stdin" => use_stdin = true,
                    other if other.starts_with('-') => {
                        anyhow::bail!("unknown option for `zeron tool call`: {other}");
                    }
                    pos => positionals.push(pos),
                }
            }
            if positionals.is_empty() || positionals.len() > 2 {
                anyhow::bail!("usage: zeron tool call <name> [<json_args>] [--stdin] [--json]");
            }
            let mut arguments =
                parse_call_arguments(positionals.get(1).copied(), use_stdin, stdin_override)?;
            resolve_cli_relative_tool_paths(positionals[0], &mut arguments);
            let req_id = Value::String(next_rpc_id());
            let rpc_body = json!({
                "jsonrpc": "2.0",
                "id": &req_id,
                "method": "tools/call",
                "params": {
                    "name": positionals[0],
                    "arguments": arguments,
                },
            })
            .to_string();
            let (status, val) = endpoint.request_expecting_id(
                "POST",
                &endpoint.mcp_path,
                Some(&rpc_body),
                Some(&req_id),
            )?;
            check_http_status(status, &val)?;
            let result = extract_rpc_result(&val)?;
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(result)?)?;
                if result.get("isError").and_then(Value::as_bool).unwrap_or(false) {
                    anyhow::bail!("tool returned an error");
                }
                return Ok(());
            }
            let content = result
                .get("content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let structured = result.get("structuredContent");
            let is_error = result.get("isError").and_then(Value::as_bool).unwrap_or(false);
            write_call_result(&content, structured, is_error, out, err_out)
        }
        other => anyhow::bail!("unknown `zeron tool` subcommand: {other}\n{TOOL_USAGE}"),
    }
}

/// Resolve relative local file paths for `show_image` and `show_visual`
/// against the invoking shell's working directory before sending them to the
/// engine (whose process cwd may differ from the shell's cwd).
fn resolve_cli_relative_tool_paths(tool: &str, arguments: &mut Value) {
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let resolve = |raw: &str| -> Option<String> {
        let p = std::path::Path::new(raw);
        p.is_relative()
            .then(|| cwd.join(p).to_string_lossy().into_owned())
    };
    match tool {
        "show_image" => {
            if let Some(obj) = arguments.as_object_mut()
                && let Some(raw) = obj.get("path").and_then(Value::as_str).map(str::to_owned)
                && let Some(abs) = resolve(&raw)
            {
                obj.insert("path".into(), Value::String(abs));
            }
        }
        "show_visual" => {
            if let Some(assets) = arguments
                .as_object_mut()
                .and_then(|obj| obj.get_mut("assets"))
                .and_then(Value::as_object_mut)
            {
                for val in assets.values_mut() {
                    if let Some(raw) = val.as_str().map(str::to_owned)
                        && let Some(abs) = resolve(&raw)
                    {
                        *val = Value::String(abs);
                    }
                }
            }
        }
        _ => {}
    }
}

fn extract_rpc_result(val: &Value) -> anyhow::Result<&Value> {
    if let Some(err) = val.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("JSON-RPC error");
        anyhow::bail!("{msg}");
    }
    val.get("result")
        .ok_or_else(|| anyhow::anyhow!("malformed JSON-RPC response: missing `result`"))
}

fn parse_call_arguments(
    inline: Option<&str>,
    use_stdin: bool,
    stdin_override: Option<&str>,
) -> anyhow::Result<Value> {
    let raw = if let Some(inline) = inline {
        inline.to_owned()
    } else if let Some(mock) = stdin_override {
        mock.to_owned()
    } else if use_stdin || !std::io::stdin().is_terminal() {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        buf
    } else {
        return Ok(json!({}));
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(json!({}));
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|e| anyhow::anyhow!("invalid JSON arguments: {e}"))?;
    if !parsed.is_object() {
        anyhow::bail!("tool arguments must be a JSON object");
    }
    Ok(parsed)
}

fn write_call_result(
    content: &[Value],
    structured: Option<&Value>,
    is_error: bool,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> anyhow::Result<()> {
    let target: &mut dyn Write = if is_error { err_out } else { out };
    let mut wrote_any = false;
    for item in content {
        if item.get("type").and_then(Value::as_str) == Some("text")
            && let Some(text) = item.get("text").and_then(Value::as_str)
        {
            writeln!(target, "{text}")?;
            wrote_any = true;
        } else {
            writeln!(target, "{}", serde_json::to_string_pretty(item)?)?;
            wrote_any = true;
        }
    }
    if !wrote_any && let Some(structured) = structured {
        writeln!(target, "{}", serde_json::to_string_pretty(structured)?)?;
    }
    if is_error {
        anyhow::bail!("tool call returned an error");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;

    use async_trait::async_trait;
    use zeron_rpc::{RpcError, RpcReply, RpcService, memory_client, methods};

    use crate::http::{McpHttpServer, ToolsFactory};
    use crate::pool::{ExternalMcpPool, PoolFuture};
    use crate::tools::Tools;
    use crate::zeron::{Origin, Zeron};

    struct FakePool;

    impl ExternalMcpPool for FakePool {
        fn list_servers(&self) -> PoolFuture<Vec<PooledServerInfo>> {
            Box::pin(async {
                vec![PooledServerInfo {
                    id: "slack".into(),
                    name: "Slack".into(),
                    agent_name: "slack".into(),
                    account: Some("Work".into()),
                    status: "connected".into(),
                    transport: "http".into(),
                    ready: true,
                    tool_count: Some(2),
                    error: None,
                }]
            })
        }

        fn ready_server_names(&self) -> Vec<String> {
            vec!["slack".into()]
        }

        fn list_tools(
            &self,
            _scope: &crate::pool::SessionScope,
            server: Option<String>,
            search: Option<String>,
            _refresh: bool,
        ) -> PoolFuture<Result<Vec<PooledToolSummary>, String>> {
            Box::pin(async move {
                if server.as_deref().is_some_and(|s| s != "slack") {
                    return Err("server not found".into());
                }
                let mut tools = vec![
                    PooledToolSummary {
                        server: "slack".into(),
                        name: "slack_send_message".into(),
                        description: "Send a Slack message.".into(),
                    },
                    PooledToolSummary {
                        server: "slack".into(),
                        name: "slack_add_reaction".into(),
                        description: "Add an emoji reaction.".into(),
                    },
                ];
                if let Some(q) = search {
                    let q = q.to_ascii_lowercase();
                    tools.retain(|t| t.name.contains(&q) || t.description.to_ascii_lowercase().contains(&q));
                }
                Ok(tools)
            })
        }

        fn tool_schema(
            &self,
            _scope: &crate::pool::SessionScope,
            server: String,
            tool: String,
        ) -> PoolFuture<Result<PooledToolSchema, String>> {
            Box::pin(async move {
                Ok(PooledToolSchema {
                    server,
                    name: tool,
                    description: "Send a Slack message to a channel.".into(),
                    input_schema: json!({
                        "type": "object",
                        "properties": { "channel": { "type": "string" }, "text": { "type": "string" } },
                        "required": ["channel", "text"]
                    }),
                })
            })
        }

        fn call_tool(
            &self,
            _scope: &crate::pool::SessionScope,
            _server: String,
            tool: String,
            arguments: Value,
        ) -> PoolFuture<Result<PooledCallResult, String>> {
            Box::pin(async move {
                if tool == "fail_me" {
                    return Ok(PooledCallResult {
                        content: vec![json!({ "type": "text", "text": "boom" })],
                        structured_content: None,
                        is_error: true,
                    });
                }
                if tool == "return_image" {
                    return Ok(PooledCallResult {
                        content: vec![json!({
                            "type": "image",
                            "data": "iVBORw0KGgo=",
                            "mimeType": "image/png"
                        })],
                        structured_content: Some(json!({ "ok": true })),
                        is_error: false,
                    });
                }
                let ch = arguments["channel"].as_str().unwrap_or("");
                Ok(PooledCallResult {
                    content: vec![json!({ "type": "text", "text": format!("sent to {ch}") })],
                    structured_content: None,
                    is_error: false,
                })
            })
        }
    }

    struct FakeEngine;

    #[async_trait]
    impl RpcService for FakeEngine {
        async fn handle(&self, method: &str, _params: Value) -> Result<RpcReply, RpcError> {
            match method {
                methods::LIST_PLUGIN_TOOLS => {
                    Ok(RpcReply::Value(json!({ "device": { "id": "d" }, "tools": [] })))
                }
                methods::LOCAL_DEVICE => Ok(RpcReply::Value(json!({ "deviceId": "dev-1" }))),
                methods::ENGINE_INFO => Ok(RpcReply::Value(json!({
                    "deviceId": "dev-1",
                    "workspaceScope": "local",
                }))),
                other => Err(RpcError::UnknownMethod(other.into())),
            }
        }
    }

    #[tokio::test]
    async fn fast_path_cli_drives_pool_and_zeron_tools_and_revokes_on_grant_drop() {
        let engine = Arc::new(FakeEngine);
        let factory: ToolsFactory = Arc::new(move |origin: &Origin| {
            let service = zeron_rpc::agent_service(
                engine.clone(),
                origin.chat_id.clone().unwrap_or_default(),
            );
            Arc::new(Tools::new(Arc::new(Zeron::with_client(
                memory_client(service),
                origin.clone(),
            ))))
        });
        let server = McpHttpServer::bind_with_backends(factory, None, Some(Arc::new(FakePool)))
            .await
            .unwrap();
        let grant = server
            .grant(Origin {
                chat_id: Some("chat-42".into()),
                device_id: Some("dev-1".into()),
                ..Default::default()
            })
            .unwrap();
        let token_file = grant.token_file().unwrap();
        let token = std::fs::read_to_string(&token_file).unwrap();
        let endpoint = ClientEndpoint::parse(&server.url(), token).unwrap();

        let ep = endpoint.clone();
        tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            let mut err = Vec::new();

            // 1. zeron mcp servers
            exec_mcp(&ep, &["servers".into()], Some(""), &mut out, &mut err).unwrap();
            let text = String::from_utf8(out).unwrap();
            assert!(text.contains("slack (connected, http, 2 tools) — Slack [Work]"), "{text}");

            // 2. zeron mcp tools --search send
            let mut out = Vec::new();
            exec_mcp(
                &ep,
                &["tools".into(), "--search".into(), "send".into()],
                Some(""),
                &mut out,
                &mut err,
            )
            .unwrap();
            let text = String::from_utf8(out).unwrap();
            assert!(text.contains("slack_send_message"), "{text}");
            assert!(!text.contains("slack_add_reaction"), "{text}");

            // 3. zeron mcp schema slack slack_send_message
            let mut out = Vec::new();
            exec_mcp(
                &ep,
                &["schema".into(), "slack".into(), "slack_send_message".into()],
                Some(""),
                &mut out,
                &mut err,
            )
            .unwrap();
            let text = String::from_utf8(out).unwrap();
            assert!(text.contains("\"channel\""), "{text}");

            // 4. zeron mcp call slack slack_send_message '{"channel":"C9"}'
            let mut out = Vec::new();
            exec_mcp(
                &ep,
                &[
                    "call".into(),
                    "slack".into(),
                    "slack_send_message".into(),
                    r#"{"channel":"C9"}"#.into(),
                ],
                Some(""),
                &mut out,
                &mut err,
            )
            .unwrap();
            assert_eq!(String::from_utf8(out).unwrap().trim(), "sent to C9");

            // 5. zeron mcp call with isError fails with non-zero error
            let mut out = Vec::new();
            let mut err = Vec::new();
            assert!(
                exec_mcp(
                    &ep,
                    &["call".into(), "slack".into(), "fail_me".into()],
                    Some(""),
                    &mut out,
                    &mut err
                )
                .is_err()
            );
            assert_eq!(String::from_utf8_lossy(&err).trim(), "boom");
            err.clear();

            // 6. zeron tool list --search whoami & zeron tool call whoami
            let mut out = Vec::new();
            exec_tool(
                &ep,
                &["list".into(), "--search".into(), "whoami".into()],
                Some(""),
                &mut out,
                &mut err,
            )
            .unwrap();
            assert!(String::from_utf8(out).unwrap().contains("whoami"));

            let mut out = Vec::new();
            exec_tool(&ep, &["call".into(), "whoami".into()], Some(""), &mut out, &mut err)
                .unwrap();
            let whoami_text = String::from_utf8(out).unwrap();
            assert!(whoami_text.contains("chat-42"), "{whoami_text}");
        })
        .await
        .unwrap();

        // Dropping the run's Grant revokes the token immediately (401).
        drop(grant);
        assert!(!token_file.exists());
        tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let res = exec_mcp(&endpoint, &["servers".into()], Some(""), &mut out, &mut err);
            assert!(res.is_err());
            assert!(res.unwrap_err().to_string().contains("401"));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn run_file_and_compact_bridge_expose_two_mcp_tools_while_cli_keeps_full_catalog() {
        // Env var name must never match Codex's default `*KEY*`/`*SECRET*`/`*TOKEN*` filter.
        let env_name = zeron_proto::McpServer::RUN_FILE_ENV;
        assert!(!env_name.contains("KEY"));
        assert!(!env_name.contains("SECRET"));
        assert!(!env_name.contains("TOKEN"));

        let engine = Arc::new(FakeEngine);
        let pool: Arc<dyn crate::pool::ExternalMcpPool> = Arc::new(FakePool);
        let factory_pool = pool.clone();
        let factory: ToolsFactory = Arc::new(move |origin: &Origin| {
            let service = zeron_rpc::agent_service(
                engine.clone(),
                origin.chat_id.clone().unwrap_or_default(),
            );
            Arc::new(Tools::with_pool(
                Arc::new(Zeron::with_client(
                    memory_client(service),
                    origin.clone(),
                )),
                Some(factory_pool.clone()),
            ))
        });
        let server = McpHttpServer::bind_with_backends(factory, None, Some(pool))
            .await
            .unwrap();
        let grant = server
            .grant(Origin {
                chat_id: Some("chat-99".into()),
                device_id: Some("dev-1".into()),
                compact_bridge: true,
                ..Default::default()
            })
            .unwrap();

        // Memoized 0600 run file holds loopback url + token, removed on drop.
        let run_file = grant.run_file().unwrap();
        assert_eq!(run_file, grant.run_file().unwrap());
        let endpoint = ClientEndpoint::from_run_file(run_file.to_str().unwrap()).unwrap();

        // 1. Standard MCP client (no X-Zeron-Cli header) sees ONLY 2 compact bridge tools.
        let ep_for_mcp = endpoint.clone();
        tokio::task::spawn_blocking(move || {
            let post_mcp = |payload: Value| -> Value {
                let addr = ("127.0.0.1", ep_for_mcp.port);
                let mut stream = TcpStream::connect(addr).unwrap();
                let body = payload.to_string();
                let head = format!(
                    "POST {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    ep_for_mcp.mcp_path, ep_for_mcp.port, ep_for_mcp.token, body.len()
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(body.as_bytes()).unwrap();
                let (status, _, raw) = read_http_response(stream).unwrap();
                assert_eq!(status, 200, "{raw}");
                serde_json::from_str(&raw).unwrap()
            };

            let list_resp = post_mcp(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }));
            let tools_arr = list_resp["result"]["tools"].as_array().unwrap();
            let names: Vec<&str> = tools_arr
                .iter()
                .map(|t| t["name"].as_str().unwrap())
                .collect();
            assert_eq!(names, vec!["zeron_discover", "zeron_call"]);
            let serialized_len = serde_json::to_string(tools_arr).unwrap().len();
            assert!(
                serialized_len < 1_800,
                "compact bridge should stay tiny (<1.8 KB), got {serialized_len} bytes"
            );

            // 2. zeron_discover lists Zeron tools + externalServers, fetches show_visual guide,
            //    and routes external MCP discovery when `server` is provided.
            let discover_zeron = post_mcp(json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "zeron_discover", "arguments": { "search": "whoami" } }
            }));
            assert_eq!(discover_zeron["result"]["isError"], false);
            assert_eq!(
                discover_zeron["result"]["structuredContent"]["tools"][0]["name"],
                "whoami"
            );
            assert_eq!(
                discover_zeron["result"]["structuredContent"]["externalServers"],
                json!(["slack"])
            );

            let discover_visual = post_mcp(json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "zeron_discover", "arguments": { "tool": "show_visual" } }
            }));
            assert!(
                discover_visual["result"]["structuredContent"]["guide"]
                    .as_str()
                    .is_some_and(|g| g.contains("ui.column")),
                "{discover_visual}"
            );

            // 3. zeron_call invokes Zeron tools (`whoami`) and external MCP tools (`slack`).
            let call_whoami = post_mcp(json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": { "name": "zeron_call", "arguments": { "tool": "whoami" } }
            }));
            assert_eq!(call_whoami["result"]["isError"], false);
            assert!(
                call_whoami["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("chat-99")
            );

            let call_slack = post_mcp(json!({
                "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": {
                    "name": "zeron_call",
                    "arguments": { "server": "slack", "tool": "slack_send_message", "arguments": { "channel": "C7" } }
                }
            }));
            assert_eq!(call_slack["result"]["isError"], false);
            assert!(
                call_slack["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("sent to C7")
            );

            // 4. Native external image content blocks pass through `zeron_call` without flattening.
            let call_img = post_mcp(json!({
                "jsonrpc": "2.0", "id": 6, "method": "tools/call",
                "params": {
                    "name": "zeron_call",
                    "arguments": { "server": "slack", "tool": "return_image", "arguments": {} }
                }
            }));
            assert_eq!(call_img["result"]["isError"], false);
            assert_eq!(call_img["result"]["content"][0]["type"], "image");
            assert_eq!(call_img["result"]["content"][0]["mimeType"], "image/png");

            // 5. Stateless CLI (`X-Zeron-Cli: 1`) on the SAME compact_bridge grant
            //    still gets the full Zeron tool list via `zeron tool list`, and
            //    `zeron tool schema show_visual --json` includes the guide.
            let mut out = Vec::new();
            let mut err = Vec::new();
            exec_tool(&ep_for_mcp, &["list".into()], Some(""), &mut out, &mut err).unwrap();
            let text = String::from_utf8(out).unwrap();
            assert!(text.contains("whoami"), "{text}");
            assert!(text.contains("list_devices"), "{text}");
            assert!(!text.contains("zeron_discover"), "{text}");

            let mut out = Vec::new();
            exec_tool(
                &ep_for_mcp,
                &["schema".into(), "show_visual".into(), "--json".into()],
                Some(""),
                &mut out,
                &mut err,
            )
            .unwrap();
            let schema_json: Value = serde_json::from_slice(&out).unwrap();
            assert!(
                schema_json["guide"]
                    .as_str()
                    .is_some_and(|g| g.contains("ui.column")),
                "{schema_json}"
            );
        })
        .await
        .unwrap();

        // Restricted compact bridge (`access != FullAccess`) MUST refuse external calls
        // on `zeron_call(mcp)`, `mcp_call`, AND `/mcp/pool/call` (403).
        let restricted = server
            .grant(Origin {
                chat_id: Some("chat-restricted".into()),
                device_id: Some("dev-1".into()),
                compact_bridge: true,
                access: zeron_proto::AccessMode::Supervised,
                allow_external_pool_calls: false,
                ..Default::default()
            })
            .unwrap();
        let restricted_ep =
            ClientEndpoint::parse(&server.url(), restricted.token().to_owned()).unwrap();
        assert!(!format!("{restricted_ep:?}").contains(restricted.token()));
        tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let pool_err = exec_mcp(
                &restricted_ep,
                &["call".into(), "slack".into(), "slack_send_message".into()],
                Some(""),
                &mut out,
                &mut err,
            )
            .unwrap_err();
            assert!(pool_err.to_string().contains("403"), "{pool_err}");

            let body = json!({
                "jsonrpc": "2.0", "id": "r1", "method": "tools/call",
                "params": {
                    "name": "zeron_call",
                    "arguments": { "server": "slack", "tool": "slack_send_message", "arguments": {} }
                }
            })
            .to_string();
            let (status, val) = restricted_ep
                .request_expecting_id("POST", &restricted_ep.mcp_path, Some(&body), Some(&json!("r1")))
                .unwrap();
            assert_eq!(status, 200);
            assert_eq!(val["result"]["isError"], true, "{val}");
            assert!(
                val["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains("restricted access mode"),
                "{val}"
            );
        })
        .await
        .unwrap();

        drop(grant);
        assert!(!run_file.exists());
    }

    #[test]
    fn strict_http_parser_rejects_truncation_and_parses_crlf_sse() {
        // Truncated Content-Length fails instead of returning partial payload.
        let truncated = b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n{\"ok\":true}";
        assert!(read_http_response(&truncated[..]).is_err());

        // Truncated chunked stream without terminating 0 chunk fails.
        let bad_chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n";
        assert!(read_http_response(&bad_chunked[..]).is_err());

        // Bad chunk terminator fails.
        let bad_crlf = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}XX0\r\n\r\n";
        assert!(read_http_response(&bad_crlf[..]).is_err());

        // Valid CRLF SSE stream selects matching JSON-RPC id and skips notifications.
        let sse = "event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\r\n\r\n\
                   event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":\"req-9\",\"result\":{\"ok\":true}}\r\n\r\n";
        let decoded = decode_http_payload(200, true, sse, Some(&json!("req-9"))).unwrap();
        assert_eq!(decoded["result"]["ok"], true);

        // Invalid JSON on HTTP 200 fails instead of returning empty success.
        assert!(decode_http_payload(200, false, "not json", None).is_err());

        // Truncated trailer section (EOF before terminating empty line) fails.
        let truncated_trailer = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\nX-Trailer: val\r\n";
        assert!(read_http_response(&truncated_trailer[..]).is_err());

        // Oversized trailer section (> 64 KiB) fails.
        let mut huge_trailers = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n".to_vec();
        for _ in 0..80 {
            huge_trailers.extend_from_slice(format!("X-T: {}\r\n", "a".repeat(1000)).as_bytes());
        }
        huge_trailers.extend_from_slice(b"\r\n");
        assert!(read_http_response(&huge_trailers[..]).is_err());

        // Bare-LF trailer terminator and malformed trailer field lines are rejected.
        let bare_lf_trailer = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\n";
        assert!(read_http_response(&bare_lf_trailer[..]).is_err());
        let bare_lf_field = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\nX-T: 1\n\r\n";
        assert!(read_http_response(&bare_lf_field[..]).is_err());
        let invalid_trailer = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\nnot-a-header\r\n\r\n";
        assert!(read_http_response(&invalid_trailer[..]).is_err());
        let bad_name_trailer = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\nBad Name: val\r\n\r\n";
        assert!(read_http_response(&bad_name_trailer[..]).is_err());
        // Valid CRLF trailer succeeds.
        let valid_trailer = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\nX-Digest: sha256=abc\r\n\r\n";
        assert_eq!(read_http_response(&valid_trailer[..]).unwrap().2, "{}");
    }

    #[test]
    fn incremental_sse_returns_on_matching_event_without_waiting_for_eof() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let srv = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let event = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":\"req-open\",\"result\":{\"ok\":42}}\n\n";
            // Declare a large 4096-byte chunk (`1000`) but only send the small
            // SSE event and stall before completing the rest of the chunk so we
            // verify streaming mid-chunk matching without waiting for chunk end.
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n1000\r\n{event}",
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
            // Intentionally keep the TCP stream open (never sending the rest of
            // the 4096-byte chunk, `0\r\n\r\n`, or EOF) until the client returns.
            let _ = done_rx.recv_timeout(Duration::from_secs(5));
        });
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let (status, val) = read_http_response_value(stream, Some(&json!("req-open"))).unwrap();
        assert_eq!(status, 200);
        assert_eq!(val["result"]["ok"], 42);
        let _ = done_tx.send(());
        srv.join().unwrap();
    }

    #[test]
    fn client_endpoint_diagnostics_never_leak_url_path_or_query() {
        let ep = ClientEndpoint::parse(
            "http://127.0.0.1:4321/secret-path?api_key=supersecret",
            "tok-secret".into(),
        )
        .unwrap();
        let dbg = format!("{ep:?}");
        assert!(dbg.contains("127.0.0.1:4321"), "{dbg}");
        assert!(!dbg.contains("secret-path"), "{dbg}");
        assert!(!dbg.contains("supersecret"), "{dbg}");
        assert!(!dbg.contains("tok-secret"), "{dbg}");

        for bad_url in [
            "https://127.0.0.1:4321/p?secret=abc",
            "http://127.0.0.1/p?secret=abc",
            "http://evil.example:4321/p?secret=abc",
            "http://127.0.0.1:notaport/p?secret=abc",
        ] {
            let err = ClientEndpoint::parse(bad_url, "tok".into()).unwrap_err().to_string();
            assert!(!err.contains("secret=abc"), "error leaked query: {err}");
            assert!(!err.contains("/p"), "error leaked path: {err}");
        }
    }
}
