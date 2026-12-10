use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::{Mutex, OnceCell, watch};
use tokio::task::JoinHandle;
use zeron_proto::{EngineInfo, WorkspaceScope};
use zeron_rpc::{RpcError, RpcReply, RpcService, methods};

use crate::{Engine, EngineConfig, EngineRuntime, InstanceLock};

#[derive(Clone, Debug)]
pub enum DeferredState {
    Waiting,
    Ready,
    Failed(String),
}

struct DeferredEngineRpc {
    engine_info: EngineInfo,
    state: watch::Receiver<DeferredState>,
    service: Arc<OnceCell<Arc<dyn RpcService>>>,
}

#[async_trait]
impl RpcService for DeferredEngineRpc {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        if method == methods::ENGINE_INFO {
            return RpcReply::value(&self.engine_info);
        }
        if method == methods::ENGINE_READY {
            let mut state = self.state.clone();
            return match wait(&mut state).await {
                Ok(()) => RpcReply::value(&serde_json::json!({ "ready": true })),
                Err(message) => Err(RpcError::Failed(message)),
            };
        }
        let mut state = self.state.clone();
        loop {
            let current = { state.borrow().clone() };
            match current {
                DeferredState::Waiting => {}
                DeferredState::Ready => {
                    let service = self.service.get().ok_or_else(|| {
                        RpcError::Failed("engine became ready without an RPC service".into())
                    })?;
                    return service.handle(method, params).await;
                }
                DeferredState::Failed(message) => return Err(RpcError::Failed(message)),
            }
            state.changed().await.map_err(|_| RpcError::Closed)?;
        }
    }
}

pub async fn wait(state: &mut watch::Receiver<DeferredState>) -> Result<(), String> {
    loop {
        let current = { state.borrow().clone() };
        match current {
            DeferredState::Waiting => {}
            DeferredState::Ready => return Ok(()),
            DeferredState::Failed(message) => return Err(message),
        }
        state
            .changed()
            .await
            .map_err(|_| "engine assembly ended without a result".to_string())?;
    }
}

pub struct DeferredEngine {
    pub service: Arc<dyn RpcService>,
    pub engine_info: EngineInfo,
    pub runtime: Arc<Mutex<Option<EngineRuntime>>>,
    state_tx: Option<watch::Sender<DeferredState>>,
    state: watch::Receiver<DeferredState>,
    assembled: Arc<OnceCell<Arc<dyn RpcService>>>,
}

impl DeferredEngine {
    pub fn prepare(config: &EngineConfig) -> anyhow::Result<Self> {
        let engine_info = Engine::engine_info(config, WorkspaceScope::Local)?;
        let (state_tx, state) = watch::channel(DeferredState::Waiting);
        let assembled = Arc::new(OnceCell::new());
        let service = Arc::new(DeferredEngineRpc {
            engine_info: engine_info.clone(),
            state: state.clone(),
            service: assembled.clone(),
        });
        Ok(Self {
            service,
            engine_info,
            runtime: Arc::new(Mutex::new(None)),
            state_tx: Some(state_tx),
            state,
            assembled,
        })
    }

    pub fn state(&self) -> watch::Receiver<DeferredState> {
        self.state.clone()
    }

    pub fn spawn_boot(
        &mut self,
        config: EngineConfig,
        lock: InstanceLock,
        served_ipc_port: Option<u16>,
        on_ready: impl FnOnce(&EngineRuntime) + Send + 'static,
    ) -> JoinHandle<()> {
        let state_tx = self.state_tx.take().expect("spawn_boot called twice");
        let runtime_slot = self.runtime.clone();
        let assembled = self.assembled.clone();
        let ipc_token_file = zeron_rpc::ipc_auth::agent_token_path(&config.data_dir);
        tokio::spawn(async move {
            match Engine::assemble_local_runtime(&config, Some(lock)).await {
                Ok(runtime) => {
                    let service: Arc<dyn RpcService> = runtime.core().rpc_service();
                    if let Some(port) = served_ipc_port {
                        runtime.core().sessions.set_ipc_token_file(ipc_token_file);
                        if let Err(err) = runtime.core().sessions.serve_mcp_endpoint(service.clone()).await {
                            tracing::warn!(error = %err, "agent MCP endpoint not served; agents get `zeron mcp`");
                        }
                        runtime.core().sessions.set_ipc_port(port);
                    } else {
                        runtime.core().sessions.set_no_ipc_port();
                    }
                    on_ready(&runtime);
                    *runtime_slot.lock().await = Some(runtime);
                    if assembled.set(service).is_err() {
                        state_tx.send_replace(DeferredState::Failed(
                            "engine RPC service was assembled more than once".into(),
                        ));
                        return;
                    }
                    state_tx.send_replace(DeferredState::Ready);
                }
                Err(err) => {
                    tracing::error!(error = %err, "engine assembly failed");
                    state_tx.send_replace(DeferredState::Failed(format!("{err:#}")));
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn local_calls_wait_for_workspace_assembly() {
        let (state_tx, state) = watch::channel(DeferredState::Waiting);
        let rpc = DeferredEngineRpc {
            engine_info: EngineInfo {
                device_id: "device-1".into(),
                workspace_scope: WorkspaceScope::Local,
                cursor_sdk_version: None,
                capabilities: Vec::new(),
                build: None,
            },
            state,
            service: Arc::new(OnceCell::new()),
        };
        assert!(rpc.handle(methods::ENGINE_INFO, serde_json::json!({})).await.is_ok());
        for method in [methods::WATCH_CHATS, methods::LIST_HARNESSES, methods::MUTATE, methods::QUEUE_MESSAGE, methods::LIST_PLUGINS] {
            let waiting = tokio::time::timeout(Duration::from_millis(100), rpc.handle(method, serde_json::json!({}))).await;
            assert!(waiting.is_err(), "{method} waits for the workspace");
        }
        state_tx.send_replace(DeferredState::Failed("boom".into()));
        let failed = rpc.handle(methods::LIST_PLUGINS, serde_json::json!({})).await;
        assert!(matches!(failed, Err(RpcError::Failed(m)) if m == "boom"));
    }
}
