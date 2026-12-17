mod background;
pub mod catalog;
mod discovery;
mod fork_tail;
mod mcp_config;
pub use mcp_config::configured_mcp_servers;
mod normalize;
pub mod refresh_lock;
mod wire;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

use zeron_proto::{
    AccessMode, AgentEvent, DoneStatus, HarnessId, McpServer, Model, ReasoningLevel, RunRequest,
    SlashCommand, SteeringMode, UserInputAnswer, UserInputQuestion,
};

use crate::approval::{self, Action};
use crate::process::owned::Child;
use crate::process::{ChildStdin, Command, Stdio};
use crate::{Harness, HarnessError, RunControls, Signal, send_signal};
use catalog::{apply_ultrathink, to_effort};
use fork_tail::ForkTail;
use normalize::{Normalizer, Transcript};
use wire::{
    ControlRequestFrame, Frame, allow_response, control_error_line, control_response_line,
    deny_response,
};

const ROUTER_DISALLOWED: &str = "Agent,Task,Workflow,Bash,Edit,Write,MultiEdit,NotebookEdit,WebFetch,WebSearch,CronCreate,CronDelete";

const WAIT_ON_BACKGROUND_NOTE: &str = "\
When you start background work you will come back to once it finishes (a test run, a build, a \
long check) and you end your turn before it finishes, call the Zeron tool wait_on_background \
with its task id first, so the person sees this chat waiting rather than finished. Never for work \
you leave running on purpose (a dev server, a watcher). Zeron tools may be deferred: load it \
with tool search first.";

fn resolve_claude_executable() -> Option<PathBuf> {
    let mut extra = Vec::new();
    if let Some(home) = crate::executable::home_dir() {
        extra.push(home.join(".claude").join("local").join("claude"));
        extra.push(home.join(".local").join("bin").join("claude"));
        extra.push(home.join(".npm-global").join("bin").join("claude"));
    }
    extra.push(PathBuf::from("/opt/homebrew/bin/claude"));
    extra.push(PathBuf::from("/usr/local/bin/claude"));
    let found = crate::executable::find_on_paths("claude", extra)?;
    Some(native_beside_npm_shim(&found).unwrap_or(found))
}

fn native_beside_npm_shim(shim: &std::path::Path) -> Option<PathBuf> {
    let ext = shim.extension()?.to_str()?;
    if !(ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat")) {
        return None;
    }
    let native = shim
        .parent()?
        .join("node_modules")
        .join("@anthropic-ai")
        .join("claude-code")
        .join("bin")
        .join("claude.exe");
    native.is_file().then_some(native)
}

fn config_root(env: &std::collections::BTreeMap<String, String>) -> PathBuf {
    if let Some(dir) = env.get("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(home) = env.get("HOME").filter(|h| !h.is_empty()) {
        return PathBuf::from(home).join(".claude");
    }
    crate::model_context::root(
        "CLAUDE_CONFIG_DIR",
        crate::executable::home_or_current_dir().join(".claude"),
    )
}

fn managed_mcp_config() -> bool {
    let path = if cfg!(target_os = "macos") {
        "/Library/Application Support/ClaudeCode/managed-mcp.json"
    } else if cfg!(windows) {
        r"C:\Program Files\ClaudeCode\managed-mcp.json"
    } else {
        "/etc/claude-code/managed-mcp.json"
    };
    std::path::Path::new(path).is_file()
}

fn no_conversation(text: &str) -> bool {
    text.contains("No conversation found")
}

const REPORTS_BACKGROUND_SINCE: semver::Version = semver::Version::new(2, 1, 312);

fn reports_background(version: Option<&semver::Version>) -> bool {
    version.is_some_and(|version| *version >= REPORTS_BACKGROUND_SINCE)
}

const SESSION_LOST: &str = "The previous Claude session could not be restored, so this chat \
     continues in a new one without its earlier context.";

#[cfg(test)]
fn mcp_config_arg(mcp: &zeron_proto::McpServer) -> String {
    serde_json::json!({
        "mcpServers": {
            &mcp.name: {
                "command": mcp.command,
                "args": mcp.args,
                "env": mcp.env,
            }
        }
    })
    .to_string()
}

fn mcp_server_entry(server: &zeron_proto::McpServer) -> Value {
    match &server.http {
        Some(http) => serde_json::json!({
            "type": "http",
            "url": http.url,
            "headers": http.headers,
        }),
        None => serde_json::json!({
            "command": server.command,
            "args": server.args,
            "env": server.env,
        }),
    }
}

fn carries_secret(server: &zeron_proto::McpServer) -> bool {
    server.http.is_some() || server.env.contains_key(McpServer::TOKEN_ENV)
}

fn mcp_servers_config(
    mcp: Option<&zeron_proto::McpServer>,
    extras: &[zeron_proto::McpServer],
) -> Option<(String, bool)> {
    if mcp.is_none() && extras.is_empty() {
        return None;
    }
    let mut servers = serde_json::Map::new();
    for server in extras.iter().chain(mcp) {
        servers.insert(server.name.clone(), mcp_server_entry(server));
    }
    let secret = extras.iter().chain(mcp).any(carries_secret);
    Some((serde_json::json!({ "mcpServers": servers }).to_string(), secret))
}

#[cfg(test)]
fn mcp_servers_config_arg(
    mcp: Option<&zeron_proto::McpServer>,
    extras: &[zeron_proto::McpServer],
) -> Option<String> {
    mcp_servers_config(mcp, extras).map(|(config, _)| config)
}

fn private_mcp_config(config: &str) -> std::io::Result<(crate::scratch::ScratchDir, PathBuf)> {
    use std::io::Write as _;
    let dir = crate::scratch::ScratchDir::new("claude-mcp")?;
    let path = dir.path().join("mcp.json");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    file.write_all(config.as_bytes())?;
    Ok((dir, path))
}

struct McpConfigArgs {
    args: Vec<std::ffi::OsString>,
    dir: Option<crate::scratch::ScratchDir>,
    zeron_left_out: bool,
}

fn mcp_config_args(
    mcp: Option<&zeron_proto::McpServer>,
    extras: &[zeron_proto::McpServer],
    write: impl FnOnce(&str) -> std::io::Result<(crate::scratch::ScratchDir, PathBuf)>,
) -> McpConfigArgs {
    let mut out = McpConfigArgs {
        args: Vec::new(),
        dir: None,
        zeron_left_out: false,
    };
    let Some((config, secret)) = mcp_servers_config(mcp, extras) else {
        return out;
    };
    if !secret {
        out.args = vec!["--mcp-config".into(), config.into()];
        return out;
    }
    match write(&config) {
        Ok((dir, path)) => {
            out.args = vec!["--mcp-config".into(), path.into()];
            out.dir = Some(dir);
        }
        Err(err) => {
            let mcp_kept = mcp.filter(|server| !carries_secret(server));
            let extras_kept: Vec<_> = extras
                .iter()
                .filter(|server| !carries_secret(server))
                .cloned()
                .collect();
            out.zeron_left_out = mcp.is_some() && mcp_kept.is_none();
            tracing::warn!(
                target: "zeron_harness::claude",
                error = %err,
                left_out = extras.len() - extras_kept.len() + usize::from(out.zeron_left_out),
                "no private MCP config file: starting without the MCP servers that carry a token"
            );
            if let Some((config, secret)) = mcp_servers_config(mcp_kept, &extras_kept) {
                debug_assert!(!secret);
                out.args = vec!["--mcp-config".into(), config.into()];
            }
        }
    }
    out
}

fn model_arg(request: &RunRequest) -> Option<String> {
    let model = request.model.as_ref()?;
    let one_m = request
        .model_options
        .get("contextWindow")
        .and_then(Value::as_str)
        == Some("1m");
    Some(if one_m {
        format!("{model}[1m]")
    } else {
        model.clone()
    })
}

fn caps_context_at_200k(request: &RunRequest) -> bool {
    request
        .model_options
        .get("contextWindow")
        .and_then(Value::as_str)
        .is_some_and(|window| window.eq_ignore_ascii_case("200k"))
}

fn flag_settings(request: &RunRequest) -> Value {
    let on = |set: bool| if set { Value::Bool(true) } else { Value::Null };
    serde_json::json!({
        "effortLevel": to_effort(request.reasoning, request.model.as_deref()),
        "fastMode": on(option_is_on(&request.model_options, "fastMode")),
        "alwaysThinkingEnabled": on(option_is_on(&request.model_options, "thinking")),
        "ultracode": on(request.reasoning == Some(ReasoningLevel::Ultracode)),
    })
}

fn option_is_on(options: &serde_json::Map<String, Value>, key: &str) -> bool {
    match options.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "on" || s == "true",
        _ => false,
    }
}

fn access(request: &RunRequest) -> AccessMode {
    if request.auto_approve {
        AccessMode::FullAccess
    } else {
        request.access
    }
}

fn access_permission_mode(request: &RunRequest) -> &'static str {
    if request.auto_approve {
        return "bypassPermissions";
    }
    match request.access {
        AccessMode::AutoAcceptEdits => "acceptEdits",
        AccessMode::Auto => "auto",
        AccessMode::Supervised | AccessMode::FullAccess => "default",
    }
}

fn permission_mode(request: &RunRequest) -> &'static str {
    if request.plan {
        "plan"
    } else {
        access_permission_mode(request)
    }
}

fn strictness(mode: &str) -> u8 {
    match mode {
        "bypassPermissions" => 0,
        "auto" => 1,
        "acceptEdits" => 2,
        "default" => 3,
        _ => 4,
    }
}

const EDIT_TOOLS: [&str; 4] = ["Edit", "Write", "MultiEdit", "NotebookEdit"];

fn approval_question(
    tool: &str,
    display_name: Option<&str>,
    description: Option<&str>,
    input: &Value,
    access: AccessMode,
) -> Option<UserInputQuestion> {
    if tool == "ExitPlanMode" {
        return (!access.is_full_access()).then(|| {
            approval::question(
                "Approve plan",
                "Claude wants to start implementing its plan. Allow it?",
            )
        });
    }
    let edit = EDIT_TOOLS.contains(&tool);
    let action = if edit { Action::Edit } else { Action::Other };
    if approval::allowed_without_asking(access, action) {
        return None;
    }
    let field = |key: &str| input.get(key).and_then(Value::as_str);
    Some(if tool == "Bash" {
        approval::command("Claude", field("command").unwrap_or_default())
    } else if edit {
        let paths: Vec<&str> = field("file_path")
            .or_else(|| field("notebook_path"))
            .into_iter()
            .collect();
        approval::edit("Claude", &paths)
    } else {
        let name = display_name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(tool);
        approval::tool("Claude", name, description)
    })
}

const APPROVAL_DENIED: &str = "The user did not allow this.";

pub struct ClaudeHarness {
    executable: Option<PathBuf>,
    interrupt_grace: Duration,
    kill_grace: Duration,
    initialize: discovery::InitializeCache,
    models_cache: crate::catalog::Catalog,
    workspace_commands: crate::skills::CommandDiscovery,
    warm: std::sync::Mutex<std::collections::HashMap<String, Warm>>,
}

struct Warm {
    request: RunRequest,
    exe: Option<PathBuf>,
    runtime: Runtime,
}

impl Default for ClaudeHarness {
    fn default() -> Self {
        Self {
            executable: None,
            interrupt_grace: Duration::from_secs(2),
            kill_grace: Duration::from_secs(3),
            initialize: discovery::InitializeCache::default(),
            models_cache: crate::catalog::Catalog::default(),
            workspace_commands: crate::skills::CommandDiscovery::default(),
            warm: Default::default(),
        }
    }
}

impl ClaudeHarness {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_executable(mut self, path: impl Into<PathBuf>) -> Self {
        self.executable = Some(path.into());
        self
    }

    pub fn with_graces(mut self, interrupt_grace: Duration, kill_grace: Duration) -> Self {
        self.interrupt_grace = interrupt_grace;
        self.kill_grace = kill_grace;
        self
    }

