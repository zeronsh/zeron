use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use zeron_rpc::direct::{Access, CAPABILITY, ISSUE_TOKEN, Listener, REVOKE_TOKEN};
use zeron_rpc::{Caller, RpcError, RpcReply, RpcService, methods, with_caller};

pub struct Config {
    addr: SocketAddr,
    cert: PathBuf,
    key: PathBuf,
}

impl Config {
    pub fn from_env() -> Result<Option<Self>> {
        let cert = std::env::var_os("ZERON_DIRECT_TLS_CERT");
        let key = std::env::var_os("ZERON_DIRECT_TLS_KEY");
        let Some(addr) = std::env::var_os("ZERON_DIRECT_LISTEN") else {
            ensure!(
                cert.is_none() && key.is_none(),
                "set ZERON_DIRECT_LISTEN with the direct TLS configuration"
            );
            return Ok(None);
        };
        let addr: SocketAddr = addr
            .to_str()
            .context("invalid ZERON_DIRECT_LISTEN")?
            .parse()
            .context("ZERON_DIRECT_LISTEN must be an IP address and port")?;
        ensure!(
            addr.port() != 0,
            "ZERON_DIRECT_LISTEN must specify a nonzero port"
        );
        let cert = cert
            .context("ZERON_DIRECT_TLS_CERT is required for direct access")?
            .into();
        let key = key
            .context("ZERON_DIRECT_TLS_KEY is required for direct access")?
            .into();
        Ok(Some(Self { addr, cert, key }))
    }

    pub(crate) async fn bind(self, data_dir: &Path) -> Result<Bound> {
        let access = Arc::new(Access::load(data_dir.join("direct-token.sha256"))?);
        let listener = Listener::bind(self.addr, &self.cert, &self.key).await?;
        Ok(Bound { access, listener })
    }
}

pub(crate) struct Bound {
    pub(crate) access: Arc<Access>,
    listener: Listener,
}

impl Bound {
    pub(crate) fn start(
        self,
        inner: Arc<dyn RpcService>,
        device_id: String,
        stop: CancellationToken,
    ) -> JoinHandle<()> {
        let service = Arc::new(RemoteRpc { inner, device_id });
        tokio::spawn(self.listener.serve(self.access, service, stop))
    }
}

pub(crate) fn manage_token(access: Option<&Access>, method: &str) -> Result<RpcReply, RpcError> {
    if !zeron_rpc::caller().is_local() {
        return Err(RpcError::Failed(
            "direct credentials are managed over local IPC".into(),
        ));
    }
    let access = access.ok_or_else(|| RpcError::Failed("direct access is disabled".into()))?;
    let result = match method {
        ISSUE_TOKEN => access.issue().map(|token| json!({ "token": token })),
        REVOKE_TOKEN => access.revoke().map(|()| json!({ "ok": true })),
        _ => return Err(RpcError::UnknownMethod(method.into())),
    };
    RpcReply::value(&result.map_err(|err| RpcError::Failed(err.to_string()))?)
}

struct RemoteRpc {
    inner: Arc<dyn RpcService>,
    device_id: String,
}

#[async_trait::async_trait]
impl RpcService for RemoteRpc {
    async fn handle(&self, method: &str, mut params: Value) -> Result<RpcReply, RpcError> {
        if let Some(target) = params.get("targetDeviceId") {
            match target.as_str() {
                None if target.is_null() => {}
                Some(id) if id == self.device_id => {
                    if let Some(obj) = params.as_object_mut() {
                        obj.remove("targetDeviceId");
                    }
                }
                _ => {
                    return Err(RpcError::Failed(format!(
                        "{method} cannot target another device over direct RPC"
                    )));
                }
            }
        }
        if !method_allowed(&self.device_id, method, &params) {
            return Err(RpcError::Failed(format!(
                "{method} is outside the direct RPC scope"
            )));
        }
        if method == methods::MUTATE
            && matches!(
                params["op"].as_str(),
                Some("createChat" | "createSpace" | "renameDevice")
            )
        {
            params["deviceId"] = json!(self.device_id);
        }
        let reply = with_caller(
            Caller::Peer { device: None },
            self.inner.handle(method, params),
        )
        .await?;
        if method == methods::ENGINE_INFO
            && let RpcReply::Value(value) = reply
        {
            let mut info: crate::EngineInfo = zeron_rpc::parse_params(value)?;
            info.capabilities.push(CAPABILITY.into());
            return RpcReply::value(&info);
        }
        Ok(reply)
    }
}

