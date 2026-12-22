pub mod daemon;
mod env;
pub mod logging;
pub mod paths;
pub mod update_cli;

use clap::{CommandFactory as _, FromArgMatches as _, Parser, Subcommand};

pub use env::{
    DEFAULT_EDGE_URL, DEFAULT_IPC_PORT, DEFAULT_WORKOS_CLIENT_ID, edge_url_from_env, ipc_port_from,
    ipc_port_from_env, workos_client_id_from_env,
};
pub use logging::{
    ErrorLogRecord, RotatingLog, init_logging, long_running_setup, open_log_file,
    set_error_log_sink, should_capture_error_log,
};

#[derive(Parser)]
#[command(
    name = "zeron",
    version,
    about = "Multi-device controller for coding agents"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[arg(value_name = "URL", help = "Open a Zeron conversation URL.")]
    open_url: Option<String>,
    #[arg(
        long,
        help = "Open with Zeron's own interface, whatever template is in use (as holding Alt, or ⌥ on a Mac, as Zeron opens does)."
    )]
    safe_mode: bool,
    #[cfg(windows)]
    #[arg(long, hide = true)]
    wait_for_exit: Option<u32>,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Run the engine without a UI (local-only unless a saved session enables sync).")]
    Headless,
    #[command(
        hide = true,
        about = "The desktop app's background engine (`zeron-engine` where it ships separately): started by the app, it keeps sessions running with the app closed."
    )]
    Engine,
    #[command(about = "Sign in and enable sync on the next engine start.")]
    Login,
    #[command(about = "Remove the saved session and return to local-only on the next start.")]
    Logout,
    #[command(about = "Show workspace mode, optional auth, and engine status.")]
    Status,
    #[command(
        about = "Live sync introspection from the running engine: per-room connection state, last pushed-frame/ack ages, rejoin/probe/resync counters."
    )]
    Sync,
    #[command(
        hide = true,
        about = "Cloud sleep handshake: ask the running engine to start no new work. Exits 0 when quiesced, 75 when busy (a turn in flight, a message waiting) — the edge then keeps the machine awake."
    )]
    Quiesce,
    #[cfg(target_os = "linux")]
    #[command(about = "Trigger an Appshot in the running headed instance (desktop shortcut fallback).")]
    Appshot,
    #[command(
        about = "Serve the Zeron MCP (Model Context Protocol) server on stdin/stdout, proxying to the running engine's IPC. Agents use it to create, read, and message chats. Logs go to stderr; stdout is the protocol.",
        long_about = "Serve the Zeron MCP (Model Context Protocol) server on stdin/stdout, proxying to the running engine's IPC. Agents use it to create, read, and message chats. Logs go to stderr; stdout is the protocol.\n\nWith a subcommand, manage the other MCP servers Zeron gives agents (Linear, Notion, your own…) through the running Zeron, as Settings → MCP does."
    )]
    Mcp {
        #[command(subcommand)]
        command: Option<McpCommand>,
    },
    #[command(
        about = "Call Zeron's own agent tools statelessly (`list`, `schema`, `call`) from an agent shell using `ZERON_RUN_FILE` (or `ZERON_MCP_URL` + token)."
    )]
    Tool {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    #[command(about = "Make, sign, check and list plugins (through the running Zeron).")]
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
    #[command(
        about = "List, make, use and delete templates: whole replacements of Zeron's interface (through the running Zeron). `zeron template use zeron` puts Zeron's own back."
    )]
    Template {
        #[command(subcommand)]
        command: TemplateCommand,
    },
    #[command(about = "Manage `zeron headless` as a background service (launchd / systemd --user).")]
    Daemon {
        #[command(subcommand)]
        command: DaemonCommand,
    },
    #[command(
        about = "Check for a newer release and apply it (download → verify → swap → service restart). `--check` only reports (exits 1 when one is available)."
    )]
    Update {
        #[arg(long)]
        check: bool,
    },
    #[command(
        name = "update-watchdog",
        hide = true,
        about = "Watches a new version while it proves itself after an update: started by the old version just before it hands over."
    )]
    UpdateWatchdog,
    #[command(
        name = "discover-models",
        hide = true,
        about = "An agent's models, discovered now with the credentials this process's environment points it at, as JSON on stdout: what a Cloud sign-in on this computer keeps as the new account's (started by the engine)."
    )]
    DiscoverModels {
        #[arg(help = "The agent (`antigravity`, `grok`, …).")]
        harness: String,
    },
}