    fn resolve_executable(&self) -> Result<PathBuf, HarnessError> {
        Self::resolve_executable_for(self.executable.as_deref())
    }

    fn resolve_executable_for(override_path: Option<&std::path::Path>) -> Result<PathBuf, HarnessError> {
        if let Some(p) = override_path {
            return crate::executable::validate_native_override(p);
        }
        if let Some(p) = std::env::var_os("CLAUDE_CODE_EXECUTABLE")
            && !p.is_empty()
        {
            return crate::executable::validate_native_override(&PathBuf::from(p));
        }
        resolve_claude_executable().ok_or_else(|| {
            HarnessError::NotInstalled(
                "claude (searched PATH, the login shell's PATH, ~/.claude/local, \
                 ~/.local/bin, /opt/homebrew/bin, /usr/local/bin, and \
                 fnm/nvm/volta/pnpm/bun install dirs; Windows also checks USERPROFILE \
                 and explicit NVM_SYMLINK/VOLTA_HOME/PNPM_HOME; set \
                 CLAUDE_CODE_EXECUTABLE to override)"
                    .into(),
            )
        })
    }

    fn launch_args(request: &RunRequest) -> Vec<String> {
        let mut args: Vec<String> = [
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--replay-user-messages",
            "--thinking-display",
            "summarized",
            "--permission-prompt-tool",
            "stdio",
        ]
        .map(str::to_owned)
        .into();
        if let Some(model) = model_arg(request) {
            args.push("--model".into());
            args.push(model);
        }
        if let Some(effort) = to_effort(request.reasoning, request.model.as_deref()) {
            args.extend(["--effort".into(), effort.into()]);
        }
        args.extend(["--permission-mode".into(), permission_mode(request).into()]);
        if request.auto_approve {
            args.push(if request.plan {
                "--allow-dangerously-skip-permissions".into()
            } else {
                "--dangerously-skip-permissions".into()
            });
        }
        let mut settings = serde_json::Map::new();
        if option_is_on(&request.model_options, "fastMode") {
            settings.insert("fastMode".into(), Value::Bool(true));
        }
        if option_is_on(&request.model_options, "thinking") {
            settings.insert("alwaysThinkingEnabled".into(), Value::Bool(true));
        }
        if request.reasoning == Some(ReasoningLevel::Ultracode) {
            settings.insert("ultracode".into(), Value::Bool(true));
        }
        if !settings.is_empty() {
            args.push("--settings".into());
            args.push(Value::Object(settings).to_string());
        }
        args
    }

    #[cfg(test)]
    fn build_command(exe: &std::path::Path, request: &RunRequest, title_only: bool) -> Command {
        Self::build_command_with_config(exe, request, title_only).0
    }

    fn build_command_with_config(
        exe: &std::path::Path,
        request: &RunRequest,
        title_only: bool,
    ) -> (Command, Option<crate::scratch::ScratchDir>) {
        let mut mcp_config_dir = None;
        let mut cmd = Command::new(exe);
        crate::process::owned::configure(&mut cmd);
        crate::compose_child_path(&mut cmd, exe);
        cmd.env("CLAUDE_CODE_FORWARD_SUBAGENT_TEXT", "1");
        cmd.env("CLAUDE_CODE_DISABLE_TERMINAL_TITLE", "1");
        if caps_context_at_200k(request) {
            cmd.env("CLAUDE_CODE_DISABLE_1M_CONTEXT", "1");
        }
        crate::apply_run_env(&mut cmd, &request.env);
        if request.env.contains_key("ANTHROPIC_API_KEY") && request.env.contains_key("ANTHROPIC_BASE_URL") {
            cmd.env_remove("ANTHROPIC_AUTH_TOKEN");
            cmd.env_remove("CLAUDE_CODE_OAUTH_TOKEN");
        }
        cmd.args(Self::launch_args(request));
        if let Some(resume) = &request.resume {
            cmd.arg(format!("--resume={resume}"));
        }
        if title_only {
            cmd.args([
                "--system-prompt",
                crate::TITLE_INSTRUCTIONS,
                "--tools",
                "",
                "--mcp-config",
                "{\"mcpServers\":{}}",
                "--setting-sources",
                "",
            ]);
            if !managed_mcp_config() {
                cmd.arg("--strict-mcp-config");
            }
        } else {
            let config =
                mcp_config_args(request.mcp.as_ref(), &request.extra_mcp, private_mcp_config);
            cmd.args(&config.args);
            mcp_config_dir = config.dir;
            if request.zeron_mcp_only {
                if !managed_mcp_config() {
                    if config.args.is_empty() {
                        cmd.args(["--mcp-config", "{\"mcpServers\":{}}"]);
                    }
                    cmd.arg("--strict-mcp-config");
                }
                cmd.env("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
            }
            let router = request.mcp.as_ref().is_some_and(McpServer::router_only);
            let mut appended: Vec<&str> = Vec::new();
            if let Some(instr) = request
                .system_instructions
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                appended.push(instr);
            } else if !config.zeron_left_out
                && request
                    .mcp
                    .as_ref()
                    .is_some_and(McpServer::waits_on_background)
            {
                appended.push(WAIT_ON_BACKGROUND_NOTE);
            }
            if router {
                appended.push(zeron_proto::orchestration::role_prompts::BRAIN_DUMP);
            }
            if !appended.is_empty() {
                cmd.args(["--append-system-prompt", &appended.join("\n\n")]);
            }
            if router {
                cmd.arg(format!("--disallowedTools={ROUTER_DISALLOWED}"));
            } else if request.disable_native_subagents
                || request
                    .mcp
                    .as_ref()
                    .is_some_and(|mcp| mcp.side_chats_only())
            {
                cmd.arg("--disallowedTools=Agent,Task,Workflow");
            }
        }
        if !request.cwd.is_empty() {
            cmd.current_dir(&request.cwd);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        (cmd, mcp_config_dir)
    }

    fn launch(
        exe: &std::path::Path,
        request: &RunRequest,
        title_only: bool,
    ) -> Result<Runtime, HarnessError> {
        let (mut command, mcp_config) = Self::build_command_with_config(exe, request, title_only);
        tracing::debug!(target: "first_word", title_only, "claude spawning");
        let mut child = crate::process::spawn_agent(&mut command).map_err(|e| {
            let cwd = (!request.cwd.is_empty()).then(|| std::path::Path::new(&request.cwd));
            crate::executable::spawn_error(e, cwd, || crate::executable::binary_hint(exe))
        })?;
        tracing::debug!(target: "first_word", title_only, pid = child.id(), "claude spawned");
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let child = Child::new(child);
        let stdin =
            stdin.ok_or_else(|| HarnessError::Protocol("claude child has no stdin".into()))?;
        let stdout =
            stdout.ok_or_else(|| HarnessError::Protocol("claude child has no stdout".into()))?;
        let stderr_tail = crate::StderrTail::default();
        if let Some(stderr) = stderr {
            tokio::spawn(read_stderr(stderr, stderr_tail.clone()));
        }
        Ok(Runtime {
            child,
            stdout_lines: crate::lossy_lines::lossy_lines(stdout),
            stdin: Stdin::new(
                stdin,
                request.resume.is_some(),
                refresh_lock::config_dir_for(&request.env),
            ),
            stderr_tail,
            mcp_config,
        })
    }

    async fn resolve_cacheable_key(&self) -> Result<[u8; 32], HarnessError> {
        self.resolve_model_context(Duration::from_millis(1500))
            .await?
            .filter(|c| c.cacheable)
            .map(|c| c.key())
            .ok_or_else(|| {
                HarnessError::Protocol(
                    "Harness credentials changed during model discovery; retry".into(),
                )
            })
    }

    async fn uncached_model_catalog(
        &self,
        cli: Option<String>,
    ) -> Result<crate::ModelCatalog, HarnessError> {
        let cli = match cli {
            Some(cli) => Some(cli),
            None => {
                let executable = self.executable.clone();
                tokio::task::spawn_blocking(move || {
                    let exe = Self::resolve_executable_for(executable.as_deref())?;
                    Ok::<Option<String>, HarnessError>(
                        crate::executable::binary_version(&exe).map(|v| v.to_string()),
                    )
                })
                .await
                .map_err(|err| {
                    HarnessError::Protocol(format!("model discovery task failed: {err}"))
                })??
            }
        };
        let response = tokio::time::timeout(Duration::from_secs(35), self.probe_initialize(None))
            .await
            .map_err(|_| {
                HarnessError::from(crate::CatalogFailure {
                    code: crate::CatalogFailureCode::Timeout,
                    message: "Harness model discovery timed out".into(),
                })
            })??;
        let models = catalog::with_discovered_models_for(
            catalog::configured_models(),
            &response,
            cli.as_deref(),
        )?;
        Ok(crate::ModelCatalog {
            models,
            source: "live",
        })
    }

    async fn initialize_for(&self, ctx: &crate::ModelContext) -> Result<Value, HarnessError> {
        if !ctx.cacheable {
            return self.probe_initialize(None).await;
        }
        self.initialize
            .get_async(
                ctx.key(),
                || self.resolve_cacheable_key(),
                || self.probe_initialize(None),
            )
            .await
    }

    async fn initialize(&self) -> Result<Value, HarnessError> {
        let Some(ctx) = self
            .resolve_model_context(Duration::from_millis(1500))
            .await?
        else {
            return self.probe_initialize(None).await;
        };
        self.initialize_for(&ctx).await
    }

    async fn discover_commands(
        &self,
        cwd: Option<&std::path::Path>,
    ) -> Result<Vec<SlashCommand>, HarnessError> {
        let response = match cwd {
            Some(cwd) => self.probe_initialize(Some(cwd)).await?,
            None => self.initialize().await?,
        };
        Ok(parse_initialize_commands(&response))
    }

    async fn probe_initialize(&self, cwd: Option<&std::path::Path>) -> Result<Value, HarnessError> {
        let exe = self.resolve_executable()?;
        let mut cmd = Command::new(&exe);
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        crate::process::owned::configure(&mut cmd);
        crate::compose_child_path(&mut cmd, &exe);
        cmd.args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--settings",
            r#"{"disableAllHooks":true}"#,
        ]);
        cmd.env("CLAUDE_CODE_AUTO_CONNECT_IDE", "0")
            .env("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL", "1");
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = crate::process::spawn_agent(&mut cmd).map_err(|e| {
            crate::executable::spawn_error(e, cwd, || crate::executable::binary_hint(&exe))
        })?;
        let stdio = (child.stdin.take(), child.stdout.take());
        let stderr_tail = crate::StderrTail::default();
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(read_stderr(stderr, stderr_tail.clone()));
        }
        let mut child = Child::new(child);
        let (Some(mut stdin), Some(stdout)) = stdio else {
            refresh_lock::settle(&refresh_lock::config_dir(), refresh_lock::SETTLE_MAX).await;
            child.shutdown(self.kill_grace).await;
            return Err(HarnessError::Protocol("claude child has no stdio".into()));
        };
        const PROBE_ID: &str = "zeron-command-probe";
        let discovery = async {
            let request = serde_json::json!({
                "type": "control_request",
                "request_id": PROBE_ID,
                "request": { "subtype": "initialize" },
            });
            let sent = match stdin.write_all(format!("{request}\n").as_bytes()).await {
                Ok(()) => stdin.flush().await,
                Err(error) => Err(error),
            };
            if let Err(error) = sent {
                tracing::debug!(
                    target: "zeron_harness::claude",
                    %error,
                    "initialize request not delivered to the discovery probe"
                );
            }
            let mut lines = crate::lossy_lines::lossy_lines(stdout);
            while let Some(line) = lines.next_line().await.map_err(HarnessError::Io)? {
                let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if frame.get("type").and_then(Value::as_str) != Some("control_response") {
                    continue;
                }
                let response = frame.get("response").cloned().unwrap_or(Value::Null);
                if response.get("request_id").and_then(Value::as_str) != Some(PROBE_ID) {
                    continue;
                }
                if response.get("subtype").and_then(Value::as_str) == Some("error") {
                    let msg = response
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("initialize control request failed");
                    return Err(HarnessError::Protocol(msg.into()));
                }
                return Ok(Some(response));
            }
            Ok(None)
        };
        let result = tokio::time::timeout(PROBE_TIMEOUT, discovery).await;
        let result = match result {
            Ok(Ok(Some(response))) => Ok(response),
            Ok(Ok(None)) => {
                let status = tokio::time::timeout(Duration::from_millis(200), child.wait())
                    .await
                    .ok()
                    .and_then(Result::ok);
                stderr_tail.wait_closed().await;
                Err(HarnessError::Protocol(format!(
                    "{} before answering the initialize control request",
                    crate::crash_message("claude", status, &stderr_tail)
                )))
            }
            Ok(Err(error)) => Err(error),
            Err(_) => Err(HarnessError::Protocol(probe_timeout_message(
                stderr_tail.snapshot(),
            ))),
        };
        let kill_grace = self.kill_grace;
        let lock_dir = refresh_lock::config_dir();
        tokio::spawn(async move {
            refresh_lock::settle(&lock_dir, refresh_lock::SETTLE_MAX).await;
            drop(stdin);
            child.shutdown(kill_grace).await;
        });
        result
    }
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(25);

