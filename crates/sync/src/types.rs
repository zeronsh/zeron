use futures::future::BoxFuture;

#[derive(Debug, Clone, thiserror::Error)]
pub enum SyncError {
    #[error("websocket: {0}")]
    WebSocket(String),
    #[error("protocol: {0}")]
    Protocol(String),
    #[error("join refused: {0}")]
    JoinRefused(String),
    #[error("loro: {0}")]
    Loro(String),
    #[error("auth: {0}")]
    Auth(String),
    #[error("temporarily unavailable: {0}")]
    TemporarilyUnavailable(String),
    #[error("throttled: {message}")]
    Throttled {
        message: String,
        retry_after: Option<std::time::Duration>,
    },
    /// The server read the request and refused what it carries (HTTP 400
    /// or 413): sending the same thing again gets the same answer. Holds
    /// the response body.
    #[error("refused: {0}")]
    Refused(String),
    #[error("client is shut down")]
    Closed,
}

pub fn parse_retry_after(raw: &str) -> Option<std::time::Duration> {
    raw.trim()
        .parse::<u64>()
        .ok()
        .map(std::time::Duration::from_secs)
}

pub fn http_status_error(
    label: &str,
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
) -> SyncError {
    let message = format!("{label} http {status}");
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status == reqwest::StatusCode::SERVICE_UNAVAILABLE
    {
        let retry_after = headers
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_retry_after);
        SyncError::Throttled {
            message,
            retry_after,
        }
    } else {
        SyncError::Protocol(message)
    }
}

pub trait UrlProvider: Send + Sync + 'static {
    fn url(&self) -> BoxFuture<'static, Result<String, SyncError>>;
}

pub struct StaticUrl(pub String);

impl UrlProvider for StaticUrl {
    fn url(&self) -> BoxFuture<'static, Result<String, SyncError>> {
        let url = self.0.clone();
        Box::pin(async move { Ok(url) })
    }
}

#[derive(Debug, Clone, Default)]
pub struct RoomStatsSnapshot {
    pub connected: bool,
    pub synced: bool,
    pub last_pushed_ms: i64,
    pub last_ack_ms: i64,
    pub rejoins: u64,
    pub probes: u64,
    pub full_resyncs: u64,
    pub disconnects: u64,
    pub rejected: u64,
}