#[derive(Subcommand)]
enum DaemonCommand {
    #[command(about = "Install, enable, and start the service (captures ZERON_* env).")]
    Install,
    #[command(about = "Stop and remove the service.")]
    Uninstall,
    #[command(about = "Start the installed service.")]
    Start,
    #[command(about = "Stop the service.")]
    Stop,
    #[command(about = "Restart the service.")]
    Restart,
    #[command(about = "Show the service manager's view of the daemon.")]
    Status,
}

#[derive(Subcommand)]
pub enum PluginCommand {
    #[command(about = "Connect the optional local Design Lab renderer over standard input/output.")]
    DesignRenderer,
    #[command(about = "Import an editable design file project in Design Lab, or open the picker without a file.")]
    DesignImport {
        #[arg(value_parser = absolute_path, help = "Local design file document, with its linked project assets on Linux.")]
        path: Option<std::path::PathBuf>,
        #[arg(long, help = "Name for the imported copy.")]
        name: Option<String>,
    },
    #[command(about = "Attach a local image to a Design Lab document and print its image fill.")]
    DesignImage {
        #[arg(help = "The document ID returned by design_state.")]
        did: String,
        #[arg(value_parser = absolute_path)]
        path: std::path::PathBuf,
    },
    #[command(
        about = "Run Design Lab tool calls in order from a JSON file or standard input, one JSON result per line. Steps are {\"tool\", \"args\", \"label\"}; ${did}, ${version}, ${last.x} and ${label.x} reuse earlier results. Exits non-zero when a step fails."
    )]
    DesignBatch {
        #[arg(value_parser = absolute_path, help = "Steps as a JSON array, {\"steps\": [...]} or JSON lines (standard input when left out).")]
        file: Option<std::path::PathBuf>,
        #[arg(long, value_parser = absolute_path, help = "Write the results here instead of standard output.")]
        out: Option<std::path::PathBuf>,
        #[arg(long, help = "Run every step even after one fails.")]
        keep_going: bool,
    },
    #[command(about = "Export a Design Lab document, page or nodes to files: svg, pdf, png, html, file, project or zdesign.")]
    DesignExport {
        #[arg(help = "The document ID returned by design_state.")]
        did: String,
        #[arg(long, default_value = "svg")]
        format: String,
        #[arg(long, help = "Only this page.")]
        page: Option<String>,
        #[arg(long = "node", value_name = "ID", help = "Only this node (repeat for more).")]
        nodes: Vec<String>,
        #[arg(long, help = "Raster scale, 0.1 to 4.")]
        scale: Option<f64>,
        #[arg(long, help = "Accept an export with missing content, with its warnings.")]
        partial: bool,
        #[arg(long, value_parser = absolute_path, help = "A file for a one-file export, otherwise a folder.")]
        out: std::path::PathBuf,
        #[arg(long, help = "Replace files that exist.")]
        force: bool,
    },
    #[command(about = "List Design Lab's agent tools.")]
    DesignTools,
    #[command(about = "Call Design Lab tools interactively: a tool name and JSON arguments per line, :tools, :help, :quit.")]
    DesignShell,
    #[command(about = "Serve Design Lab browser review links on 127.0.0.1 until stopped.")]
    DesignReview {
        #[arg(long, default_value_t = 0, help = "Loopback port (0 picks a free one).")]
        port: u16,
    },
    #[command(about = "Make a new plugin in Zeron's plugins folder, signed as you.")]
    New {
        #[arg(help = "Its id: lowercase letters, digits and dashes.")]
        id: String,
        #[arg(long, help = "Its name (defaults to the id).")]
        name: Option<String>,
        #[arg(
            long = "permission",
            value_name = "P",
            help = "A permission it asks for (repeat for more)."
        )]
        permissions: Vec<String>,
    },
    #[command(about = "Sign a plugin as you: an id in the plugins folder, or a folder's path.")]
    Sign { target: String },
    #[command(about = "Check a plugin folder's signature and who made it.")]
    Verify { path: String },
    #[command(
        about = "List the plugins Zeron knows: each one's version, who made it, whether it's on, and `account` for one switched for your whole account."
    )]
    List,
    #[command(
        about = "Turn a plugin on. One of Zeron's own whose switch is your account's (Orchestrators) turns on on every device; anything else on this one."
    )]
    On {
        #[arg(help = "The plugin's id (`zeron plugin list` names them).")]
        id: String,
    },
    #[command(about = "Turn a plugin off (it stays installed), as `zeron plugin on` turns it on.")]
    Off {
        #[arg(help = "The plugin's id (`zeron plugin list` names them).")]
        id: String,
    },
    #[command(
        about = "Save a plugin as one signed .zeron-plugin file to share (attach it to a GitHub release, or send it): anyone installs it from that file or its link. Your own plugin is signed again first."
    )]
    Export {
        #[arg(help = "The plugin's id (`zeron plugin list` names them).")]
        id: String,
        #[arg(
            long,
            value_name = "PATH",
            value_parser = absolute_path,
            help = "Where to save it: a folder, or a file ending .zeron-plugin (defaults to Zeron's plugin-exports folder)."
        )]
        to: Option<std::path::PathBuf>,
    },
}

