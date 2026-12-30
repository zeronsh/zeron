use serde_json::Value;

pub(crate) enum HostStream {
    Live(zeron_rpc::RpcSubscription),
    Local(tokio::sync::mpsc::Receiver<Value>),
}

impl HostStream {
    pub(crate) async fn recv(&mut self) -> Option<Value> {
        match self {
            Self::Live(subscription) => subscription.recv().await,
            Self::Local(rx) => rx.recv().await,
        }
    }
}