fn probe_timeout_message(stderr: Option<String>) -> String {
    let timed_out = format!(
        "Claude initialize timed out after {}s",
        PROBE_TIMEOUT.as_secs()
    );
    match stderr {
        Some(tail) => format!("{timed_out}: {}", crate::redact_secrets(&tail)),
        None => timed_out,
    }
}

fn parse_initialize_commands(response: &Value) -> Vec<SlashCommand> {
    response
        .get("response")
        .and_then(|r| r.get("commands"))
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            let name = c.get("name").and_then(Value::as_str)?.trim();
            if name.is_empty() {
                return None;
            }
            Some(SlashCommand {
                name: name.to_owned(),
                description: c
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                input_hint: c
                    .get("argumentHint")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|h| !h.is_empty())
                    .map(str::to_owned),
            })
        })
        .collect()
}

#[async_trait]
impl Harness for ClaudeHarness {
    fn id(&self) -> HarnessId {
        HarnessId::ClaudeCode
    }
    fn wakes_on_background(&self) -> bool {
        true
    }
    fn configured_mcp_servers(&self, request: &RunRequest) -> Vec<crate::process::KnownServer> {
        if request.zeron_mcp_only {
            return Vec::new();
        }
        let cwd = if request.cwd.is_empty() {
            std::env::current_dir().unwrap_or_default()
        } else {
            PathBuf::from(&request.cwd)
        };
        configured_mcp_servers(&request.env, &cwd)
    }
    fn stops_when_idle(&self) -> bool {
        reports_background(
            self.executable_path()
                .and_then(|path| crate::executable::binary_version(&path))
                .as_ref(),
        )
    }
    fn display_name(&self) -> &str {
        "Claude Code"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
            ReasoningLevel::XHigh,
            ReasoningLevel::Max,
        ]
    }
    fn installed(&self) -> bool {
        self.resolve_executable().is_ok()
    }
    fn executable_path(&self) -> Option<PathBuf> {
        self.resolve_executable().ok()
    }
    fn deterministic_turn_end(&self) -> bool {
        true
    }
    fn stops_turn_in_place(&self) -> bool {
        true
    }
    fn steer_stops_tool(&self) -> bool {
        true
    }
    fn same_runtime(&self, live: &RunRequest, next: &RunRequest) -> bool {
        live.cwd == next.cwd
            && Self::launch_args(live) == Self::launch_args(next)
            && caps_context_at_200k(live) == caps_context_at_200k(next)
            && access(live) == access(next)
            && live.system_instructions == next.system_instructions
            && live.disable_native_subagents == next.disable_native_subagents
    }
    fn reconfigures_in_place(&self, live: &RunRequest, next: &RunRequest) -> bool {
        live.cwd == next.cwd
            && live.auto_approve == next.auto_approve
            && caps_context_at_200k(live) == caps_context_at_200k(next)
            && strictness(permission_mode(next)) <= strictness(permission_mode(live))
    }
    fn access_modes(&self) -> &[AccessMode] {
        &AccessMode::WITH_AUTO
    }
    fn supports_plan(&self) -> bool {
        true
    }

    fn model_context(&self) -> Result<Option<crate::ModelContext>, HarnessError> {
        crate::model_context::context_opt(self.id(), &self.resolve_executable()?, &[])
    }
    async fn resolve_model_context(
        &self,
        budget: Duration,
    ) -> Result<Option<crate::ModelContext>, HarnessError> {
        let id = self.id();
        let executable = self.executable.clone();
        tokio::task::spawn_blocking(move || {
            let exe = Self::resolve_executable_for(executable.as_deref())?;
            crate::model_context::context_opt_with_budget(id, &exe, &[], budget)
        })
        .await
        .map_err(|err| HarnessError::Protocol(format!("model context task failed: {err}")))?
    }
    fn fallback_models(&self) -> Vec<Model> {
        let cli = self
            .resolve_executable()
            .ok()
            .and_then(|p| crate::executable::binary_version(&p).map(|v| v.to_string()));
        catalog::fallback_models(cli.as_deref())
    }
    async fn model_catalog(&self, force: bool) -> Result<crate::ModelCatalog, HarnessError> {
        self.model_catalog_with_context(force, None).await
    }
    async fn model_catalog_uncached(&self) -> Result<crate::ModelCatalog, HarnessError> {
        self.uncached_model_catalog(None).await
    }
    async fn model_catalog_with_context(
        &self,
        force: bool,
        initial_context: Option<&crate::ModelContext>,
    ) -> Result<crate::ModelCatalog, HarnessError> {
        let ctx = match initial_context {
            Some(ctx) => ctx.clone(),
            None => match self
                .resolve_model_context(Duration::from_millis(1500))
                .await?
            {
                Some(ctx) => ctx,
                None => return self.uncached_model_catalog(None).await,
            },
        };
        if !ctx.cacheable {
            return self.uncached_model_catalog(ctx.binary_version.clone()).await;
        }
        ctx.log();
        let cli = ctx.binary_version.clone();
        self.models_cache
            .get_with_timeout_async(
                force,
                Duration::from_secs(35),
                ctx.key(),
                || self.resolve_cacheable_key(),
                || async {
                    let response = self.initialize_for(&ctx).await?;
                    catalog::with_discovered_models_for(
                        catalog::configured_models(),
                        &response,
                        cli.as_deref(),
                    )
                },
            )
            .await
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        self.resolve_executable()?;
        match self.model_catalog(false).await {
            Ok(catalog) => Ok(catalog.models),
            Err(error) => {
                tracing::warn!(%error, source = "static", "Claude model discovery failed");
                Ok(self.fallback_models())
            }
        }
    }

    async fn skills(
        &self,
        cwd: &std::path::Path,
    ) -> Result<Option<Vec<zeron_proto::invocation::Skill>>, HarnessError> {
        let (skills, commands) = tokio::try_join!(
            crate::skills::discover(self.id(), cwd),
            self.workspace_commands
                .get(cwd, self.discover_commands(Some(cwd)))
        )?;
        Ok(Some(
            skills
                .into_iter()
                .filter_map(|mut skill| {
                    if crate::skills::is_shared_skill(&skill.path) {
                        Some(skill)
                    } else if zeron_proto::invocation::valid_skill_command_name(&skill.name)
                        && commands.iter().any(|command| command.name == skill.name)
                    {
                        skill.command = Some(zeron_proto::invocation::SkillCommand {
                            name: skill.name.clone(),
                            harness: self.id(),
                        });
                        Some(skill)
                    } else {
                        None
                    }
                })
                .collect(),
        ))
    }

    async fn commands(&self) -> Result<Vec<SlashCommand>, HarnessError> {
        self.discover_commands(None).await
    }

    async fn commands_for(&self, cwd: &std::path::Path) -> Result<Vec<SlashCommand>, HarnessError> {
        self.workspace_commands
            .get(cwd, self.discover_commands(Some(cwd)))
            .await
    }

    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.run_with_mode(request, controls, false, None).await
    }

    fn prewarms(&self) -> bool {
        true
    }

    async fn prewarm(&self, key: &str, request: RunRequest) -> Result<(), HarnessError> {
        self.discard_warm(key).await;
        let exe = self.resolve_executable()?;
        let release = std::fs::canonicalize(&exe).ok();
        let mut runtime = Self::launch(&exe, &request, false)?;
        crate::process::warm_in_background(runtime.child.id());
        runtime
            .stdin
            .line(wire::initialize_request_line("zeron_initialize"));
        tracing::debug!(target: "first_word", key, pid = runtime.child.id(), "claude warm start");
        let warm = Warm {
            request,
            exe: release,
            runtime,
        };
        let replaced = lock(&self.warm).insert(key.to_owned(), warm);
        if let Some(old) = replaced {
            spawn_retire(old, self.kill_grace);
        }
        Ok(())
    }

    async fn run_warm(
        &self,
        key: &str,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let warm = lock(&self.warm).remove(key);
        let runtime = match warm {
            Some(mut warm) => {
                let alive = matches!(warm.runtime.child.try_wait(), Ok(None));
                let release = self
                    .resolve_executable()
                    .ok()
                    .and_then(|exe| std::fs::canonicalize(exe).ok());
                let why_not = if !alive {
                    Some("its process exited")
                } else if release.is_none() || release != warm.exe {
                    Some("the CLI changed since")
                } else if !launches_alike(&warm.request, &request) {
                    Some("launched otherwise")
                } else {
                    None
                };
                match why_not {
                    None => {
                        tracing::debug!(target: "first_word", key, "claude warm start taken");
                        crate::process::warm_taken(warm.runtime.child.id());
                        Some(warm.runtime)
                    }
                    Some(why) => {
                        tracing::info!(
                            target: "zeron_harness::claude",
                            key,
                            why,
                            "warm start not used; starting afresh"
                        );
                        spawn_retire(warm, self.kill_grace);
                        None
                    }
                }
            }
            None => None,
        };
        self.run_with_mode(request, controls, false, runtime).await
    }

    async fn discard_warm(&self, key: &str) {
        let warm = lock(&self.warm).remove(key);
        if let Some(warm) = warm {
            tracing::debug!(target: "first_word", key, "claude warm start ended");
            retire(warm, self.kill_grace).await;
        }
    }

    async fn run_title(
        &self,
        mut request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        request.resume = None;
        request.worktree = None;
        request.attachments.clear();
        request.mcp = None;
        request.extra_mcp.clear();
        request.model_options.clear();
        request.auto_approve = false;
        request.access = AccessMode::default();
        request.plan = false;
        request.system_instructions = None;
        request.disable_native_subagents = false;
        self.run_with_mode(request, controls, true, None).await
    }
}

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn launches_alike(warm: &RunRequest, request: &RunRequest) -> bool {
    warm.cwd == request.cwd
        && warm.resume == request.resume
        && warm.env == request.env
        && caps_context_at_200k(warm) == caps_context_at_200k(request)
        && ClaudeHarness::launch_args(warm) == ClaudeHarness::launch_args(request)
        && mcp_servers_config(warm.mcp.as_ref(), &warm.extra_mcp)
            == mcp_servers_config(request.mcp.as_ref(), &request.extra_mcp)
        && warm.mcp.as_ref().is_some_and(McpServer::waits_on_background)
            == request.mcp.as_ref().is_some_and(McpServer::waits_on_background)
        && warm.mcp.as_ref().is_some_and(|m| m.side_chats_only())
            == request.mcp.as_ref().is_some_and(|m| m.side_chats_only())
        && warm.system_instructions == request.system_instructions
        && warm.disable_native_subagents == request.disable_native_subagents
        && warm.zeron_mcp_only == request.zeron_mcp_only
}

async fn retire(warm: Warm, kill_grace: Duration) {
    let Warm { request, runtime, .. } = warm;
    let lock_dir = refresh_lock::config_dir_for(&request.env);
    let Runtime {
        mut child,
        stdin,
        mcp_config,
        ..
    } = runtime;
    refresh_lock::settle(&lock_dir, refresh_lock::SETTLE_MAX).await;
    drop(stdin);
    child.shutdown(kill_grace).await;
    drop(mcp_config);
}

