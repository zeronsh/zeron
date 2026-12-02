//! zeron-mcp — a Model Context Protocol server over the running engine.
//!
//! `zeron mcp` speaks MCP (JSON-RPC 2.0, newline-delimited) on stdin/stdout
//! and proxies every tool into the engine's localhost IPC — the same
//! `zeron_rpc` WebSocket the headed app and `zeron sync` dial. Nothing here
//! talks to the edge or touches the filesystem: the engine stays the single
//! authority for chats, devices, projects, and the command plane.
//!
//! The server is hand-rolled rather than an SDK: the MCP surface a stdio
//! tool server needs is five methods (`initialize`, `ping`, `tools/list`,
//! `tools/call`, and the `initialized` notification), and the repo already
//! owns JSON-RPC framing for the Codex and ACP drivers. Zero new crates.
//!
//! When the engine launches a harness it can inject this server into the
//! agent's MCP config with `ZERON_CHAT_ID` / `ZERON_DEVICE_ID` in the
//! environment. Every send from such an agent is then attributed to its
//! originating chat, and a chat can never message itself.

pub mod computer;
mod helpers;
pub mod http;
mod jsonrpc;
pub mod proxy;
mod tools;
mod transcript;
mod zeron;

pub use computer::Computer;
pub use http::{ExternalMcpProxy, ExternalProxyRequest, ExternalProxyResponse};
pub use jsonrpc::serve_stdio;
pub use tools::{ListedTool, ToolDef, Tools};
pub use transcript::{RenderOptions, RenderedMessage, render_entries};
pub use zeron::{Delegation, Origin, Zeron};

/// How `zeron mcp` finds the engine and who it speaks for.
#[derive(Debug, Clone)]
pub struct McpConfig {
    /// Loopback IPC port of the engine to proxy (`ZERON_IPC_PORT`, default 27654).
    pub ipc_port: u16,
    /// The engine's data dir, whose `ipc-token-agent` authenticates the IPC
    /// dial (`ZERON_DATA_DIR`; the `zeron` binary fills in its default). The
    /// token itself is resolved at every dial — the `ZERON_IPC_TOKEN_FILE`
    /// the engine injects, else `{data_dir}/ipc-token-agent`, never the
    /// app's full token — so a long-lived server follows the engine across
    /// restarts and reaches only what its tools need.
    pub data_dir: Option<std::path::PathBuf>,
    /// The chat whose agent spawned this server, when injected by the engine.
    pub origin: Origin,
}

impl McpConfig {
    /// Resolve from the process environment: `ZERON_IPC_PORT` /
    /// `ZERON_DATA_DIR` for the engine, `ZERON_CHAT_ID` / `ZERON_DEVICE_ID`
    /// for the originating chat.
    pub fn from_env() -> Self {
        let ipc_port = std::env::var("ZERON_IPC_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(27654);
        Self {
            ipc_port,
            data_dir: std::env::var_os("ZERON_DATA_DIR")
                .filter(|dir| !dir.is_empty())
                .map(std::path::PathBuf::from),
            origin: Origin::from_env(),
        }
    }
}

/// Run the MCP server on this process's stdin/stdout until stdin closes.
pub async fn run(config: McpConfig) -> anyhow::Result<()> {
    let data_dir = config.data_dir.clone();
    let origin = config.origin.clone();
    let zeron = std::sync::Arc::new(Zeron::new(config.ipc_port, config.data_dir, config.origin));
    let mut tools = Tools::new(zeron.clone());
    if zeron_proto::computer_settings::computer_enabled(data_dir.as_deref()) {
        let computer = std::sync::Arc::new(
            Computer::new()
                .with_data_dir(data_dir)
                .with_chat_id(origin.chat_id.clone()),
        );
        if let Some(chat_id) = origin.chat_id {
            tokio::spawn(watch_turns(
                zeron,
                chat_id,
                origin.device_id,
                std::sync::Arc::downgrade(&computer),
            ));
        }
        tools = tools.with_computer(computer);
    }
    serve_stdio(std::sync::Arc::new(tools)).await
}

/// Follow this chat's session and end the computer's turn when the chat stops
/// working (the turn finished, or the user pressed Stop). Long-lived harness
/// processes keep this bridge alive across turns, so without this a running
/// action would outlive Stop and the agent cursor would linger.
async fn watch_turns(
    zeron: std::sync::Arc<Zeron>,
    chat_id: String,
    device_id: Option<String>,
    computer: std::sync::Weak<Computer>,
) {
    use zeron_proto::SessionStatus;
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SessionSlice {
        device_id: String,
        status: SessionStatus,
        updated_at: chrono::DateTime<chrono::Utc>,
    }
    const RETRY: std::time::Duration = std::time::Duration::from_secs(5);
    let mut working = false;
    loop {
        if computer.strong_count() == 0 {
            return;
        }
        let mut sessions = match zeron
            .subscribe(zeron_rpc::methods::WATCH_SESSIONS, serde_json::json!({}))
            .await
        {
            Ok(sessions) => sessions,
            Err(error) => {
                tracing::debug!(%error, "computer use: session watch unavailable");
                tokio::time::sleep(RETRY).await;
                continue;
            }
        };
        while let Some(item) = sessions.recv().await {
            let Some(rows) = item.as_array() else {
                continue;
            };
            // Filter by chatId before deserializing so heartbeats from other
            // sessions allocate nothing.
            let mut best: Option<SessionSlice> = None;
            for entry in rows {
                if entry.get("chatId").and_then(serde_json::Value::as_str) != Some(chat_id.as_str())
                {
                    continue;
                }
                let Ok(row) = serde_json::from_value::<SessionSlice>(entry.clone()) else {
                    continue;
                };
                if device_id.as_deref() == Some(row.device_id.as_str()) {
                    best = Some(row);
                    break;
                }
                if best
                    .as_ref()
                    .is_none_or(|old| row.updated_at > old.updated_at)
                {
                    best = Some(row);
                }
            }
            let now_working = best.is_some_and(|s| s.status == SessionStatus::Working);
            if working && !now_working {
                let Some(computer) = computer.upgrade() else {
                    return;
                };
                computer.turn_ended().await;
            }
            working = now_working;
        }
        tokio::time::sleep(RETRY).await;
    }
}