fn absolute_path(text: &str) -> Result<std::path::PathBuf, String> {
    if text.trim().is_empty() {
        return Err("give a path".into());
    }
    std::path::absolute(text).map_err(|e| e.to_string())
}

#[derive(Subcommand)]
pub enum TemplateCommand {
    #[command(about = "List the templates on this device, Zeron's own first.")]
    List,
    #[command(
        about = "Run Zeron's window with a template. `zeron template use zeron` puts Zeron's own back, even with Zeron closed."
    )]
    Use { id: String },
    #[command(about = "Make a new template: a full copy of Zeron's interface to rewrite.")]
    Create {
        #[arg(help = "Its id: lowercase letters, digits and dashes.")]
        id: String,
        #[arg(long, help = "Its name (defaults to the id).")]
        name: Option<String>,
        #[arg(long, help = "A template to start from (defaults to Zeron's own).")]
        from: Option<String>,
    },
    #[command(about = "Show a template's errors, out-of-date files and what it inherits.")]
    Status { id: String },
    #[command(about = "Delete a template (it's set aside in the templates folder's .removed).")]
    Delete { id: String },
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum McpCommand {
    #[command(
        about = "List the servers, by service: each account, the name agents see it by, whether it's signed in and where it's kept. Then the ones there are to add."
    )]
    List {
        #[arg(long, help = "Print the running Zeron's whole list (servers and the ones to add) as JSON.")]
        json: bool,
    },
    #[command(
        about = "Add a server: one of Zeron's by its id (`zeron mcp list` names them), a remote one by its address (`--url`), or one this device runs (`--command`). One that signs in in the browser starts its sign-in."
    )]
    Add(McpAdd),
    #[command(about = "Sign in to a server in the browser (Ctrl-C cancels).")]
    SignIn {
        server: String,
        #[command(flatten)]
        client: McpClientArgs,
    },
    #[command(about = "Sign out of a server, keeping it (sign in again with `sign-in`).")]
    SignOut { server: String },
    #[command(
        about = "Name a server's account (\"Work\"), telling it apart from the service's other accounts, here and to agents. An empty name clears it."
    )]
    Rename { server: String, account: String },
    #[command(about = "Turn a server on: agents get it again.")]
    On { server: String },
    #[command(about = "Turn a server off: agents don't get it until it's on again.")]
    Off { server: String },
    #[command(about = "Remove a server and its sign-in.")]
    Remove {
        server: String,
        #[arg(long, short, help = "Don't ask first.")]
        yes: bool,
    },
    #[command(about = "List connected external MCP servers from an agent run (fast stateless CLI).")]
    Servers {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    #[command(about = "List or search tools on connected external MCP servers (fast stateless CLI).")]
    Tools {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    #[command(about = "Print the full inputSchema for one external MCP tool (fast stateless CLI).")]
    Schema {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    #[command(about = "Call one external MCP tool via the engine pool (fast stateless CLI).")]
    Call {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(clap::Args, Debug, PartialEq, Eq)]
#[command(group(clap::ArgGroup::new("server").required(true).args(["preset", "url", "command"])))]
pub struct McpAdd {
    #[arg(value_name = "ID", help = "One of Zeron's servers, by id (`linear`, `notion`, …).")]
    pub preset: Option<String>,
    #[arg(
        long,
        value_parser = remote_url,
        help = "A remote server's address: https://…, or http:// on this computer."
    )]
    pub url: Option<String>,
    #[arg(
        long,
        value_name = "CMD",
        value_parser = non_empty,
        conflicts_with_all = ["auth", "token_env", "client_id"],
        help = "A server this device runs, speaking MCP on its stdin/stdout; its arguments follow `--`."
    )]
    pub command: Option<String>,
    #[arg(
        long,
        value_parser = non_empty,
        required_unless_present = "preset",
        conflicts_with = "preset",
        help = "Its name (`--url` and `--command` servers'; a preset has its own)."
    )]
    pub name: Option<String>,
    #[arg(
        long,
        value_name = "NAME",
        help = "The account's name (\"Work\"): what tells two accounts of one service apart. Needed to add a second account of a service."
    )]
    pub account: Option<String>,
    #[arg(
        long,
        value_enum,
        conflicts_with = "preset",
        help = "How a `--url` server signs in (default: oauth, or bearer with `--token-env`)."
    )]
    pub auth: Option<McpAuth>,
    #[arg(
        long,
        value_name = "VAR",
        help = "The environment variable holding its token, for one that signs in with a bearer token (never on the command line, where other processes and your shell's history would see it)."
    )]
    pub token_env: Option<String>,
    #[arg(
        long = "env",
        value_name = "VAR",
        conflicts_with_all = ["preset", "url"],
        help = "An environment variable of this shell's to hand a `--command` server, with its value now (repeat for more)."
    )]
    pub env: Vec<String>,
    #[command(flatten)]
    pub client: McpClientArgs,
    #[arg(
        last = true,
        value_name = "ARGS",
        conflicts_with_all = ["preset", "url"],
        help = "The `--command` server's arguments."
    )]
    pub args: Vec<String>,
}