fn spawn_retire(warm: Warm, kill_grace: Duration) {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            handle.spawn(retire(warm, kill_grace));
        }
        Err(_) => drop(warm),
    }
}

impl ClaudeHarness {
    async fn run_with_mode(
        &self,
        mut request: RunRequest,
        controls: RunControls,
        title_only: bool,
        warm: Option<Runtime>,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let exe = self.resolve_executable()?;
        let mut notice = None;
        let normalizer = match request.resume.clone() {
            Some(session_id) => {
                let (normalizer, transcript) =
                    Normalizer::for_resume(&config_root(&request.env), &session_id).await;
                if transcript == Transcript::Empty {
                    tracing::info!(
                        target: "zeron_harness::claude",
                        %session_id,
                        "no conversation to resume; starting a new session"
                    );
                    request.resume = None;
                    notice = Some(SESSION_LOST.to_owned());
                }
                normalizer
            }
            None => Normalizer::new(),
        };
        let warmed = warm.is_some();
        let Runtime {
            child,
            stdout_lines,
            mut stdin,
            stderr_tail,
            mcp_config,
        } = match warm {
            Some(runtime) => runtime,
            None => Self::launch(&exe, &request, title_only)?,
        };
        controls.turn.set_agent_pid(child.id());

        let lock_dir = refresh_lock::config_dir_for(&request.env);
        if !title_only && !warmed {
            stdin.line(wire::initialize_request_line("zeron_initialize"));
        }

        let images = load_image_blocks(&request.attachments).await;
        let first_command = uuid::Uuid::new_v4().to_string();
        let first = wire::prompt_line(
            &apply_ultrathink(request.reasoning, &request.prompt),
            &first_command,
            &images,
        );
        stdin.line(first);

        let (event_tx, event_rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(256);
        if let Some(message) = notice {
            let _ = event_tx.try_send(Ok(AgentEvent::Error { message }));
        }
        tokio::spawn(run_session(Session {
            normalizer,
            title_only,
            exe,
            launched: request.clone(),
            child,
            stdout_lines,
            first_command,
            stdin,
            event_tx,
            controls,
            config: request,
            interrupt_grace: self.interrupt_grace,
            kill_grace: self.kill_grace,
            lock_dir,
            stderr_tail,
            _mcp_config: mcp_config,
        }));

        Ok(futures::stream::unfold(event_rx, |mut rx| async move {
            rx.recv().await.map(|ev| (ev, rx))
        })
        .boxed())
    }
}

async fn read_stderr(stderr: impl tokio::io::AsyncRead + Unpin, tail: crate::StderrTail) {
    let mut lines = crate::lossy_lines::lossy_lines(stderr);
    while let Ok(Some(line)) = lines.next_line().await {
        tracing::debug!(target: "zeron_harness::claude", "stderr: {line}");
        tail.push(&line);
    }
    tail.close();
}

struct Runtime {
    child: Child,
    stdout_lines: crate::lossy_lines::LossyLines<crate::process::ChildStdout>,
    stdin: Stdin,
    stderr_tail: crate::StderrTail,
    mcp_config: Option<crate::scratch::ScratchDir>,
}

struct Stdin {
    tx: mpsc::UnboundedSender<StdinMsg>,
    replay: Option<Vec<StdinMsg>>,
}

impl Stdin {
    fn new(stdin: ChildStdin, keep_for_replay: bool, lock_dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(stdin_writer(stdin, rx, lock_dir));
        Self {
            tx,
            replay: keep_for_replay.then(Vec::new),
        }
    }

    fn send(&mut self, msg: StdinMsg) -> bool {
        if let Some(replay) = &mut self.replay {
            replay.push(msg.clone());
        }
        self.tx.send(msg).is_ok()
    }

    fn line(&mut self, line: String) -> bool {
        self.send(StdinMsg::Line(line))
    }

    fn close_for_teardown(&self) {
        #[cfg(windows)]
        let _ = self.tx.send(StdinMsg::Close);
    }
}

#[derive(Clone)]
enum StdinMsg {
    Line(String),
    Close,
}

const MAX_INLINE_IMAGE_BYTES: u64 = 5 * 1024 * 1024;

fn image_media_type(path: &std::path::Path, bytes: &[u8]) -> Option<&'static str> {
    let by_ext = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("gif") => Some("image/gif"),
        Some("webp") => Some("image/webp"),
        _ => None,
    };
    by_ext.or(match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("image/webp"),
        _ => None,
    })
}

async fn load_image_blocks(paths: &[String]) -> Vec<wire::ImageBlock> {
    use base64::Engine as _;
    let mut blocks = Vec::new();
    for path in paths {
        let owned = PathBuf::from(path);
        let read = tokio::task::spawn_blocking(move || {
            crate::bounded_file::read_if_header(&owned, MAX_INLINE_IMAGE_BYTES, 12, |head| {
                if head.is_empty() {
                    return None;
                }
                image_media_type(&owned, head)
            })
            .map(|found| {
                found.map(|(media_type, bytes)| wire::ImageBlock {
                    media_type: media_type.to_string(),
                    data: base64::engine::general_purpose::STANDARD.encode(&bytes),
                })
            })
        })
        .await;
        match read {
            Ok(Ok(Some(block))) => blocks.push(block),
            Ok(Ok(None)) => {
                tracing::debug!(target: "zeron_harness::claude", %path, "attachment not an inline-supported image; path ref only");
            }
            Ok(Err(err)) if err.kind() == std::io::ErrorKind::FileTooLarge => {
                tracing::debug!(target: "zeron_harness::claude", %path, "attachment over inline cap; path ref only");
            }
            Ok(Err(err)) => {
                tracing::warn!(target: "zeron_harness::claude", %path, error = %err, "attachment unreadable; path ref only");
            }
            Err(err) => {
                tracing::warn!(target: "zeron_harness::claude", %path, error = %err, "attachment reader task failed; path ref only");
            }
        }
    }
    blocks
}

async fn stdin_writer(
    mut stdin: ChildStdin,
    mut rx: mpsc::UnboundedReceiver<StdinMsg>,
    lock_dir: PathBuf,
) {
    while let Some(msg) = rx.recv().await {
        match msg {
            StdinMsg::Line(line) => {
                let write = async {
                    stdin.write_all(line.as_bytes()).await?;
                    stdin.write_all(b"\n").await?;
                    stdin.flush().await
                };
                if let Err(e) = write.await {
                    tracing::debug!(target: "zeron_harness::claude", "stdin write failed (tolerated): {e}");
                    return;
                }
            }
            StdinMsg::Close => {
                refresh_lock::settle(&lock_dir, refresh_lock::SETTLE_MAX).await;
                let _ = stdin.shutdown().await;
                return;
            }
        }
    }
}

struct Session {
    normalizer: Normalizer,
    title_only: bool,
    exe: PathBuf,
    launched: RunRequest,
    child: Child,
    stdout_lines: crate::lossy_lines::LossyLines<crate::process::ChildStdout>,
    first_command: String,
    stdin: Stdin,
    event_tx: mpsc::Sender<Result<AgentEvent, HarnessError>>,
    controls: RunControls,
    config: RunRequest,
    interrupt_grace: Duration,
    kill_grace: Duration,
    lock_dir: PathBuf,
    stderr_tail: crate::StderrTail,
    _mcp_config: Option<crate::scratch::ScratchDir>,
}

