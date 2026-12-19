use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use base64::Engine as _;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use super::{CredentialBroker, Grant, GrantOutcome, Inner};

pub(super) const CCPA_BASE_URL_ENV: &str = "AGY_ACP_CCPA_BASE_URL";
pub(super) const CLOUD_CODE_URL_ENV: &str = "CLOUD_CODE_URL";
pub(super) const PROXIED_TOKEN_EXPIRY: &str = "2099-01-01T00:00:00";
pub(super) const PROXIED_TOKEN_EXPIRY_RFC3339: &str = "2099-01-01T00:00:00Z";

const PROD_CCPA_ENDPOINT: &str = "https://cloudcode-pa.googleapis.com";
const DAILY_CCPA_ENDPOINT: &str = "https://daily-cloudcode-pa.googleapis.com";

/// Canonicalize a request-supplied CCPA upstream override if and only if it matches one of
/// the trusted Google CCPA endpoints. Rejects arbitrary hosts, paths, userinfo, and ports.
pub(super) fn canonical_trusted_ccpa_upstream(url: &str) -> Option<&'static str> {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.eq_ignore_ascii_case(PROD_CCPA_ENDPOINT) {
        Some(PROD_CCPA_ENDPOINT)
    } else if trimmed.eq_ignore_ascii_case(DAILY_CCPA_ENDPOINT) {
        Some(DAILY_CCPA_ENDPOINT)
    } else {
        None
    }
}
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(30);
const UPSTREAM_READ_TIMEOUT: Duration = Duration::from_secs(300);
const LOAD_CODE_ASSIST_TIMEOUT: Duration = Duration::from_secs(10);

type GrantFuture<'a> = Pin<Box<dyn Future<Output = GrantOutcome> + Send + 'a>>;

trait TokenProvider: Send + Sync + 'static {
    fn get_grant(&self, force_refresh: bool, expected_slot: Option<&str>) -> GrantFuture<'_>;
}

struct BrokerTokenProvider {
    broker: Weak<Inner>,
}

impl TokenProvider for BrokerTokenProvider {
    fn get_grant(&self, force_refresh: bool, expected_slot: Option<&str>) -> GrantFuture<'_> {
        let weak = self.broker.clone();
        let expected_slot = expected_slot.map(str::to_owned);
        Box::pin(async move {
            let Some(inner) = weak.upgrade() else {
                return GrantOutcome::Unavailable("credential broker shut down".into());
            };
            let broker = CredentialBroker { inner };
            broker
                .antigravity_proxy_grant(force_refresh, expected_slot.as_deref())
                .await
        })
    }
}

pub(super) struct AntigravityProxy {
    base_url: String,
    shutdown: CancellationToken,
}

impl AntigravityProxy {
    pub(super) fn base_url(&self) -> &str {
        &self.base_url
    }

    pub(super) async fn start(
        broker: Weak<Inner>,
        expected_slot: Option<String>,
        fixed_upstream: Option<String>,
    ) -> std::io::Result<Self> {
        Self::start_with_provider(
            Arc::new(BrokerTokenProvider { broker }),
            expected_slot,
            fixed_upstream,
            PROD_CCPA_ENDPOINT.to_owned(),
        )
        .await
    }

    async fn start_with_provider(
        tokens: Arc<dyn TokenProvider>,
        expected_slot: Option<String>,
        fixed_upstream: Option<String>,
        load_code_assist_base: String,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr: SocketAddr = listener.local_addr()?;
        let secret = generate_secret()?;
        let base_url = format!("http://{addr}/{secret}");
        let shutdown = CancellationToken::new();
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(UPSTREAM_READ_TIMEOUT)
            .build()
            .map_err(std::io::Error::other)?;
        let normalized_fixed = fixed_upstream.map(|u| u.trim_end_matches('/').to_owned());
        let state = Arc::new(ProxyState {
            client,
            tokens,
            secret,
            expected_slot,
            fixed_upstream: normalized_fixed.clone(),
            load_code_assist_base: load_code_assist_base.trim_end_matches('/').to_owned(),
            probe_epoch: AtomicU64::new(0),
            resolved_upstream: Mutex::new(None),
        });
        let cancel = shutdown.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else {
                            break;
                        };
                        let state = state.clone();
                        let conn_cancel = cancel.clone();
                        tokio::spawn(async move {
                            tokio::select! {
                                _ = conn_cancel.cancelled() => {}
                                res = handle_connection(stream, state) => {
                                    if let Err(err) = res {
                                        tracing::debug!(
                                            target: "zeron_engine::credentials::antigravity_proxy",
                                            %err,
                                            "Antigravity CCPA auth proxy connection ended with error"
                                        );
                                    }
                                }
                            }
                        });
                    }
                }
            }
        });
        Ok(Self {
            base_url,
            shutdown,
        })
    }
}

impl Drop for AntigravityProxy {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AccountKey {
    slot: Option<String>,
    project_id: Option<String>,
}

impl AccountKey {
    fn from_grant(grant: &Grant) -> Self {
        Self {
            slot: grant.slot.clone(),
            project_id: grant.settings.get("project_id").cloned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedEndpoint {
    key: AccountKey,
    grant_generation: i64,
    probe_epoch: u64,
    url: String,
}

struct ProxyState {
    client: reqwest::Client,
    tokens: Arc<dyn TokenProvider>,
    secret: String,
    expected_slot: Option<String>,
    fixed_upstream: Option<String>,
    load_code_assist_base: String,
    probe_epoch: AtomicU64,
    resolved_upstream: Mutex<Option<ResolvedEndpoint>>,
}

fn generate_secret() -> std::io::Result<String> {
    let mut bytes = [0u8; 24];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| std::io::Error::other("system RNG unavailable"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

struct ParsedHead {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    content_length: Option<usize>,
    is_chunked: bool,
}

async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
    too_large_msg: &'static str,
) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let limit = max_bytes.saturating_add(1) as u64;
    let n = reader.take(limit).read_until(b'\n', &mut buf).await?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            too_large_msg,
        ));
    }
    let line = String::from_utf8(buf).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid UTF-8 in HTTP framing")
    })?;
    Ok(Some(line))
}