#[derive(clap::Args, Debug, PartialEq, Eq, Default)]
pub struct McpClientArgs {
    #[arg(
        long,
        value_name = "ID",
        value_parser = non_empty,
        help = "Your OAuth app's client ID, for a server that signs in only with an app of your own."
    )]
    pub client_id: Option<String>,
    #[arg(
        long,
        value_name = "VAR",
        requires = "client_id",
        help = "The environment variable holding that app's client secret."
    )]
    pub client_secret_env: Option<String>,
}

#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpAuth {
    #[value(help = "In the browser (OAuth).")]
    Oauth,
    #[value(help = "With a token (`--token-env`).")]
    Bearer,
    #[value(help = "Not at all.")]
    None,
}

fn remote_url(text: &str) -> Result<String, String> {
    let url = text.trim();
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("an address has no spaces".into());
    }
    let host_rest = if let Some(rest) = url.strip_prefix("https://") {
        rest
    } else if let Some(rest) = url.strip_prefix("http://") {
        let loopback = ["127.0.0.1", "localhost", "[::1]"].iter().any(|host| {
            rest.strip_prefix(host)
                .is_some_and(|after| after.is_empty() || after.starts_with([':', '/', '?']))
        });
        if !loopback {
            return Err("use https:// (plain http:// only to this computer)".into());
        }
        rest
    } else {
        return Err("give an https:// address".into());
    };
    if host_rest.is_empty() || host_rest.starts_with(['/', '?', ':']) {
        return Err("the address has no host".into());
    }
    Ok(url.to_owned())
}

fn non_empty(text: &str) -> Result<String, String> {
    match text.trim() {
        "" => Err("it can't be empty".into()),
        text => Ok(text.to_owned()),
    }
}

