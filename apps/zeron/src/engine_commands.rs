use zeron_cli::EngineCommand;

use crate::{engine_config_from_env, ipc_cli, mcp_cli, plugin_cli};

pub fn run_engine_command(command: EngineCommand) -> anyhow::Result<()> {
    match command {
        EngineCommand::Headless => {
            crate::crash::install_panic_hook();
            let config = engine_config_from_env();
            let direct = zeron_engine::direct::Config::from_env()?;
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(async {
                let engine = zeron_engine::Engine::new(config);
                engine.run_with_direct(direct).await
            })
        }
        EngineCommand::DirectToken(command) => {
            let config = engine_config_from_env();
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(ipc_cli::direct_token(command, config.ipc_port, &config.data_dir))
        }
        EngineCommand::Status => {
            let config = engine_config_from_env();
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(ipc_cli::status(config.ipc_port, &config.data_dir))
        }
        EngineCommand::Mcp => crate::run_mcp(),
        EngineCommand::McpPool(args) => zeron_mcp::cli::run_mcp_command(&args),
        EngineCommand::Tool(args) => zeron_mcp::cli::run_tool_command(&args),
        EngineCommand::McpServers(command) => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(mcp_cli::run(command, config.ipc_port, &config.data_dir))
        }
        EngineCommand::Plugin(command) => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(plugin_cli::run(command, config.ipc_port, &config.data_dir))
        }
        EngineCommand::Template(command) => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(plugin_cli::run_template(
                command,
                config.ipc_port,
                &config.data_dir,
            ))
        }
        EngineCommand::Engine => crate::background::run(),
        EngineCommand::DiscoverModels(harness) => {
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(zeron_engine::sign_in_catalog::print_discovered(&harness))
        }
    }
}