async fn read_http_head<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Option<ParsedHead>> {
    let mut remaining = MAX_HEADER_BYTES;
    let Some(request_line) =
        read_bounded_line(reader, remaining, "HTTP headers too large").await?
    else {
        return Ok(None);
    };
    remaining = remaining.saturating_sub(request_line.len());
    let trimmed = request_line.trim_end_matches(['\r', '\n']);
    let mut parts = trimmed.split_whitespace();
    let Some(method) = parts.next() else {
        return Ok(None);
    };
    let Some(target) = parts.next() else {
        return Ok(None);
    };
    let method = method.to_owned();
    let target = target.to_owned();

    let mut headers = Vec::new();
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    loop {
        let Some(line) = read_bounded_line(reader, remaining, "HTTP headers too large").await?
        else {
            break;
        };
        remaining = remaining.saturating_sub(line.len());
        let line_trimmed = line.trim_end_matches(['\r', '\n']);
        if line_trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = line_trimmed.split_once(':') {
            let name = name.trim().to_owned();
            let value = value.trim().to_owned();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.parse::<usize>().ok();
            } else if name.eq_ignore_ascii_case("transfer-encoding")
                && value.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
            headers.push((name, value));
        }
    }

    Ok(Some(ParsedHead {
        method,
        target,
        headers,
        content_length,
        is_chunked,
    }))
}

async fn read_http_body<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    content_length: Option<usize>,
    is_chunked: bool,
) -> std::io::Result<Vec<u8>> {
    if is_chunked {
        read_chunked_body(reader).await
    } else if let Some(len) = content_length {
        if len > MAX_BODY_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HTTP body too large",
            ));
        }
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf).await?;
        Ok(buf)
    } else {
        Ok(Vec::new())
    }
}

async fn read_chunked_body<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut remaining_budget = MAX_BODY_BYTES;
    loop {
        let line_cap = remaining_budget.min(MAX_HEADER_BYTES);
        let Some(size_line) =
            read_bounded_line(reader, line_cap, "HTTP body too large").await?
        else {
            break;
        };
        remaining_budget = remaining_budget.saturating_sub(size_line.len());
        let size_hex = size_line
            .trim()
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_hex, 16).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid chunk size")
        })?;
        if size == 0 {
            let mut trailer_budget = remaining_budget.min(MAX_HEADER_BYTES);
            loop {
                let Some(trailer) =
                    read_bounded_line(reader, trailer_budget, "HTTP body too large").await?
                else {
                    break;
                };
                trailer_budget = trailer_budget.saturating_sub(trailer.len());
                if trailer.trim_end_matches(['\r', '\n']).is_empty() {
                    break;
                }
            }
            break;
        }
        let frame_bytes = size.checked_add(2).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "HTTP body too large")
        })?;
        if frame_bytes > remaining_budget {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HTTP body too large",
            ));
        }
        remaining_budget -= frame_bytes;
        let next_len = out.len().checked_add(size).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "HTTP body too large")
        })?;
        let start = out.len();
        out.resize(next_len, 0);
        reader.read_exact(&mut out[start..]).await?;
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).await?;
    }
    Ok(out)
}

fn is_loopback_host(host: &str) -> bool {
    let host = host.trim();
    if let Some(rest) = host.strip_prefix("[::1]") {
        return rest.is_empty() || rest.starts_with(':');
    }
    let name = host.split(':').next().unwrap_or("");
    name.eq_ignore_ascii_case("127.0.0.1") || name.eq_ignore_ascii_case("localhost")
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn normalize_target_path(target: &str) -> &str {
    if target.starts_with('/') {
        return target;
    }
    if let Some(after_scheme) = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("https://"))
        && let Some(slash) = after_scheme.find('/')
    {
        return &after_scheme[slash..];
    }
    target
}

fn validate_and_strip_target<'a>(target: &'a str, secret: &str) -> Option<&'a str> {
    let target = normalize_target_path(target);
    let after_slash = target.strip_prefix('/')?;
    let (candidate_secret, rest_without_slash) = after_slash.split_once('/')?;
    if !constant_time_eq(candidate_secret.as_bytes(), secret.as_bytes()) {
        return None;
    }
    let stripped = &target[1 + secret.len()..];
    debug_assert_eq!(&stripped[1..], rest_without_slash);
    if !is_allowed_ccpa_target(stripped) {
        return None;
    }
    Some(stripped)
}

fn is_allowed_ccpa_target(target: &str) -> bool {
    if target.contains('\r') || target.contains('\n') || target.contains('@') {
        return false;
    }
    let path = target.split('?').next().unwrap_or(target);
    if path.contains("..") || path.contains('\\') {
        return false;
    }
    path.starts_with("/v1internal:") || path.starts_with("/v1internal/")
}

fn is_hop_by_hop_or_auth_request_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("host")
        || name.eq_ignore_ascii_case("connection")
        || name.eq_ignore_ascii_case("content-length")
        || name.eq_ignore_ascii_case("transfer-encoding")
        || name.eq_ignore_ascii_case("keep-alive")
        || name.eq_ignore_ascii_case("proxy-connection")
        || name.eq_ignore_ascii_case("te")
        || name.eq_ignore_ascii_case("trailer")
        || name.eq_ignore_ascii_case("upgrade")
        || name.eq_ignore_ascii_case("accept-encoding")
}