pub enum EngineCommand {
    Headless,
    Engine,
    Login,
    Logout,
    Status,
    Sync,
    Quiesce,
    Mcp,
    McpServers(McpCommand),
    McpPool(Vec<String>),
    Tool(Vec<String>),
    Plugin(PluginCommand),
    Template(TemplateCommand),
    DiscoverModels(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engines {
    InProcess,
    Helper,
}

pub enum Launch {
    Done(anyhow::Result<()>),
    Engine(EngineCommand),
    Window { open_url: Option<String>, safe_mode: bool },
    #[cfg(target_os = "linux")]
    Appshot,
}

pub fn command(version: &'static str) -> clap::Command {
    Cli::command().version(version)
}

pub fn run(version: &'static str, engines: Engines) -> Launch {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--noop-browser")) {
        return Launch::Done(Ok(()));
    }
    #[cfg(windows)]
    attach_parent_console();
    let cli = match Cli::from_arg_matches(&command(version).get_matches()) {
        Ok(cli) => cli,
        Err(error) => error.exit(),
    };
    if engines == Engines::Helper && cli.command.as_ref().is_some_and(Command::runs_engine) {
        #[cfg(windows)]
        if matches!(&cli.command, Some(Command::Headless) | Some(Command::Engine)) {
            zeron_update::windows::cleanup_previous_image();
        }
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => return Launch::Done(Err(error.into())),
        };
        let error = zeron_launch::exec_helper(&exe, std::env::args_os().skip(1));
        return Launch::Done(Err(anyhow::anyhow!("couldn't start the engine: {error}")));
    }
    #[cfg(windows)]
    if let Some(pid) = cli.wait_for_exit {
        if let Err(error) = zeron_update::windows::wait_for_exit(pid) {
            return Launch::Done(Err(error));
        }
    } else if matches!(
        &cli.command,
        None | Some(Command::Headless) | Some(Command::Engine)
    ) {
        zeron_update::windows::cleanup_previous_image();
    }
    let long_running = matches!(&cli.command, None | Some(Command::Headless));
    let mode = if cli.command.is_some() {
        "headless"
    } else {
        "headed"
    };
    if !matches!(&cli.command, Some(Command::Engine)) {
        init_logging(
            long_running,
            mode,
            matches!(
                &cli.command,
                Some(
                    Command::Mcp { .. }
                        | Command::Tool { .. }
                        | Command::Plugin { .. }
                        | Command::Template { .. }
                        | Command::DiscoverModels { .. }
                )
            ),
        );
    }
    if long_running {
        long_running_setup();
    }

    let engine = |command| match engines {
        Engines::InProcess => Launch::Engine(command),
        Engines::Helper => unreachable!("engine commands run in the helper"),
    };
    match cli.command {
        Some(Command::Headless) => engine(EngineCommand::Headless),
        Some(Command::Engine) => engine(EngineCommand::Engine),
        Some(Command::Login) => engine(EngineCommand::Login),
        Some(Command::Logout) => engine(EngineCommand::Logout),
        Some(Command::Status) => engine(EngineCommand::Status),
        Some(Command::Sync) => engine(EngineCommand::Sync),
        Some(Command::Quiesce) => engine(EngineCommand::Quiesce),
        Some(Command::Mcp { command: None }) => engine(EngineCommand::Mcp),
        Some(Command::Mcp { command: Some(McpCommand::Servers { args }) }) => {
            let mut full = vec!["servers".to_owned()];
            full.extend(args);
            engine(EngineCommand::McpPool(full))
        }
        Some(Command::Mcp { command: Some(McpCommand::Tools { args }) }) => {
            let mut full = vec!["tools".to_owned()];
            full.extend(args);
            engine(EngineCommand::McpPool(full))
        }
        Some(Command::Mcp { command: Some(McpCommand::Schema { args }) }) => {
            let mut full = vec!["schema".to_owned()];
            full.extend(args);
            engine(EngineCommand::McpPool(full))
        }
        Some(Command::Mcp { command: Some(McpCommand::Call { args }) }) => {
            let mut full = vec!["call".to_owned()];
            full.extend(args);
            engine(EngineCommand::McpPool(full))
        }
        Some(Command::Mcp { command: Some(command) }) => engine(EngineCommand::McpServers(command)),
        Some(Command::Tool { args }) => engine(EngineCommand::Tool(args)),
        Some(Command::DiscoverModels { harness }) => engine(EngineCommand::DiscoverModels(harness)),
        Some(Command::Plugin { command }) => engine(EngineCommand::Plugin(command)),
        Some(Command::Template { command }) => engine(EngineCommand::Template(command)),
        #[cfg(target_os = "linux")]
        Some(Command::Appshot) => Launch::Appshot,
        Some(Command::Update { check }) => Launch::Done(
            tokio::runtime::Runtime::new()
                .map_err(anyhow::Error::from)
                .and_then(|runtime| runtime.block_on(update_cli::update(&edge_url_from_env(), check))),
        ),
        Some(Command::UpdateWatchdog) => Launch::Done(zeron_update::transaction::run_watchdog()),
        Some(Command::Daemon { command }) => Launch::Done(match command {
            DaemonCommand::Install => daemon::install(&paths::data_dir()),
            DaemonCommand::Uninstall => daemon::uninstall(),
            DaemonCommand::Start => daemon::start(),
            DaemonCommand::Stop => daemon::stop(),
            DaemonCommand::Restart => daemon::restart(),
            DaemonCommand::Status => daemon::status(),
        }),
        None => Launch::Window {
            open_url: cli.open_url,
            safe_mode: cli.safe_mode,
        },
    }
}

