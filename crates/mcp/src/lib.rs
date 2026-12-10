pub mod cli;
pub mod http;
mod jsonrpc;
pub mod pool;
pub mod proxy;
mod tools;
mod transcript;
mod zeron;

pub use http::{ActionGate, ExternalMcpProxy, ExternalProxyRequest, ExternalProxyResponse, Gate};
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

#[derive(Debug, Clone)]
pub struct McpConfig {
    pub ipc_port: u16,
    pub data_dir: Option<std::path::PathBuf>,
    pub origin: Origin,
}

impl McpConfig {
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

pub async fn run(config: McpConfig) -> anyhow::Result<()> {
    let zeron = Zeron::new(config.ipc_port, config.data_dir, config.origin);
    let tools = Tools::new(std::sync::Arc::new(zeron));
    // Which orchestration tools this chat's agent sees (its rows decide).
    tools.resolve_role().await;
    serve_stdio(std::sync::Arc::new(tools)).await
}