async fn run_session(session: Session) {
    let Session {
        normalizer: mut norm,
        title_only,
        exe,
        launched,
        mut child,
        mut stdout_lines,
        first_command,
        mut stdin,
        event_tx,
        controls,
        mut config,
        interrupt_grace,
        kill_grace,
        lock_dir,
        mut stderr_tail,
        mut _mcp_config,
    } = session;
    let RunControls {
        realtime: _,
        execution_lease: _execution_lease,
        request_input,
        mut steering,
        interrupt,
        turn,
    } = controls;
    let request_input = Arc::new(request_input);

    let mut pending_steers = std::collections::VecDeque::new();
    let mut reconfigures = 0u64;
    let mut mode_switches = 0u64;
    let mut open_tools = std::collections::HashSet::new();
    let mut steering_open = true;
    let mut interrupted = false;
    let mut interrupt_sent = false;
    let mut turn_open = true;
    turn.set_wakes_on_background(true);
    let mut restore_fallback = launched.resume.is_some();
    let mut relaunch = false;
    const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);
    let mut pending_controls: std::collections::HashMap<
        String,
        (&'static str, Value, tokio::time::Instant),
    > = std::collections::HashMap::new();
    let mut config_unsure = false;
    let mut refused: std::collections::HashMap<&'static str, Value> =
        std::collections::HashMap::new();
    let mut cli_mode: Option<String> = None;
    const STOP_SETTLE: Duration = Duration::from_secs(3);
    let mut stops_sent = 0u64;
    let mut stopping: Option<String> = None;
    let mut stop_settle_at: Option<tokio::time::Instant> = None;
    let mut stopped_end: Option<AgentEvent> = None;
    let mut stop_done_at: Option<tokio::time::Instant> = None;
    let mut active_since_stop = false;
    let mut commands = Commands::default();
    commands.written(first_command);
    let mut held_done: Option<AgentEvent> = None;
    let mut last_frame_at = tokio::time::Instant::now();
    let mut done_after_interrupt = false;
    let mut escalation: Option<tokio::task::JoinHandle<()>> = None;
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut torn_down: Vec<crate::process::Tracked> = Vec::new();
    let claude_root = config_root(&launched.env);
    let mut tail: Option<ForkTail> = None;
    let mut shells = background::BackgroundShells::default();
    let mut task_stops_sent = 0u64;
    let mut first_lines = 0u8;

    'main: loop {
        if std::mem::take(&mut relaunch) {
            let replay = stdin.replay.take().unwrap_or_default();
            if matches!(child.try_wait(), Ok(None)) {
                refresh_lock::settle(&lock_dir, refresh_lock::SETTLE_MAX).await;
            }
            stdin.close_for_teardown();
            child.shutdown(kill_grace).await;
            shells = background::BackgroundShells::default();
            turn.set_background_processes(Vec::new());
            turn.set_background_agents(Vec::new());
            turn.set_wake_pending(None);
            let mut fresh = launched.clone();
            fresh.resume = None;
            match ClaudeHarness::launch(&exe, &fresh, title_only) {
                Ok(runtime) => {
                    child = runtime.child;
                    stdout_lines = runtime.stdout_lines;
                    stdin = runtime.stdin;
                    stderr_tail = runtime.stderr_tail;
                    _mcp_config = runtime.mcp_config;
                    turn.set_agent_pid(child.id());
                }
                Err(error) => {
                    let _ = event_tx.send(Err(error)).await;
                    break 'main;
                }
            }
            for msg in replay {
                if !stdin.send(msg) {
                    break;
                }
            }
            if event_tx
                .send(Ok(AgentEvent::Error {
                    message: SESSION_LOST.to_owned(),
                }))
                .await
                .is_err()
            {
                break 'main;
            }
        }
        let control_deadline = pending_controls.values().map(|(_, _, at)| *at).min();
        match norm.fork_to_follow() {
            Some(fork) if tail.as_ref().is_none_or(|t| t.chip != fork.0) => {
                tail = Some(ForkTail::new(&claude_root, fork));
            }
            Some(_) => {}
            None => tail = None,
        }
        let tail_at = tail.as_ref().and_then(ForkTail::next_read);
        tokio::select! {
            line = stdout_lines.next_line() => match line {
                Ok(Some(line)) => {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    last_frame_at = tokio::time::Instant::now();
                    if first_lines < 16 {
                        first_lines += 1;
                        tracing::debug!(target: "first_word", title_only, frame = %line.chars().take(60).collect::<String>(), "claude stdout");
                    }
                    let frame = match wire::parse_frame(line) {
                        Ok(frame) => frame,
                        Err(e) => {
                            tracing::debug!(target: "zeron_harness::claude", "unparseable frame (skipped): {e}");
                            continue;
                        }
                    };
                    if restore_fallback
                        && !interrupted
                        && !norm.started()
                        && let Frame::Result(result) = &frame
                        && result
                            .errors
                            .iter()
                            .any(|e| e.as_str().is_some_and(no_conversation))
                    {
                        tracing::info!(
                            target: "zeron_harness::claude",
                            session = ?launched.resume,
                            "session could not be restored; relaunching fresh"
                        );
                        restore_fallback = false;
                        relaunch = true;
                        continue;
                    }
                    if let Frame::ControlResponse(response) = &frame {
                        let response = &response.response;
                        if stopping.as_deref() == Some(response.request_id.as_str()) {
                            stop_settle_at = Some(tokio::time::Instant::now() + STOP_SETTLE);
                        }
                        let error = response.error_message();
                        if let Some((what, asked, _)) = pending_controls.remove(&response.request_id) {
                            if let Some(error) = &error {
                                config_unsure = true;
                                if refused.get(what) != Some(&asked) {
                                    refused.insert(what, asked);
                                    if event_tx.send(Ok(AgentEvent::Error {
                                        message: format!("Claude could not change its {what}: {error}"),
                                    })).await.is_err() { break 'main; }
                                }
                            } else {
                                refused.remove(what);
                            }
                        } else if let Some(error) = error {
                            tracing::warn!(
                                target: "zeron_harness::claude",
                                request = %response.request_id,
                                "control request failed: {error}"
                            );
                        }
                        continue;
                    }
                    let listed = shells.observe(&frame);
                    if listed {
                        turn.set_background_processes(shells.tasks());
                    }
                    if listed || matches!(frame, Frame::User(_)) {
                        for (id, path) in shells.output_files() {
                            turn.set_background_output(&id, crate::OutputSource::File(path));
                        }
                    }
                    if let Frame::System(system) = &frame {
                        if let Some(mode) = &system.permission_mode {
                            cli_mode = Some(mode.clone());
                        }
                        match system.subtype.as_str() {
                            "background_tasks_changed" => {
                                turn.set_background(system.tasks.as_ref().map_or(0, Vec::len));
                                turn.set_background_agents(shells.awaited_agents());
                            }
                            "task_started" if system.owned_by_subagent => {
                                turn.set_background_agents(shells.awaited_agents());
                            }
                            "init" => {
                                if !turn_open {
                                    turn.note_wake();
                                }
                                turn_open = true;
                            }
                            _ => {}
                        }
                    }
                    if let Frame::ControlRequest(req) = frame {
                        handle_control_request(req, title_only, &config, &request_input, &stdin.tx);
                        continue;
                    }
                    let (confirmed, taken_up) = match &frame {
                        Frame::CommandLifecycle(cmd) => {
                            let started = commands.lifecycle(&cmd.command_uuid, &cmd.state);
                            let confirmed = started || Commands::is_terminal(&cmd.state);
                            (confirmed.then(|| cmd.command_uuid.clone()), started)
                        }
                        Frame::User(user) if user.parent_tool_use_id.is_none() => {
                            let replayed = user.uuid.clone().filter(|id| pending_steers.contains(id));
                            let taken_up = replayed.is_some();
                            (replayed, taken_up)
                        }
                        _ => (None, false),
                    };
                    if taken_up {
                        held_done = None;
                        active_since_stop = true;
                    }
                    if let Some(at) = confirmed
                        .and_then(|id| pending_steers.iter().position(|p| *p == id))
                    {
                        for _ in 0..=at {
                            pending_steers.pop_front();
                            let (prev, next) = norm.rotate_for_steer();
                            if event_tx.send(Ok(AgentEvent::Steered {
                                assistant_message_id: Some(prev), next_assistant_message_id: Some(next),
                            })).await.is_err() { break 'main; }
                        }
                    }
                    if matches!(frame, Frame::CommandLifecycle(_))
                        && !commands.waiting()
                        && let Some(done) = held_done.take()
                    {
                        if event_tx.send(Ok(done)).await.is_err() {
                            break 'main;
                        }
                        turn_open = false;
                    }
                    if matches!(frame, Frame::Result(_))
                        && !interrupted
                        && stopping.is_none()
                        && !active_since_stop
                        && stop_done_at.is_some_and(|at| at.elapsed() < STOP_SETTLE)
                    {
                        tracing::debug!(
                            target: "zeron_harness::claude",
                            "late result of a stopped turn dropped"
                        );
                        continue;
                    }
                    if let Frame::Result(res) = &frame {
                        turn.set_wake_pending(res.queued_turn_count.map(|n| n > 0));
                    }
                    let events = norm.normalize(frame, interrupted || stopping.is_some());
                    if norm.started() {
                        restore_fallback = false;
                        stdin.replay = None;
                    }
                    for ev in events {
                        match &ev {
                            AgentEvent::ToolCall { id, .. } => {
                                open_tools.insert(id.clone());
                            }
                            AgentEvent::ToolResult { id, .. } => {
                                open_tools.remove(id);
                            }
                            AgentEvent::Done { .. } => open_tools.clear(),
                            _ => {}
                        }
                        let is_done = matches!(ev, AgentEvent::Done { .. });
                        let boundary = if commands.reported {
                            commands.waiting()
                        } else {
                            !pending_steers.is_empty()
                        };
                        if stop_done_at.is_some()
                            && match &ev {
                                AgentEvent::TextDelta { text }
                                | AgentEvent::ReasoningDelta { text } => !text.is_empty(),
                                AgentEvent::ToolCall { .. }
                                | AgentEvent::ToolResult { .. }
                                | AgentEvent::InputRequested { .. }
                                | AgentEvent::Subagent { .. } => true,
                                _ => false,
                            }
                        {
                            active_since_stop = true;
                        }
                        if is_done && !interrupted && stopping.is_none() && boundary {
                            held_done = Some(ev);
                            continue;
                        }
                        if is_done {
                            held_done = None;
                            if stopping.take().is_some() {
                                stopped_end = None;
                                stop_done_at = Some(tokio::time::Instant::now());
                                active_since_stop = false;
                            }
                            stop_settle_at = None;
                        }
                        if event_tx.send(Ok(ev)).await.is_err() {
                            break 'main;
                        }
                        if is_done {
                            turn_open = false;
                            if interrupted {
                                done_after_interrupt = true;
                                break 'main;
                            }
                        }
                    }
                }
                Ok(None) => {
                    if restore_fallback && !interrupted && !norm.started() {
                        stderr_tail.wait_closed().await;
                        if stderr_tail.snapshot().is_some_and(|tail| no_conversation(&tail)) {
                            restore_fallback = false;
                            relaunch = true;
                            continue;
                        }
                    }
                    break 'main;
                }
                Err(e) => {
                    let _ = event_tx.send(Err(HarnessError::Io(e))).await;
                    break 'main;
                }
            },

            _ = tokio::time::sleep_until(tail_at.unwrap_or_else(tokio::time::Instant::now)),
                if tail_at.is_some() => {
                let records = tail.as_mut().map_or_else(Vec::new, ForkTail::read);
                for ev in records.into_iter().flat_map(|record| norm.fork_record(record)) {
                    if event_tx.send(Ok(ev)).await.is_err() {
                        break 'main;
                    }
                }
            },

            steer = steering.recv(), if steering_open && !interrupted => match steer {
                Some(msg) => {
                    active_since_stop = true;
                    let mut switch_mode = !turn_open
                        && cli_mode.as_deref().is_some_and(|mode| mode != permission_mode(&config));
                    if let Some(next) = msg.config {
                        reconfigures += 1;
                        let resend = std::mem::take(&mut config_unsure);
                        let deadline = tokio::time::Instant::now() + CONTROL_TIMEOUT;
                        switch_mode |= resend || permission_mode(&next) != permission_mode(&config);
                        if resend || model_arg(&next) != model_arg(&config) {
                            let id = format!("zeron_model_{reconfigures}");
                            let model = model_arg(&next);
                            let line = wire::set_model_request_line(&id, model.as_deref());
                            pending_controls.insert(id, ("model", Value::from(model), deadline));
                            if !stdin.line(line) { break 'main; }
                        }
                        if resend || flag_settings(&next) != flag_settings(&config) {
                            let id = format!("zeron_settings_{reconfigures}");
                            let settings = flag_settings(&next);
                            let line = wire::apply_flag_settings_line(&id, settings.clone());
                            pending_controls.insert(id, ("settings", settings, deadline));
                            if !stdin.line(line) { break 'main; }
                        }
                        config = *next;
                    }
                    if switch_mode {
                        mode_switches += 1;
                        let id = format!("zeron_mode_{mode_switches}");
                        let mode = permission_mode(&config);
                        let deadline = tokio::time::Instant::now() + CONTROL_TIMEOUT;
                        let line = wire::set_permission_mode_line(&id, mode);
                        pending_controls.insert(id, ("permission mode", Value::from(mode), deadline));
                        if !stdin.line(line) { break 'main; }
                    }
                    let id = uuid::Uuid::new_v4().to_string();
                    let images = load_image_blocks(&msg.attachments).await;
                    let line = wire::steer_message_line_with_images(
                        &apply_ultrathink(config.reasoning, &msg.prompt),
                        &id,
                        open_tools.is_empty(),
                        &images,
                    );
                    pending_steers.push_back(id.clone());
                    commands.written(id);
                    turn_open = true;
                    if !stdin.line(line) { break 'main; }
                }
                None => {
                    steering_open = false;
                    stdin.send(StdinMsg::Close);
                }
            },

            _ = turn.stop_requested(), if !interrupted => {
                stops_sent += 1;
                let id = format!("zeron_stop_{stops_sent}");
                pending_steers.clear();
                commands.cancel_waiting();
                stopping = Some(id.clone());
                stop_settle_at = None;
                stop_done_at = None;
                if !stdin.line(wire::stop_turn_request_line(&id)) {
                    break 'main;
                }
                if let Some(mut done) = held_done.take() {
                    if let AgentEvent::Done { status, .. } = &mut done {
                        *status = DoneStatus::Interrupted;
                    }
                    stopped_end = Some(done);
                }
            },

            task = turn.background_stop_requested(), if !interrupted => {
                task_stops_sent += 1;
                let id = format!("zeron_stop_task_{task_stops_sent}");
                if !stdin.line(wire::stop_task_request_line(&id, &task)) {
                    break 'main;
                }
            },

            _ = tokio::time::sleep_until(stop_settle_at.unwrap_or_else(tokio::time::Instant::now)),
                if stop_settle_at.is_some() => {
                stop_settle_at = None;
                if stopping.take().is_some() {
                    let done = stopped_end.take().unwrap_or(AgentEvent::Done {
                        status: DoneStatus::Interrupted,
                        result: None,
                        error: None,
                        session_id: norm.session_id.clone(),
                    });
                    for ev in norm.settle_typed_fork(DoneStatus::Interrupted) {
                        if event_tx.send(Ok(ev)).await.is_err() {
                            break 'main;
                        }
                    }
                    if event_tx.send(Ok(done)).await.is_err() {
                        break 'main;
                    }
                    open_tools.clear();
                    turn_open = false;
                    stop_done_at = Some(tokio::time::Instant::now());
                    active_since_stop = false;
                }
            },

            _ = interrupt.cancelled(), if !interrupt_sent => {
                interrupt_sent = true;
                interrupted = true;
                #[cfg(unix)]
                if let Some(pid) = child.id() {
                    torn_down = crate::process::descendants(pid).await;
                }
                stdin.line(wire::interrupt_request_line("int_1"));
                if let Some(pid) = crate::process::signal_target(&child) {
                    let lock_dir = lock_dir.clone();
                    escalation = Some(tokio::spawn(async move {
                        tokio::time::sleep(interrupt_grace).await;
                        refresh_lock::settle(&lock_dir, refresh_lock::SETTLE_MAX).await;
                        send_signal(&pid, Signal::Term);
                        tokio::time::sleep(kill_grace).await;
                        refresh_lock::settle(&lock_dir, refresh_lock::SETTLE_MAX).await;
                        send_signal(&pid, Signal::Kill);
                    }));
                }
            },

            _ = tokio::time::sleep_until(
                last_frame_at + commands.held_settle().unwrap_or_default()
            ), if held_done.is_some() && commands.held_settle().is_some() => {
                commands.cancel_waiting();
                while pending_steers.pop_front().is_some() {
                    let (prev, next) = norm.rotate_for_steer();
                    if event_tx.send(Ok(AgentEvent::Steered {
                        assistant_message_id: Some(prev), next_assistant_message_id: Some(next),
                    })).await.is_err() { break 'main; }
                }
                let done = held_done.take().expect("guarded by if");
                if event_tx.send(Ok(done)).await.is_err() {
                    break 'main;
                }
                turn_open = false;
            },

            _ = tokio::time::sleep_until(control_deadline.unwrap_or_else(tokio::time::Instant::now)),
                if control_deadline.is_some() => {
                let now = tokio::time::Instant::now();
                pending_controls.retain(|id, (_, _, at)| {
                    let waiting = *at > now;
                    if !waiting {
                        tracing::warn!(target: "zeron_harness::claude", request = %id, "control request unanswered");
                    }
                    waiting
                });
                config_unsure = true;
            },

            _ = event_tx.closed() => break 'main,
        }
    }

    if let Some(done) = held_done.take()
        && !event_tx.is_closed()
        && event_tx.send(Ok(done)).await.is_ok()
    {
        turn_open = false;
    }

    if !event_tx.is_closed() {
        if interrupted && !done_after_interrupt {
            let _ = event_tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                    result: None,
                    error: None,
                    session_id: norm.session_id.clone(),
                }))
                .await;
        } else if !interrupted && turn_open {
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                for pid in crate::process::descendants(pid).await {
                    if !torn_down.contains(&pid) {
                        torn_down.push(pid);
                    }
                }
            }
            let status = tokio::time::timeout(Duration::from_millis(200), child.wait())
                .await
                .ok()
                .and_then(Result::ok);
            stderr_tail.wait_closed().await;
            let _ = event_tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Errored,
                    result: None,
                    error: Some(crate::crash_message("claude", status, &stderr_tail)),
                    session_id: norm.session_id.clone(),
                }))
                .await;
        }
    }

    if matches!(child.try_wait(), Ok(None)) {
        refresh_lock::settle(&lock_dir, refresh_lock::SETTLE_MAX).await;
    }
    stdin.close_for_teardown();
    child.shutdown_with(torn_down, kill_grace).await;
    turn.set_agent_pid(None);
    if let Some(handle) = escalation {
        handle.abort();
    }
}