impl Command {
    fn runs_engine(&self) -> bool {
        match self {
            Self::Headless
            | Self::Engine
            | Self::Login
            | Self::Logout
            | Self::Status
            | Self::Sync
            | Self::Quiesce
            | Self::Mcp { .. }
            | Self::Tool { .. }
            | Self::Plugin { .. }
            | Self::Template { .. }
            | Self::DiscoverModels { .. } => true,
            #[cfg(target_os = "linux")]
            Self::Appshot => false,
            Self::Update { .. } | Self::UpdateWatchdog | Self::Daemon { .. } => false,
        }
    }
}

#[cfg(windows)]
fn attach_parent_console() {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE, SetStdHandle,
    };

    unsafe {
        let saved = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .map(|id| (id, GetStdHandle(id)));
        if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
            for (id, handle) in saved {
                if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                    SetStdHandle(id, handle);
                }
            }
        }
    }
}

pub fn subcommand_paths(version: &'static str) -> Vec<Vec<String>> {
    fn walk(command: &clap::Command, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
        out.push(path.clone());
        for sub in command.get_subcommands() {
            if sub.get_name() == "help" {
                continue;
            }
            path.push(sub.get_name().to_owned());
            walk(sub, path, out);
            path.pop();
        }
    }
    let mut out = Vec::new();
    walk(&command(version), &mut Vec::new(), &mut out);
    out
}

