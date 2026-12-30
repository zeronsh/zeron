use std::future::Future;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caller {
    Local,
    Agent { chat: Option<String> },
    Peer { device: Option<String> },
}

impl Caller {
    pub fn is_local(&self) -> bool {
        matches!(self, Caller::Local)
    }

    pub fn record(&self) -> Option<serde_json::Value> {
        match self {
            Caller::Local => None,
            Caller::Agent { chat } => Some(serde_json::json!({ "agent": true, "chat": chat })),
            Caller::Peer { device } => Some(serde_json::json!({ "peer": true, "device": device })),
        }
    }
}

tokio::task_local! {
    static CALLER: Caller;
}

pub fn caller() -> Caller {
    CALLER.try_with(Clone::clone).unwrap_or(Caller::Local)
}

pub async fn with_caller<F: Future>(caller: Caller, f: F) -> F::Output {
    CALLER.scope(caller, f).await
}