#[derive(Default)]
struct Commands {
    open: std::collections::HashMap<String, CommandState>,
    reported: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CommandState {
    Written,
    Queued,
    Started,
}

impl Commands {
    const UNREPORTED_SETTLE: Duration = Duration::from_secs(5);
    const UNACKNOWLEDGED_SETTLE: Duration = Duration::from_secs(30);

    fn written(&mut self, id: String) {
        self.open.insert(id, CommandState::Written);
    }

    fn is_terminal(state: &str) -> bool {
        matches!(state, "completed" | "cancelled" | "canceled" | "failed")
    }

    fn lifecycle(&mut self, id: &str, state: &str) -> bool {
        self.reported = true;
        if Self::is_terminal(state) {
            self.open.remove(id);
            return false;
        }
        let next = match state {
            "started" => CommandState::Started,
            "queued" => CommandState::Queued,
            _ => return false,
        };
        if let Some(current) = self.open.get_mut(id)
            && *current != CommandState::Started
        {
            *current = next;
        }
        next == CommandState::Started
    }

    fn waiting(&self) -> bool {
        self.open.values().any(|s| *s != CommandState::Started)
    }

    fn cancel_waiting(&mut self) {
        self.open.retain(|_, s| *s == CommandState::Started);
    }

    fn held_settle(&self) -> Option<Duration> {
        if !self.reported {
            Some(Self::UNREPORTED_SETTLE)
        } else if self.open.values().any(|s| *s == CommandState::Queued) {
            None
        } else {
            Some(Self::UNACKNOWLEDGED_SETTLE)
        }
    }
}

type RequestInputFn = Box<
    dyn Fn(Vec<UserInputQuestion>) -> tokio::sync::oneshot::Receiver<Vec<UserInputAnswer>>
        + Send
        + Sync,
>;

fn handle_control_request(
    req: ControlRequestFrame,
    title_only: bool,
    config: &RunRequest,
    request_input: &Arc<RequestInputFn>,
    stdin_tx: &mpsc::UnboundedSender<StdinMsg>,
) {
    if req.request.subtype != "can_use_tool" {
        tracing::debug!(
            target: "zeron_harness::claude",
            "unhandled control_request subtype: {}", req.request.subtype
        );
        let line = control_error_line(
            &req.request_id,
            &format!("unsupported control request: {}", req.request.subtype),
        );
        let _ = stdin_tx.send(StdinMsg::Line(line));
        return;
    }
    if title_only {
        let line = control_response_line(
            &req.request_id,
            serde_json::json!({
                "behavior": "deny", "message": "Tools are disabled for title generation"
            }),
        );
        let _ = stdin_tx.send(StdinMsg::Line(line));
        return;
    }
    if req.request.tool_name != "AskUserQuestion" {
        let body = req.request;
        let allow = {
            let after_plan = access_permission_mode(config);
            let exit_plan = body.tool_name == "ExitPlanMode";
            move |input: Value| {
                if exit_plan {
                    wire::exit_plan_response(input, after_plan)
                } else {
                    allow_response(input)
                }
            }
        };
        let question = approval_question(
            &body.tool_name,
            body.display_name.as_deref(),
            body.description.as_deref(),
            &body.input,
            access(config),
        );
        let Some(question) = question else {
            let line = control_response_line(&req.request_id, allow(body.input));
            let _ = stdin_tx.send(StdinMsg::Line(line));
            return;
        };
        let answers = (request_input)(vec![question.clone()]);
        let stdin_tx = stdin_tx.clone();
        tokio::spawn(async move {
            let answers = answers.await.unwrap_or_default();
            let response = if approval::approved(&question, &answers) {
                allow(body.input)
            } else {
                deny_response(APPROVAL_DENIED)
            };
            let line = control_response_line(&req.request_id, response);
            let _ = stdin_tx.send(StdinMsg::Line(line));
        });
        return;
    }
    let request_input = Arc::clone(request_input);
    let stdin_tx = stdin_tx.clone();
    tokio::spawn(async move {
        let request_id = req.request_id;
        let input = req.request.input;
        let questions = parse_questions(&input);
        let answers = (request_input)(questions.clone()).await.unwrap_or_default();
        let response = if answers.is_empty() {
            serde_json::json!({ "behavior": "deny", "message": QUESTIONS_DISMISSED })
        } else {
            allow_response(updated_input_with_answers(&input, &questions, &answers))
        };
        let line = control_response_line(&request_id, response);
        let _ = stdin_tx.send(StdinMsg::Line(line));
    });
}

const QUESTIONS_DISMISSED: &str = "The user dismissed the questions without answering.";

fn parse_questions(input: &Value) -> Vec<UserInputQuestion> {
    let raw = input.get("questions").and_then(Value::as_array);
    raw.map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|q| {
            let field =
                |keys: [&str; 2]| keys.iter().find_map(|k| q.get(*k).and_then(Value::as_str));
            UserInputQuestion {
                note: None,
                id: uuid::Uuid::new_v4().to_string(),
                header: field(["header", "title"]).unwrap_or("Question").into(),
                question: field(["question", "prompt"]).unwrap_or("").into(),
                prefill: None,
                multiline: false,
                multi_select: ["multiSelect", "multi_select"]
                    .iter()
                    .find_map(|k| q.get(*k).and_then(Value::as_bool))
                    .unwrap_or(false),
                options: q
                    .get("options")
                    .and_then(Value::as_array)
                    .map(|a| a.as_slice())
                    .unwrap_or_default()
                    .iter()
                    .map(|op| match op {
                        Value::String(s) => s.clone(),
                        other => other
                            .get("label")
                            .or_else(|| other.get("value"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .into(),
                    })
                    .collect(),
            }
        })
        .collect()
}

fn updated_input_with_answers(
    input: &Value,
    questions: &[UserInputQuestion],
    answers: &[UserInputAnswer],
) -> Value {
    let mut updated = match input {
        Value::Object(map) => map.clone(),
        _ => serde_json::Map::new(),
    };
    let mut by_question = serde_json::Map::new();
    for q in questions {
        let labels: Vec<String> = answers
            .iter()
            .find(|a| a.question_id == q.id)
            .map(|a| a.labels.clone())
            .unwrap_or_default();
        let value = if q.multi_select {
            Value::Array(labels.into_iter().map(Value::String).collect())
        } else {
            Value::String(labels.into_iter().next().unwrap_or_default())
        };
        by_question.insert(q.question.clone(), value);
    }
    updated.insert("answers".into(), Value::Object(by_question));
    Value::Object(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn probe_timeout_says_what_the_cli_printed_without_its_secrets() {
        let message = probe_timeout_message(Some(
            "Invalid API key sk-ant-secret-value\nPlease run /login".into(),
        ));
        assert!(
            message.starts_with("Claude initialize timed out after"),
            "{message}"
        );
        assert!(message.contains("Please run /login"), "{message}");
        assert!(!message.contains("secret-value"), "{message}");
        assert_eq!(
            probe_timeout_message(None),
            format!(
                "Claude initialize timed out after {}s",
                PROBE_TIMEOUT.as_secs()
            )
        );
    }

    #[test]
    fn parses_questions_tolerantly() {
        let input = json!({
            "questions": [
                {
                    "header": "Choice",
                    "question": "Pick one",
                    "options": ["A", {"label": "B", "description": "second"}],
                    "multiSelect": false
                },
                { "title": "Alt", "prompt": "Pick many", "multi_select": true }
            ]
        });
        let qs = parse_questions(&input);
        assert_eq!(qs.len(), 2);
        assert_eq!(qs[0].header, "Choice");
        assert_eq!(qs[0].options, vec!["A".to_string(), "B".to_string()]);
        assert!(!qs[0].multi_select);
        assert_eq!(qs[1].header, "Alt");
        assert_eq!(qs[1].question, "Pick many");
        assert!(qs[1].multi_select);
    }

    #[test]
    fn answers_key_by_question_text() {
        let input =
            json!({"questions": [{"header": "H", "question": "Pick one", "options": ["A", "B"]}]});
        let qs = parse_questions(&input);
        let answers = vec![UserInputAnswer {
            question_id: qs[0].id.clone(),
            labels: vec!["B".into()],
        }];
        let updated = updated_input_with_answers(&input, &qs, &answers);
        assert_eq!(updated["answers"]["Pick one"], json!("B"));
        assert!(updated["questions"].is_array());
    }

    #[test]
    fn runs_turn_off_the_clis_own_session_titles() {
        let request = RunRequest {
            mcp: None,
            prompt: "Read src/paginate.ts and list every bug".into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: serde_json::Map::new(),
            cwd: String::new(),
            sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
            auto_approve: false,
            access: Default::default(),
            plan: false,
            code_mode: false,
            zeron_mcp_only: false,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
            env: Default::default(),
            extra_mcp: Vec::new(),
            system_instructions: None,
            disable_native_subagents: false,
        };
        for title_only in [false, true] {
            let mut cmd =
                ClaudeHarness::build_command(std::path::Path::new("claude"), &request, title_only);
            let value = cmd
                .as_std_mut()
                .get_envs()
                .find(|(key, _)| *key == "CLAUDE_CODE_DISABLE_TERMINAL_TITLE")
                .and_then(|(_, value)| value.map(|v| v.to_os_string()));
            assert_eq!(
                value.as_deref(),
                Some(std::ffi::OsStr::new("1")),
                "title_only {title_only}"
            );
        }
    }

    #[test]
    fn zeron_mcp_only_launches_strict_without_connectors() {
        let request = |only: bool| RunRequest {
            mcp: None,
            prompt: "hi".into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: serde_json::Map::new(),
            cwd: String::new(),
            sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
            auto_approve: false,
            access: Default::default(),
            plan: false,
            code_mode: false,
            zeron_mcp_only: only,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
            env: Default::default(),
            extra_mcp: Vec::new(),
            system_instructions: None,
            disable_native_subagents: false,
        };
        for only in [false, true] {
            let mut cmd =
                ClaudeHarness::build_command(std::path::Path::new("claude"), &request(only), false);
            let std = cmd.as_std_mut();
            let strict = std.get_args().any(|arg| arg == "--strict-mcp-config");
            let connectors = std
                .get_envs()
                .find(|(key, _)| *key == "ENABLE_CLAUDEAI_MCP_SERVERS")
                .and_then(|(_, value)| value.map(|v| v.to_os_string()));
            assert_eq!(strict, only && !managed_mcp_config(), "only {only}");
            assert_eq!(
                connectors.as_deref(),
                only.then_some(std::ffi::OsStr::new("false")),
                "only {only}"
            );
        }
        assert!(launches_alike(&request(true), &request(true)));
        assert!(!launches_alike(&request(false), &request(true)));
        assert!(ClaudeHarness::new().configured_mcp_servers(&request(true)).is_empty());
    }

    #[test]
    fn runs_ask_the_cli_to_forward_subagent_text() {
        let request = RunRequest {
            mcp: None,
            prompt: "hi".into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: serde_json::Map::new(),
            cwd: String::new(),
            sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
            auto_approve: false,
            access: Default::default(),
            plan: false,
            code_mode: false,
            zeron_mcp_only: false,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
            env: Default::default(),
            extra_mcp: Vec::new(),
            system_instructions: None,
            disable_native_subagents: false,
        };
        let mut cmd = ClaudeHarness::build_command(std::path::Path::new("claude"), &request, false);
        let value = cmd
            .as_std_mut()
            .get_envs()
            .find(|(key, _)| *key == "CLAUDE_CODE_FORWARD_SUBAGENT_TEXT")
            .and_then(|(_, value)| value.map(|v| v.to_os_string()));
        assert_eq!(value.as_deref(), Some(std::ffi::OsStr::new("1")));
    }

    #[test]
    fn a_chats_run_is_told_when_to_say_it_waits_and_nothing_else_is() {
        let appended = |mcp: Option<McpServer>| {
            let request = RunRequest {
                mcp,
                prompt: "hi".into(),
                harness: None,
                model: None,
                reasoning: None,
                model_options: serde_json::Map::new(),
                cwd: String::new(),
                sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
                auto_approve: false,
                access: Default::default(),
                plan: false,
                code_mode: false,
                zeron_mcp_only: false,
                attachments: Vec::new(),
                worktree: None,
                resume: None,
                env: Default::default(),
                extra_mcp: Vec::new(),
                system_instructions: None,
                disable_native_subagents: false,
            };
            let cmd = ClaudeHarness::build_command(std::path::Path::new("claude"), &request, false);
            let args: Vec<String> = cmd
                .as_std()
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            args.iter()
                .position(|a| a == "--append-system-prompt")
                .map(|i| args[i + 1].clone())
        };
        let server = |env: &[(&str, &str)]| McpServer {
            name: "zeron".into(),
            command: "zeron-engine".into(),
            args: vec!["mcp".into()],
            env: env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(),
            http: None,
        };
        let waits = (McpServer::WAITS_ON_BACKGROUND_ENV, "1");
        assert_eq!(
            appended(Some(server(&[(McpServer::CHAT_ID_ENV, "c1"), waits]))).as_deref(),
            Some(WAIT_ON_BACKGROUND_NOTE)
        );
        let cli_req = RunRequest {
            mcp: None,
            prompt: "hi".into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: serde_json::Map::new(),
            cwd: String::new(),
            sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            access: AccessMode::FullAccess,
            plan: false,
            code_mode: false,
            zeron_mcp_only: true,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
            env: Default::default(),
            extra_mcp: Vec::new(),
            system_instructions: Some("use zeron tool".into()),
            disable_native_subagents: true,
        };
        let cmd = ClaudeHarness::build_command(std::path::Path::new("claude"), &cli_req, false);
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let prompt_idx = args.iter().position(|a| a == "--append-system-prompt").unwrap();
        assert_eq!(args[prompt_idx + 1], "use zeron tool");
        assert!(args.iter().any(|a| a == "--disallowedTools=Agent,Task,Workflow"));
        if !managed_mcp_config() {
            let cfg_idx = args.iter().position(|a| a == "--mcp-config").unwrap();
            assert_eq!(args[cfg_idx + 1], "{\"mcpServers\":{}}");
            assert!(args.iter().any(|a| a == "--strict-mcp-config"));
        }
        assert_eq!(appended(Some(server(&[(McpServer::CHAT_ID_ENV, "c1")]))), None);
        assert_eq!(appended(Some(server(&[waits]))), None);
        assert_eq!(appended(Some(server(&[]))), None);
        assert_eq!(appended(None), None);
        // The Brain dump: its routing rules in the system prompt, beside the
        // waiting note when it has one.
        let router = (McpServer::ROUTER_ONLY_ENV, "1");
        let both = appended(Some(server(&[(McpServer::CHAT_ID_ENV, "c1"), router, waits]))).unwrap();
        assert!(both.contains(WAIT_ON_BACKGROUND_NOTE));
        assert!(both.contains(zeron_proto::orchestration::role_prompts::BRAIN_DUMP));
    }
}

#[cfg(test)]
mod access_tests {
    use super::*;
    use serde_json::json;

    fn request(access: AccessMode, auto_approve: bool, plan: bool) -> RunRequest {
        RunRequest {
            mcp: None,
            prompt: "hi".into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: serde_json::Map::new(),
            cwd: "/work".into(),
            sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
            auto_approve,
            access,
            plan,
            code_mode: false,
            zeron_mcp_only: false,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
            env: Default::default(),
            extra_mcp: Vec::new(),
            system_instructions: None,
            disable_native_subagents: false,
        }
    }

    fn permission_args(request: &RunRequest) -> Vec<String> {
        let args = ClaudeHarness::launch_args(request);
        let mut out = Vec::new();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            if arg == "--permission-mode" {
                out.push(arg);
                out.extend(args.next());
            } else if arg.contains("skip-permissions") {
                out.push(arg);
            }
        }
        out
    }

    #[test]
    fn modes_launch_with_their_permission_mode() {
        use AccessMode::*;
        let cases: [(AccessMode, bool, bool, &[&str]); 10] = [
            (
                FullAccess,
                true,
                false,
                &[
                    "--permission-mode",
                    "bypassPermissions",
                    "--dangerously-skip-permissions",
                ],
            ),
            (FullAccess, false, false, &["--permission-mode", "default"]),
            (
                Supervised,
                true,
                false,
                &[
                    "--permission-mode",
                    "bypassPermissions",
                    "--dangerously-skip-permissions",
                ],
            ),
            (
                AutoAcceptEdits,
                false,
                false,
                &["--permission-mode", "acceptEdits"],
            ),
            (Supervised, false, false, &["--permission-mode", "default"]),
            (
                FullAccess,
                true,
                true,
                &[
                    "--permission-mode",
                    "plan",
                    "--allow-dangerously-skip-permissions",
                ],
            ),
            (AutoAcceptEdits, false, true, &["--permission-mode", "plan"]),
            (Supervised, false, true, &["--permission-mode", "plan"]),
            (Auto, false, false, &["--permission-mode", "auto"]),
            (Auto, false, true, &["--permission-mode", "plan"]),
        ];
        for (access, auto_approve, plan, expected) in cases {
            assert_eq!(
                permission_args(&request(access, auto_approve, plan)),
                expected,
                "{access:?} auto_approve={auto_approve} plan={plan}"
            );
        }
        assert_eq!(
            access_permission_mode(&request(AutoAcceptEdits, false, true)),
            "acceptEdits"
        );
    }

    #[test]
    fn mode_changes_reconfigure_the_live_process() {
        use AccessMode::*;
        let harness = ClaudeHarness::new();
        let full = request(FullAccess, false, false);
        let supervised = request(Supervised, false, false);
        assert!(!harness.same_runtime(&full, &supervised));
        assert!(harness.reconfigures_in_place(&full, &supervised));
        let planning = request(Supervised, false, true);
        assert!(!harness.same_runtime(&supervised, &planning));
        assert!(harness.reconfigures_in_place(&planning, &supervised));
        assert!(!harness.reconfigures_in_place(&supervised, &planning));
        let auto_edits = request(AutoAcceptEdits, false, false);
        assert!(harness.reconfigures_in_place(&supervised, &auto_edits));
        assert!(!harness.reconfigures_in_place(&auto_edits, &supervised));
        let auto_mode = request(Auto, false, false);
        assert!(harness.reconfigures_in_place(&auto_edits, &auto_mode));
        assert!(!harness.reconfigures_in_place(&auto_mode, &auto_edits));
        let auto_planning = request(FullAccess, true, true);
        let auto = request(FullAccess, true, false);
        assert!(harness.reconfigures_in_place(&auto_planning, &auto));
        assert!(!harness.reconfigures_in_place(&full, &auto));
        assert!(harness.same_runtime(&auto, &request(Supervised, true, false)));
        assert_eq!(harness.access_modes(), &AccessMode::WITH_AUTO);
        assert!(harness.supports_plan());
    }

    fn with_options(model: &str, options: Value) -> RunRequest {
        let mut r = request(AccessMode::FullAccess, true, false);
        r.model = Some(model.into());
        r.model_options = options.as_object().cloned().unwrap_or_default();
        r
    }

    #[test]
    fn the_200k_choice_limits_the_window_through_the_cli() {
        let chosen = with_options("claude-opus-5-5", json!({"contextWindow": "200k"}));
        let unset = with_options("claude-opus-5-5", json!({}));
        assert!(caps_context_at_200k(&chosen));
        assert!(!caps_context_at_200k(&unset));
        assert!(catalog::static_models().iter().any(|m| m.id == "claude-opus-5-5"
            && m.options
                .iter()
                .any(|o| o.id == "contextWindow" && o.default_choice == "1m")));
        let one_m = with_options("claude-opus-5-5", json!({"contextWindow": "1m"}));
        assert!(!caps_context_at_200k(&one_m));
        assert_eq!(model_arg(&one_m).as_deref(), Some("claude-opus-5-5[1m]"));
        assert!(!caps_context_at_200k(&with_options(
            "claude-haiku-4-5",
            json!({})
        )));
        let harness = ClaudeHarness::default();
        assert!(!harness.same_runtime(&chosen, &one_m));
        assert!(!harness.reconfigures_in_place(&chosen, &one_m));
        assert!(!harness.reconfigures_in_place(&one_m, &chosen));
        assert!(!harness.same_runtime(&chosen, &unset));
        assert!(harness.same_runtime(&unset, &with_options("claude-opus-5-5", json!({}))));
        let env_of = |r: &RunRequest| {
            let cmd = ClaudeHarness::build_command(std::path::Path::new("claude"), r, false);
            cmd.as_std()
                .get_envs()
                .find(|(k, _)| *k == "CLAUDE_CODE_DISABLE_1M_CONTEXT")
                .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        };
        assert_eq!(env_of(&chosen).as_deref(), Some("1"));
        assert_eq!(env_of(&one_m), None);
        assert_eq!(env_of(&unset), None);
    }

    #[test]
    fn tool_calls_ask_what_the_mode_does_not_cover() {
        use AccessMode::*;
        let bash = json!({"command": "cargo test", "description": "Run tests"});
        let edit = json!({"file_path": "/work/src/lib.rs", "old_string": "a"});
        let notebook = json!({"notebook_path": "/work/a.ipynb"});
        let ask = |tool: &str, input: &Value, access: AccessMode| {
            approval_question(tool, None, None, input, access).map(|q| q.question)
        };
        for tool in ["Bash", "Edit", "WebFetch", "ExitPlanMode", "mcp__x__y"] {
            assert_eq!(ask(tool, &bash, FullAccess), None, "{tool}");
        }
        for tool in EDIT_TOOLS {
            assert_eq!(ask(tool, &edit, AutoAcceptEdits), None, "{tool}");
        }
        assert_eq!(
            ask("Bash", &bash, AutoAcceptEdits).as_deref(),
            Some("Claude wants to run `cargo test`. Allow it?")
        );
        assert_eq!(
            ask("Write", &edit, Supervised).as_deref(),
            Some("Claude wants to modify /work/src/lib.rs. Allow it?")
        );
        assert_eq!(
            ask("NotebookEdit", &notebook, Supervised).as_deref(),
            Some("Claude wants to modify /work/a.ipynb. Allow it?")
        );
        let mcp = approval_question(
            "mcp__linear__search",
            Some("search (linear)"),
            Some("Find the bug"),
            &json!({}),
            Supervised,
        )
        .unwrap();
        assert_eq!(mcp.header, "Approve tool");
        assert_eq!(
            mcp.question,
            "Claude wants to use search (linear) (Find the bug). Allow it?"
        );
        assert_eq!(
            ask("ExitPlanMode", &json!({"plan": "p"}), AutoAcceptEdits).as_deref(),
            Some("Claude wants to start implementing its plan. Allow it?")
        );
        let plan = approval_question("ExitPlanMode", None, None, &json!({}), Supervised).unwrap();
        assert_eq!(plan.options, vec![approval::ALLOW, approval::DENY]);
    }
}

#[cfg(test)]
mod resolution_tests {
    use super::*;

    #[test]
    fn an_npm_shim_resolves_to_the_native_cli_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("claude.cmd");
        std::fs::write(&shim, b"@echo off").unwrap();
        assert_eq!(native_beside_npm_shim(&shim), None);
        let bin = dir
            .path()
            .join("node_modules/@anthropic-ai/claude-code/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude.exe"), b"MZ").unwrap();
        assert_eq!(native_beside_npm_shim(&shim), Some(bin.join("claude.exe")));
        assert_eq!(native_beside_npm_shim(&dir.path().join("claude.exe")), None);
        assert_eq!(native_beside_npm_shim(&dir.path().join("claude")), None);
    }

