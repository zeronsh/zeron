use zeron_cli::{Engines, Launch};

fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    if std::env::args().nth(1).as_deref() == Some("--keychain-update-helper") {
        std::process::exit(zeron_engine::agent_accounts::run_keychain_update_helper());
    }
    if std::env::args().nth(1).as_deref() == Some("--builtin-plugins-digest") {
        println!("{}", zeron_engine::builtin_plugins_digest());
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("mcp-proxy") {
        return zeron_mcp::proxy::run();
    }
    if let Some(result) = zeron_mcp::cli::try_fast_path() {
        return result;
    }
    match zeron_cli::run(zeron_update::current_version(), Engines::InProcess) {
        Launch::Done(result) => result,
        Launch::Engine(command) => zeron_app::run_engine_command(command),
        #[cfg(target_os = "linux")]
        Launch::Appshot => anyhow::bail!("Appshots are the desktop app's: open Zeron and use its shortcut"),
        Launch::Window { .. } => anyhow::bail!(
            "this `zeron` has no window: open the Zeron app, or run `zeron headless` for the engine alone"
        ),
    }
}
