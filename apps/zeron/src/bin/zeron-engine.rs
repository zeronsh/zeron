#![cfg_attr(windows, windows_subsystem = "windows")]

use zeron_cli::{Engines, Launch};

fn main() -> anyhow::Result<()> {
    if let Some(result) = zeron_mcp::cli::try_fast_path() {
        return result;
    }
    // Started from a command an Antigravity agent ran, the engine would lend
    // that session's (soon dead) Code Assist proxy to every agent it starts.
    zeron_engine::scrub_inherited_antigravity_env();
    match std::env::args().nth(1).as_deref() {
        Some("--noop-browser") => Ok(()),
        Some("mcp-proxy") => zeron_mcp::proxy::run(),
        Some("--version" | "-V") => {
            println!("zeron-engine {}", zeron_update::current_version());
            Ok(())
        }
        Some("--build-id") => {
            println!("{}", zeron_engine::build_id());
            Ok(())
        }
        None => zeron_app::background::run(),
        Some(_) => match zeron_cli::run(zeron_update::current_version(), Engines::InProcess) {
            Launch::Done(result) => result,
            Launch::Engine(command) => zeron_app::run_engine_command(command),
            Launch::Window { .. } => {
                anyhow::bail!("zeron-engine has no window: open the Zeron app")
            }
            #[cfg(target_os = "linux")]
            Launch::Appshot => anyhow::bail!("zeron-engine has no window: open the Zeron app"),
        },
    }
}
