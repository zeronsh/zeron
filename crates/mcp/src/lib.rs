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

pub mod cli;
pub mod http;
mod jsonrpc;
pub mod pool;
pub mod proxy;
mod tools;
mod transcript;
mod zeron;

pub use http::{ExternalMcpProxy, ExternalProxyRequest, ExternalProxyResponse};
pub use jsonrpc::{cli_instructions, serve_stdio};
pub use pool::{
    ExternalMcpPool, PoolFuture, PooledCallResult, PooledServerInfo, PooledToolSchema,
    PooledToolSummary,
};
pub use tools::{
    AuthenticatedToolDispatch, BlockingWaitObserver, ListedTool, ToolDef, ToolDispatchObserver,
    Tools,
};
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
    let zeron = Zeron::new(config.ipc_port, config.data_dir, config.origin);
    let tools = Tools::new(std::sync::Arc::new(zeron));
    // Which orchestration tools this chat's agent sees (its rows decide).
    tools.resolve_role().await;
    serve_stdio(std::sync::Arc::new(tools)).await
}