fn is_hop_by_hop_response_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("connection")
        || name.eq_ignore_ascii_case("content-length")
        || name.eq_ignore_ascii_case("transfer-encoding")
        || name.eq_ignore_ascii_case("content-encoding")
        || name.eq_ignore_ascii_case("keep-alive")
        || name.eq_ignore_ascii_case("proxy-connection")
        || name.eq_ignore_ascii_case("te")
        || name.eq_ignore_ascii_case("trailer")
        || name.eq_ignore_ascii_case("upgrade")
}

fn endpoint_from_load_code_assist(load_response: &Value) -> &'static str {
    let uses_gcp_tos = load_response
        .get("paidTier")
        .and_then(|t| t.get("usesGcpTos"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if uses_gcp_tos {
        PROD_CCPA_ENDPOINT
    } else {
        DAILY_CCPA_ENDPOINT
    }
}

async fn probe_load_code_assist(
    state: &ProxyState,
    access_token: &str,
    headers: &[(String, String)],
) -> Result<Result<String, reqwest::StatusCode>, reqwest::Error> {
    let ua = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
        .map(|(_, v)| v.as_str());
    let mut req = state
        .client
        .post(format!(
            "{}/v1internal:loadCodeAssist",
            state.load_code_assist_base
        ))
        .timeout(LOAD_CODE_ASSIST_TIMEOUT)
        .bearer_auth(access_token)
        .header("content-type", "application/json")
        .body(r#"{"metadata":{"ideType":"ANTIGRAVITY"}}"#);
    if let Some(ua) = ua {
        req = req.header("user-agent", ua);
    }
    let resp = req.send().await?;
    let status = resp.status();
    if status.is_success()
        && let Ok(json) = resp.json::<Value>().await
    {
        return Ok(Ok(endpoint_from_load_code_assist(&json).to_owned()));
    }
    Ok(Err(status))
}

const SLOT_CHANGED_ERROR: &str = "Antigravity Vault account changed during request";

async fn cache_resolved_upstream(
    state: &ProxyState,
    key: AccountKey,
    grant_generation: i64,
    probe_epoch: u64,
    url: String,
) {
    let mut cached = state.resolved_upstream.lock().await;
    let should_update = match cached.as_ref() {
        Some(existing) => {
            (grant_generation, probe_epoch) >= (existing.grant_generation, existing.probe_epoch)
        }
        None => true,
    };
    if should_update {
        *cached = Some(ResolvedEndpoint {
            key,
            grant_generation,
            probe_epoch,
            url,
        });
    }
}

async fn resolve_upstream_and_grant(
    state: &ProxyState,
    grant: Grant,
    headers: &[(String, String)],
    allow_refresh: bool,
) -> Result<(String, Grant), &'static str> {
    if let Some(fixed) = &state.fixed_upstream {
        return Ok((fixed.clone(), grant));
    }
    let key = AccountKey::from_grant(&grant);
    if let Some(cached) = state.resolved_upstream.lock().await.as_ref()
        && cached.key == key
        && cached.grant_generation >= grant.generation
    {
        return Ok((cached.url.clone(), grant));
    }
    let probe_epoch = state.probe_epoch.fetch_add(1, Ordering::SeqCst) + 1;
    match probe_load_code_assist(state, &grant.access_token, headers).await {
        Ok(Ok(resolved)) => {
            tracing::debug!(
                target: "zeron_engine::credentials::antigravity_proxy",
                endpoint = %resolved,
                generation = grant.generation,
                probe_epoch,
                "resolved Antigravity CCPA upstream endpoint"
            );
            cache_resolved_upstream(state, key, grant.generation, probe_epoch, resolved.clone())
                .await;
            return Ok((resolved, grant));
        }
        Ok(Err(status)) if status == reqwest::StatusCode::UNAUTHORIZED && allow_refresh => {
            tracing::info!(
                target: "zeron_engine::credentials::antigravity_proxy",
                "loadCodeAssist returned 401; forcing vault refresh for Antigravity token"
            );
            match state
                .tokens
                .get_grant(true, state.expected_slot.as_deref())
                .await
            {
                GrantOutcome::Granted(fresh) => {
                    if fresh.slot != state.expected_slot {
                        tracing::warn!(
                            target: "zeron_engine::credentials::antigravity_proxy",
                            expected_slot = ?state.expected_slot,
                            new_slot = ?fresh.slot,
                            "forced vault refresh switched Antigravity slot during loadCodeAssist; aborting in-flight request"
                        );
                        return Err(SLOT_CHANGED_ERROR);
                    }
                    let fresh_key = AccountKey::from_grant(&fresh);
                    let fresh_epoch = state.probe_epoch.fetch_add(1, Ordering::SeqCst) + 1;
                    if let Ok(Ok(resolved)) =
                        probe_load_code_assist(state, &fresh.access_token, headers).await
                    {
                        cache_resolved_upstream(
                            state,
                            fresh_key,
                            fresh.generation,
                            fresh_epoch,
                            resolved.clone(),
                        )
                        .await;
                        return Ok((resolved, fresh));
                    }
                    return Ok((DAILY_CCPA_ENDPOINT.to_owned(), fresh));
                }
                GrantOutcome::NotConnected(_) => return Err(SLOT_CHANGED_ERROR),
                GrantOutcome::Unavailable(_) => {}
            }
        }
        Ok(Err(status)) => {
            tracing::debug!(
                target: "zeron_engine::credentials::antigravity_proxy",
                %status,
                "loadCodeAssist returned non-2xx; defaulting to daily CCPA endpoint"
            );
        }
        Err(err) => {
            tracing::debug!(
                target: "zeron_engine::credentials::antigravity_proxy",
                %err,
                "loadCodeAssist failed; defaulting to daily CCPA endpoint"
            );
        }
    }
    Ok((DAILY_CCPA_ENDPOINT.to_owned(), grant))
}

async fn send_upstream(
    client: &reqwest::Client,
    method: &str,
    url: &str,
    headers: &[(String, String)],
    access_token: &str,
    body: Vec<u8>,
) -> Result<reqwest::Response, reqwest::Error> {
    let parsed_method =
        reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::POST);
    let mut req = client.request(parsed_method, url).bearer_auth(access_token);
    for (name, value) in headers {
        if !is_hop_by_hop_or_auth_request_header(name) {
            req = req.header(name.as_str(), value.as_str());
        }
    }
    if !body.is_empty() {
        req = req.body(body);
    }
    req.send().await
}

