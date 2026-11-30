#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClientError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("host unavailable: {0}")]
    HostUnavailable(String),
    #[error("not supported by the host: {0}")]
    Unsupported(String),
    #[error("host error: {0}")]
    HostError(String),
    #[error("network: {0}")]
    Network(String),
    #[error("auth: {0}")]
    Auth(String),
    #[error("storage: {0}")]
    Storage(String),
    #[error("not implemented yet: {0}")]
    NotImplemented(String),
    #[error("client is shut down")]
    Closed,
    #[error("{0}")]
    Internal(String),
}

impl From<zeron_doc::DocError> for ClientError {
    fn from(err: zeron_doc::DocError) -> Self {
        ClientError::Internal(err.to_string())
    }
}

impl ClientError {
    /// A host's own failure of `method` (`Failed`, `BadParams` or a stable
    /// `Capability` code): what the relay (and the demo host) report as
    /// [`ClientError::HostError`]. One format, so a caller that needs the
    /// host's words back ([`Self::host_failure_of`]) can rely on it.
    pub(crate) fn host_failure(method: &str, message: &str) -> Self {
        ClientError::HostError(format!("{method}: {message}"))
    }

    /// The host's message when this is [`Self::host_failure`] of `method`.
    pub(crate) fn host_failure_of(&self, method: &str) -> Option<&str> {
        match self {
            ClientError::HostError(text) => text.strip_prefix(method)?.strip_prefix(": "),
            _ => None,
        }
    }
}

pub type Result<T, E = ClientError> = std::result::Result<T, E>;
