use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::{Mutex, OnceCell, watch};
use tokio::task::JoinHandle;
use zeron_proto::{EngineInfo, WorkspaceScope};
use zeron_rpc::{RpcError, RpcReply, RpcService, methods};

use crate::rpc::AuthRpc;
use crate::{Auth, Engine, EngineConfig, EngineProfile, EngineRuntime, InstanceLock};

#[derive(Clone, Debug)]
pub enum DeferredState {
    Onboarding,
    Waiting,
    Ready,
    Failed(String),
}

struct DeferredEngineRpc {
    auth: AuthRpc,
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
        if AuthRpc::handles(method) {
            return self.auth.handle(method, params).await;
        }

        let mut state = self.state.clone();
        loop {
            let current = { state.borrow().clone() };
            match current {
                DeferredState::Onboarding if crate::plugins::handles(method) => {
                    return Err(RpcError::Capability(SETUP_INCOMPLETE.into()));
                }
                DeferredState::Onboarding | DeferredState::Waiting => {}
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

pub const SETUP_INCOMPLETE: &str = "setup_incomplete";

pub async fn wait(state: &mut watch::Receiver<DeferredState>) -> Result<(), String> {
    loop {
        let current = { state.borrow().clone() };
        match current {
            DeferredState::Onboarding | DeferredState::Waiting => {}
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
    pub auth: Auth,
    pub workspace_scope: WorkspaceScope,
    pub profile_is_resolved: bool,
    pub runtime: Arc<Mutex<Option<EngineRuntime>>>,
    pub refresh_task: JoinHandle<()>,
    state_tx: Option<watch::Sender<DeferredState>>,
    state: watch::Receiver<DeferredState>,
    assembled: Arc<OnceCell<Arc<dyn RpcService>>>,
    initial_profile: Option<Option<EngineProfile>>,
}

impl DeferredEngine {
    pub async fn prepare(config: &EngineConfig) -> anyhow::Result<Self> {
        let auth = Engine::build_auth(config).await;
        let workspace_scope = Engine::initial_workspace_scope(&auth);
        let initial_profile = Engine::resolve_profile(config, &auth, workspace_scope)?;
        let profile_is_resolved = initial_profile.is_some();
        let engine_info = Engine::engine_info(config, workspace_scope)?;
        let refresh_task = auth.spawn_refresh_loop();
        let (state_tx, state) = watch::channel(if profile_is_resolved {
            DeferredState::Waiting
        } else {
            DeferredState::Onboarding
        });
        let assembled = Arc::new(OnceCell::new());
        let service: Arc<dyn RpcService> = Arc::new(DeferredEngineRpc {
            auth: AuthRpc::new(auth.clone()),
            engine_info: engine_info.clone(),
            state: state.clone(),
            service: assembled.clone(),
        });
        Ok(Self {
            service,
            engine_info,
            auth,
            workspace_scope,
            profile_is_resolved,
            runtime: Arc::new(Mutex::new(None)),
            refresh_task,
            state_tx: Some(state_tx),
            state,
            assembled,
            initial_profile: Some(initial_profile),
        })
    }

    pub fn initial_profile(&self) -> Option<&EngineProfile> {
        self.initial_profile.as_ref().and_then(Option::as_ref)
    }

    pub fn state(&self) -> watch::Receiver<DeferredState> {
        self.state.clone()
    }

    pub fn spawn_boot(
        &mut self,
        config: EngineConfig,
        lock: Option<InstanceLock>,
        served_ipc: Option<(u16, zeron_rpc::ipc_auth::IpcTokens)>,
        descriptor_dir: Arc<std::sync::Mutex<Option<std::path::PathBuf>>>,
        on_ready: impl FnOnce(&EngineRuntime) + Send + 'static,
    ) -> JoinHandle<()> {
        let state_tx = self.state_tx.take().expect("spawn_boot called twice");
        let initial_profile = self
            .initial_profile
            .take()
            .expect("spawn_boot called twice");
        let auth = self.auth.clone();
        let workspace_scope = self.workspace_scope;
        let runtime_slot = self.runtime.clone();
        let assembled = self.assembled.clone();
        tokio::spawn(async move {
            let profile = match initial_profile {
                Some(profile) => profile,
                None => {
                    let mut auth_state = auth.watch_state();
                    while !auth_state.borrow().is_signed_in() {
                        if auth_state.changed().await.is_err() {
                            state_tx.send_replace(DeferredState::Failed(
                                "authentication state closed before workspace onboarding".into(),
                            ));
                            return;
                        }
                    }
                    match Engine::resolve_profile(&config, &auth, workspace_scope) {
                        Ok(Some(profile)) => {
                            state_tx.send_replace(DeferredState::Waiting);
                            profile
                        }
                        Ok(None) => {
                            state_tx.send_replace(DeferredState::Failed(
                                "workspace onboarding completed without an organization".into(),
                            ));
                            return;
                        }
                        Err(err) => {
                            state_tx.send_replace(DeferredState::Failed(err.to_string()));
                            return;
                        }
                    }
                }
            };

            let store_root = profile.store_root().to_path_buf();
            let lock = match lock {
                Some(lock) => lock,
                None => match crate::managed::acquire_lock(&store_root).await {
                    Ok(lock) => lock,
                    Err(err) => {
                        tracing::error!(error = %err, "engine lock acquisition failed");
                        state_tx.send_replace(DeferredState::Failed(format!("{err:#}")));
                        return;
                    }
                },
            };

            if let Some((port, ref tokens)) = served_ipc
                && store_root != config.data_dir
            {
                let _ = zeron_rpc::ipc_auth::write_token(
                    &zeron_rpc::ipc_auth::token_path(&store_root),
                    &tokens.full,
                );
                let _ = zeron_rpc::ipc_auth::write_token(
                    &zeron_rpc::ipc_auth::agent_token_path(&store_root),
                    &tokens.agent,
                );
                let descriptor = crate::build_descriptor(&profile, port, &store_root);
                if let Err(err) = zeron_launch::write_descriptor_atomic(&store_root, &descriptor) {
                    tracing::warn!(error = %err, "failed to write engine descriptor");
                } else {
                    *descriptor_dir
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) =
                        Some(store_root.clone());
                }
            }
            let ipc_token_file = zeron_rpc::ipc_auth::agent_token_path(&store_root);

            match Engine::assemble_runtime_with_lock(&config, auth, profile, lock).await {
                Ok(runtime) => {
                    let service: Arc<dyn RpcService> = runtime.core().rpc_service();
                    if let Some((port, _)) = served_ipc {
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

    fn engine(state: watch::Receiver<DeferredState>) -> (tempfile::TempDir, DeferredEngineRpc) {
        let dir = tempfile::tempdir().unwrap();
        let auth = crate::Auth::new(crate::AuthConfig::new("https://edge.invalid", dir.path()));
        let rpc = DeferredEngineRpc {
            auth: AuthRpc::new(auth),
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
        (dir, rpc)
    }

    #[tokio::test]
    async fn calls_answer_setup_incomplete_while_the_account_is_being_set_up() {
        let (state_tx, state) = watch::channel(DeferredState::Onboarding);
        let (_dir, rpc) = engine(state);
        for method in [
            methods::LIST_PLUGINS,
            methods::WATCH_PLUGINS,
            methods::INSTALL_PLUGIN,
            methods::LIST_TEMPLATES,
            methods::USE_TEMPLATE,
            methods::DESCRIBE_APP,
            methods::CHECK_PLUGIN_UPDATES,
        ] {
            let answered = tokio::time::timeout(Duration::from_secs(1), rpc.handle(method, serde_json::json!({})))
                .await
                .unwrap_or_else(|_| panic!("{method} hung during setup"));
            assert!(
                matches!(&answered, Err(RpcError::Capability(code)) if code == SETUP_INCOMPLETE),
                "{method}: {:?}",
                answered.err()
            );
        }
        assert!(rpc.handle(methods::ENGINE_INFO, serde_json::json!({})).await.is_ok());
        for method in [methods::WATCH_CHATS, methods::LIST_HARNESSES, methods::MUTATE, methods::QUEUE_MESSAGE] {
            let waiting = tokio::time::timeout(Duration::from_millis(100), rpc.handle(method, serde_json::json!({}))).await;
            assert!(waiting.is_err(), "{method} waits for the workspace");
        }

        state_tx.send_replace(DeferredState::Waiting);
        let waiting = tokio::time::timeout(Duration::from_millis(100), rpc.handle(methods::LIST_PLUGINS, serde_json::json!({}))).await;
        assert!(waiting.is_err(), "assembling: waits rather than refusing");
        state_tx.send_replace(DeferredState::Failed("boom".into()));
        let failed = rpc.handle(methods::LIST_PLUGINS, serde_json::json!({})).await;
        assert!(matches!(failed, Err(RpcError::Failed(m)) if m == "boom"));
    }
}