async fn write_error_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &str,
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await
}

async fn stream_chunked_response(
    stream: &mut TcpStream,
    mut resp: reqwest::Response,
) -> std::io::Result<()> {
    let status = resp.status();
    let reason = status.canonical_reason().unwrap_or("OK");
    let mut head = format!("HTTP/1.1 {} {}\r\n", status.as_u16(), reason);
    for (name, value) in resp.headers() {
        let name_str = name.as_str();
        if is_hop_by_hop_response_header(name_str) {
            continue;
        }
        if let Ok(val) = value.to_str() {
            head.push_str(name_str);
            head.push_str(": ");
            head.push_str(val);
            head.push_str("\r\n");
        }
    }
    head.push_str("Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.flush().await?;

    while let Some(chunk) = resp.chunk().await.map_err(std::io::Error::other)? {
        if chunk.is_empty() {
            continue;
        }
        let size_hdr = format!("{:x}\r\n", chunk.len());
        stream.write_all(size_hdr.as_bytes()).await?;
        stream.write_all(&chunk).await?;
        stream.write_all(b"\r\n").await?;
        stream.flush().await?;
    }
    stream.write_all(b"0\r\n\r\n").await?;
    stream.flush().await
}

async fn handle_connection(stream: TcpStream, state: Arc<ProxyState>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let head = match tokio::time::timeout(CLIENT_READ_TIMEOUT, read_http_head(&mut reader)).await {
        Ok(Ok(Some(head))) => head,
        Ok(Ok(None)) => return Ok(()),
        Ok(Err(err)) if err.to_string().contains("headers too large") => {
            let mut stream = reader.into_inner();
            return write_error_response(
                &mut stream,
                431,
                "Request Header Fields Too Large",
                "HTTP headers too large",
            )
            .await;
        }
        Ok(Err(err)) => return Err(err),
        Err(_) => {
            let mut stream = reader.into_inner();
            let _ = write_error_response(&mut stream, 408, "Request Timeout", "Read timed out")
                .await;
            return Ok(());
        }
    };

    if head
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("origin"))
    {
        let mut stream = reader.into_inner();
        return write_error_response(&mut stream, 403, "Forbidden", "Origin not allowed").await;
    }
    if let Some((_, host)) = head
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("host"))
        && !is_loopback_host(host)
    {
        let mut stream = reader.into_inner();
        return write_error_response(&mut stream, 403, "Forbidden", "Non-loopback Host").await;
    }
    let Some(target) = validate_and_strip_target(&head.target, &state.secret).map(str::to_owned)
    else {
        let mut stream = reader.into_inner();
        return write_error_response(&mut stream, 403, "Forbidden", "Invalid CCPA proxy path")
            .await;
    };

    let body = match tokio::time::timeout(
        CLIENT_READ_TIMEOUT,
        read_http_body(&mut reader, head.content_length, head.is_chunked),
    )
    .await
    {
        Ok(Ok(body)) => body,
        Ok(Err(err)) if err.to_string().contains("body too large") => {
            let mut stream = reader.into_inner();
            return write_error_response(&mut stream, 413, "Payload Too Large", "Body too large")
                .await;
        }
        Ok(Err(err)) => return Err(err),
        Err(_) => {
            let mut stream = reader.into_inner();
            let _ = write_error_response(&mut stream, 408, "Request Timeout", "Read timed out")
                .await;
            return Ok(());
        }
    };
    let mut stream = reader.into_inner();

    let grant = match state
        .tokens
        .get_grant(false, state.expected_slot.as_deref())
        .await
    {
        GrantOutcome::Granted(grant) => grant,
        GrantOutcome::NotConnected(reason) => {
            return write_error_response(&mut stream, 401, "Unauthorized", &reason).await;
        }
        GrantOutcome::Unavailable(reason) => {
            return write_error_response(&mut stream, 503, "Service Unavailable", &reason).await;
        }
    };

    if grant.slot != state.expected_slot {
        tracing::warn!(
            target: "zeron_engine::credentials::antigravity_proxy",
            expected_slot = ?state.expected_slot,
            actual_slot = ?grant.slot,
            "Antigravity Vault slot changed since this CCPA proxy URL was issued; refusing request"
        );
        return write_error_response(&mut stream, 401, "Unauthorized", SLOT_CHANGED_ERROR).await;
    }

    let (upstream_base, grant) =
        match resolve_upstream_and_grant(&state, grant, &head.headers, true).await {
            Ok(pair) => pair,
            Err(reason) => {
                return write_error_response(&mut stream, 401, "Unauthorized", reason).await;
            }
        };
    let url = format!("{upstream_base}{target}");
    let resp = match send_upstream(
        &state.client,
        &head.method,
        &url,
        &head.headers,
        &grant.access_token,
        body.clone(),
    )
    .await
    {
        Ok(resp) => resp,
        Err(err) => {
            let msg = format!("upstream CCPA request failed: {err}");
            return write_error_response(&mut stream, 502, "Bad Gateway", &msg).await;
        }
    };

    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        tracing::info!(
            target: "zeron_engine::credentials::antigravity_proxy",
            "CCPA returned 401; forcing vault refresh for Antigravity token"
        );
        if let GrantOutcome::Granted(fresh) = state
            .tokens
            .get_grant(true, state.expected_slot.as_deref())
            .await
        {
            if fresh.slot != state.expected_slot {
                tracing::warn!(
                    target: "zeron_engine::credentials::antigravity_proxy",
                    expected_slot = ?state.expected_slot,
                    new_slot = ?fresh.slot,
                    "forced vault refresh switched Antigravity slot during CCPA 401 retry; aborting"
                );
                return write_error_response(&mut stream, 401, "Unauthorized", SLOT_CHANGED_ERROR)
                    .await;
            }
            let (retry_base, fresh) =
                match resolve_upstream_and_grant(&state, fresh, &head.headers, false).await {
                    Ok(pair) => pair,
                    Err(reason) => {
                        return write_error_response(&mut stream, 401, "Unauthorized", reason)
                            .await;
                    }
                };
            let retry_url = format!("{retry_base}{target}");
            match send_upstream(
                &state.client,
                &head.method,
                &retry_url,
                &head.headers,
                &fresh.access_token,
                body,
            )
            .await
            {
                Ok(retry_resp) => return stream_chunked_response(&mut stream, retry_resp).await,
                Err(err) => {
                    let msg = format!("upstream CCPA retry failed: {err}");
                    return write_error_response(&mut stream, 502, "Bad Gateway", &msg).await;
                }
            }
        }
    }

    stream_chunked_response(&mut stream, resp).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MockTokenProvider {
        grants: std::sync::Mutex<Vec<(String, Option<String>)>>,
        force_refreshes: AtomicUsize,
        seen_expected_slots: std::sync::Mutex<Vec<(bool, Option<String>)>>,
    }

    impl MockTokenProvider {
        fn new(initial: &str) -> Self {
            Self {
                grants: std::sync::Mutex::new(vec![(initial.to_owned(), Some("acct-1".into()))]),
                force_refreshes: AtomicUsize::new(0),
                seen_expected_slots: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn push(&self, token: &str) {
            self.push_with_slot(token, Some("acct-1"));
        }

        fn push_with_slot(&self, token: &str, slot: Option<&str>) {
            self.grants
                .lock()
                .unwrap()
                .push((token.to_owned(), slot.map(str::to_owned)));
        }
    }

    impl TokenProvider for MockTokenProvider {
        fn get_grant(&self, force_refresh: bool, expected_slot: Option<&str>) -> GrantFuture<'_> {
            self.seen_expected_slots
                .lock()
                .unwrap()
                .push((force_refresh, expected_slot.map(str::to_owned)));
            let (token, slot) = {
                let mut list = self.grants.lock().unwrap();
                if force_refresh {
                    self.force_refreshes.fetch_add(1, Ordering::SeqCst);
                    if list.len() > 1 {
                        list.remove(0);
                    }
                }
                list[0].clone()
            };
            Box::pin(async move {
                GrantOutcome::Granted(Grant {
                    provider: "antigravity".into(),
                    access_token: token,
                    expires_at: chrono::Utc::now().timestamp_millis() + 3_600_000,
                    account_id: None,
                    id_token: None,
                    account: None,
                    scopes: None,
                    subscription_type: None,
                    settings: BTreeMap::new(),
                    generation: 1,
                    slot,
                })
            })
        }
    }

    #[allow(dead_code)]
    struct ParsedRequest {
        method: String,
        target: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    async fn read_http_request(stream: &mut TcpStream) -> std::io::Result<Option<ParsedRequest>> {
        let mut reader = BufReader::new(stream);
        let Some(head) = read_http_head(&mut reader).await? else {
            return Ok(None);
        };
        let body = read_http_body(&mut reader, head.content_length, head.is_chunked).await?;
        Ok(Some(ParsedRequest {
            method: head.method,
            target: head.target,
            headers: head.headers,
            body,
        }))
    }

    async fn start_mock_upstream<F>(handler: F) -> (String, CancellationToken)
    where
        F: Fn(ParsedRequest) -> (u16, Vec<(String, String)>, Vec<Vec<u8>>) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break };
                        let handler = handler.clone();
                        tokio::spawn(async move {
                            let Ok(Some(req)) = read_http_request(&mut stream).await else { return };
                            let (status, headers, chunks) = handler(req);
                            let mut head = format!("HTTP/1.1 {status} OK\r\n");
                            for (k, v) in headers {
                                head.push_str(&format!("{k}: {v}\r\n"));
                            }
                            head.push_str("Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
                            let _ = stream.write_all(head.as_bytes()).await;
                            for chunk in chunks {
                                let _ = stream.write_all(format!("{:x}\r\n", chunk.len()).as_bytes()).await;
                                let _ = stream.write_all(&chunk).await;
                                let _ = stream.write_all(b"\r\n").await;
                                let _ = stream.flush().await;
                            }
                            let _ = stream.write_all(b"0\r\n\r\n").await;
                            let _ = stream.flush().await;
                        });
                    }
                }
            }
        });
        (format!("http://{addr}"), cancel)
    }

    #[test]
    fn validates_secret_and_ccpa_target_paths() {
        assert_eq!(
            validate_and_strip_target(
                "/sec123/v1internal:streamGenerateContent?alt=sse",
                "sec123"
            ),
            Some("/v1internal:streamGenerateContent?alt=sse")
        );
        assert_eq!(
            validate_and_strip_target("/sec123/v1internal/operations/op-1", "sec123"),
            Some("/v1internal/operations/op-1")
        );
        assert_eq!(
            validate_and_strip_target("/wrong/v1internal:generateContent", "sec123"),
            None
        );
        assert_eq!(
            validate_and_strip_target("/sec123/other/path", "sec123"),
            None
        );
        assert_eq!(
            validate_and_strip_target("/sec123/v1internal:foo/../bar", "sec123"),
            None
        );
        assert_eq!(
            validate_and_strip_target("/sec123/v1internal:foo@evil.com", "sec123"),
            None
        );
    }

    #[test]
    fn resolves_endpoint_from_load_code_assist_response() {
        assert_eq!(
            endpoint_from_load_code_assist(&serde_json::json!({"paidTier": {"usesGcpTos": true}})),
            PROD_CCPA_ENDPOINT
        );
        assert_eq!(
            endpoint_from_load_code_assist(&serde_json::json!({"paidTier": {"usesGcpTos": false}})),
            DAILY_CCPA_ENDPOINT
        );
        assert_eq!(
            endpoint_from_load_code_assist(&serde_json::json!({})),
            DAILY_CCPA_ENDPOINT
        );
    }

    #[tokio::test]
    async fn injects_fresh_token_streams_sse_and_retries_once_on_401() {
        let seen_auth = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_auth_clone = seen_auth.clone();
        let (upstream, stop_upstream) = start_mock_upstream(move |req| {
            let auth = req
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            seen_auth_clone.lock().unwrap().push(auth.clone());
            if auth == "Bearer ya29.expired" {
                (
                    401,
                    vec![("content-type".into(), "application/json".into())],
                    vec![b"{\"error\":\"expired\"}".to_vec()],
                )
            } else {
                (
                    200,
                    vec![("content-type".into(), "text/event-stream".into())],
                    vec![
                        b"data: {\"chunk\":1}\n\n".to_vec(),
                        b"data: {\"chunk\":2}\n\n".to_vec(),
                    ],
                )
            }
        })
        .await;

        let provider = Arc::new(MockTokenProvider::new("ya29.expired"));
        provider.push("ya29.fresh");
        let proxy = AntigravityProxy::start_with_provider(
            provider.clone(),
            Some("acct-1".into()),
            Some(upstream.clone()),
            upstream,
        )
        .await
        .unwrap();

        let client = reqwest::Client::new();
        let resp = client
            .post(format!(
                "{}/v1internal:streamGenerateContent?alt=sse",
                proxy.base_url()
            ))
            .header("authorization", "Bearer ya29.stale-startup")
            .header("content-type", "application/json")
            .body(r#"{"model":"gemini-4-neon"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let body = resp.text().await.unwrap();
        assert_eq!(body, "data: {\"chunk\":1}\n\ndata: {\"chunk\":2}\n\n");
        assert_eq!(provider.force_refreshes.load(Ordering::SeqCst), 1);
        assert_eq!(
            *seen_auth.lock().unwrap(),
            vec!["Bearer ya29.expired", "Bearer ya29.fresh"]
        );

        let origin_resp = client
            .post(format!(
                "{}/v1internal:generateContent",
                proxy.base_url()
            ))
            .header("origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(origin_resp.status(), reqwest::StatusCode::FORBIDDEN);

        let host = proxy.base_url().rsplit_once('/').unwrap().0;
        let bad_secret = client
            .post(format!("{host}/bad-secret/v1internal:generateContent"))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_secret.status(), reqwest::StatusCode::FORBIDDEN);

        let bad_path = client
            .post(format!("{}/v1/metadata", proxy.base_url()))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_path.status(), reqwest::StatusCode::FORBIDDEN);

        stop_upstream.cancel();
    }

    #[tokio::test]
    async fn rejects_forbidden_headers_before_reading_body_and_caps_body_size() {
        let provider = Arc::new(MockTokenProvider::new("ya29.ok"));
        let proxy = AntigravityProxy::start_with_provider(
            provider,
            Some("acct-1".into()),
            Some("http://127.0.0.1:1".into()),
            "http://127.0.0.1:1".into(),
        )
        .await
        .unwrap();
        let without_scheme = proxy.base_url().strip_prefix("http://").unwrap();
        let (addr, secret) = without_scheme.split_once('/').unwrap();

        // Send Origin header with huge Content-Length and NO body — proxy must reject with 403 immediately.
        let mut sock = TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "POST /{secret}/v1internal:generateContent HTTP/1.1\r\nHost: {addr}\r\nOrigin: https://evil.example\r\nContent-Length: 999999999\r\n\r\n"
        );
        sock.write_all(req.as_bytes()).await.unwrap();
        let mut resp = String::new();
        tokio::time::timeout(Duration::from_secs(3), sock.read_to_string(&mut resp))
            .await
            .expect("forbidden request must not block waiting for body")
            .unwrap();
        assert!(resp.starts_with("HTTP/1.1 403"), "unexpected response: {resp}");

        // Valid headers + oversized Content-Length must reject with 413.
        let mut sock = TcpStream::connect(addr).await.unwrap();
        let too_big = MAX_BODY_BYTES + 1;
        let req = format!(
            "POST /{secret}/v1internal:generateContent HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {too_big}\r\n\r\n"
        );
        sock.write_all(req.as_bytes()).await.unwrap();
        let mut resp = String::new();
        tokio::time::timeout(Duration::from_secs(3), sock.read_to_string(&mut resp))
            .await
            .expect("oversized body must be rejected immediately")
            .unwrap();
        assert!(resp.starts_with("HTTP/1.1 413"), "unexpected response: {resp}");
    }

    #[tokio::test]
    async fn refreshes_token_when_load_code_assist_returns_401() {
        let seen_load_auth = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_clone = seen_load_auth.clone();
        let (load_base, stop_load) = start_mock_upstream(move |req| {
            let auth = req
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            seen_clone.lock().unwrap().push(auth.clone());
            if auth == "Bearer ya29.expired" {
                (
                    401,
                    vec![("content-type".into(), "application/json".into())],
                    vec![b"{}".to_vec()],
                )
            } else {
                (
                    200,
                    vec![("content-type".into(), "application/json".into())],
                    vec![b"{\"paidTier\":{\"usesGcpTos\":true}}".to_vec()],
                )
            }
        })
        .await;

        let provider = Arc::new(MockTokenProvider::new("ya29.expired"));
        provider.push("ya29.fresh");
        let state = ProxyState {
            client: reqwest::Client::new(),
            tokens: provider.clone(),
            secret: "sec".into(),
            expected_slot: Some("acct-1".into()),
            fixed_upstream: None,
            load_code_assist_base: load_base,
            probe_epoch: AtomicU64::new(0),
            resolved_upstream: Mutex::new(None),
        };
        let initial = match provider.get_grant(false, Some("acct-1")).await {
            GrantOutcome::Granted(g) => g,
            _ => unreachable!(),
        };
        let (endpoint, grant) = resolve_upstream_and_grant(&state, initial, &[], true)
            .await
            .expect("same-slot refresh succeeds");
        assert_eq!(endpoint, PROD_CCPA_ENDPOINT);
        assert_eq!(grant.access_token, "ya29.fresh");
        assert_eq!(provider.force_refreshes.load(Ordering::SeqCst), 1);
        assert!(
            provider
                .seen_expected_slots
                .lock()
                .unwrap()
                .contains(&(true, Some("acct-1".into()))),
            "forced refresh must pass the proxy's expected slot"
        );
        assert_eq!(
            *seen_load_auth.lock().unwrap(),
            vec!["Bearer ya29.expired", "Bearer ya29.fresh"]
        );
        stop_load.cancel();
    }

    #[tokio::test]
    async fn aborts_in_flight_request_when_forced_refresh_switches_vault_slot() {
        let seen_auth = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_clone = seen_auth.clone();
        let (upstream_url, stop) = start_mock_upstream(move |req| {
            let auth = req
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            seen_clone.lock().unwrap().push(auth);
            (401, vec![], vec![b"expired".to_vec()])
        })
        .await;

        // 1. Main CCPA 401 retry refuses to forward under a different Vault slot.
        let provider = Arc::new(MockTokenProvider::new("ya29.slot1-expired"));
        provider.push_with_slot("ya29.slot2-other", Some("slot-2"));
        let proxy = AntigravityProxy::start_with_provider(
            provider.clone(),
            Some("acct-1".into()),
            Some(upstream_url.clone()),
            upstream_url.clone(),
        )
        .await
        .unwrap();
        let client = reqwest::Client::new();
        let resp = client
            .post(format!("{}/v1internal:generateContent", proxy.base_url()))
            .header("content-type", "application/json")
            .body(r#"{"prompt":"slot-1-only"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert_eq!(provider.force_refreshes.load(Ordering::SeqCst), 1);
        assert_eq!(*seen_auth.lock().unwrap(), vec!["Bearer ya29.slot1-expired"]);

        // 2. loadCodeAssist 401 refresh also refuses when the forced grant switches slots.
        seen_auth.lock().unwrap().clear();
        let provider2 = Arc::new(MockTokenProvider::new("ya29.slot1-load"));
        provider2.push_with_slot("ya29.slot2-load", Some("slot-2"));
        let state = ProxyState {
            client: reqwest::Client::new(),
            tokens: provider2.clone(),
            secret: "test".into(),
            expected_slot: Some("acct-1".into()),
            fixed_upstream: None,
            load_code_assist_base: upstream_url,
            probe_epoch: AtomicU64::new(0),
            resolved_upstream: Mutex::new(None),
        };
        let initial = match provider2.get_grant(false, Some("acct-1")).await {
            GrantOutcome::Granted(g) => g,
            _ => unreachable!(),
        };
        let err = resolve_upstream_and_grant(&state, initial, &[], true)
            .await
            .expect_err("slot change during loadCodeAssist 401 must fail");
        assert_eq!(err, SLOT_CHANGED_ERROR);
        assert_eq!(*seen_auth.lock().unwrap(), vec!["Bearer ya29.slot1-load"]);
        stop.cancel();
    }

    #[tokio::test]
    async fn rejects_retained_proxy_url_when_vault_slot_changes() {
        let seen = Arc::new(std::sync::Mutex::new(0usize));
        let seen_clone = seen.clone();
        let (upstream_url, stop) = start_mock_upstream(move |_| {
            *seen_clone.lock().unwrap() += 1;
            (200, vec![], vec![b"ok".to_vec()])
        })
        .await;

        // Proxy was issued for slot "acct-1", but broker now returns a grant for "acct-2".
        let provider = Arc::new(MockTokenProvider {
            grants: std::sync::Mutex::new(vec![(
                "ya29.acct2-token".into(),
                Some("acct-2".into()),
            )]),
            force_refreshes: AtomicUsize::new(0),
            seen_expected_slots: std::sync::Mutex::new(Vec::new()),
        });
        let proxy = AntigravityProxy::start_with_provider(
            provider,
            Some("acct-1".into()),
            Some(upstream_url.clone()),
            upstream_url,
        )
        .await
        .unwrap();

        let resp = reqwest::Client::new()
            .post(format!("{}/v1internal:generateContent", proxy.base_url()))
            .header("content-type", "application/json")
            .body(r#"{"prompt":"reused-url"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert_eq!(
            *seen.lock().unwrap(),
            0,
            "retained proxy URL must never forward under a different Vault account"
        );
        stop.cancel();
    }

    #[tokio::test]
    async fn rejects_oversized_request_line_and_chunk_framing_before_buffering() {
        let provider = Arc::new(MockTokenProvider::new("ya29.ok"));
        let proxy = AntigravityProxy::start_with_provider(
            provider,
            Some("acct-1".into()),
            Some("http://127.0.0.1:1".into()),
            "http://127.0.0.1:1".into(),
        )
        .await
        .unwrap();
        let without_scheme = proxy.base_url().strip_prefix("http://").unwrap();
        let (addr, secret) = without_scheme.split_once('/').unwrap();

        // 1. Oversized request line without newline must be rejected with 431.
        let mut sock = TcpStream::connect(addr).await.unwrap();
        let huge_req_line = format!("POST /{} HTTP/1.1\r\n", "a".repeat(MAX_HEADER_BYTES + 128));
        let _ = sock.write_all(huge_req_line.as_bytes()).await;
        let mut resp = String::new();
        tokio::time::timeout(Duration::from_secs(3), sock.read_to_string(&mut resp))
            .await
            .expect("oversized request line must not hang")
            .unwrap();
        assert!(resp.starts_with("HTTP/1.1 431"), "unexpected response: {resp}");

        // 2. Oversized chunk-size line must be rejected with 413.
        let mut sock = TcpStream::connect(addr).await.unwrap();
        let head = format!(
            "POST /{secret}/v1internal:generateContent HTTP/1.1\r\nHost: {addr}\r\nTransfer-Encoding: chunked\r\n\r\n"
        );
        let huge_chunk_hdr = format!("1;{}\r\n", "z".repeat(MAX_HEADER_BYTES + 128));
        let _ = sock.write_all(head.as_bytes()).await;
        let _ = sock.write_all(huge_chunk_hdr.as_bytes()).await;
        let mut resp = String::new();
        tokio::time::timeout(Duration::from_secs(3), sock.read_to_string(&mut resp))
            .await
            .expect("oversized chunk framing must not hang")
            .unwrap();
        assert!(resp.starts_with("HTTP/1.1 413"), "unexpected response: {resp}");
    }

    #[test]
    fn allowlists_only_exact_google_ccpa_endpoints() {
        assert_eq!(
            canonical_trusted_ccpa_upstream("https://cloudcode-pa.googleapis.com"),
            Some(PROD_CCPA_ENDPOINT)
        );
        assert_eq!(
            canonical_trusted_ccpa_upstream("https://daily-cloudcode-pa.googleapis.com/"),
            Some(DAILY_CCPA_ENDPOINT)
        );
        assert_eq!(
            canonical_trusted_ccpa_upstream("https://CLOUDCODE-PA.GOOGLEAPIS.COM/"),
            Some(PROD_CCPA_ENDPOINT)
        );
        for bad in [
            "http://cloudcode-pa.googleapis.com",
            "https://evil.example",
            "http://127.0.0.1:9999",
            "https://cloudcode-pa.googleapis.com@evil.example",
            "https://cloudcode-pa.googleapis.com.evil.example",
            "https://cloudcode-pa.googleapis.com/v1internal",
            "https://cloudcode-pa.googleapis.com:8443",
        ] {
            assert_eq!(
                canonical_trusted_ccpa_upstream(bad),
                None,
                "must reject untrusted upstream: {bad}"
            );
        }
    }

    #[tokio::test]
    async fn slower_earlier_load_code_assist_probe_cannot_overwrite_newer_route() {
        let slow_entered = Arc::new(tokio::sync::Notify::new());
        let release_slow = Arc::new(tokio::sync::Notify::new());
        let slow_entered_c = slow_entered.clone();
        let release_slow_c = release_slow.clone();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = CancellationToken::new();
        let stop_c = stop.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop_c.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break };
                        let slow_entered = slow_entered_c.clone();
                        let release_slow = release_slow_c.clone();
                        tokio::spawn(async move {
                            let Ok(Some(req)) = read_http_request(&mut stream).await else { return };
                            let auth = req
                                .headers
                                .iter()
                                .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
                                .map(|(_, v)| v.clone())
                                .unwrap_or_default();
                            let body = if auth == "Bearer ya29.gen1" {
                                slow_entered.notify_one();
                                release_slow.notified().await;
                                r#"{"paidTier":{"usesGcpTos":false}}"#
                            } else {
                                r#"{"paidTier":{"usesGcpTos":true}}"#
                            };
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes()).await;
                            let _ = stream.flush().await;
                        });
                    }
                }
            }
        });

        let state = Arc::new(ProxyState {
            client: reqwest::Client::new(),
            tokens: Arc::new(MockTokenProvider::new("ya29.gen1")),
            secret: "sec".into(),
            expected_slot: Some("acct-1".into()),
            fixed_upstream: None,
            load_code_assist_base: format!("http://{addr}"),
            probe_epoch: AtomicU64::new(0),
            resolved_upstream: Mutex::new(None),
        });

        let make_grant = |token: &str, generation: i64| Grant {
            provider: "antigravity".into(),
            access_token: token.into(),
            expires_at: chrono::Utc::now().timestamp_millis() + 3_600_000,
            account_id: None,
            id_token: None,
            account: None,
            scopes: None,
            subscription_type: None,
            settings: BTreeMap::new(),
            generation,
            slot: Some("acct-1".into()),
        };

        // Start a slow generation-1 probe (will eventually resolve to DAILY).
        let state_slow = state.clone();
        let slow_task = tokio::spawn(async move {
            resolve_upstream_and_grant(&state_slow, make_grant("ya29.gen1", 1), &[], false).await
        });
        slow_entered.notified().await;

        // While the gen-1 probe is in flight, a newer gen-2 probe completes first and resolves to PROD.
        let (fast_url, _) =
            resolve_upstream_and_grant(&state, make_grant("ya29.gen2", 2), &[], false)
                .await
                .expect("gen-2 probe succeeds");
        assert_eq!(fast_url, PROD_CCPA_ENDPOINT);

        // Now release the slower gen-1 probe; it must NOT overwrite the cached PROD route.
        release_slow.notify_one();
        let (slow_url, _) = slow_task.await.unwrap().expect("gen-1 probe completes");
        assert_eq!(slow_url, DAILY_CCPA_ENDPOINT);

        // Subsequent gen-2 request must still hit the cached PROD route, not the stale DAILY route.
        let cached = state.resolved_upstream.lock().await.clone().unwrap();
        assert_eq!(cached.url, PROD_CCPA_ENDPOINT);
        assert_eq!(cached.grant_generation, 2);

        let (subsequent_url, _) =
            resolve_upstream_and_grant(&state, make_grant("ya29.gen2", 2), &[], false)
                .await
                .expect("cached route returned");
        assert_eq!(subsequent_url, PROD_CCPA_ENDPOINT);

        stop.cancel();
    }
}