pub(crate) fn method_allowed(device_id: &str, method: &str, params: &Value) -> bool {
    let own_or_missing_device = |field: &str, params: &Value| {
        params[field].is_null() || params[field].as_str() == Some(device_id)
    };
    match method {
            // Engine metadata & readiness
            methods::ENGINE_INFO
            | methods::ENGINE_READY
            | methods::LOCAL_DEVICE
            | methods::DEVICE_STATS
            | methods::SYNC_STATUS
            | methods::WATCH_CONNECTIVITY
            // Harnesses, models, skills, commands, read-only settings & accounts
            | methods::LIST_HARNESSES
            | methods::LIST_MODELS
            | methods::LIST_ACP_REGISTRY
            | methods::LIST_SKILLS
            | methods::LIST_COMMANDS
            | methods::LIST_AGENT_ACCOUNTS
            | methods::GET_TITLE_SETTINGS
            | methods::GET_COMMIT_CREDIT
            | methods::GET_NATIVE_SUBAGENTS
            | methods::GET_CODE_MODE
            | methods::GET_ZERON_MCP_ONLY
            | methods::GET_WORKTREE_SETTINGS
            // Workspace, sessions, chats & message queue
            | methods::WATCH_CHATS
            | methods::WATCH_DEVICES
            | methods::WATCH_SPACES
            | methods::WATCH_SESSIONS
            | methods::WATCH_SIDEBAR_PREFERENCES
            | methods::WATCH_DOC_MESSAGES
            | methods::WATCH_QUEUE
            | methods::WATCH_TRANSFERS
            | methods::WATCH_HELD_SENDS
            | methods::WATCH_WAITING_MESSAGES
            | methods::WATCH_PREVIEWS
            | methods::WATCH_BACKGROUND_COMMANDS
            | methods::QUEUE_MESSAGE
            | methods::QUEUE_COMMAND
            | methods::UPDATE_QUEUED_MESSAGE
            | methods::BEGIN_QUEUED_MESSAGE_EDIT
            | methods::RENEW_QUEUED_MESSAGE_EDIT
            | methods::FINISH_QUEUED_MESSAGE_EDIT
            | methods::MOVE_QUEUED_MESSAGE
            | methods::REMOVE_QUEUED_MESSAGE
            | methods::SEND_QUEUED_MESSAGE_NOW
            | methods::STEER_QUEUED_MESSAGE_NOW
            | methods::REMOVE_HELD_SEND
            | methods::RETRY_DELIVERY
            | methods::FORK_SIDE_CHAT
            | methods::FOCUS_CHAT
            | methods::SET_VIEWPORT_FOCUS
            | methods::WARM_START
            | methods::WARM_STOP
            | methods::FETCH_TOOL_BLOB
            | methods::READ_TOOL_OUTPUT
            | methods::TAKE_PROJECT_ACTION_SETUP
            // Terminals, commands & project actions
            | methods::OPEN_TERMINAL
            | methods::SUBSCRIBE_TERMINAL
            | methods::WRITE_TERMINAL
            | methods::RESIZE_TERMINAL
            | methods::CLOSE_TERMINAL
            | methods::TERMINAL_STATUS
            | methods::RUN_COMMAND
            | methods::READ_COMMAND_OUTPUT
            | methods::STOP_COMMAND
            | methods::LIST_BACKGROUND_COMMANDS
            | methods::STOP_BACKGROUND_TASK
            | methods::READ_BACKGROUND_TASK_OUTPUT
            | methods::AWAIT_BACKGROUND
            | methods::STOP_WAITING
            | methods::LIST_DELEGATED_TASKS
            | methods::LIST_PROJECT_ACTIONS
            | methods::UPSERT_PROJECT_ACTION
            | methods::DELETE_PROJECT_ACTION
            | methods::RUN_PROJECT_ACTION
            // Workspace files & search
            | methods::LIST_FOLDERS
            | methods::LIST_DRIVES
            | methods::SEARCH_HOME_FOLDERS
            | methods::RELEASE_HOME_FOLDER_SEARCH
            | methods::SEARCH_FILES
            | methods::LIST_WORKSPACE_DIRECTORY
            | methods::SEARCH_WORKSPACE_FILES
            | methods::WARM_WORKSPACE_SEARCH
            | methods::SEARCH_WORKSPACE_CONTENT
            | methods::READ_WORKSPACE_IMAGE
            | methods::READ_WORKSPACE_FILE
            | methods::MOVE_WORKSPACE_ENTRY
            | methods::DELETE_WORKSPACE_ENTRY
            | methods::CREATE_WORKSPACE_ENTRY
            | methods::WRITE_WORKSPACE_FILE
            | methods::WATCH_WORKSPACE_FILES
            // Git, repos, diffs, worktrees & change requests
            | methods::LIST_REPOS
            | methods::ADD_REPO
            | methods::CLONE_REPO
            | methods::CREATE_REPO
            | methods::LIST_BRANCHES
            | methods::LIST_REFS
            | methods::LIST_GIT_HISTORY
            | methods::SEARCH_GIT_HISTORY
            | methods::RESOLVE_GIT_AVATARS
            | methods::FETCH_ALL
            | methods::SWITCH_REF
            | methods::CREATE_WORKTREE
            | methods::DELETE_WORKTREE
            | methods::WATCH_CHECKOUT_DIFFS
            | methods::WATCH_WORKSPACE_GIT_STATUS
            | methods::GET_CHECKOUT_DIFF
            | methods::DISCARD_WORKING_TREE
            | methods::GET_CHECKOUT_FILE_DIFF_TEXT
            | methods::WATCH_CHECKOUT_CHANGE_REQUEST
            | methods::LIST_CHANGE_REQUEST_PAGE
            | methods::GET_CHANGE_REQUEST_REPOSITORY
            | methods::GET_CHANGE_REQUEST
            | methods::GET_CHANGE_REQUEST_DIFF
            // Attachments & visuals
            | methods::UPLOAD_CHUNK
            | methods::UPLOAD_COMMIT
            | methods::READ_ATTACHMENT_CHUNK
            | methods::READ_CHAT_IMAGE_CHUNK
            | methods::PUBLISH_VISUAL
            | methods::PUBLISH_IMAGE
            // Read-only MCP & plugins inspection
            | methods::WATCH_MCP_SERVERS
            | methods::LIST_MCP_SERVERS
            | methods::WATCH_PLUGINS
            | methods::LIST_PLUGINS
            | methods::LIST_PLUGIN_TOOLS
            | methods::WATCH_PLUGIN_TOOLS
            // Operational MCP reconnect (restarts already-configured local MCP servers; no config mutation)
            | methods::REFRESH_MCP_SERVERS => true,
            methods::MUTATE => match params["op"].as_str() {
                Some("createChat") => {
                    own_or_missing_device("deviceId", params)
                        && params["cloudReach"].is_null()
                        && params["cloud"].as_bool() != Some(true)
                }
                Some("createSpace" | "renameDevice") => own_or_missing_device("deviceId", params),
                Some(
                    "renameSpace"
                    | "setSpaceIcon"
                    | "deleteSpace"
                    | "renameChat"
                    | "setChatBranch"
                    | "setChatCwd"
                    | "setChatActivity"
                    | "setChatArchived"
                    | "changeSidebarPin"
                    | "setChatConfig"
                    | "deleteChat"
                    | "markChatSeen"
                    | "setChatSleep",
                ) => true,
                _ => false,
            },
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_rpc_scope_blocks_privileged_and_cross_host_operations() {
        let dev = "dev-host-a";
        let forbidden = [
            methods::STOP_ENGINE,
            methods::APP_QUITTING,
            methods::QUIT_CHECK,
            methods::QUIESCE_FOR_SLEEP,
            ISSUE_TOKEN,
            REVOKE_TOKEN,
            methods::APPLY_UPDATE,
            methods::UPDATE_STATUS,
            methods::INSTALL_PLUGIN,
            methods::REMOVE_PLUGIN,
            methods::UPDATE_PLUGIN,
            methods::DECIDE_PLUGIN,
            methods::SET_PLUGIN_OFF,
            methods::UPSERT_MCP_SERVER,
            methods::DELETE_MCP_SERVER,
            methods::START_MCP_AUTH,
            methods::DISCONNECT_MCP_AUTH,
            methods::ADD_AGENT_API_KEY,
            methods::START_AGENT_LOGIN,
            methods::FORGET_AGENT_ACCOUNT,
        ];
        for method in forbidden {
            assert!(
                !method_allowed(dev, method, &json!({})),
                "{method} must never be exposed over direct WSS"
            );
        }

        // Cloud or foreign-device mutations are blocked.
        assert!(!method_allowed(
            dev,
            methods::MUTATE,
            &json!({ "op": "createChat", "deviceId": dev, "cloud": true })
        ));
        assert!(!method_allowed(
            dev,
            methods::MUTATE,
            &json!({ "op": "createChat", "deviceId": "dev-host-b" })
        ));
        assert!(!method_allowed(
            dev,
            methods::MUTATE,
            &json!({ "op": "removeDevice", "deviceId": dev })
        ));
        assert!(!method_allowed(
            dev,
            methods::MUTATE,
            &json!({ "op": "setChatHost", "chatId": "c1", "deviceId": dev })
        ));

        // Own-device mutations and workspace/terminal/file RPCs are allowed.
        assert!(method_allowed(
            dev,
            methods::MUTATE,
            &json!({ "op": "createChat", "deviceId": dev })
        ));
        assert!(method_allowed(dev, methods::OPEN_TERMINAL, &json!({})));
        assert!(method_allowed(dev, methods::WRITE_WORKSPACE_FILE, &json!({})));
        assert!(method_allowed(dev, methods::UPLOAD_COMMIT, &json!({})));
    }
}