pub fn help_for(version: &'static str, path: &[String]) -> String {
    let argv = std::iter::once("zeron".to_owned())
        .chain(path.iter().cloned())
        .chain(std::iter::once("--help".to_owned()));
    match command(version).try_get_matches_from(argv) {
        Err(help) if help.kind() == clap::error::ErrorKind::DisplayHelp => help.render().to_string(),
        other => panic!("zeron {} --help didn't print help: {other:?}", path.join(" ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_is_well_formed() {
        command("0.0.0").debug_assert();
    }

    #[test]
    fn every_subcommand_is_reachable() {
        let paths = subcommand_paths("0.0.0");
        for expected in [
            &["headless"][..],
            &["engine"],
            &["login"],
            &["logout"],
            &["status"],
            &["sync"],
            &["quiesce"],
            &["mcp"],
            &["mcp", "list"],
            &["mcp", "add"],
            &["mcp", "sign-in"],
            &["mcp", "remove"],
            &["plugin", "new"],
            &["plugin", "export"],
            &["plugin", "on"],
            &["plugin", "off"],
            &["template", "use"],
            &["daemon", "install"],
            &["update"],
        ] {
            assert!(
                paths.iter().any(|path| path == expected),
                "{expected:?} missing from {paths:?}"
            );
        }
    }

    #[test]
    fn engine_commands_are_the_ones_that_run_the_engine() {
        let parse = |args: &[&str]| {
            let argv = std::iter::once("zeron").chain(args.iter().copied());
            Cli::from_arg_matches(&command("0.0.0").try_get_matches_from(argv).unwrap())
                .unwrap()
                .command
        };
        for args in [
            &["headless"][..],
            &["engine"],
            &["login"],
            &["logout"],
            &["status"],
            &["sync"],
            &["quiesce"],
            &["mcp"],
            &["plugin", "list"],
            &["plugin", "export", "focus"],
            &["plugin", "on", "orchestrators"],
            &["plugin", "off", "orchestrators"],
            &["template", "list"],
        ] {
            assert!(parse(args).unwrap().runs_engine(), "{args:?}");
        }
        for args in [&["update", "--check"][..], &["daemon", "status"]] {
            assert!(!parse(args).unwrap().runs_engine(), "{args:?}");
        }
        assert!(parse(&[]).is_none());
    }

    #[test]
    fn plugin_on_and_off_take_an_id() {
        let parse = |args: &[&str]| {
            let argv = ["zeron", "plugin"].into_iter().chain(args.iter().copied());
            command("0.0.0")
                .try_get_matches_from(argv)
                .map(|m| Cli::from_arg_matches(&m).unwrap().command)
        };
        match parse(&["on", "orchestrators"]) {
            Ok(Some(Command::Plugin { command: PluginCommand::On { id } })) => assert_eq!(id, "orchestrators"),
            _ => panic!("not plugin on"),
        }
        match parse(&["off", "orchestrators"]) {
            Ok(Some(Command::Plugin { command: PluginCommand::Off { id } })) => assert_eq!(id, "orchestrators"),
            _ => panic!("not plugin off"),
        }
        assert!(parse(&["on"]).is_err());
        assert!(parse(&["off"]).is_err());
        assert!(parse(&["on", "a", "b"]).is_err());
    }

    #[test]
    fn plugin_export_takes_a_full_path() {
        let export = |args: &[&str]| {
            let argv = ["zeron", "plugin", "export"].into_iter().chain(args.iter().copied());
            match Cli::from_arg_matches(&command("0.0.0").try_get_matches_from(argv).unwrap())
                .unwrap()
                .command
            {
                Some(Command::Plugin { command: PluginCommand::Export { id, to } }) => (id, to),
                _ => panic!("not plugin export"),
            }
        };
        assert_eq!(export(&["focus"]), ("focus".to_owned(), None));
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(
            export(&["focus", "--to", "dist/focus.zeron-plugin"]).1,
            Some(cwd.join("dist/focus.zeron-plugin"))
        );
        assert_eq!(export(&["focus", "--to", "."]).1.unwrap(), cwd);
        let full = if cfg!(windows) { r"C:\out" } else { "/tmp/out" };
        assert_eq!(export(&["focus", "--to", full]).1, Some(std::path::PathBuf::from(full)));
        assert!(
            command("0.0.0")
                .try_get_matches_from(["zeron", "plugin", "export", "focus", "--to", ""])
                .is_err()
        );
        assert!(command("0.0.0").try_get_matches_from(["zeron", "plugin", "export"]).is_err());
    }

    fn mcp(args: &[&str]) -> Result<Option<McpCommand>, clap::Error> {
        let argv = ["zeron", "mcp"].into_iter().chain(args.iter().copied());
        match Cli::from_arg_matches(&command("0.0.0").try_get_matches_from(argv)?)?.command {
            Some(Command::Mcp { command }) => Ok(command),
            _ => panic!("not mcp"),
        }
    }

    #[test]
    fn plain_mcp_still_serves_stdio() {
        assert_eq!(mcp(&[]).unwrap(), None);
        assert!(mcp(&["--no-such-flag"]).is_err());
        assert!(mcp(&["serve"]).is_err());
        assert_eq!(mcp(&["list"]).unwrap(), Some(McpCommand::List { json: false }));
        assert_eq!(mcp(&["list", "--json"]).unwrap(), Some(McpCommand::List { json: true }));
        assert_eq!(
            mcp(&["sign-in", "linear/Work"]).unwrap(),
            Some(McpCommand::SignIn { server: "linear/Work".into(), client: McpClientArgs::default() })
        );
        assert_eq!(mcp(&["sign-out", "linear"]).unwrap(), Some(McpCommand::SignOut { server: "linear".into() }));
        assert_eq!(
            mcp(&["rename", "linear", ""]).unwrap(),
            Some(McpCommand::Rename { server: "linear".into(), account: String::new() })
        );
        assert_eq!(mcp(&["on", "linear"]).unwrap(), Some(McpCommand::On { server: "linear".into() }));
        assert_eq!(mcp(&["off", "linear"]).unwrap(), Some(McpCommand::Off { server: "linear".into() }));
        assert_eq!(
            mcp(&["remove", "linear", "-y"]).unwrap(),
            Some(McpCommand::Remove { server: "linear".into(), yes: true })
        );
        assert!(mcp(&["remove"]).is_err());
        let parse = |args: &[&str]| {
            let argv = ["zeron", "mcp"].into_iter().chain(args.iter().copied());
            Cli::from_arg_matches(&command("0.0.0").try_get_matches_from(argv).unwrap()).unwrap().command.unwrap()
        };
        assert!(parse(&[]).runs_engine());
        assert!(parse(&["list"]).runs_engine());
    }

    #[test]
    fn mcp_add_takes_one_kind_of_server() {
        let add = |args: &[&str]| match mcp(&[&["add"][..], args].concat()) {
            Ok(Some(McpCommand::Add(add))) => Ok(add),
            Ok(other) => panic!("not add: {other:?}"),
            Err(error) => Err(error),
        };
        let preset = add(&["linear", "--account", "Work"]).unwrap();
        assert_eq!(preset.preset.as_deref(), Some("linear"));
        assert_eq!(preset.account.as_deref(), Some("Work"));
        assert_eq!((preset.url, preset.command, preset.name), (None, None, None));

        let remote = add(&["--url", "https://mcp.example.com/mcp", "--name", "Example", "--token-env", "EXAMPLE_TOKEN"]).unwrap();
        assert_eq!(remote.url.as_deref(), Some("https://mcp.example.com/mcp"));
        assert_eq!(remote.name.as_deref(), Some("Example"));
        assert_eq!(remote.token_env.as_deref(), Some("EXAMPLE_TOKEN"));
        assert_eq!(add(&["--url", "https://x.dev", "--name", "X", "--auth", "none"]).unwrap().auth, Some(McpAuth::None));
        assert!(add(&["--url", "http://localhost:3000/mcp", "--name", "Dev"]).is_ok());
        assert!(add(&["--url", "http://127.0.0.1", "--name", "Dev"]).is_ok());

        let local = add(&["--command", "npx", "--name", "Files", "--env", "ROOT", "--", "-y", "@acme/files", "--root"]).unwrap();
        assert_eq!(local.command.as_deref(), Some("npx"));
        assert_eq!(local.args, ["-y", "@acme/files", "--root"]);
        assert_eq!(local.env, ["ROOT"]);

        for bad in [
            &[][..],
            &["linear", "--url", "https://x.dev"],
            &["--url", "https://x.dev", "--command", "npx", "--name", "X"],
            &["--url", "https://x.dev"],
            &["--command", "npx"],
            &["linear", "--name", "Mine"],
            &["--url", "https://x.dev", "--name", " "],
            &["--url", "http://mcp.example.com", "--name", "X"],
            &["--url", "http://localhost.evil.com", "--name", "X"],
            &["--url", "ftp://x.dev", "--name", "X"],
            &["--url", "https://", "--name", "X"],
            &["--url", "https://x.dev/a b", "--name", "X"],
            &["linear", "--auth", "none"],
            &["--command", "npx", "--name", "X", "--token-env", "T"],
            &["--command", "npx", "--name", "X", "--client-id", "abc"],
            &["linear", "--env", "ROOT"],
            &["linear", "--", "-y"],
            &["--url", "https://x.dev", "--name", "X", "--client-secret-env", "S"],
        ] {
            assert!(add(bad).is_err(), "zeron mcp add {bad:?} parsed");
        }
    }

    #[test]
    fn mcp_sign_in_takes_your_own_app() {
        let Some(McpCommand::SignIn { server, client }) =
            mcp(&["sign-in", "slack", "--client-id", "123.456", "--client-secret-env", "SLACK_SECRET"]).unwrap()
        else {
            panic!("not sign-in");
        };
        assert_eq!(server, "slack");
        assert_eq!(client.client_id.as_deref(), Some("123.456"));
        assert_eq!(client.client_secret_env.as_deref(), Some("SLACK_SECRET"));
        assert!(mcp(&["sign-in", "slack", "--client-secret-env", "S"]).is_err());
        assert!(mcp(&["sign-in", "slack", "--client-secret", "s3cret"]).is_err());
    }

    #[test]
    fn the_version_is_the_build_s() {
        let version = command("0.2.136-beta.1").render_version();
        assert_eq!(version.trim(), "zeron 0.2.136-beta.1");
    }
}