    #[test]
    fn a_runs_own_config_dir_wins() {
        let mut env = std::collections::BTreeMap::new();
        env.insert("HOME".to_owned(), "/home/cloud".to_owned());
        assert_eq!(config_root(&env), PathBuf::from("/home/cloud/.claude"));
        env.insert("CLAUDE_CONFIG_DIR".to_owned(), "/cfg".to_owned());
        assert_eq!(config_root(&env), PathBuf::from("/cfg"));
    }
}

#[cfg(test)]
mod mcp_injection_tests {
    use super::*;

    #[test]
    fn idle_stops_need_a_cli_that_reports_its_background_work() {
        let v = |text: &str| semver::Version::parse(text).unwrap();
        assert!(reports_background(Some(&v("2.1.312"))));
        assert!(reports_background(Some(&v("2.1.322"))));
        assert!(reports_background(Some(&v("2.2.0"))));
        assert!(!reports_background(Some(&v("2.1.311"))));
        assert!(!reports_background(None));
    }

    fn engine_served() -> zeron_proto::McpServer {
        zeron_proto::McpServer {
            name: "zeron".into(),
            command: "/opt/zeron/zeron-engine".into(),
            args: vec!["mcp-proxy".into()],
            env: [
                (McpServer::CHAT_ID_ENV.to_owned(), "chat-1".to_owned()),
                (McpServer::TOKEN_ENV.to_owned(), "secret-token".to_owned()),
            ]
            .into_iter()
            .collect(),
            http: Some(zeron_proto::McpHttp {
                url: "http://127.0.0.1:4321/mcp".into(),
                headers: [("Authorization".to_owned(), "Bearer secret-token".to_owned())]
                    .into_iter()
                    .collect(),
            }),
        }
    }

