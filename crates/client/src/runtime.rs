use std::future::Future;
use std::sync::OnceLock;

use tokio::runtime::{Handle, Runtime};

use crate::error::ClientError;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

pub fn shared() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("zeron-client")
            .enable_all()
            .build()
            .expect("zeron-client runtime")
    })
}

pub fn handle() -> Handle {
    shared().handle().clone()
}

pub async fn run<F, T>(fut: F) -> Result<T, ClientError>
where
    F: Future<Output = Result<T, ClientError>> + Send + 'static,
    T: Send + 'static,
{
    match shared().spawn(fut).await {
        Ok(result) => result,
        Err(err) if err.is_cancelled() => Err(ClientError::Closed),
        Err(err) => Err(ClientError::Internal(format!("task panicked: {err}"))),
    }
}