    #[test]
    fn an_engine_served_server_is_http_in_a_private_file() {
        let (config, secret) = mcp_servers_config(Some(&engine_served()), &[]).unwrap();
        assert!(secret);
        let parsed: Value = serde_json::from_str(&config).unwrap();
        assert_eq!(parsed["mcpServers"]["zeron"]["type"], "http");
        assert_eq!(parsed["mcpServers"]["zeron"]["url"], "http://127.0.0.1:4321/mcp");
        assert_eq!(
            parsed["mcpServers"]["zeron"]["headers"]["Authorization"],
            "Bearer secret-token"
        );
        assert!(parsed["mcpServers"]["zeron"].get("command").is_none());

        let mut request = access_tests_request();
        request.mcp = Some(engine_served());
        let (cmd, dir) = ClaudeHarness::build_command_with_config(
            std::path::Path::new("claude"),
            &request,
            false,
        );
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args.iter().all(|arg| !arg.contains("secret-token")), "{args:?}");
        let at = args.iter().position(|arg| arg == "--mcp-config").unwrap();
        let path = std::path::PathBuf::from(&args[at + 1]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), config);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            let dir_mode = std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode();
            assert_eq!(dir_mode & 0o777, 0o700);
        }
        drop(dir);
        assert!(!path.exists(), "the config goes with the run");
    }

    #[test]
    fn a_config_whose_private_file_fails_leaves_the_token_off_the_command_line() {
        let plugin = zeron_proto::McpServer {
            name: "plugin".into(),
            command: "/opt/plugin/server".into(),
            args: vec!["--stdio".into()],
            ..Default::default()
        };
        let tokened_plugin = zeron_proto::McpServer {
            name: "tokened".into(),
            command: "/opt/plugin/other".into(),
            env: [(McpServer::TOKEN_ENV.to_owned(), "plugin-secret".to_owned())]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let config = mcp_config_args(Some(&engine_served()), &[plugin, tokened_plugin], |_| {
            Err(std::io::Error::other("no space left on device"))
        });
        assert!(config.dir.is_none());
        assert!(config.zeron_left_out);
        let args: Vec<String> = config
            .args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.iter()
                .all(|arg| !arg.contains("secret-token") && !arg.contains("plugin-secret")),
            "{args:?}"
        );
        assert_eq!(args[0], "--mcp-config");
        let parsed: Value = serde_json::from_str(&args[1]).unwrap();
        let servers = parsed["mcpServers"].as_object().unwrap();
        assert_eq!(servers.keys().collect::<Vec<_>>(), vec!["plugin"]);

        let config = mcp_config_args(Some(&engine_served()), &[], |_| {
            Err(std::io::Error::other("no space left on device"))
        });
        assert!(config.args.is_empty());
        assert!(config.zeron_left_out);
    }

    fn access_tests_request() -> RunRequest {
        RunRequest {
            mcp: None,
            prompt: "hi".into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: serde_json::Map::new(),
            cwd: String::new(),
            sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
            auto_approve: false,
            access: AccessMode::FullAccess,
            plan: false,
            code_mode: false,
            zeron_mcp_only: false,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
            env: Default::default(),
            extra_mcp: Vec::new(),
            system_instructions: None,
            disable_native_subagents: false,
        }
    }

    #[test]
    fn mcp_config_arg_spells_the_server_the_way_the_cli_reads_it() {
        let mcp = zeron_proto::McpServer {
            name: "zeron".into(),
            command: "/opt/zeron/zeron".into(),
            args: vec!["mcp".into()],
            env: [("ZERON_CHAT_ID".to_owned(), "chat-1".to_owned())]
                .into_iter()
                .collect(),
            http: None,
        };
        let parsed: Value = serde_json::from_str(&mcp_config_arg(&mcp)).unwrap();
        assert_eq!(parsed["mcpServers"]["zeron"]["command"], "/opt/zeron/zeron");
        assert_eq!(
            parsed["mcpServers"]["zeron"]["args"],
            serde_json::json!(["mcp"])
        );
        assert_eq!(
            parsed["mcpServers"]["zeron"]["env"]["ZERON_CHAT_ID"],
            "chat-1"
        );
    }
    #[test]
    fn mcp_servers_config_arg_adds_plugin_servers_beside_zeron() {
        let zeron = zeron_proto::McpServer {
            name: "zeron".into(),
            command: "/opt/zeron/zeron".into(),
            args: vec!["mcp".into()],
            env: Default::default(),
            http: None,
        };
        let extra = zeron_proto::McpServer {
            name: "plugin-focus".into(),
            command: "/data/plugins/.loaded/focus/0123/bin/server".into(),
            args: vec!["--stdio".into()],
            env: [("FOCUS".to_owned(), "1".to_owned())].into_iter().collect(),
            http: None,
        };
        assert_eq!(mcp_servers_config_arg(None, &[]), None);
        let both: Value = serde_json::from_str(
            &mcp_servers_config_arg(Some(&zeron), std::slice::from_ref(&extra)).unwrap(),
        )
        .unwrap();
        assert_eq!(both["mcpServers"]["zeron"]["command"], "/opt/zeron/zeron");
        let plugin = &both["mcpServers"]["plugin-focus"];
        assert_eq!(
            plugin["command"],
            "/data/plugins/.loaded/focus/0123/bin/server"
        );
        assert_eq!(plugin["args"], serde_json::json!(["--stdio"]));
        assert_eq!(plugin["env"]["FOCUS"], "1");
        let only: Value =
            serde_json::from_str(&mcp_servers_config_arg(None, &[extra]).unwrap()).unwrap();
        assert!(only["mcpServers"].get("zeron").is_none());
        assert!(only["mcpServers"].get("plugin-focus").is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn uncached_catalog_probes_cli_without_populating_caches() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let count_file = dir.path().join("calls.txt");
        let script = dir.path().join("fake-claude");
        let body = format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo \"2.1.0\"\n  exit 0\nfi\necho 1 >> '{}'\nread -r _line\nprintf '%s\\n' '{{\"type\":\"control_response\",\"response\":{{\"request_id\":\"zeron-command-probe\",\"subtype\":\"success\",\"response\":{{\"models\":[{{\"value\":\"claude-opus-5-5\",\"displayName\":\"Opus 5.5\"}}]}}}}}}'\n",
            count_file.display()
        );
        std::fs::write(&script, body).unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let harness = ClaudeHarness::new().with_executable(&script);
        let first = harness.model_catalog_uncached().await.unwrap();
        assert_eq!(first.source, "live");
        assert!(first.models.iter().any(|m| m.id == "claude-opus-5-5"));
        let second = harness.model_catalog_uncached().await.unwrap();
        assert_eq!(second.source, "live");
        let calls = std::fs::read_to_string(&count_file)
            .unwrap()
            .lines()
            .count();
        assert_eq!(
            calls, 2,
            "uncached discovery must run live probe every time without populating in-memory caches"
        );
    }

    #[tokio::test]
    async fn load_image_blocks_bounds_huge_non_image_and_special_files() {
        let dir = tempfile::tempdir().unwrap();

        let png = dir.path().join("shot.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\npayload").unwrap();

        let huge = dir.path().join("dump.bin");
        let file = std::fs::File::create(&huge).unwrap();
        file.set_len(2 * 1024 * 1024 * 1024).unwrap();
        drop(file);

        let huge_png = dir.path().join("huge.png");
        let file = std::fs::File::create(&huge_png).unwrap();
        file.set_len(MAX_INLINE_IMAGE_BYTES + 1).unwrap();
        drop(file);

        let empty_png = dir.path().join("empty.png");
        std::fs::write(&empty_png, b"").unwrap();

        let mut paths = vec![
            huge.display().to_string(),
            huge_png.display().to_string(),
            empty_png.display().to_string(),
            png.display().to_string(),
        ];

        #[cfg(unix)]
        {
            let zero = dir.path().join("zero.png");
            std::os::unix::fs::symlink("/dev/zero", &zero).unwrap();
            paths.push(zero.display().to_string());
        }

        let blocks = load_image_blocks(&paths).await;
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].media_type, "image/png");
    }
}
