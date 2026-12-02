//! ACP harness: spawns an Agent Client Protocol agent (JSON-RPC 2.0 over
//! stdio, protocol v1) and maps its session updates onto [`AgentEvent`]s.
//!
//! KEPT ONLY for agents built ground-up on ACP: Grok ([`AcpHarness::grok`],
//! `grok agent stdio`), Devin ([`AcpHarness::devin`], `devin acp`) and Hermes
//! ([`AcpHarness::hermes`], `hermes acp`), fx ([`AcpHarness::fx`],
//! `fx acp`) and Antigravity
//! ([`AcpHarness::antigravity`], Google's `agy_acp_server`, installed from its
//! pinned release archive). Pi, Claude, Codex and Cursor use native drivers
//! ([`crate::ClaudeHarness`], [`crate::CodexHarness`], [`crate::CursorHarness`])
//! after adapter-mediated ACP kept manufacturing done-status bugs the native
//! wires don't have (turn-hold bookkeeping vs the CLI's own eager result).
//!
//! - `initialize` (protocolVersion 1, fs/terminal capabilities declined) →
//!   `session/new`, or `session/load` with a fresh-session fallback when
//!   resuming; replayed history during a load is dropped (the doc already
//!   holds it).
//! - `session/prompt` owns the turn: its response's `stopReason` ends the
//!   turn (`cancelled` → Interrupted, `refusal` → Errored, else Completed).
//! - `session/update` notifications normalize per [`normalize::map_update`].
//! - Permission requests auto-accept with the agent's preferred allow option
//!   in full access; an agent that honors other access modes (Antigravity)
//!   is kept in its asking session mode and each permission is decided per
//!   [`permission`]. Question-shaped requests block on the engine's input
//!   bridge.
//! - Steering: agents advertising `_session/steering` get mid-turn injection;
//!   others queue steers and deliver them as the next `session/prompt` at the
//!   turn boundary. The session stays parked between turns while the
//!   steering mailbox lives.
//! - Turn stop ([`crate::TurnControl::stop_turn`]): `session/cancel` settles
//!   the prompt `cancelled`; the agent and its session take the next prompt.
//! - Interrupt: `session/cancel`, escalating SIGTERM → SIGKILL; the stream
//!   always ends with `Done { status: Interrupted }`.

mod antigravity_eligibility;
mod antigravity_paths;
mod ccpa_thoughts;
mod devin_models;
mod hermes_names;
/// How long Hermes's model names may take to read before the list goes
/// out with ids.
const HERMES_NAMING_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
mod normalize;
mod permission;
mod subagent;
mod subagent_devin;
mod system_message;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::process::{ChildStdin, ChildStdout};
use async_trait::async_trait;
use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use zeron_proto::{
    AccessMode, AgentEvent, DoneStatus, HarnessId, Model, ModelOption, ModelOptionChoice,
    ReasoningLevel, RunRequest, SlashCommand, SteeringMode, UserInputAnswer, UserInputQuestion,
};

use crate::jsonrpc::{Incoming, RpcClient};
pub(crate) use crate::process::owned as child;
use crate::process::{Command, Stdio};
use crate::scratch::ScratchDir;
use crate::{
    CancellationToken, Harness, HarnessError, RunControls, Signal, TurnControl, send_signal,
    shutdown_child,
};
use child::Child;
use normalize::{map_update, parse_commands, preferred_allow_option};
use subagent::SubagentTracker;
use subagent_devin::DevinTracker;

const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_MODEL_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(10);
// The one-file server unpacks on launch. A local cold probe took 1.903s, but
// slower disks need substantially more headroom than the generic 10s budget.
const ANTIGRAVITY_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(90);
/// Bound on one session control call (model / config option switch).
const CONTROL_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// `session/load`'s own budget, on top of the handshake's: it replays the
/// whole transcript, which on a long chat takes far longer than the rest of
/// setup. Past it the run errors and keeps the session for the next message:
/// a slow load is no reason to give up the conversation's context.
const SESSION_LOAD_TIMEOUT: Duration = Duration::from_secs(90);
/// A stopped turn normally settles `cancelled` within moments. An agent still
/// holding the prompt past this is wedged on the cancel (a tool that ignores
/// it, a dead model stream): the turn is closed as stopped and the process
/// retired, and the next message restores the session in a fresh one.
const DEFAULT_STOP_TIMEOUT: Duration = Duration::from_secs(12);

/// Per-agent configuration: which binary to spawn and what to tell the picker.
struct AcpAgentSpec {
    id: HarnessId,
    display_name: &'static str,
    /// Binary name searched on PATH (and platform install dirs).
    executable: &'static str,
    /// Env var overriding executable resolution (tests, custom installs).
    env_override: &'static str,
    /// Arguments that put the binary in ACP-serving mode.
    args: &'static [&'static str],
    /// Pinned npm package (`name@version`) installed ONCE into the managed
    /// adapters dir when the binary isn't already present — the launch then
    /// spawns `node <entry>` directly, keeping npm (and every way a user's
    /// npm state can break) out of chat turns. See [`crate::adapter_install`].
    npm_package: Option<&'static str>,
    /// pinned release archive for this platform, installed once into the
    /// managed adapters dir when the binary isn't already present. See
    /// [`crate::archive_install`].
    archive: Option<crate::archive_install::ArchivePin>,
    /// Extra install locations to probe after PATH.
    extra_paths: fn() -> Vec<PathBuf>,
    /// The agent's own CLI binary (`claude`, `codex`, …) — what "installed"
    /// means to the user. Distinct from `executable` where the spawned adapter
    /// wraps the CLI (third-party ACP adapters), and the npx
    /// fallback deliberately doesn't count: npx can fetch an adapter on
    /// demand, but an absent CLI still means no logins/config to drive.
    cli_executable: &'static str,
    /// Extra install locations probed for [`Self::cli_executable`].
    cli_extra_paths: fn() -> Vec<PathBuf>,
    /// Search summary + install hint for the NotInstalled error.
    install_hint: &'static str,
    models: fn() -> Vec<Model>,
    steering_mode: SteeringMode,
    /// Effort ladder surfaced in the picker; applied per session via the
    /// `thought_level` config option (must mirror the registry descriptor).
    reasoning_levels: &'static [ReasoningLevel],
    /// Transform applied to the initial prompt and every steer — Claude's
    /// Ultrathink is a prompt-prefix convention, not an effort flag.
    prompt_transform: fn(Option<ReasoningLevel>, &str) -> String,
    /// Preference-ordered `thought_level` value ids for the run's reasoning
    /// (per-agent clamping, e.g. Claude xhigh→max off the xhigh family). The
    /// first value the agent actually advertises wins.
    effort_values: fn(Option<ReasoningLevel>, Option<&str>) -> Vec<&'static str>,
    /// Levels appended to a DISCOVERED model's non-empty ladder: modes the
    /// wire can't advertise because they aren't `thought_level` values.
    ladder_extras: &'static [ReasoningLevel],
    /// The agent emits `_x.ai/session/prompt_complete` (Grok): treat it as
    /// the AUTHORITATIVE turn end — grok's `session/prompt` RPC can hang
    /// silently after the turn really finished (field reports: total silent
    /// non-response on some machines). The prompt response stays as the
    /// fallback; whichever lands first settles the turn, exactly once.
    prompt_complete_extension: bool,
    /// Bound on prompt-send → FIRST sign of life on the wire. `None`
    /// disables. Grok's healthy runs acknowledge a prompt within
    /// milliseconds (queue bookkeeping precedes any model work), so total
    /// silence past this window is a wedged agent (a stale shared leader,
    /// a dead update check) — surface a visible error chip instead of
    /// indefinite Working.
    prompt_stall: Option<Duration>,
    /// Agent-specific advice appended to the stall error chip: what a wedge
    /// usually means for THIS agent and what the user can check.
    stall_hint: &'static str,
    /// the agent advertises every effort as its own model id (`…-low`,
    /// `…-high`) instead of a `thought_level` option: discovered variants fold
    /// into one row with a ladder, and a run sends the variant for its level.
    effort_in_model_id: bool,
    /// auth method to sign in with when `session/new` answers auth_required —
    /// for agents that expect the client to pick one before the first session.
    auth_method: Option<&'static str>,
    /// folders of `<skill>/SKILL.md` the agent loads itself but never
    /// advertises, listed as slash commands alongside its own.
    skill_dirs: fn() -> Vec<PathBuf>,
    /// advertised commands the picker leaves out.
    hidden_commands: &'static [&'static str],
    /// A prompt cancelled before it produced anything vanishes from the
    /// agent's history (Grok, verified live); preemption re-sends its text.
    drops_unstarted_cancelled_prompt: bool,
    /// The access modes the agent honors. Beyond full access an agent must
    /// have a session mode that asks before acting (see [`ASKING_MODES`]):
    /// one that approves on its own never sends the permission to decide.
    access_modes: &'static [AccessMode],
}

/// Only full access: the agent decides its own approvals.
const FULL_ACCESS_ONLY: &[AccessMode] = &[AccessMode::FullAccess];

fn identity_transform(_reasoning: Option<ReasoningLevel>, text: &str) -> String {
    text.to_owned()
}

/// PATH + login-shell + extra dirs + node-version-manager scan for a binary.
pub(crate) fn find_on_paths(exe: &str, extra: Vec<PathBuf>) -> Option<PathBuf> {
    crate::executable::find_on_paths(exe, extra)
}

/// Generic effort ladder for agents without their own clamping rules.
fn default_effort_values(
    reasoning: Option<ReasoningLevel>,
    _model: Option<&str>,
) -> Vec<&'static str> {
    let Some(level) = reasoning else {
        return Vec::new();
    };
    match level {
        ReasoningLevel::Minimal => vec!["minimal", "low"],
        ReasoningLevel::Low => vec!["low", "minimal"],
        ReasoningLevel::Medium => vec!["medium"],
        ReasoningLevel::High => vec!["high"],
        ReasoningLevel::XHigh => vec!["xhigh", "extra_high", "x-high", "high"],
        ReasoningLevel::Max => vec!["max", "xhigh", "high"],
        ReasoningLevel::Ultra | ReasoningLevel::Ultracode | ReasoningLevel::Ultrathink => {
            vec!["ultra", "max", "high"]
        }
    }
}

/// Devin's `thought_level` also offers `none` ("No Thinking"), which the
/// catalog maps to Zeron's lowest level.
fn devin_effort_values(
    reasoning: Option<ReasoningLevel>,
    model: Option<&str>,
) -> Vec<&'static str> {
    match reasoning {
        Some(ReasoningLevel::Minimal) => vec!["none", "minimal", "low"],
        _ => default_effort_values(reasoning, model),
    }
}

fn grok_install_paths() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = crate::executable::home_dir() {
        dirs.push(home.join(".local").join("bin").join("grok"));
        dirs.push(home.join(".grok").join("bin").join("grok"));
        dirs.push(home.join(".npm-global").join("bin").join("grok"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin/grok"));
    dirs.push(PathBuf::from("/usr/local/bin/grok"));
    dirs
}

/// Whether the agent exits promptly once its stdin closes, which Windows'
/// teardown waits for (see [`crate::shutdown_child`]). Measured against the
/// installed CLIs: Hermes keeps running after EOF, and Grok takes over 2s
/// to go (on SIGTERM it takes a fifth of a second); Devin exits within a
/// quarter second.
fn exits_on_stdin_eof(id: HarnessId) -> bool {
    !matches!(id, HarnessId::Grok | HarnessId::Hermes)
}

fn grok_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Grok,
        display_name: "Grok",
        executable: "grok",
        env_override: "GROK_EXECUTABLE",
        // Flag placement verified against grok 1.0.4: `--no-auto-update` is
        // TOP-LEVEL (before the subcommand) and kills the launch-time update
        // check (a silent multi-second network stall); `--no-leader` lives on
        // the `agent` subcommand and starts a fresh agent even when
        // `[cli] use_leader` is set — leader mode ATTACHES `agent stdio` to a
        // shared process via ~/.grok/leader.sock, so a wedged/stale leader
        // (the user's TUI) reads as total silent non-response in zeron.
        args: &["--no-auto-update", "agent", "--no-leader", "stdio"],
        npm_package: Some("@xai-official/grok@1.0.4"),
        archive: None,
        extra_paths: grok_install_paths,
        cli_executable: "grok",
        cli_extra_paths: grok_install_paths,
        install_hint: "grok (searched PATH, the login shell's PATH, ~/.local/bin, \
             ~/.grok/bin, ~/.npm-global/bin, /opt/homebrew/bin, /usr/local/bin, and \
             fnm/nvm/volta/pnpm/bun install dirs; install with \
             `curl -fsSL https://x.ai/cli/install.sh | bash` or \
             `npm install -g @xai-official/grok`; set GROK_EXECUTABLE to override)",
        models: || {
            vec![Model {
                default: false,
                id: "grok-4.5".into(),
                label: "Grok 4.5".into(),
                provider: None,
                description: Some("xAI's coding model — 500k context".into()),
                reasoning_levels: vec![
                    ReasoningLevel::Low,
                    ReasoningLevel::Medium,
                    ReasoningLevel::High,
                ],
                options: Vec::new(),
            }]
        },
        // No `_session/steering` extension: a steer preempts the generation
        // (waiting out running tools) and continues the turn — immediate.
        steering_mode: SteeringMode::StepBoundary,
        // Grok Build's advertised efforts (default high); applied through the
        // session's `thought_level` config option.
        reasoning_levels: &[
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
        ],
        prompt_transform: identity_transform,
        effort_values: default_effort_values,
        ladder_extras: &[],
        // Verified live (1.0.4): the notification fires with the echoed
        // `_meta.promptId`, just ahead of the RPC response.
        prompt_complete_extension: true,
        prompt_stall: Some(Duration::from_secs(30)),
        stall_hint: "The agent process is likely wedged — a stale shared leader \
             process or a hung startup check; zeron launches it with --no-leader \
             and --no-auto-update to avoid both.",
        effort_in_model_id: false,
        auth_method: None,
        skill_dirs: Vec::new,
        hidden_commands: &[],
        drops_unstarted_cancelled_prompt: true,
        // Grok Build's own Auto permission mode (`_meta.autoMode` on the
        // session, see `with_permission_meta`): its safety classifier lets
        // safe actions through and what it escalates is asked of the person
        // (see `run_initialize_params`). Full access is `_meta.yoloMode`,
        // always-approve. Grok advertises no session mode or config option
        // for either, and without one a session follows the user's own
        // `[ui] permission_mode`, so both are always sent.
        access_modes: &[AccessMode::Auto, AccessMode::FullAccess],
    }
}

fn devin_install_paths() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = crate::executable::home_dir() {
        // The official installer's launcher symlink (the binary lives below
        // ~/.local/share/devin/cli/_versions).
        dirs.push(home.join(".local").join("bin").join("devin"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin/devin"));
    dirs.push(PathBuf::from("/usr/local/bin/devin"));
    dirs
}

fn devin_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Devin,
        display_name: "Devin",
        executable: "devin",
        env_override: "DEVIN_EXECUTABLE",
        args: &["acp"],
        // Native ACP server — no adapter package in between.
        npm_package: None,
        archive: None,
        extra_paths: devin_install_paths,
        cli_executable: "devin",
        cli_extra_paths: devin_install_paths,
        install_hint: "devin (searched PATH, the login shell's PATH, ~/.local/bin, \
             /opt/homebrew/bin, and /usr/local/bin; install with \
             `curl -fsSL https://cli.devin.ai/install.sh | bash` or \
             `brew install --cask devin-cli`, then `devin auth login`; set \
             DEVIN_EXECUTABLE to override)",
        // Fallback metadata only: discovery uses `devin models list`, grouped
        // into one model per family with effort levels (see `devin_models`).
        models: || {
            vec![
                Model {
                    default: false,
                    id: "swe-1-7-medium".into(),
                    label: "SWE-1.7 Medium".into(),
                    provider: None,
                    description: Some("Devin's default coding model".into()),
                    reasoning_levels: Vec::new(),
                    options: Vec::new(),
                },
                Model {
                    default: false,
                    id: "claude-fable-5-1-high".into(),
                    label: "Claude Fable 5.1 High".into(),
                    provider: None,
                    description: Some("Anthropic's frontier model through Devin".into()),
                    reasoning_levels: Vec::new(),
                    options: Vec::new(),
                },
                Model {
                    default: false,
                    id: "adaptive".into(),
                    label: "Adaptive".into(),
                    provider: None,
                    description: Some("Devin picks the model per request".into()),
                    reasoning_levels: Vec::new(),
                    options: Vec::new(),
                },
            ]
        },
        // No `_session/steering` extension: a steer preempts the generation
        // (waiting out running tools) and continues the turn — immediate.
        steering_mode: SteeringMode::StepBoundary,
        // Effort levels are per model (catalog groups, see `devin_models`)
        // and applied through the session's `thought_level` option.
        reasoning_levels: &[],
        prompt_transform: identity_transform,
        effort_values: devin_effort_values,
        ladder_extras: &[],
        prompt_complete_extension: false,
        prompt_stall: None,
        stall_hint: "The agent process is likely wedged.",
        effort_in_model_id: false,
        auth_method: None,
        skill_dirs: Vec::new,
        hidden_commands: &[],
        drops_unstarted_cancelled_prompt: false,
        // Only Devin's `bypass` mode value is known; which of its others
        // asks before every command and edit is not.
        access_modes: FULL_ACCESS_ONLY,
    }
}

/// The spec every registry agent shares: nothing about the agent beyond its
/// id and name, its launch read from its record each time (an update moves
/// it), its models and sign-in from its own handshake.
fn registry_spec(agent: zeron_proto::RegistryAgent, name: &str) -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Registry(agent),
        // (Interned with the agent's id: bounded by the agents ever added.)
        display_name: Box::leak(name.to_owned().into_boxed_str()),
        executable: agent.registry_id(),
        env_override: "",
        args: &[],
        npm_package: None,
        archive: None,
        extra_paths: Vec::new,
        cli_executable: agent.registry_id(),
        cli_extra_paths: Vec::new,
        install_hint: "Add it again from Settings → Providers → Add an agent.",
        models: Vec::new,
        // Steers wait for the turn's end: what an unknown agent does with a
        // cancel mid-turn isn't known.
        steering_mode: SteeringMode::TurnBoundary,
        reasoning_levels: &[],
        prompt_transform: identity_transform,
        effort_values: default_effort_values,
        ladder_extras: &[],
        prompt_complete_extension: false,
        prompt_stall: None,
        stall_hint: "The agent may be waiting on its own sign-in or setup.",
        effort_in_model_id: false,
        auth_method: None,
        skill_dirs: Vec::new,
        hidden_commands: &[],
        drops_unstarted_cancelled_prompt: false,
        access_modes: &[AccessMode::Supervised, AccessMode::FullAccess],
    }
}

fn fx_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Fx,
        display_name: "fx",
        executable: "fx",
        env_override: "FX_EXECUTABLE",
        args: &["acp"],
        npm_package: None,
        archive: None,
        extra_paths: fx_install_paths,
        cli_executable: "fx",
        cli_extra_paths: fx_install_paths,
        install_hint: "Install with `curl -fsSL https://fx.sh/setup.sh | bash`, then configure a provider with `fx`. Set FX_EXECUTABLE for a custom installation.",
        models: Vec::new,
        steering_mode: SteeringMode::TurnBoundary,
        reasoning_levels: &[],
        prompt_transform: identity_transform,
        effort_values: default_effort_values,
        ladder_extras: &[],
        prompt_complete_extension: false,
        prompt_stall: None,
        stall_hint: "Check fx's provider configuration.",
        effort_in_model_id: false,
        auth_method: None,
        skill_dirs: Vec::new,
        hidden_commands: &[],
        drops_unstarted_cancelled_prompt: false,
        access_modes: &[AccessMode::Supervised, AccessMode::FullAccess],
    }
}

fn fx_install_paths() -> Vec<PathBuf> {
    crate::executable::home_dir()
        .map(|home| vec![home.join(".local/bin/fx")])
        .unwrap_or_default()
}

fn hermes_install_paths() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = crate::executable::home_dir() {
        dirs.push(home.join(".local").join("bin").join("hermes"));
        dirs.push(home.join(".hermes").join("bin").join("hermes"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin/hermes"));
    dirs.push(PathBuf::from("/usr/local/bin/hermes"));
    dirs
}

fn hermes_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Hermes,
        display_name: "Hermes",
        executable: "hermes",
        env_override: "HERMES_EXECUTABLE",
        args: &["acp"],
        // Python/uv install — no npm fallback exists.
        npm_package: None,
        archive: None,
        extra_paths: hermes_install_paths,
        cli_executable: "hermes",
        cli_extra_paths: hermes_install_paths,
        install_hint: "hermes (searched PATH, the login shell's PATH, ~/.local/bin, \
             ~/.hermes/bin, /opt/homebrew/bin, /usr/local/bin, and fnm/nvm/volta/pnpm/bun \
             install dirs; install with \
             `curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash`, then \
             `cd ~/.hermes/hermes-agent && uv pip install -e '.[acp]'` for the ACP \
             server; set HERMES_EXECUTABLE to override)",
        // Hermes derives its model list from the providers the user has
        // authenticated (`hermes model`); these are the Nous flagships every
        // portal account gets. Ids the agent doesn't advertise are skipped by
        // the config-option set, falling back to the agent's own default.
        models: || {
            vec![
                Model {
                    default: false,
                    id: "hermes-4-405b".into(),
                    label: "Hermes 4 405B".into(),
                    provider: None,
                    description: Some("Nous Research's hybrid-reasoning flagship".into()),
                    reasoning_levels: Vec::new(),
                    options: Vec::new(),
                },
                Model {
                    default: false,
                    id: "hermes-4-70b".into(),
                    label: "Hermes 4 70B".into(),
                    provider: None,
                    description: Some("Faster Hermes 4 — same post-training, 70B".into()),
                    reasoning_levels: Vec::new(),
                    options: Vec::new(),
                },
            ]
        },
        // No `_session/steering` extension: steers deliver at turn boundaries.
        steering_mode: SteeringMode::TurnBoundary,
        // Hermes exposes no effort config over ACP today (hybrid reasoning is
        // model-internal); revisit when the adapter advertises a ladder.
        reasoning_levels: &[],
        prompt_transform: identity_transform,
        effort_values: default_effort_values,
        ladder_extras: &[],
        prompt_complete_extension: false,
        prompt_stall: None,
        stall_hint: "The agent process is likely wedged.",
        effort_in_model_id: false,
        auth_method: None,
        skill_dirs: Vec::new,
        hidden_commands: &[],
        drops_unstarted_cancelled_prompt: false,
        // Hermes advertises no session mode, and nothing shows it asking
        // before every command and edit.
        access_modes: FULL_ACCESS_ONLY,
    }
}

/// Google's unified Antigravity CLI (`antigravity` / `antigravity.exe`) builds,
/// pinned as an offline/fallback release; `None` on unsupported targets.
fn antigravity_archive() -> Option<crate::archive_install::ArchivePin> {
    let (url, entry, sha512) = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.15-5514532022517760/darwin-arm/cli_mac_arm64.tar.gz",
            "antigravity",
            "b03a841eb3a29be918a66960b775f68ed4f3bcc02f33962131bbbc26c46ea983ceac6c832ad46efd11d73d9a2cb97df4ab24d4bc92ee47d3d5ece7b8d8b61235",
        )
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.15-5514532022517760/darwin-x64/cli_mac_x64.tar.gz",
            "antigravity",
            "2276e0f189a917e7eaa4b00ece59fe6a1062914472e13247f402b56fe26c9afacd0af494476e31a5610fb0b273400ca4013f273d56d69c6fdd7e2d0ec933f596",
        )
    } else if cfg!(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_env = "musl"
    )) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.15-5514532022517760/linux-x64-musl/cli_linux_x64_musl.tar.gz",
            "antigravity",
            "1b90904a8ae77e4d19914bdd6277baf071405d879b0c29cbcb6a59a95f7f18830a03e37aa43fb7d59eee4c34dbb9f45acf718f0288f866ffdf11a4de1498cae5",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.15-5514532022517760/linux-x64/cli_linux_x64.tar.gz",
            "antigravity",
            "af3f0be58b8475940d79f9abea19e762ecc3d265ea9f56cff8dd805e27ba299b44a305a79504a7ffe6ebdfa29a294c56edc4caed1875990bfaf2fef1508ec8b0",
        )
    } else if cfg!(all(
        target_os = "linux",
        target_arch = "aarch64",
        target_env = "musl"
    )) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.15-5514532022517760/linux-arm-musl/cli_linux_arm64_musl.tar.gz",
            "antigravity",
            "07cf3940e3e7052f7e58f80e0fc2e3c17f7f32aa3ddbd987447001abec89ed5f2117c5577400d7db1c6b1841948b94c86fadf3823eea4b00488c3fa066598ea7",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.15-5514532022517760/linux-arm/cli_linux_arm64.tar.gz",
            "antigravity",
            "d64ad759781b50dfacfa7d9826c0ad469959d01bdf5a170acd4c83472eba31c677baf0052ac8ab48eef40f0d3f0e26057e752aabd24331c79f4c881d4b872125",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.15-5514532022517760/windows-x64/cli_windows_x64.exe",
            "antigravity.exe",
            "f9b9d4ffe050c9b909df2afffc5dcca834cd97ed18c1a4cc1b686244c24cf53fd44b45c34c99c25b9892cb8057cbf35a27a376db0a62a5222e1cbf9e8e0bb47e",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.15-5514532022517760/windows-arm/cli_windows_arm64.exe",
            "antigravity.exe",
            "1be97ba06c66176bae16c9034ac0f813df495232084c40df0c76460f947b58ed688019593dfb430f2256acf544f233055a3390b3e9043fadffc9ff7b46a9660a",
        )
    } else {
        return None;
    };
    Some(crate::archive_install::ArchivePin {
        name: "antigravity-acp",
        version: "1.5.15",
        url,
        entry,
        sha512,
    })
}

/// Legacy standalone `agy_acp_server` 1.5.0 pin, kept trusted so existing
/// installs keep launching until updated and are pruned once superseded.
fn antigravity_legacy_1_5_0_archive() -> Option<crate::archive_install::ArchivePin> {
    let (url, entry, sha512) = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/macos/agy-acp-server-1.5.0-darwin-arm64.zip",
            "agy_acp_server.par",
            "141f73cff7085b4ab6d3cc6e148a85dcb1add045d6d57e53c8e5e36d1d406cde392ceb3dce9e5520c54c741e107bdbf76cc7df9ef8628bb05225cb8b5c85b844",
        )
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/macos/agy-acp-server-1.5.0-darwin-x86_64.zip",
            "agy_acp_server.par",
            "0459ec0772efcdfd0ab6a209dca0d57c2120d56535b8a6f265acf6c578b96ebbeb6bd9d793dfc021a04936733bf31207c70bbce7e55875e133b28f9f6aa5eabe",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-1.5.0-linux-x86_64.zip",
            "agy_acp_server.par",
            "5dad51168529f6920e28bcb3af284f2c8bdbafd9d0d7062b186793e39ff6e3b3457a49ed10774661380559610771ed24b4ed33098c2e166254c64fccaa3e0d30",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-1.5.0-linux-arm64.zip",
            "agy_acp_server.par",
            "891fa17158127bad56addb5e398c364eb0de4cf31f6a2a35cac991a9f32ab03726200d08abf299643b1c41ed61232ea027888f0c2aed1cbeb2d3a2ae1e13b840",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/windows/agy-acp-server-1.5.0-windows-x86_64.zip",
            "agy_acp_server.exe",
            "a583af1f539ea51ed6ae7861a8821ae9176211048e49da714abb8c540e785c2e3fdb41c71bc95ba7f09b569d10e2aea367fa206ed0cfdb5af419b2f430e5f0ad",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/windows/agy-acp-server-1.5.0-windows-arm64.zip",
            "agy_acp_server.exe",
            "779c450461532a860c2021bcc6d9b286cf6a7047dc5d4bc69801314e07dfa57e8d2d179b36dac742dc5ca93dc424f829abf81b5b2f767c58dc3cfcd08aaba3d7",
        )
    } else {
        return None;
    };
    Some(crate::archive_install::ArchivePin {
        name: "antigravity-acp",
        version: "1.5.0",
        url,
        entry,
        sha512,
    })
}

/// Legacy standalone `agy_acp_server` 1.2.1 pin, kept trusted for upgrades/pruning.
fn antigravity_previous_archive() -> Option<crate::archive_install::ArchivePin> {
    let (url, entry, sha512) = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/macos/agy-acp-server-1.2.1-darwin-arm64.zip",
            "agy_acp_server.par",
            "c0049b1f423ffdf0e6a79a6caa104a27b6368522b1eb2c67d9eeed1424af2a07898a66b475b0824a734a0bdd01264473a7d67d1550357a8607fb136507b0afae",
        )
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/macos/agy-acp-server-1.2.1-darwin-x86_64.zip",
            "agy_acp_server.par",
            "790541c7e7bbbac1cb15bb4a77b02c53f30c997090487fbf42df16846e2e5d8d4f1cec92038d88956fbec33331ebacefe8faf974aad0690aadc2332215712ff2",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-1.2.1-linux-x86_64.zip",
            "agy_acp_server.par",
            "dd9b778479dbfc753661d63ff66a3235e7249e8451af12adc11d26509172de1ff50452c3af57684009bb944314bd587b2be200bab17df743a2706ce4067d6731",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-1.2.1-linux-arm64.zip",
            "agy_acp_server.par",
            "d907f928609ff2232bfeeec9177fe925d3e02e1773295cfb30097e5c4e134758021bff916ba5ae2e2e2ff81d374564349f268f92a4577bc88370537011473e29",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/windows/agy-acp-server-1.2.1-windows-x86_64.zip",
            "agy_acp_server.exe",
            "515c0af1d00164ca3a608f4ef04caa4ef8045ffa94a3ef2405c9b43c87c7a74c9f71a232c81917353dc3f2d49b69230f935d2ebfa28f7ee021b5aa088f3fa554",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/windows/agy-acp-server-1.2.1-windows-arm64.zip",
            "agy_acp_server.exe",
            "ae3f4c2d2255c03d4d9548e10a760a107c41c99e4c6c710bd82758791e4fd497b75bdef0cd2cfd7fdff1a5bb2fee7afd81f5d043da92ab52dce5505dd2aa58b3",
        )
    } else {
        return None;
    };
    Some(crate::archive_install::ArchivePin {
        name: "antigravity-acp",
        version: "1.2.1",
        url,
        entry,
        sha512,
    })
}

fn antigravity_legacy_archive() -> Option<crate::archive_install::ArchivePin> {
    let (url, entry, sha512) = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/macos/agy-acp-server-agy_acp_server_1.1.1-darwin-arm64.zip",
            "agy_acp_server.par",
            "82576ba00164331daeba798db43f9e7c9097b76f0cd536cc07956f976e0132e3500f51b28288f07bdb5a3f90f9702dabc20ca0627edb25aa7e8e50f9fac29b8a",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-agy_acp_server_1.1.1-linux-x86_64.zip",
            "agy_acp_server.par",
            "bccda188b2903d3ff7a56691064fc8698f76d7bc2bb0f24e99bb5f8cda02c77f77629edc5dba640d6e713edf8e6576dfa38e88fb532752a53e26710934b5e4f0",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-agy_acp_server_1.1.1-linux-arm64.zip",
            "agy_acp_server.par",
            "f895b4ade624e25f9765c90df66f3a864b19b2d1f2bde2fc485de6b6782ce30be458abed2da587d7cdd2272ea0812a8452639682c6318127e4fe0b4b8fc62dcf",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/windows/agy-acp-server-agy_acp_server_1.1.1-windows-x86_64.zip",
            "agy_acp_server.exe",
            "5f1c7ad17a3f3a877552bcb9c75da7c53d05417916728a3436962d81a136bb136e9d9e35a880c9c8ca4db0fcbab9c76e959b26965c5ce6e16ebdea51e4ea28b5",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/windows/agy-acp-server-agy_acp_server_1.1.1-windows-arm64.zip",
            "agy_acp_server.exe",
            "5ac47faa3d74a447f8c2b0aa6d174360c2fd08d0009368c2eff97ed8f24d0fedc6b798e5709e91d18ab756af9b06657dd9d90103cd37c67392afb94229fcc536",
        )
    } else {
        return None;
    };
    Some(crate::archive_install::ArchivePin {
        name: "antigravity-acp",
        version: "1.1.1",
        url,
        entry,
        sha512,
    })
}

const ANTIGRAVITY_ARCHIVE_NAME: &str = "antigravity-acp";

/// Google's unified Antigravity CLI release manifest endpoint, serving
/// `<target>.json` (`{ version, url, sha512 }`) per platform.
pub const ANTIGRAVITY_MANIFEST_BASE_URL: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";

/// install marker for a release proven by google's code signature, which has
/// no digest in zeron's source to record instead.
const ANTIGRAVITY_SIGNED_MARKER: &str = "google-code-signature";

/// install marker prefix for a Google-hosted unified CLI release verified by
/// its manifest SHA-512 digest on platforms without OS code-signature verification.
const ANTIGRAVITY_SHA512_MARKER_PREFIX: &str = "manifest-sha512:";

/// Legacy install marker prefix kept trusted for pre-unified-CLI Linux installs.
const ANTIGRAVITY_SHA256_MARKER_PREFIX: &str = "registry-sha256:";

fn is_sha512_hex(value: &str) -> bool {
    value.len() == 128 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_trusted_sha512_marker(marker: &str) -> bool {
    !crate::code_signature::SUPPORTED
        && marker
            .strip_prefix(ANTIGRAVITY_SHA512_MARKER_PREFIX)
            .is_some_and(|digest| {
                digest.len() == 128
                    && digest
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            })
}

fn is_trusted_sha256_marker(marker: &str) -> bool {
    !crate::code_signature::SUPPORTED
        && marker
            .strip_prefix(ANTIGRAVITY_SHA256_MARKER_PREFIX)
            .is_some_and(|digest| {
                digest.len() == 64
                    && digest
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            })
}

fn antigravity_entry() -> &'static str {
    if cfg!(windows) {
        "antigravity.exe"
    } else {
        "antigravity"
    }
}

fn antigravity_legacy_entry() -> &'static str {
    if cfg!(windows) {
        "agy_acp_server.exe"
    } else {
        "agy_acp_server.par"
    }
}

/// Whether `executable` is Google's unified Antigravity CLI (`antigravity`,
/// `agy`, or `cli_*`) rather than the legacy standalone `agy_acp_server`.
pub fn is_unified_antigravity_cli(executable: &Path) -> bool {
    let Some(name) = executable.to_str().and_then(|s| s.rsplit(['/', '\\']).next()) else {
        return false;
    };
    let stem = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
        .unwrap_or(name)
        .to_ascii_lowercase();
    matches!(stem.as_str(), "antigravity" | "agy") || stem.starts_with("cli_")
}

fn antigravity_manifest_target() -> Option<&'static str> {
    Some(if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "darwin_arm64"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "darwin_amd64"
    } else if cfg!(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_env = "musl"
    )) {
        "linux_amd64_musl"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux_amd64"
    } else if cfg!(all(
        target_os = "linux",
        target_arch = "aarch64",
        target_env = "musl"
    )) {
        "linux_arm64_musl"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux_arm64"
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "windows_amd64"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "windows_arm64"
    } else {
        return None;
    })
}

/// completed installs whose marker proves their origin: a digest pinned by
/// this or an earlier build, google's verified code signature (macOS/Windows),
/// or the manifest's verified SHA-512 (or legacy SHA-256) digest (Linux).
fn trusted_antigravity_installs() -> Vec<(semver::Version, PathBuf)> {
    let pins: Vec<_> = [
        antigravity_archive(),
        antigravity_legacy_1_5_0_archive(),
        antigravity_previous_archive(),
        antigravity_legacy_archive(),
    ]
    .into_iter()
    .flatten()
    .collect();
    crate::archive_install::installed_versions(ANTIGRAVITY_ARCHIVE_NAME)
        .into_iter()
        .filter_map(|(version, marker)| {
            let parsed = semver::Version::parse(&version).ok()?;
            let trusted = pins
                .iter()
                .any(|pin| pin.version == version && pin.sha512 == marker)
                || (crate::code_signature::SUPPORTED && marker == ANTIGRAVITY_SIGNED_MARKER)
                || is_trusted_sha512_marker(&marker)
                || is_trusted_sha256_marker(&marker);
            if !trusted {
                return None;
            }
            [antigravity_entry(), antigravity_legacy_entry()]
                .into_iter()
                .find_map(|entry| {
                    crate::archive_install::installed_entry_with_marker(
                        ANTIGRAVITY_ARCHIVE_NAME,
                        &version,
                        entry,
                        &marker,
                    )
                })
                .map(|entry| (parsed, entry))
        })
        .collect()
}

fn newest_antigravity_install() -> Option<(semver::Version, PathBuf)> {
    trusted_antigravity_installs()
        .into_iter()
        .max_by(|(left, _), (right, _)| left.cmp(right))
}

/// whether `executable` is the server zeron installed and may replace.
pub fn is_managed_antigravity_server(executable: &Path) -> bool {
    newest_antigravity_install().is_some_and(|(_, entry)| entry == executable)
}

/// the manifest's current release for this platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityRelease {
    pub version: String,
    /// `None` when the manifest has no usable google-hosted artifact here.
    archive_url: Option<String>,
    /// lowercase hex SHA-512 published by Google's CLI manifest for `archive_url`.
    sha512: Option<String>,
}

impl AntigravityRelease {
    /// whether zeron can prove this release's origin before installing it.
    pub fn installable(&self) -> bool {
        antigravity_archive().is_some_and(|pin| pin.version == self.version)
            || (self.archive_url.is_some()
                && (crate::code_signature::SUPPORTED || self.sha512.is_some()))
    }
}

pub fn antigravity_release(manifest: &Value) -> Option<AntigravityRelease> {
    let version = manifest.get("version")?.as_str()?.trim();
    semver::Version::parse(version).ok()?;
    let archive_url = manifest
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| is_google_release_url(url))
        .map(str::to_owned);
    let sha512 = archive_url.as_ref().and_then(|_| {
        manifest
            .get("sha512")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|digest| is_sha512_hex(digest))
            .map(str::to_ascii_lowercase)
    });
    Some(AntigravityRelease {
        version: version.to_owned(),
        archive_url,
        sha512,
    })
}

/// fetch the current Antigravity CLI release manifest for this platform.
pub async fn fetch_antigravity_release(
    client: &reqwest::Client,
) -> Result<AntigravityRelease, String> {
    let Some(target) = antigravity_manifest_target() else {
        return Err("Antigravity CLI has no release manifest for this platform".into());
    };
    let url = format!("{ANTIGRAVITY_MANIFEST_BASE_URL}/{target}.json");
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|error| format!("Antigravity release check failed: {error}"))?
        .error_for_status()
        .map_err(|error| format!("Antigravity release check failed: {error}"))?;
    let json: Value = response
        .json()
        .await
        .map_err(|error| format!("Antigravity release response was invalid: {error}"))?;
    antigravity_release(&json)
        .ok_or_else(|| "Antigravity release response contained no valid version".into())
}

fn is_google_release_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        if url.scheme() != "https"
            || url.host_str() != Some("storage.googleapis.com")
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return false;
        }
        let Some(rest) = url.path().strip_prefix("/antigravity-public/antigravity-cli/") else {
            return false;
        };
        let parts: Vec<&str> = rest.split('/').collect();
        if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
            return false;
        }
        let file = parts[2];
        let expected_ext = if cfg!(windows) { ".exe" } else { ".tar.gz" };
        file.starts_with("cli_") && file.ends_with(expected_ext)
    })
}

/// install `release` beside earlier ones; launches switch to it once complete.
pub async fn install_antigravity_release(
    release: &AntigravityRelease,
) -> Result<PathBuf, HarnessError> {
    if let Some(pin) = antigravity_archive().filter(|pin| pin.version == release.version) {
        return crate::archive_install::ensure_installed(pin, "Antigravity").await;
    }
    let url = release.archive_url.as_deref().ok_or_else(|| {
        HarnessError::Install(format!(
            "Google's Antigravity manifest lists no valid {} download for this platform",
            release.version
        ))
    })?;
    let marker = if crate::code_signature::SUPPORTED {
        ANTIGRAVITY_SIGNED_MARKER.to_owned()
    } else {
        let Some(sha512) = release.sha512.as_deref() else {
            return Err(HarnessError::Install(format!(
                "Google's Antigravity manifest lists no SHA-512 checksum for {} on this platform",
                release.version
            )));
        };
        format!("{ANTIGRAVITY_SHA512_MARKER_PREFIX}{sha512}")
    };
    let verified = crate::archive_install::VerifiedRelease {
        name: ANTIGRAVITY_ARCHIVE_NAME,
        version: &release.version,
        url,
        entry: antigravity_entry(),
        sha512: release.sha512.as_deref(),
        sha256: None,
        marker: &marker,
    };
    let expected = release.version.clone();
    crate::archive_install::install_verified(&verified, "Antigravity", |dir| async move {
        if crate::code_signature::SUPPORTED {
            crate::code_signature::verify_google_signed(&dir).await?;
        }
        // a signature or manifest digest proves what was fetched, not that it
        // is the release the manifest named; the install directory, and so
        // launch order, is keyed by that name.
        confirm_reported_version(&dir.join(antigravity_entry()), &expected).await
    })
    .await
}

const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(60);

async fn confirm_reported_version(server: &Path, expected: &str) -> Result<(), HarnessError> {
    let mut command = Command::new(server);
    command
        .arg("--version")
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(VERSION_PROBE_TIMEOUT, command.output())
        .await
        .map_err(|_| {
            HarnessError::Install(format!(
                "the downloaded Antigravity binary did not report its version within {}s",
                VERSION_PROBE_TIMEOUT.as_secs()
            ))
        })??;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    match antigravity_build_version(&text) {
        Some(reported) if reported == expected => Ok(()),
        Some(reported) => Err(HarnessError::Install(format!(
            "Google's Antigravity manifest lists {expected}, but its download contains {reported}"
        ))),
        None => Err(HarnessError::Install(format!(
            "the downloaded Antigravity {expected} binary reported no build label"
        ))),
    }
}

/// the release version from `--version` output: either the legacy
/// `agy_acp_server` `Build label:` line (ignoring branch revisions) or the
/// unified `antigravity` CLI's standalone semver line (e.g. `1.5.15`).
pub fn antigravity_build_version(output: &str) -> Option<String> {
    if let Some(version) = output
        .lines()
        .find_map(|line| line.trim().strip_prefix("Build label: "))
        // 1.1.1 prefixed its label with the target name; 1.2.1 dropped it.
        .map(|label| label.trim_start_matches("agy_acp_server_"))
        .filter(|version| semver::Version::parse(version).is_ok())
    {
        return Some(version.to_owned());
    }
    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .find(|line| semver::Version::parse(line).is_ok())
        .map(str::to_owned)
}

/// remove trusted installs older than the one launches resolve to. a version
/// still running (in any process, including another zeron) is kept, and on
/// failure to inspect processes nothing is removed.
pub fn prune_superseded_antigravity_installs() {
    let Some((newest, _)) = newest_antigravity_install() else {
        return;
    };
    let Some(adapters) = crate::adapter_install::adapters_root() else {
        return;
    };
    let Some(running) = running_command_lines() else {
        return;
    };
    for (version, entry) in trusted_antigravity_installs() {
        let Some(dir) = entry.parent().filter(|_| version < newest) else {
            continue;
        };
        let prefixes = install_path_prefixes(dir);
        if running.iter().any(|line| {
            let line = comparable_path(line);
            prefixes.iter().any(|prefix| line.contains(prefix))
        }) {
            continue;
        }
        // windows also refuses to rename a directory holding a running
        // image, which covers processes the scan could not open.
        let trash = adapters.join(format!(
            ".trash-{ANTIGRAVITY_ARCHIVE_NAME}-{version}-{}",
            std::process::id()
        ));
        if std::fs::rename(dir, &trash).is_ok()
            && let Err(error) = std::fs::remove_dir_all(&trash)
        {
            tracing::warn!(%error, %version, "could not remove a superseded Antigravity server");
        }
    }
}

#[cfg(unix)]
pub(crate) fn running_command_lines() -> Option<Vec<String>> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-axww", "-o", "command="])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    Some(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::to_owned)
            .collect(),
    )
}

/// the image path of every process this user can inspect.
#[cfg(windows)]
pub(crate) fn running_command_lines() -> Option<Vec<String>> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    // SAFETY: the snapshot and every process handle are closed below.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut images = Vec::new();
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
            if !process.is_null() {
                let mut path = [0u16; 32_768];
                let mut length = path.len() as u32;
                if QueryFullProcessImageNameW(
                    process,
                    PROCESS_NAME_WIN32,
                    path.as_mut_ptr(),
                    &mut length,
                ) != 0
                {
                    images.push(String::from_utf16_lossy(&path[..length as usize]));
                }
                CloseHandle(process);
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        Some(images)
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn running_command_lines() -> Option<Vec<String>> {
    None
}

/// how a process may name files under `dir`: as zeron spawned it, and in its
/// canonical form, which windows reports for images even when the adapters
/// directory was reached through an 8.3 short name such as `RUNNER~1`.
fn install_path_prefixes(dir: &Path) -> Vec<String> {
    let with_separator = |path: &Path| {
        let path = path.display().to_string();
        let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
        comparable_path(&format!("{path}{}", std::path::MAIN_SEPARATOR))
    };
    let mut prefixes = vec![with_separator(dir)];
    if let Ok(canonical) = std::fs::canonicalize(dir) {
        prefixes.push(with_separator(&canonical));
    }
    prefixes.dedup();
    prefixes
}

/// windows paths compare case-insensitively.
fn comparable_path(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_owned()
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AntigravityInstallTarget {
    Registry(AntigravityRelease),
    Fallback(crate::archive_install::ArchivePin),
}

fn select_antigravity_install_target(
    registry_release: Option<AntigravityRelease>,
    fallback: Option<crate::archive_install::ArchivePin>,
) -> Option<AntigravityInstallTarget> {
    if let Some(release) = registry_release.filter(AntigravityRelease::installable) {
        let newer_or_equal = fallback.as_ref().is_none_or(|pin| {
            match (
                semver::Version::parse(&release.version),
                semver::Version::parse(pin.version),
            ) {
                (Ok(reg), Ok(pinned)) => reg >= pinned,
                _ => false,
            }
        });
        if newer_or_equal {
            return Some(AntigravityInstallTarget::Registry(release));
        }
    }
    fallback.map(AntigravityInstallTarget::Fallback)
}

/// Whether the listing device supports Zeron's managed Antigravity archive install.
pub fn can_install(harness: HarnessId) -> bool {
    harness == HarnessId::Antigravity && antigravity_manifest_target().is_some()
}

/// Only an explicit Settings action may call this installer.
pub async fn install_harness(harness: HarnessId) -> Result<(), HarnessError> {
    if harness != HarnessId::Antigravity || antigravity_manifest_target().is_none() {
        return Err(HarnessError::NotInstalled(
            "Set ANTIGRAVITY_ACP_EXECUTABLE to an installed Antigravity binary".into(),
        ));
    }
    let registry_release = match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(20))
        .build()
    {
        Ok(client) => match fetch_antigravity_release(&client).await {
            Ok(release) => Some(release),
            Err(error) => {
                tracing::warn!(
                    %error,
                    "Antigravity manifest lookup failed during install; falling back to bundled release"
                );
                None
            }
        },
        Err(error) => {
            tracing::warn!(
                %error,
                "could not build HTTP client for Antigravity manifest lookup; falling back to bundled release"
            );
            None
        }
    };
    match select_antigravity_install_target(registry_release, antigravity_archive()) {
        Some(AntigravityInstallTarget::Registry(release)) => {
            install_antigravity_release(&release).await?;
            Ok(())
        }
        Some(AntigravityInstallTarget::Fallback(pin)) => {
            crate::archive_install::ensure_installed(pin, "Antigravity").await?;
            Ok(())
        }
        None => Err(HarnessError::NotInstalled(
            "Set ANTIGRAVITY_ACP_EXECUTABLE to an installed Antigravity binary".into(),
        )),
    }
}

/// User-global skill folders the server loads (`resolve_skills_paths`).
/// Shared discovery adds project `.gemini/skills` and `.agents/skills` using
/// the selected session's cwd.
pub(crate) fn antigravity_skill_dirs() -> Vec<PathBuf> {
    antigravity_paths::home()
        .map(|home| {
            vec![
                home.join("config").join("skills"),
                home.join("antigravity-cli").join("skills"),
            ]
        })
        .unwrap_or_default()
}

/// the pinned server keeps accepting `vertex-ai` for the method its
/// `initialize` advertises as `agent-platform`, so a settings file saved under
/// the old name still has to resolve.
const ANTIGRAVITY_AUTH_ALIASES: &[(&str, &str)] = &[("vertex-ai", "agent-platform")];

struct ConfiguredAuthMethod {
    /// what the settings file holds, so an error names what the user wrote.
    configured: String,
    /// the id `initialize` advertises for it.
    canonical: String,
}

impl ConfiguredAuthMethod {
    fn new(configured: String) -> Self {
        let canonical = ANTIGRAVITY_AUTH_ALIASES
            .iter()
            .find(|(alias, _)| *alias == configured)
            .map_or(configured.as_str(), |(_, canonical)| canonical)
            .to_owned();
        Self {
            configured,
            canonical,
        }
    }
}

#[derive(serde::Deserialize)]
struct AntigravitySettings {
    #[serde(default)]
    auth: Option<AntigravityAuthSettings>,
}

#[derive(serde::Deserialize)]
struct AntigravityAuthSettings {
    #[serde(default, rename = "type")]
    method: Option<String>,
}

fn configured_auth_method_in(path: &Path) -> Result<Option<ConfiguredAuthMethod>, HarnessError> {
    let settings = match std::fs::read_to_string(path) {
        Ok(settings) => settings,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(HarnessError::Protocol(format!(
                "could not read Antigravity auth settings at {}: {error}",
                path.display()
            )));
        }
    };
    let settings: AntigravitySettings = deser_hjson::from_str(&settings).map_err(|error| {
        HarnessError::Protocol(format!(
            "could not parse Antigravity auth settings at {}: {error}",
            path.display()
        ))
    })?;
    Ok(settings
        .auth
        .and_then(|auth| auth.method)
        .filter(|method| !method.is_empty())
        .map(ConfiguredAuthMethod::new))
}

/// Antigravity's `GEMINI_HOME`, resolved exactly as a launch resolves it —
/// the directory whose `antigravity-acp/` holds its settings and tokens.
pub fn antigravity_home() -> Result<PathBuf, HarnessError> {
    antigravity_paths::home()
}

/// The Antigravity home a sign-in signs in to, whose settings name its method:
/// `env`'s `GEMINI_HOME` (the last one, as the child sees it) — a home of its
/// own, a throwaway one, never takes this computer's choice — else `live`.
fn signs_in_to(env: &[(String, std::ffi::OsString)], live: Option<&Path>) -> Option<PathBuf> {
    env.iter()
        .rev()
        .find(|(key, _)| key == "GEMINI_HOME")
        .map(|(_, home)| PathBuf::from(home))
        .or_else(|| live.map(Path::to_path_buf))
}

/// Value set on `SSH_CONNECTION` so older unified Antigravity CLI builds store
/// and read OAuth tokens from `<gemini-dir>/antigravity-acp/antigravity-oauth-token`
/// instead of the OS keyring.
pub const ANTIGRAVITY_SSH_FILE_STORAGE_VALUE: &str = "127.0.0.1 0 127.0.0.1 0";

/// Environment variables that force Google's unified Antigravity CLI to store
/// and read OAuth tokens in `<gemini-dir>/antigravity-acp/antigravity-oauth-token`
/// instead of the OS keyring (`AGY_CLI_FORCE_FILE_TOKEN_STORAGE` since 1.5.16+,
/// `SSH_CONNECTION` for earlier builds).
pub const ANTIGRAVITY_FILE_STORAGE_ENV: &[(&str, &str)] = &[
    ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1"),
    ("SSH_CONNECTION", ANTIGRAVITY_SSH_FILE_STORAGE_VALUE),
];

/// The Google OAuth token file Google's unified Antigravity CLI keeps under
/// `home` when using file-backed credential storage.
pub fn antigravity_oauth_token_file(home: &Path) -> PathBuf {
    home.join("antigravity-acp").join("antigravity-oauth-token")
}

/// The legacy Google login file (`acp_token.json`) written by older
/// `agy_acp_server` builds (`AGY_ACP_FORCE_FILE_STORAGE`).
pub fn antigravity_token_file(home: &Path) -> PathBuf {
    home.join("antigravity-acp").join("acp_token.json")
}

fn json_has_nonempty_str(value: &Value, pointer: &str) -> bool {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
}

/// Whether Zeron's Antigravity runs read their login from `home`'s token file
/// rather than the Keychain: once either `antigravity-oauth-token` or legacy
/// `acp_token.json` holds a Google login (a refresh token), as a sign-in
/// through Zeron leaves it. Without one the CLI keeps its own default, so a
/// Keychain login made elsewhere still runs.
pub fn antigravity_reads_token_file(home: &Path) -> bool {
    let has_unified = std::fs::read(antigravity_oauth_token_file(home))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|doc| json_has_nonempty_str(&doc, "/token/refresh_token"));
    if has_unified {
        return true;
    }
    std::fs::read(antigravity_token_file(home))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|token| json_has_nonempty_str(&token, "/refresh_token"))
}

/// Zero-friction migration from legacy `acp_token.json` to the unified CLI's
/// `antigravity-oauth-token`. If `antigravity-oauth-token` does not yet hold
/// a token and `acp_token.json` carries a non-empty `refresh_token`, writes a
/// valid `consumer` OAuth token file with an expired placeholder access token
/// so the unified CLI auto-refreshes it on first boot without re-login.
pub fn ensure_antigravity_oauth_token(home: &Path) {
    let dest = antigravity_oauth_token_file(home);
    let already_populated = std::fs::read(&dest)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|doc| {
            json_has_nonempty_str(&doc, "/token/refresh_token")
                || json_has_nonempty_str(&doc, "/token/access_token")
        });
    if already_populated {
        return;
    }
    let Ok(bytes) = std::fs::read(antigravity_token_file(home)) else {
        return;
    };
    let Ok(legacy) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    let Some(refresh_token) = legacy
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let migrated = json!({
        "token": {
            "access_token": "expired",
            "token_type": "Bearer",
            "refresh_token": refresh_token,
            "expiry": "2020-01-01T00:00:00Z"
        },
        "auth_method": "consumer"
    });
    let Ok(payload) = serde_json::to_vec(&migrated) else {
        return;
    };
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = dest.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    if write_private_file(&tmp, &payload).is_ok() {
        if std::fs::rename(&tmp, &dest).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

fn write_private_file(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(contents)?;
    file.flush()
}

/// The auth method Antigravity's server saved in `settings.json` (it records
/// every successful `authenticate`), canonicalized the way sign-in reads it.
/// `None` when nothing is saved or the file can't be read.
pub fn antigravity_saved_auth_method(home: &Path) -> Option<String> {
    configured_auth_method_in(&home.join("antigravity-acp").join("settings.json"))
        .ok()
        .flatten()
        .map(|method| method.canonical)
}

/// Whether Antigravity's local conversation SQLite DB currently records an
/// active (`PENDING` = 1 or `RUNNING` = 2) background task step (such as a
/// `schedule` timer/cron or background command, all of which populate
/// `task_details` and emit no open ACP `tool_call` frame while sleeping).
///
/// Checked only on the rare occasion that Antigravity's prompt-stall deadline
/// elapses with zero wire or CCPA activity; missing DBs or schema differences
/// fail closed (`false`) so genuinely wedged runs still settle.
async fn antigravity_has_active_background_task(
    run_env: &std::collections::BTreeMap<String, String>,
    session_id: &str,
) -> bool {
    if session_id.is_empty()
        || session_id.contains('/')
        || session_id.contains('\\')
        || session_id.contains("..")
    {
        return false;
    }
    let home = run_env
        .get("GEMINI_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| antigravity_home().ok());
    let Some(home) = home else {
        return false;
    };
    let db_path = home
        .join("antigravity-acp")
        .join("conversations")
        .join(format!("{session_id}.db"));
    tokio::task::spawn_blocking(move || antigravity_db_has_active_background_task(&db_path))
        .await
        .unwrap_or(false)
}

fn antigravity_db_has_active_background_task(db_path: &Path) -> bool {
    if !db_path.is_file() {
        return false;
    }
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
        | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = rusqlite::Connection::open_with_flags(db_path, flags) else {
        return false;
    };
    let _ = conn.busy_timeout(Duration::from_millis(200));
    // CortexStepStatus::PENDING (1) / RUNNING (2) on steps that carry
    // background `task_details` (timers, crons, background commands).
    conn.query_row(
        "SELECT 1 FROM steps WHERE status IN (1, 2) \
         AND task_details IS NOT NULL AND length(task_details) > 0 LIMIT 1",
        [],
        |_| Ok(()),
    )
    .is_ok()
}

fn sign_in_auth_method(
    initialized: &Value,
    default_method: &str,
    configured_method: Option<&ConfiguredAuthMethod>,
) -> Result<String, HarnessError> {
    let available: Vec<&str> = initialized
        .get("authMethods")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|method| method.get("id").and_then(Value::as_str))
        .collect();
    let selected = configured_method.map_or(default_method, |method| method.canonical.as_str());
    if available.contains(&selected) {
        return Ok(selected.to_owned());
    }
    let (source, named) = match configured_method {
        Some(method) => ("configured", method.configured.as_str()),
        None => ("default", default_method),
    };
    Err(HarnessError::Protocol(format!(
        "Antigravity's {source} auth method {named} is not advertised by the server; available methods: {}",
        available.join(", ")
    )))
}

/// one command per `<dir>/<skill>/SKILL.md`, in folder order and
/// alphabetically within each folder; the first folder wins a repeated name.
fn skill_commands(dirs: &[PathBuf]) -> Vec<SlashCommand> {
    let mut commands: Vec<SlashCommand> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut skill_files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("SKILL.md"))
            .filter(|path| path.is_file())
            .collect();
        skill_files.sort();
        for file in skill_files {
            let Some((name, description)) = std::fs::read_to_string(&file)
                .ok()
                .and_then(|text| skill_frontmatter(&text))
            else {
                continue;
            };
            if commands.iter().any(|command| command.name == name) {
                continue;
            }
            commands.push(SlashCommand {
                name,
                description: first_sentence(&description),
                input_hint: None,
            });
        }
    }
    commands
}

/// `name` and `description` from a `SKILL.md` YAML frontmatter block,
/// including folded (`>`) or literal (`|`) multi-line descriptions.
fn skill_frontmatter(text: &str) -> Option<(String, String)> {
    let body = text.trim_start().strip_prefix("---")?;
    let end = body.find("\n---")?;
    let lines: Vec<&str> = body[..end].lines().collect();
    let field = |key: &str| -> Option<String> {
        let index = lines.iter().position(|line| {
            line.strip_prefix(key)
                .is_some_and(|rest| rest.starts_with(':'))
        })?;
        let value = lines[index][key.len() + 1..].trim();
        let value = if matches!(value, "" | ">" | "|" | ">-" | "|-") {
            lines[index + 1..]
                .iter()
                .take_while(|line| line.starts_with(' ') || line.starts_with('\t'))
                .map(|line| line.trim())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            value.trim_matches(|c| c == '"' || c == '\'').to_owned()
        };
        Some(value)
    };
    let name = field("name").filter(|name| !name.is_empty())?;
    Some((name, field("description").unwrap_or_default()))
}

/// skill descriptions are model-facing paragraphs; a picker row only has room
/// for the opening sentence.
fn first_sentence(text: &str) -> String {
    let text = text.trim();
    match text.find(". ") {
        Some(end) => text[..=end].to_owned(),
        None => text.to_owned(),
    }
}

/// the registry launches linux builds with an empty `--uid`, which keeps a
/// root-started server running as the invoking user.
const ANTIGRAVITY_LINUX_ARGS: &[&str] = &["--uid="];

fn antigravity_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Antigravity,
        display_name: "Antigravity",
        executable: "agy_acp_server",
        env_override: "ANTIGRAVITY_ACP_EXECUTABLE",
        args: if cfg!(target_os = "linux") {
            ANTIGRAVITY_LINUX_ARGS
        } else {
            &[]
        },
        npm_package: None,
        archive: antigravity_archive(),
        extra_paths: Vec::new,
        cli_executable: "agy_acp_server",
        cli_extra_paths: Vec::new,
        install_hint: "Install Antigravity to enable, or set ANTIGRAVITY_ACP_EXECUTABLE to its ACP server",
        models: || {
            use ReasoningLevel::{High, Low, Medium};
            vec![
                Model {
                    default: false,
                    id: "gemini-3.7-flash".into(),
                    label: "Gemini 3.7 Flash".into(),
                    provider: None,
                    description: None,
                    reasoning_levels: vec![Low, Medium, High],
                    options: Vec::new(),
                },
                Model {
                    default: false,
                    id: "gemini-3.1-pro".into(),
                    label: "Gemini 3.1 Pro".into(),
                    provider: None,
                    description: None,
                    reasoning_levels: vec![Low, High],
                    options: Vec::new(),
                },
            ]
        },
        // Step-boundary preemption verified on agy_acp_server 1.5.0: cancelling
        // mid-text, mid-tool, immediately on tool completion, and before any
        // output settles `cancelled` and answers the follow-up cleanly.
        steering_mode: SteeringMode::StepBoundary,
        reasoning_levels: &[],
        prompt_transform: identity_transform,
        effort_values: default_effort_values,
        ladder_extras: &[],
        prompt_complete_extension: false,
        // Generous bound (30s past CCPA's own 300s HTTP timeout) so silent
        // xhigh thinking never false-positives while wedged turns still settle.
        prompt_stall: Some(Duration::from_secs(330)),
        stall_hint: "Antigravity stopped responding. Send your message again to resume.",
        effort_in_model_id: true,
        // the personal oauth method is only the first-run default; sign-in
        // preserves any method already selected in antigravity's settings.
        auth_method: Some("oauth-personal"),
        skill_dirs: antigravity_skill_dirs,
        hidden_commands: &[],
        drops_unstarted_cancelled_prompt: false,
        // agy_acp_server's mode select is default / auto_edit / yolo: full
        // access runs `yolo`, the others stay in `default`, which asks, and
        // each permission is decided here. No plan mode is advertised.
        access_modes: &AccessMode::ALL,
    }
}

/// how long a sign-in may wait on the browser: the antigravity server gives
/// its loopback redirect 300s, plus room for the token exchange.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(330);
/// sign-out is local credential removal; this bound covers the server's cold
/// start.
const SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(30);

/// How [`AcpHarness::sign_in_with`] runs the agent's own sign-in.
#[derive(Debug, Clone, Default)]
pub struct SignInOptions {
    /// `$BROWSER` for the agent: a no-op keeps it from opening a second tab
    /// when the caller opens the reported url itself; a recording script
    /// captures a url the agent never prints.
    pub browser: Option<PathBuf>,
    /// The `authenticate` method, overriding the spec's default — Devin has
    /// no default (`devin-browser` is its browser sign-in).
    pub method: Option<String>,
    /// Extra environment. A throwaway data home (`XDG_DATA_HOME`, …) lands a
    /// NEW login there, leaving the live one untouched.
    pub env: Vec<(String, std::ffi::OsString)>,
    /// Which printed urls are the sign-in page. `None` = the first url the
    /// agent prints (Antigravity prints nothing else); a filter keeps a url
    /// in some unrelated handshake field from being announced instead.
    pub url_filter: Option<fn(&str) -> bool>,
}

/// milestones of [`AcpHarness::sign_in`] a caller can surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInProgress {
    /// the server is being downloaded before sign-in can start.
    /// the agent is waiting on the user at this sign-in url.
    OpenBrowser(String),
    /// a line the sign-in printed (where a device code to type in shows);
    /// raw, for the caller to scan and redact, never to show as it is.
    Output(String),
}

/// How a registry agent's sign-in fails when it needs typed input: this,
/// then the command to run in a terminal on the agent's device.
pub const NEEDS_TERMINAL: &str = "needs a terminal: ";

/// A sign-in method an agent offers in `initialize`'s `authMethods`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AuthMethod {
    /// `authenticate` with this id: the agent signs in itself.
    Agent(String),
    /// A command run in a terminal: the agent's own launch with these
    /// arguments after it (`type: "terminal"`), or, as the older
    /// `_meta["terminal-auth"]` gives it, a `command` of its own with these
    /// arguments alone (Kimi's `kimi login`).
    Terminal {
        command: Option<String>,
        args: Vec<String>,
        env: Vec<(String, String)>,
    },
}

/// A registry agent's sign-in as it says it is
/// ([`AcpHarness::registry_sign_in_state`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistrySignIn {
    pub signed_in: bool,
    /// Who it's signed in as, when it says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// It offers ACP's `logout`.
    pub can_sign_out: bool,
    pub methods: Vec<AuthMethodInfo>,
}

/// One way an agent offers to sign in (`initialize`'s `authMethods`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthMethodInfo {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// "agent" (it signs in itself), "terminal" (a command, typed into) or
    /// "env_var" (a key it reads from its environment).
    pub kind: String,
    /// The environment variable(s) an `env_var` method reads.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vars: Vec<String>,
    /// Where to get the key, when the agent says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// The methods `initialize` offers, each with its kind. (A method without a
/// `type` is the agent's own; one with `_meta["terminal-auth"]` a terminal
/// one.)
fn auth_methods(initialized: &Value) -> Vec<AuthMethodInfo> {
    initialized
        .get("authMethods")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m.get("id").and_then(Value::as_str).filter(|id| !id.is_empty() && id.len() <= 128)?;
            let kind = m
                .get("type")
                .and_then(Value::as_str)
                .or_else(|| m.pointer("/_meta/terminal-auth").map(|_| "terminal"))
                .unwrap_or("agent");
            if !matches!(kind, "agent" | "terminal" | "env_var") {
                return None;
            }
            let description = m.get("description").and_then(Value::as_str);
            // An agent method that says it's a key read from the environment
            // (Factory Droid's "…set in the FACTORY_API_KEY environment
            // variable"): a key to paste, as an `env_var` method is.
            let named_var = (kind == "agent").then(|| description.and_then(env_var_named)).flatten();
            let kind = if named_var.is_some() { "env_var" } else { kind };
            let vars = match m.get("vars").and_then(Value::as_array) {
                Some(vars) => vars
                    .iter()
                    .filter_map(|v| v.get("name").and_then(Value::as_str).or_else(|| v.as_str()))
                    .map(str::to_owned)
                    .collect(),
                None => m
                    .get("varName")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or(named_var)
                    .map(|v| vec![v])
                    .unwrap_or_default(),
            };
            Some(AuthMethodInfo {
                id: id.to_owned(),
                name: m.get("name").and_then(Value::as_str).unwrap_or(id).to_owned(),
                description: m.get("description").and_then(Value::as_str).map(str::to_owned),
                kind: kind.to_owned(),
                vars,
                link: m
                    .get("link")
                    .and_then(Value::as_str)
                    .filter(|l| l.starts_with("https://"))
                    .map(str::to_owned),
            })
        })
        .collect()
}

/// The environment variable a method's description says it reads a key
/// from (`FOO_API_KEY`, `FOO_TOKEN`), when it says "environment variable".
fn env_var_named(description: &str) -> Option<String> {
    let lower = description.to_ascii_lowercase();
    if !(lower.contains("environment variable") || lower.contains("env var")) {
        return None;
    }
    description
        .split(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
        .find(|word| {
            word.len() >= 4
                && word.len() <= 64
                && word.contains('_')
                && word.starts_with(|c: char| c.is_ascii_uppercase())
                && (word.ends_with("KEY") || word.ends_with("TOKEN"))
        })
        .map(str::to_owned)
}

/// Who an agent says it's signed in as, in a `_meta` it sends: an email,
/// else an account or user name, at most a level down.
fn account_in(meta: Option<&Value>) -> Option<String> {
    fn find(value: &Value, depth: u8) -> Option<String> {
        let object = value.as_object()?;
        for want in ["email", "account", "user", "username", "login"] {
            for (key, v) in object {
                let key = key.to_ascii_lowercase().replace(['_', '-'], "");
                if (key == want || key == format!("{want}email") || key == format!("{want}name"))
                    && let Some(text) = v.as_str().map(str::trim).filter(|t| !t.is_empty() && t.len() <= 200)
                {
                    return Some(text.to_owned());
                }
            }
        }
        if depth == 0 {
            return None;
        }
        object.values().find_map(|v| find(v, depth - 1))
    }
    find(meta?, 1)
}

/// The method `wanted` names, else the first the agent runs itself, else the
/// first run as a command. (A method without a `type` is the agent's own;
/// `env_var` methods, gone from the protocol, are passed over.)
fn choose_auth_method(initialized: &Value, wanted: Option<&str>) -> Option<AuthMethod> {
    let methods: Vec<&Value> = initialized
        .get("authMethods")
        .and_then(Value::as_array)
        .map(|m| m.iter().collect())
        .unwrap_or_default();
    let read = |m: &Value| -> Option<AuthMethod> {
        let id = m.get("id").and_then(Value::as_str)?;
        let kind = m
            .get("type")
            .and_then(Value::as_str)
            .or_else(|| m.pointer("/_meta/terminal-auth").map(|_| "terminal"))
            .unwrap_or("agent");
        // (A key it reads from its environment isn't signed in this way:
        // it's pasted, and kept in the agent's environment.)
        let reads_a_key = m.get("description").and_then(Value::as_str).and_then(env_var_named).is_some();
        match kind {
            "agent" if reads_a_key && wanted.is_none() => None,
            "agent" => Some(AuthMethod::Agent(id.to_owned())),
            "terminal" => {
                let legacy = m.pointer("/_meta/terminal-auth").filter(|v| v.is_object());
                let spec = legacy.unwrap_or(m);
                let command = legacy
                    .and_then(|l| l.get("command"))
                    .and_then(Value::as_str)
                    .filter(|c| !c.trim().is_empty())
                    .map(str::to_owned);
                let args = spec
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                    .unwrap_or_default();
                let env = spec
                    .get("env")
                    .and_then(Value::as_object)
                    .map(|e| {
                        e.iter()
                            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                            .collect()
                    })
                    .unwrap_or_default();
                Some(AuthMethod::Terminal { command, args, env })
            }
            _ => None,
        }
    };
    if let Some(wanted) = wanted {
        return methods
            .iter()
            .find(|m| m.get("id").and_then(Value::as_str) == Some(wanted))
            .and_then(|m| read(m));
    }
    let all: Vec<AuthMethod> = methods.iter().filter_map(|m| read(m)).collect();
    all.iter()
        .find(|m| matches!(m, AuthMethod::Agent(_)))
        .or_else(|| all.first())
        .cloned()
}

/// The system's openers (`open`, `xdg-open`) as a sign-in sees them: a web
/// address goes to `url_file` (beside it, the sign-in's own owner-only
/// folder) instead of a browser here; anything else goes to the real one.
#[cfg(unix)]
fn login_openers(url_file: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let dir = url_file.parent()?.join("openers");
    std::fs::create_dir_all(&dir).ok()?;
    for (name, real) in [("open", "/usr/bin/open"), ("xdg-open", "/usr/bin/xdg-open")] {
        let script = format!(
            "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in http://*|https://*) umask 077; \
             printf '%s\\n' \"$a\" >> '{}'; exit 0;; esac; done\n\
             [ -x {real} ] && exec {real} \"$@\"\nexit 1\n",
            url_file.display().to_string().replace('\'', "'\\''")
        );
        let path = dir.join(name);
        std::fs::write(&path, script).ok()?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).ok()?;
    }
    Some(dir)
}

#[cfg(not(unix))]
fn login_openers(_url_file: &Path) -> Option<PathBuf> {
    None
}

/// `dir` first on the child's PATH (as composed for it, else this process's).
fn prepend_path(cmd: &mut Command, dir: &Path) {
    let current = cmd
        .as_std()
        .get_envs()
        .find(|(k, _)| *k == "PATH")
        .and_then(|(_, v)| v.map(std::ffi::OsStr::to_os_string))
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let mut paths = vec![dir.to_path_buf()];
    paths.extend(std::env::split_paths(&current));
    if let Ok(joined) = std::env::join_paths(paths) {
        cmd.env("PATH", joined);
    }
}

/// Whether an ACP error says the agent isn't signed in: the protocol's
/// `auth_required` (-32000), or its words.
fn still_signed_out(error: &HarnessError) -> bool {
    let text = error.to_string().to_ascii_lowercase();
    text.contains("-32000")
        || text.contains("auth_required")
        || text.contains("authentication required")
        || text.contains("not logged in")
        || text.contains("please log in")
}

/// Each line `stream` prints, reported (and any page in it opened).
async fn report_lines(
    stream: impl tokio::io::AsyncRead + Unpin,
    on_progress: std::sync::Arc<dyn Fn(SignInProgress) + Send + Sync>,
) {
    let mut lines = crate::lossy_lines::lossy_lines(stream);
    while let Ok(Some(line)) = lines.next_line().await {
        tracing::debug!(
            target: "zeron_harness::acp",
            "sign-in output: {}",
            crate::redact::redact_output(&line)
        );
        if let Some(url) = sign_in_url(&line) {
            on_progress(SignInProgress::OpenBrowser(url));
        }
        on_progress(SignInProgress::Output(line));
    }
}

/// A word as a POSIX shell reads it back.
fn shell_quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=:@%+,".contains(&b))
    {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

fn sign_in_url(line: &str) -> Option<String> {
    let start = [line.find("https://"), line.find("http://")]
        .into_iter()
        .flatten()
        .min()?;
    let url = line[start..]
        .split_whitespace()
        .next()?
        .trim_end_matches(['.', ',', ';', ')', ']', '}']);
    reqwest::Url::parse(url).ok().map(|url| url.to_string())
}

/// Background-install managed npm adapters for agents whose CLI is present
/// on this device, so a first chat never pays (or trips over) an npm run.
/// Skips agents whose adapter is already resolvable; failures are logged and
/// retried on the next daemon start or blocking launch. A no-op outside a
/// tokio runtime. Archive-distributed servers require explicit installation.
pub fn prewarm_managed_adapters() {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    for spec in [grok_spec()] {
        let Some(pkg) = spec.npm_package else {
            continue;
        };
        let pin = crate::adapter_install::NpmPin::parse(pkg);
        if find_on_paths(spec.executable, (spec.extra_paths)()).is_some()
            || crate::adapter_install::installed_entry(&pin, spec.executable).is_some()
            || find_on_paths(spec.cli_executable, (spec.cli_extra_paths)()).is_none()
            || crate::adapter_install::find_npm().is_none()
        {
            continue;
        }
        let (bin_name, display_name) = (spec.executable, spec.display_name);
        handle.spawn(async move {
            match crate::adapter_install::ensure_installed(pin, bin_name, display_name).await {
                Ok(entry) => tracing::info!(
                    target: "zeron_harness::adapter_install",
                    adapter = %entry.display(),
                    "prewarmed {display_name} ACP adapter"
                ),
                Err(e) => tracing::warn!(
                    target: "zeron_harness::adapter_install",
                    "prewarm of the {display_name} ACP adapter failed: {e}"
                ),
            }
        });
    }
}

/// A resolved launch: a concrete program, or a managed npm adapter that may
/// still need installing (see [`AcpHarness::resolve_program`]).
enum Launch {
    Program(PathBuf, Vec<String>),
    Managed {
        pin: crate::adapter_install::NpmPin,
        bin_name: &'static str,
        args: Vec<String>,
    },
    Archive {
        entry: PathBuf,
        args: Vec<String>,
    },
}

/// The ACP harness. Construct with [`AcpHarness::grok`]; tests point it at a
/// fake agent with [`AcpHarness::with_executable`].
pub struct AcpHarness {
    spec: AcpAgentSpec,
    executable: Option<PathBuf>,
    /// Override of the agent's on-disk sessions root (grok's
    /// `~/.grok/sessions`), where subagent transcripts are tailed from.
    sessions_root: Option<PathBuf>,
    /// Grace between `session/cancel` and SIGTERM.
    interrupt_grace: Duration,
    /// Grace between SIGTERM and SIGKILL.
    kill_grace: Duration,
    /// Bound on the initialize → session handshake; a hang past it errors the
    /// run instead of spinning "Working" forever.
    handshake_timeout: Duration,
    /// How long a stopped turn may take to settle before the runtime is
    /// retired (see [`DEFAULT_STOP_TIMEOUT`]).
    stop_timeout: Duration,
    /// `session/load`'s own budget (see [`SESSION_LOAD_TIMEOUT`]).
    session_load_timeout: Duration,
    /// Bound on the initialize → session/new probe used to populate the model
    /// picker. OpenCode shares this with its real startup budget because both
    /// paths wait for the same plugin-heavy boot.
    model_discovery_timeout: Duration,
    /// Discovery result cache: the advertised commands survive across calls.
    commands: tokio::sync::OnceCell<Vec<SlashCommand>>,
    /// Retain successful catalogs per credential/binary context through outages.
    models_cache: crate::catalog::Catalog,
    workspace_commands: crate::skills::CommandDiscovery,
    devin_models: std::sync::Arc<devin_models::Catalog>,
    /// Agents started before their chat's first message ([`Harness::prewarm`]),
    /// by key: launched, their handshake left to the run.
    warm: std::sync::Mutex<std::collections::HashMap<String, WarmAgent>>,
}

/// A parked warm start: the agent process and what it was launched with
/// (its folder, MCP server, environment, and access mode: all `spawn_agent` takes).
struct WarmAgent {
    cwd: String,
    mcp: Option<zeron_proto::McpServer>,
    env: std::collections::BTreeMap<String, String>,
    access: Option<AccessMode>,
    spawned: Spawned,
}

/// Active `antigravity acp --login` paste-code sign-in process.
pub struct AntigravityPasteLogin {
    child: crate::process::Child,
    stdin: Option<ChildStdin>,
    url: String,
    stdout_tail: crate::StderrTail,
    stderr_tail: crate::StderrTail,
    kill_grace: Duration,
}

impl AntigravityPasteLogin {
    /// The Google OAuth URL printed by `antigravity acp --login`.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Submit the pasted authorization code (or full callback URL) and wait
    /// for the CLI to finish exchanging and persisting the OAuth token.
    pub async fn complete(mut self, code: &str) -> Result<(), HarnessError> {
        use tokio::io::AsyncWriteExt;
        let trimmed = code.trim();
        if trimmed.is_empty() {
            self.cancel().await;
            return Err(HarnessError::Protocol("authorization code is empty".into()));
        }
        let already_exited = self.child.try_wait().ok().flatten();
        if already_exited.is_none() {
            self.stderr_tail.clear();
            self.stdout_tail.clear();
            if let Some(mut stdin) = self.stdin.take() {
                match stdin.write_all(format!("{trimmed}\n").as_bytes()).await {
                    Ok(()) => {
                        let _ = stdin.flush().await;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
                    Err(e) => {
                        return Err(HarnessError::Protocol(format!(
                            "failed sending authorization code to Antigravity: {e}"
                        )));
                    }
                }
                drop(stdin);
            }
        } else {
            drop(self.stdin.take());
        }
        let status = if let Some(status) = already_exited {
            status
        } else {
            match tokio::time::timeout(Duration::from_secs(60), self.child.wait()).await {
                Ok(Ok(status)) => status,
                Ok(Err(error)) => {
                    return Err(HarnessError::Protocol(format!(
                        "Antigravity sign-in process failed: {error}"
                    )));
                }
                Err(_) => {
                    shutdown_child(&mut self.child, self.kill_grace).await;
                    return Err(HarnessError::Protocol(
                        "Antigravity sign-in did not complete within 60s".into(),
                    ));
                }
            }
        };
        if status.success() {
            Ok(())
        } else {
            self.stderr_tail.wait_closed().await;
            self.stdout_tail.wait_closed().await;
            let detail = self
                .stderr_tail
                .snapshot()
                .filter(|s| !s.is_empty())
                .or_else(|| self.stdout_tail.snapshot().filter(|s| !s.is_empty()))
                .map(|tail| crate::redact::redact_output(&tail))
                .unwrap_or_else(|| format!("exit status {status}"));
            Err(HarnessError::Protocol(format!(
                "Antigravity sign-in failed: {detail}"
            )))
        }
    }

    /// Abort an abandoned paste-code login cleanly.
    pub async fn cancel(mut self) {
        drop(self.stdin.take());
        shutdown_child(&mut self.child, self.kill_grace).await;
    }
}

/// Per-child resources whose lifetimes match the spawned ACP subprocess.
struct ChildGuards {
    _scratch: Option<ScratchDir>,
    thoughts_proxy: Option<ccpa_thoughts::ThoughtsProxy>,
}

/// What `spawn_agent` hands a run.
type Spawned = (ChildGuards, Child, crate::StderrTail, CancellationToken);

fn lock_warm<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// End a warm start no message reached.
async fn retire_warm(warm: WarmAgent, kill_grace: Duration) {
    let (guards, mut child, _, _) = warm.spawned;
    drop(child.stdin.take());
    child.shutdown(kill_grace).await;
    drop(guards);
}

/// [`retire_warm`], in the background.
fn spawn_retire(warm: WarmAgent, kill_grace: Duration) {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            handle.spawn(retire_warm(warm, kill_grace));
        }
        // (No runtime: the child is killed on drop.)
        Err(_) => drop(warm),
    }
}

impl AcpHarness {
    fn with_spec(spec: AcpAgentSpec) -> Self {
        Self {
            spec,
            executable: None,
            sessions_root: None,
            interrupt_grace: Duration::from_secs(2),
            kill_grace: Duration::from_secs(3),
            // Generous: the handshake is local work for every agent
            // (session/load replays from disk), so a hang past this is a
            // wedged agent, not a slow one.
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            stop_timeout: DEFAULT_STOP_TIMEOUT,
            session_load_timeout: SESSION_LOAD_TIMEOUT,
            model_discovery_timeout: DEFAULT_MODEL_DISCOVERY_TIMEOUT,
            commands: tokio::sync::OnceCell::new(),
            models_cache: crate::catalog::Catalog::default(),
            workspace_commands: crate::skills::CommandDiscovery::default(),
            devin_models: Default::default(),
            warm: Default::default(),
        }
    }

    /// Resolve access before launching. Auto must never become full access
    /// just because an agent cannot honor it.
    fn access_for(&self, request: &RunRequest) -> Option<AccessMode> {
        if request.auto_approve {
            Some(AccessMode::FullAccess)
        } else {
            request.access.honored_by(self.spec.access_modes)
        }
    }

    /// Devin (`devin acp`) — Cognition's native ACP server.
    pub fn devin() -> Self {
        Self::with_spec(devin_spec())
    }

    /// Grok Build (`grok agent stdio`) — xAI's native ACP agent.
    pub fn grok() -> Self {
        Self::with_spec(grok_spec())
    }

    /// fx native ACP server.
    pub fn fx() -> Self {
        Self::with_spec(fx_spec())
    }

    /// Hermes Agent (`hermes acp`) — Nous Research's native ACP server.
    pub fn hermes() -> Self {
        Self::with_spec(hermes_spec())
    }

    /// An agent added from the ACP registry, launched from its record
    /// ([`crate::acp_registry`]): the generic harness, the same for every
    /// registry agent. `name` is how it's shown.
    pub fn registry(agent: zeron_proto::RegistryAgent, name: &str) -> Self {
        Self::with_spec(registry_spec(agent, name))
    }

    /// Google Antigravity over its unified CLI (`antigravity acp`) or legacy
    /// `agy_acp_server`.
    pub fn antigravity() -> Self {
        Self::with_spec(antigravity_spec())
            .with_model_discovery_timeout(ANTIGRAVITY_DISCOVERY_TIMEOUT)
    }

    /// Whether this Antigravity harness currently resolves to Google's unified
    /// `antigravity` CLI (as opposed to a legacy `agy_acp_server` or test fixture).
    pub fn uses_unified_antigravity_cli(&self) -> bool {
        self.spec.id == HarnessId::Antigravity
            && self
                .executable_path()
                .is_some_and(|path| is_unified_antigravity_cli(&path))
    }

    /// Start Google's unified Antigravity CLI OAuth sign-in in file-storage
    /// paste-code mode (`antigravity acp --login`), writing credentials to
    /// `<gemini_home>/antigravity-acp/antigravity-oauth-token` without touching
    /// the OS keyring.
    pub async fn start_antigravity_paste_login(
        &self,
        gemini_home: &Path,
    ) -> Result<AntigravityPasteLogin, HarnessError> {
        let (exe, _) = self.resolve_program(false).await?;
        let mut cmd = Command::new(&exe);
        cmd.args(["acp", "--login", "--disable-telemetry"])
            .arg("--gemini-dir")
            .arg(gemini_home)
            .args(["--app-data-dir", "antigravity-acp"]);
        crate::compose_child_path(&mut cmd, &exe);
        self.configure_adapter_environment(&mut cmd, &exe);
        if let Some(home) = crate::executable::home_dir() {
            cmd.current_dir(home);
        }
        cmd.env("GEMINI_HOME", gemini_home)
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1");
        for &(key, value) in ANTIGRAVITY_FILE_STORAGE_ENV {
            cmd.env(key, value);
        }
        if let Ok(browser) = noop_browser() {
            cmd.env("BROWSER", browser);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = crate::process::spawn_agent(&mut cmd).map_err(|e| {
            crate::executable::spawn_error(e, None, || crate::executable::binary_hint(&exe))
        })?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let stdout_tail = crate::StderrTail::default();
        let stderr_tail = crate::StderrTail::default();
        let (url_tx, mut url_rx) = mpsc::channel::<String>(4);

        let url_captured = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

        let spawn_reader = |reader: Option<Box<dyn tokio::io::AsyncRead + Unpin + Send>>,
                            tx: mpsc::Sender<String>,
                            tail: crate::StderrTail,
                            url_captured: std::sync::Arc<std::sync::atomic::AtomicBool>| {
            let Some(stream) = reader else {
                tail.close();
                return;
            };
            tokio::spawn(async move {
                use std::sync::atomic::Ordering;
                let mut lines = crate::lossy_lines::lossy_lines(stream);
                let mut pending_url: Option<String> = None;
                while let Ok(Some(line)) = lines.next_line().await {
                    if !url_captured.load(Ordering::Acquire)
                        && let Some(url) = sign_in_url(&line)
                        && url_captured
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                    {
                        pending_url = Some(url);
                    } else {
                        tail.push(&line);
                    }
                    if pending_url.is_some()
                        && !lines.has_buffered_line()
                        && let Some(url) = pending_url.take()
                    {
                        let _ = tx.try_send(url);
                    }
                }
                if let Some(url) = pending_url.take() {
                    let _ = tx.try_send(url);
                }
                tail.close();
            });
        };
        spawn_reader(
            stdout.map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
            url_tx.clone(),
            stdout_tail.clone(),
            url_captured.clone(),
        );
        spawn_reader(
            stderr.map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
            url_tx,
            stderr_tail.clone(),
            url_captured,
        );

        let url = match tokio::time::timeout(Duration::from_secs(30), url_rx.recv()).await {
            Ok(Some(url)) => url,
            Ok(None) => {
                shutdown_child(&mut child, self.kill_grace).await;
                stderr_tail.wait_closed().await;
                stdout_tail.wait_closed().await;
                let detail = stderr_tail
                    .snapshot()
                    .filter(|s| !s.is_empty())
                    .or_else(|| stdout_tail.snapshot().filter(|s| !s.is_empty()))
                    .map(|tail| crate::redact::redact_output(&tail))
                    .unwrap_or_else(|| "Antigravity exited before printing a sign-in URL".to_owned());
                return Err(HarnessError::Protocol(format!(
                    "Antigravity sign-in did not start: {detail}"
                )));
            }
            Err(_) => {
                shutdown_child(&mut child, self.kill_grace).await;
                return Err(HarnessError::Protocol(
                    "Antigravity sign-in did not print a sign-in URL within 30s".into(),
                ));
            }
        };
        Ok(AntigravityPasteLogin {
            child,
            stdin,
            url,
            stdout_tail,
            stderr_tail,
            kill_grace: self.kill_grace,
        })
    }

    /// Refresh a unified Antigravity CLI OAuth token JSON by booting an
    /// isolated headless `antigravity acp` session in a temporary `GEMINI_HOME`
    /// and reading back the refreshed `antigravity-oauth-token`. Never touches
    /// the user's live `~/.gemini` directory or OS keyring.
    pub async fn refresh_antigravity_oauth_token(
        &self,
        token_json: &Value,
    ) -> Result<Value, HarnessError> {
        struct TempCleanup(PathBuf);
        impl Drop for TempCleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        fn shred_file(path: &Path) {
            if let Ok(meta) = std::fs::metadata(path) {
                let zeros = vec![0u8; meta.len().min(64 * 1024) as usize];
                let _ = std::fs::write(path, zeros);
            }
            let _ = std::fs::remove_file(path);
        }

        let tmp_dir = std::env::temp_dir().join(format!(
            "zeron-agy-refresh-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&tmp_dir)?;
        let _cleanup = TempCleanup(tmp_dir.clone());
        let token_path = antigravity_oauth_token_file(&tmp_dir);
        if let Some(parent) = token_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let payload = serde_json::to_vec(token_json).map_err(|e| {
            HarnessError::Protocol(format!("invalid Antigravity token JSON: {e}"))
        })?;
        write_private_file(&token_path, &payload)?;

        let mut env = std::collections::BTreeMap::new();
        env.insert(
            "GEMINI_HOME".into(),
            tmp_dir.to_string_lossy().into_owned(),
        );
        for &(key, value) in ANTIGRAVITY_FILE_STORAGE_ENV {
            env.insert(key.into(), value.into());
        }
        env.insert("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "1".into());
        env.insert("ZERON_ANTIGRAVITY_THOUGHTS_PROXY".into(), "0".into());

        let (_guards, mut child, stderr_tail, sign_in_prompted) = self
            .spawn_agent(None, false, &[], None, &env, false, None)
            .await?;
        let (client, incoming) = match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => {
                client_with_sign_in_prompt(stdin, stdout, self.spec.id, &sign_in_prompted)
            }
            _ => {
                child.shutdown(self.kill_grace).await;
                shred_file(&token_path);
                return Err(HarnessError::Protocol("agent child has no stdio".into()));
            }
        };
        let drain = tokio::spawn(drain_discovery_incoming(client.clone(), incoming));
        let cwd = tmp_dir.to_string_lossy().into_owned();
        let probe = async {
            client
                .request("initialize", initialize_params(self.spec.id))
                .await?;
            client
                .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
                .await?;
            Ok::<(), HarnessError>(())
        };
        let outcome = tokio::time::timeout(
            Duration::from_secs(20),
            unless_sign_in_prompted(probe, &sign_in_prompted, self.spec.display_name),
        )
        .await;
        client.close_stdin_for_teardown();
        child.shutdown(self.kill_grace).await;
        drain.abort();

        let refreshed = std::fs::read(&token_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        shred_file(&token_path);

        match outcome {
            Ok(Ok(())) => refreshed.ok_or_else(|| {
                HarnessError::Protocol("Antigravity did not write a refreshed OAuth token".into())
            }),
            Ok(Err(err)) => Err(err),
            Err(_) => {
                let detail = match stderr_tail.snapshot() {
                    Some(tail) if !tail.is_empty() => crate::redact::redact_output(&tail),
                    _ => "timed out after 20s".to_owned(),
                };
                Err(HarnessError::Protocol(format!(
                    "Antigravity token refresh failed: {detail}"
                )))
            }
        }
    }

    /// sign the agent out with acp `logout`, clearing the credentials its
    /// sign-in stored.
    pub async fn sign_out(&self) -> Result<(), HarnessError> {
        let home = std::env::var("HOME").ok();
        let (_guards, mut child, _stderr, sign_in_prompted) = self
            .spawn_agent(
                home.as_deref(),
                false,
                &[],
                None,
                &Default::default(),
                false,
                None,
            )
            .await?;
        let (client, mut incoming) = match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => {
                client_with_sign_in_prompt(stdin, stdout, self.spec.id, &sign_in_prompted)
            }
            _ => {
                child.shutdown(self.kill_grace).await;
                return Err(HarnessError::Protocol("agent child has no stdio".into()));
            }
        };
        let flow = async {
            client
                .request("initialize", initialize_params(self.spec.id))
                .await?;
            request_draining(
                &client,
                &mut incoming,
                AccessMode::FullAccess,
                "logout",
                json!({}),
            )
            .await
        };
        let result = tokio::time::timeout(SIGN_OUT_TIMEOUT, flow).await;
        client.close_stdin_for_teardown();
        child.shutdown(self.kill_grace).await;
        match result {
            Ok(outcome) => outcome.map(|_| ()),
            Err(_) => Err(HarnessError::Protocol(format!(
                "{} sign-out did not finish within {}s",
                self.spec.display_name,
                SIGN_OUT_TIMEOUT.as_secs()
            ))),
        }
    }

    /// run the agent's own sign-in outside any chat: install the server if
    /// needed, then `authenticate` with the spec's method. The server opens
    /// the sign-in page through `browser` (`$BROWSER`), so a caller that opens
    /// the reported url itself can pass a no-op to avoid a second tab.
    pub async fn sign_in(
        &self,
        browser: Option<PathBuf>,
        on_progress: impl Fn(SignInProgress) + Send + Sync + 'static,
    ) -> Result<(), HarnessError> {
        self.sign_in_with(
            SignInOptions {
                browser,
                ..Default::default()
            },
            on_progress,
        )
        .await
    }

    /// [`Self::sign_in`] with an explicit method, extra environment and url
    /// filter (see [`SignInOptions`]).
    pub async fn sign_in_with(
        &self,
        options: SignInOptions,
        on_progress: impl Fn(SignInProgress) + Send + Sync + 'static,
    ) -> Result<(), HarnessError> {
        let SignInOptions {
            browser,
            method,
            env,
            url_filter,
        } = options;
        let display_name = self.spec.display_name;
        let Some(default_method) = method.as_deref().or(self.spec.auth_method) else {
            return Err(HarnessError::Protocol(format!(
                "{display_name} has no sign-in flow"
            )));
        };
        let accept_url = move |url: &str| url_filter.is_none_or(|accept| accept(url));
        let (exe, args) = self.resolve_program(false).await?;
        let gemini_home = (self.spec.id == HarnessId::Antigravity)
            .then(antigravity_paths::home)
            .transpose()?;
        let configured_method = signs_in_to(&env, gemini_home.as_deref())
            .as_ref()
            .map(|home| {
                configured_auth_method_in(&home.join("antigravity-acp").join("settings.json"))
            })
            .transpose()?
            .flatten();
        let mut cmd = Command::new(&exe);
        cmd.args(args);
        crate::compose_child_path(&mut cmd, &exe);
        self.configure_adapter_environment(&mut cmd, &exe);
        if let Some(home) = std::env::var_os("HOME") {
            cmd.current_dir(home);
        }
        if let Some(home) = gemini_home {
            cmd.env("GEMINI_HOME", home);
        }
        self.registry_environment(&mut cmd);
        if let Some(browser) = browser {
            cmd.env("BROWSER", browser);
        }
        for (key, value) in env {
            cmd.env(key, value);
        }
        let scratch = self.adapter_scratch()?;
        if let Some(dir) = &scratch {
            dir.apply(&mut cmd);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = crate::process::spawn_agent(&mut cmd).map_err(|e| {
            let home = std::env::var_os("HOME");
            let cwd = home.as_deref().map(std::path::Path::new);
            crate::executable::spawn_error(e, cwd, || crate::executable::binary_hint(&exe))
        })?;
        if !exits_on_stdin_eof(self.spec.id) {
            crate::process::ignores_stdin_eof(&mut child);
        }
        let on_progress = std::sync::Arc::new(on_progress);
        let announced = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        if let Some(stderr) = child.stderr.take() {
            let on_progress = on_progress.clone();
            let announced = announced.clone();
            tokio::spawn(async move {
                let mut lines = crate::lossy_lines::lossy_lines(stderr);
                while let Ok(Some(line)) = lines.next_line().await {
                    // Sign-in output carries authorize urls and device codes.
                    tracing::debug!(
                        target: "zeron_harness::acp",
                        "sign-in stderr: {}",
                        crate::redact::redact_output(&line)
                    );
                    if let Some(url) = sign_in_url(&line).filter(|url| accept_url(url))
                        && !announced.swap(true, std::sync::atomic::Ordering::AcqRel)
                    {
                        on_progress(SignInProgress::OpenBrowser(url));
                    }
                }
            });
        }
        let (client, mut incoming) = match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => RpcClient::with_stdout_observer(
                stdin,
                stdout,
                Some(Box::new(move |line| {
                    if let Some(url) = sign_in_url(line).filter(|url| accept_url(url))
                        && !announced.swap(true, std::sync::atomic::Ordering::AcqRel)
                    {
                        on_progress(SignInProgress::OpenBrowser(url));
                    }
                })),
            ),
            _ => {
                shutdown_child(&mut child, self.kill_grace).await;
                return Err(HarnessError::Protocol("agent child has no stdio".into()));
            }
        };
        let flow = async {
            let initialized = client
                .request("initialize", initialize_params(self.spec.id))
                .await?;
            let method =
                sign_in_auth_method(&initialized, default_method, configured_method.as_ref())?;
            request_draining(
                &client,
                &mut incoming,
                AccessMode::FullAccess,
                "authenticate",
                json!({ "methodId": method }),
            )
            .await
        };
        let result = tokio::time::timeout(SIGN_IN_TIMEOUT, flow).await;
        client.close_stdin_for_teardown();
        shutdown_child(&mut child, self.kill_grace).await;
        match result {
            Ok(outcome) => outcome.map(|_| ()),
            Err(_) => Err(HarnessError::Protocol(format!(
                "{display_name} sign-in did not finish within {} minutes",
                SIGN_IN_TIMEOUT.as_secs() / 60
            ))),
        }
    }

    /// A registry agent's own sign-in, the same for every one: what its
    /// `initialize` offers (`authMethods`), the one `method` names, else
    /// the first `agent` method (the agent signs in itself, through
    /// `authenticate`), else the first `terminal` one (its command run here
    /// with the method's arguments, no terminal attached). Either way the
    /// browser is the caller's (`$BROWSER`, captured), its page reported as
    /// [`SignInProgress::OpenBrowser`], and every line it prints as
    /// [`SignInProgress::Output`] (a device code). A terminal method that
    /// stops for typed input fails with [`NEEDS_TERMINAL`] and the command
    /// to run in a terminal instead.
    pub async fn sign_in_registry(
        &self,
        options: SignInOptions,
        on_progress: impl Fn(SignInProgress) + Send + Sync + 'static,
    ) -> Result<(), HarnessError> {
        let SignInOptions {
            browser, method, env, ..
        } = options;
        let display_name = self.spec.display_name;
        let on_progress: std::sync::Arc<dyn Fn(SignInProgress) + Send + Sync> =
            std::sync::Arc::new(on_progress);
        let (exe, args) = self.resolve_program(false).await?;
        // A page the agent opens however it opens one: `$BROWSER`, or the
        // system's opener (macOS `open`, `xdg-open`, as npm's `open` and
        // most CLIs call it), recorded where the caller reads it, never
        // opened here (the app opens it on the device the person is at).
        let openers = env
            .iter()
            .find(|(k, _)| k == "ZERON_LOGIN_URL_FILE")
            .and_then(|(_, file)| login_openers(Path::new(file)));
        let command = |extra: &[String], extra_env: &[(String, String)]| {
            let mut cmd = Command::new(&exe);
            cmd.args(&args).args(extra);
            crate::compose_child_path(&mut cmd, &exe);
            if let Some(home) = std::env::var_os("HOME") {
                cmd.current_dir(home);
            }
            self.registry_environment(&mut cmd);
            if let Some(browser) = &browser {
                cmd.env("BROWSER", browser);
            }
            for (key, value) in &env {
                cmd.env(key, value);
            }
            for (key, value) in extra_env {
                cmd.env(key, value);
            }
            if let Some(dir) = &openers {
                prepend_path(&mut cmd, dir);
            }
            cmd
        };
        // What it offers.
        let mut cmd = command(&[], &[]);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = crate::process::spawn_agent(&mut cmd).map_err(|e| {
            crate::executable::spawn_error(e, None, || crate::executable::binary_hint(&exe))
        })?;
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(report_lines(stderr, on_progress.clone()));
        }
        let (client, mut incoming) = match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => {
                let on_progress = on_progress.clone();
                RpcClient::with_stdout_observer(
                    stdin,
                    stdout,
                    Some(Box::new(move |line| {
                        if let Some(url) = sign_in_url(line) {
                            on_progress(SignInProgress::OpenBrowser(url));
                        }
                    })),
                )
            }
            _ => {
                shutdown_child(&mut child, self.kill_grace).await;
                return Err(HarnessError::Protocol("agent child has no stdio".into()));
            }
        };
        let mut params = initialize_params(self.spec.id);
        // Terminal methods are offered only to a client that says it runs
        // them: as the protocol now says it, and as older agents read it.
        params["clientCapabilities"]["auth"] = json!({ "terminal": true });
        params["clientCapabilities"]["_meta"]["terminal-auth"] = json!(true);
        // A page it asks to have opened (`elicitation/create`, `url` mode).
        params["clientCapabilities"]["elicitation"] = json!({ "url": {} });
        let initialized = match tokio::time::timeout(self.handshake_timeout, client.request("initialize", params)).await {
            Ok(Ok(initialized)) => initialized,
            Ok(Err(error)) => {
                client.close_stdin_for_teardown();
                shutdown_child(&mut child, self.kill_grace).await;
                return Err(error);
            }
            Err(_) => {
                client.close_stdin_for_teardown();
                shutdown_child(&mut child, self.kill_grace).await;
                return Err(HarnessError::Protocol(format!("{display_name} didn't start its sign-in")));
            }
        };
        let chosen = choose_auth_method(&initialized, method.as_deref());
        let Some(chosen) = chosen else {
            client.close_stdin_for_teardown();
            shutdown_child(&mut child, self.kill_grace).await;
            return Err(HarnessError::Protocol(format!("{display_name} offers no sign-in")));
        };
        // How it signs in through its own command, if it does: a terminal
        // method, else, for an agent that says it signs in in a terminal
        // (`agentCapabilities._meta["terminal-auth"]`), its own CLI with no
        // ACP arguments (Factory Droid's `droid`, whose `/login` is there).
        let terminal_method = choose_auth_method(&initialized, None)
            .into_iter()
            .chain(
                initialized
                    .get("authMethods")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|m| choose_auth_method(&json!({ "authMethods": [m] }), None)),
            )
            .find(|m| matches!(m, AuthMethod::Terminal { .. }));
        let signs_in_in_terminal = initialized
            .pointer("/agentCapabilities/_meta/terminal-auth")
            .is_some_and(|v| v.as_bool() == Some(true) || v.is_object());
        let own_cli = || -> Vec<String> {
            // The launch less the registry's ACP arguments at its end.
            let acp_args = self
                .spec
                .id
                .registry()
                .and_then(crate::acp_registry::record)
                .map(|r| r.args)
                .unwrap_or_default();
            let keep = if args.ends_with(&acp_args) { args.len() - acp_args.len() } else { args.len() };
            std::iter::once(exe.display().to_string()).chain(args[..keep].iter().cloned()).collect()
        };
        match chosen {
            AuthMethod::Agent(id) => {
                // ACP's own order: a session first, and `authenticate` only
                // when it answers auth_required. Signed in already: done.
                // Some agents start their sign-in there (Factory Droid mints
                // its device code in that answer, and its `authenticate`
                // then opens the page and waits for the pairing).
                let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
                let can_log_out = initialized.pointer("/agentCapabilities/auth/logout").is_some();
                let pages = on_progress.clone();
                let on_page = move |url: String| pages(SignInProgress::OpenBrowser(url));
                let on_page: &(dyn Fn(String) + Send + Sync) = &on_page;
                let mut verified: Result<(), HarnessError> = Ok(());
                for round in 0..2 {
                    let first = tokio::time::timeout(
                        self.model_discovery_timeout * 3,
                        request_draining_with(
                            &client,
                            &mut incoming,
                            AccessMode::FullAccess,
                            "session/new",
                            json!({ "cwd": home, "mcpServers": [] }),
                            Some(on_page),
                        ),
                    )
                    .await;
                    match first {
                        Ok(Ok(_)) => {
                            client.close_stdin_for_teardown();
                            shutdown_child(&mut child, self.kill_grace).await;
                            return Ok(());
                        }
                        // What it said (a device code to type in) is the
                        // sign-in's to show.
                        Ok(Err(error)) if still_signed_out(&error) => {
                            for line in error.to_string().lines().filter(|l| !l.trim().is_empty()) {
                                on_progress(SignInProgress::Output(line.trim().to_owned()));
                            }
                        }
                        _ => {}
                    }
                    let flow = request_draining_with(
                        &client,
                        &mut incoming,
                        AccessMode::FullAccess,
                        "authenticate",
                        json!({ "methodId": id }),
                        Some(on_page),
                    );
                    let result = match tokio::time::timeout(SIGN_IN_TIMEOUT, flow).await {
                        Ok(outcome) => outcome.map(|_| ()),
                        Err(_) => Err(HarnessError::Protocol(format!(
                            "{display_name} sign-in did not finish within {} minutes",
                            SIGN_IN_TIMEOUT.as_secs() / 60
                        ))),
                    };
                    // Signed in only if a session starts: some agents answer
                    // `authenticate` at once and sign nothing in.
                    verified = match result {
                        Ok(()) => {
                            let probe = request_draining_with(
                                &client,
                                &mut incoming,
                                AccessMode::FullAccess,
                                "session/new",
                                json!({ "cwd": home, "mcpServers": [] }),
                            Some(on_page),
                            );
                            match tokio::time::timeout(self.model_discovery_timeout * 3, probe).await {
                                Ok(Err(error)) if still_signed_out(&error) => Err(error),
                                // Started, or failed for another reason than
                                // sign-in (its models, its network): signed in.
                                _ => Ok(()),
                            }
                        }
                        Err(error) => Err(error),
                    };
                    // Still signed out: credentials it holds and rejects
                    // ("Authentication failed") keep some agents from starting
                    // a new sign-in at all (Factory Droid mints no code then,
                    // and its `authenticate` does nothing). Once, those go
                    // (ACP's `logout`, offered as `auth.logout`), and the
                    // sign-in starts over.
                    let rejected = matches!(&verified, Err(error) if still_signed_out(error));
                    if !(rejected && can_log_out && round == 0) {
                        break;
                    }
                    let logout = request_draining_with(
                        &client,
                        &mut incoming,
                        AccessMode::FullAccess,
                        "logout",
                        json!({}),
                        Some(on_page),
                    );
                    if !matches!(tokio::time::timeout(SIGN_OUT_TIMEOUT, logout).await, Ok(Ok(_))) {
                        break;
                    }
                }
                client.close_stdin_for_teardown();
                shutdown_child(&mut child, self.kill_grace).await;
                match verified {
                    Ok(()) => Ok(()),
                    Err(error) if still_signed_out(&error) => match terminal_method {
                        Some(method) => {
                            self.terminal_sign_in(method, &exe, &args, &command, &on_progress).await
                        }
                        None if signs_in_in_terminal => {
                            let line = own_cli().iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" ");
                            Err(HarnessError::Protocol(format!("{NEEDS_TERMINAL}{line}")))
                        }
                        None => Err(HarnessError::Protocol(format!(
                            "{display_name} still isn't signed in: {error}"
                        ))),
                    },
                    Err(error) => Err(error),
                }
            }
            terminal @ AuthMethod::Terminal { .. } => {
                client.close_stdin_for_teardown();
                shutdown_child(&mut child, self.kill_grace).await;
                self.terminal_sign_in(terminal, &exe, &args, &command, &on_progress).await
            }
        }
    }

    /// Whether a registry agent is signed in, asked without signing it in:
    /// `initialize`, then a session (ACP's own test; one refused with
    /// `auth_required` is signed out). Who it's signed in as, when it says
    /// (an email or account in its `_meta`), and the ways it offers to
    /// sign in. Errs when it can't tell (it didn't start, it timed out).
    pub async fn registry_sign_in_state(&self) -> Result<RegistrySignIn, HarnessError> {
        let (mut child, client, mut incoming, initialized) = self.start_registry().await?;
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        let session = tokio::time::timeout(
            self.model_discovery_timeout * 3,
            request_draining(
                &client,
                &mut incoming,
                AccessMode::FullAccess,
                "session/new",
                json!({ "cwd": home, "mcpServers": [] }),
            ),
        )
        .await;
        client.close_stdin_for_teardown();
        shutdown_child(&mut child, self.kill_grace).await;
        let display_name = self.spec.display_name;
        let signed_in = match session {
            Ok(Ok(started)) => Some(started),
            Ok(Err(error)) if still_signed_out(&error) => None,
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                return Err(HarnessError::Protocol(format!("{display_name} didn't say whether it's signed in")));
            }
        };
        let account = signed_in
            .as_ref()
            .and_then(|started| account_in(started.get("_meta")))
            .or_else(|| account_in(initialized.get("_meta")))
            .or_else(|| account_in(initialized.pointer("/agentInfo/_meta")));
        Ok(RegistrySignIn {
            signed_in: signed_in.is_some(),
            account,
            can_sign_out: initialized.pointer("/agentCapabilities/auth/logout").is_some(),
            methods: auth_methods(&initialized),
        })
    }

    /// Signs a registry agent out (ACP's `logout`, where it offers one).
    pub async fn sign_out_registry(&self) -> Result<(), HarnessError> {
        let (mut child, client, mut incoming, initialized) = self.start_registry().await?;
        let display_name = self.spec.display_name;
        let outcome = if initialized.pointer("/agentCapabilities/auth/logout").is_none() {
            Err(HarnessError::Protocol(format!("{display_name} doesn't offer signing out")))
        } else {
            let logout = request_draining(&client, &mut incoming, AccessMode::FullAccess, "logout", json!({}));
            match tokio::time::timeout(SIGN_OUT_TIMEOUT, logout).await {
                Ok(outcome) => outcome.map(|_| ()),
                Err(_) => Err(HarnessError::Protocol(format!("{display_name} didn't finish signing out"))),
            }
        };
        client.close_stdin_for_teardown();
        shutdown_child(&mut child, self.kill_grace).await;
        outcome
    }

    /// A registry agent started and initialized as a sign-in client
    /// (terminal sign-ins offered), its output discarded.
    async fn start_registry(&self) -> Result<(crate::process::Child, RpcClient, mpsc::Receiver<Incoming>, Value), HarnessError> {
        let display_name = self.spec.display_name;
        let (exe, args) = self.resolve_program(false).await?;
        let mut cmd = Command::new(&exe);
        cmd.args(&args);
        crate::compose_child_path(&mut cmd, &exe);
        if let Some(home) = std::env::var_os("HOME") {
            cmd.current_dir(home);
        }
        self.registry_environment(&mut cmd);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = crate::process::spawn_agent(&mut cmd).map_err(|e| {
            crate::executable::spawn_error(e, None, || crate::executable::binary_hint(&exe))
        })?;
        let (client, incoming) = match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => RpcClient::new(stdin, stdout),
            _ => {
                shutdown_child(&mut child, self.kill_grace).await;
                return Err(HarnessError::Protocol("agent child has no stdio".into()));
            }
        };
        let mut params = initialize_params(self.spec.id);
        params["clientCapabilities"]["auth"] = json!({ "terminal": true });
        params["clientCapabilities"]["_meta"]["terminal-auth"] = json!(true);
        match tokio::time::timeout(self.handshake_timeout, client.request("initialize", params)).await {
            Ok(Ok(initialized)) => Ok((child, client, incoming, initialized)),
            Ok(Err(error)) => {
                client.close_stdin_for_teardown();
                shutdown_child(&mut child, self.kill_grace).await;
                Err(error)
            }
            Err(_) => {
                client.close_stdin_for_teardown();
                shutdown_child(&mut child, self.kill_grace).await;
                Err(HarnessError::Protocol(format!("{display_name} didn't start")))
            }
        }
    }

    /// A terminal method run headless: a login that only needs the browser
    /// finishes; one that stops for typed input meets the end of its input
    /// and fails, handed to a terminal with its command ([`NEEDS_TERMINAL`]).
    async fn terminal_sign_in(
        &self,
        method: AuthMethod,
        exe: &Path,
        args: &[String],
        command: &(dyn Fn(&[String], &[(String, String)]) -> Command + Sync),
        on_progress: &std::sync::Arc<dyn Fn(SignInProgress) + Send + Sync>,
    ) -> Result<(), HarnessError> {
        let display_name = self.spec.display_name;
        let AuthMethod::Terminal { command: own, args: extra, env: extra_env } = method else {
            return Err(HarnessError::Protocol("not a terminal sign-in".into()));
        };
        // Its own command (the older `_meta` form): that program with these
        // arguments alone; a bare name is the agent's (its install) or on
        // PATH. Else the agent's launch with these arguments after it.
        let (mut cmd, line): (Command, Vec<String>) = match own {
            Some(program) => {
                let path = PathBuf::from(&program);
                let resolved = if path.is_absolute() {
                    path
                } else if exe.file_name().is_some_and(|n| n == path.as_os_str()) {
                    exe.to_path_buf()
                } else {
                    find_on_paths(&program, Vec::new()).unwrap_or(path)
                };
                let mut cmd = command(&[], &extra_env);
                let mut replaced = Command::new(&resolved);
                replaced.args(&extra);
                crate::compose_child_path(&mut replaced, &resolved);
                if let Some(home) = std::env::var_os("HOME") {
                    replaced.current_dir(home);
                }
                // (The environment the agent's own launch gets, kept.)
                self.registry_environment(&mut replaced);
                for (key, value) in cmd.as_std().get_envs() {
                    if let Some(value) = value {
                        replaced.env(key, value);
                    }
                }
                cmd = replaced;
                let line = std::iter::once(resolved.display().to_string()).chain(extra.iter().cloned()).collect();
                (cmd, line)
            }
            None => {
                let cmd = command(&extra, &extra_env);
                let line = std::iter::once(exe.display().to_string())
                    .chain(args.iter().cloned())
                    .chain(extra.iter().cloned())
                    .collect();
                (cmd, line)
            }
        };
        cmd.env("TERM", "dumb")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut login = crate::process::spawn_agent(&mut cmd).map_err(|e| {
            crate::executable::spawn_error(e, None, || crate::executable::binary_hint(exe))
        })?;
        let mut readers = Vec::new();
        if let Some(out) = login.stdout.take() {
            readers.push(tokio::spawn(report_lines(out, on_progress.clone())));
        }
        if let Some(err) = login.stderr.take() {
            readers.push(tokio::spawn(report_lines(err, on_progress.clone())));
        }
        let status = match tokio::time::timeout(SIGN_IN_TIMEOUT, login.wait()).await {
            Ok(status) => status?,
            Err(_) => {
                shutdown_child(&mut login, self.kill_grace).await;
                return Err(HarnessError::Protocol(format!(
                    "{display_name} sign-in did not finish within {} minutes",
                    SIGN_IN_TIMEOUT.as_secs() / 60
                )));
            }
        };
        for reader in readers {
            let _ = reader.await;
        }
        if status.success() {
            return Ok(());
        }
        let line = line.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" ");
        Err(HarnessError::Protocol(format!("{NEEDS_TERMINAL}{line}")))
    }

    /// Use a fixed agent binary instead of PATH/known-location resolution.
    pub fn with_executable(mut self, path: impl Into<PathBuf>) -> Self {
        self.executable = Some(path.into());
        self
    }

    /// Test seam: tail subagent transcripts from this sessions root instead
    /// of the agent's real one (`~/.grok/sessions`).
    #[doc(hidden)]
    pub fn with_sessions_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.sessions_root = Some(root.into());
        self
    }

    /// Tune the interrupt→SIGTERM→SIGKILL escalation timing.
    pub fn with_graces(mut self, interrupt_grace: Duration, kill_grace: Duration) -> Self {
        self.interrupt_grace = interrupt_grace;
        self.kill_grace = kill_grace;
        self
    }

    /// Tune the handshake bound (tests shrink it; default 120s).
    pub fn with_handshake_timeout(mut self, timeout: Duration) -> Self {
        self.handshake_timeout = timeout;
        self
    }

    /// Tune the turn-stop bound (tests shrink it; default 12s).
    #[doc(hidden)]
    pub fn with_stop_timeout(mut self, timeout: Duration) -> Self {
        self.stop_timeout = timeout;
        self
    }

    /// Tune the `session/load` bound (tests shrink it; default 90s).
    #[doc(hidden)]
    pub fn with_session_load_timeout(mut self, timeout: Duration) -> Self {
        self.session_load_timeout = timeout;
        self
    }

    /// Tune the model-probe bound (tests shrink it; OpenCode defaults to the
    /// same five-minute, environment-overridable budget as its real startup).
    #[doc(hidden)]
    pub fn with_model_discovery_timeout(mut self, timeout: Duration) -> Self {
        self.model_discovery_timeout = timeout;
        self
    }

    /// Test seam: the program `run` would spawn (the adapter binary, or —
    /// for a managed npm adapter — its installed entry, else npm as the
    /// installer that would run first).
    #[doc(hidden)]
    pub fn launch_program(&self) -> Result<PathBuf, HarnessError> {
        match self.resolve_launch()? {
            Launch::Program(program, _) => Ok(program),
            Launch::Managed { pin, bin_name, .. } => {
                match crate::adapter_install::installed_entry(&pin, bin_name) {
                    Some(entry) => Ok(entry),
                    None => crate::adapter_install::find_npm()
                        .ok_or_else(|| HarnessError::NotInstalled(self.spec.install_hint.into())),
                }
            }
            Launch::Archive { entry, .. } => Ok(entry),
        }
    }

    /// Resolve what to spawn: an explicit/installed adapter binary, or the
    /// managed install of the spec's pinned npm package. `NotInstalled` only
    /// when neither the binary nor the machinery to install it (npm) exists.
    fn find_server(&self) -> Option<PathBuf> {
        find_on_paths(self.spec.executable, (self.spec.extra_paths)()).or_else(|| {
            if self.spec.id == HarnessId::Antigravity {
                ["agy_acp_server.par", "agy_acp_server.exe"]
                    .into_iter()
                    .find_map(|name| find_on_paths(name, (self.spec.cli_extra_paths)()))
            } else {
                None
            }
        })
    }

    fn installed_archive_entry(&self) -> Option<PathBuf> {
        if self.spec.id == HarnessId::Antigravity {
            return newest_antigravity_install().map(|(_, entry)| entry);
        }
        crate::archive_install::installed_entry(self.spec.archive.as_ref()?)
    }

    fn antigravity_launch_args(&self, program: &Path, spec_args: &[String]) -> Vec<String> {
        if self.spec.id == HarnessId::Antigravity && is_unified_antigravity_cli(program) {
            vec!["acp".to_owned(), "--disable-telemetry".to_owned()]
        } else {
            spec_args.to_vec()
        }
    }

    fn resolve_launch(&self) -> Result<Launch, HarnessError> {
        let spec_args: Vec<String> = self.spec.args.iter().map(|a| a.to_string()).collect();
        if let (HarnessId::Registry(agent), None) = (self.spec.id, &self.executable) {
            let (program, args, _env) = crate::acp_registry::launch(agent)?;
            return Ok(Launch::Program(program, args));
        }
        if let Some(p) = &self.executable {
            return crate::executable::validate_native_override(p).map(|program| {
                let args = self.antigravity_launch_args(&program, &spec_args);
                Launch::Program(program, args)
            });
        }
        if let Some(p) = std::env::var_os(self.spec.env_override)
            && !p.is_empty()
        {
            return crate::executable::validate_native_override(&PathBuf::from(p)).map(|program| {
                let args = self.antigravity_launch_args(&program, &spec_args);
                Launch::Program(program, args)
            });
        }
        // For Antigravity, prefer Zeron's managed install before falling back
        // to legacy `agy_acp_server` on PATH (and never pick up an IDE wrapper
        // named `antigravity` from PATH unless explicitly overridden).
        if self.spec.id == HarnessId::Antigravity {
            if let Some(entry) = self.installed_archive_entry() {
                let args = self.antigravity_launch_args(&entry, &spec_args);
                return Ok(Launch::Archive { entry, args });
            }
            if let Some(found) = self.find_server() {
                let args = self.antigravity_launch_args(&found, &spec_args);
                return Ok(Launch::Program(found, args));
            }
            return Err(HarnessError::NotInstalled(self.spec.install_hint.into()));
        }
        if let Some(found) = self.find_server() {
            return Ok(Launch::Program(found, spec_args));
        }
        if let Some(pkg) = self.spec.npm_package {
            let pin = crate::adapter_install::NpmPin::parse(pkg);
            if crate::adapter_install::installed_entry(&pin, self.spec.executable).is_some()
                || crate::adapter_install::find_npm().is_some()
            {
                return Ok(Launch::Managed {
                    pin,
                    bin_name: self.spec.executable,
                    args: spec_args,
                });
            }
        }
        if self.spec.archive.is_some() {
            let entry = self
                .installed_archive_entry()
                .ok_or_else(|| HarnessError::NotInstalled(self.spec.install_hint.into()))?;
            return Ok(Launch::Archive {
                entry,
                args: spec_args,
            });
        }
        Err(HarnessError::NotInstalled(self.spec.install_hint.into()))
    }

    /// Resolve to a concrete (program, args), running the managed install if
    /// it hasn't completed yet. `block_on_install: false` (discovery paths)
    /// never waits on npm: it kicks the install in the background and errors
    /// out, so a picker open falls back to the static catalog instead of
    /// stalling for however long a 500MB dependency tree takes to land.
    /// Resolve the server, optionally waiting for its managed installation.
    #[doc(hidden)]
    pub async fn resolve_program(
        &self,
        block_on_install: bool,
    ) -> Result<(PathBuf, Vec<String>), HarnessError> {
        match self.resolve_launch()? {
            Launch::Program(program, args) => Ok((program, args)),
            Launch::Managed {
                pin,
                bin_name,
                args,
            } => {
                let entry = match crate::adapter_install::installed_entry(&pin, bin_name) {
                    Some(entry) => entry,
                    None if block_on_install => {
                        crate::adapter_install::ensure_installed(
                            pin,
                            bin_name,
                            self.spec.display_name,
                        )
                        .await?
                    }
                    None => {
                        let display_name = self.spec.display_name;
                        tokio::spawn(async move {
                            if let Err(e) = crate::adapter_install::ensure_installed(
                                pin,
                                bin_name,
                                display_name,
                            )
                            .await
                            {
                                tracing::warn!(
                                    target: "zeron_harness::adapter_install",
                                    "background adapter install failed: {e}"
                                );
                            }
                        });
                        return Err(HarnessError::Protocol(format!(
                            "{} adapter is installing in the background",
                            self.spec.display_name
                        )));
                    }
                };
                let (program, mut node_args) = crate::adapter_install::launch_for_entry(&entry)?;
                node_args.extend(args);
                Ok((program, node_args))
            }
            Launch::Archive { entry, args } => Ok((entry, args)),
        }
    }

    /// The agent's own CLI running `args` (`grok login`, `hermes auth add`),
    /// resolved exactly as a launch resolves it — the env override, PATH, the
    /// login shell, install dirs, the managed npm install — minus the ACP
    /// server arguments. Only meaningful for agents whose server IS their CLI
    /// (Grok, Devin, Hermes); Pi's server is a separate adapter.
    pub async fn cli_command(&self, args: &[&str]) -> Result<Command, HarnessError> {
        let (exe, mut launch_args) = self.resolve_program(false).await?;
        let prefix = launch_args.len().saturating_sub(self.spec.args.len());
        launch_args.truncate(prefix);
        let mut cmd = Command::new(&exe);
        cmd.args(launch_args).args(args);
        crate::compose_child_path(&mut cmd, &exe);
        Ok(cmd)
    }

    fn configure_adapter_environment(&self, cmd: &mut Command, executable: &Path) {
        if self.spec.id == HarnessId::Antigravity
            && let Some(parent) = executable.parent()
        {
            let sibling = parent.join("localharness_external");
            if sibling.is_file() {
                cmd.env("ANTIGRAVITY_HARNESS_PATH", sibling);
                cmd.env("PYTHONUNBUFFERED", "1");
            }
        }
    }

    /// A registry agent's environment, as its registry entry gives it.
    fn registry_environment(&self, cmd: &mut Command) {
        if let (HarnessId::Registry(agent), None) = (self.spec.id, &self.executable)
            && let Ok((_, _, env)) = crate::acp_registry::launch(agent)
        {
            for (key, value) in env {
                cmd.env(key, value);
            }
        }
    }

    fn adapter_scratch(&self) -> Result<Option<ScratchDir>, HarnessError> {
        Ok(matches!(self.resolve_launch()?, Launch::Archive { .. })
            .then(|| ScratchDir::new(self.spec.executable))
            .transpose()?)
    }

    async fn spawn_agent(
        &self,
        cwd: Option<&str>,
        block_on_install: bool,
        extra_args: &[String],
        _mcp: Option<&zeron_proto::McpServer>,
        run_env: &std::collections::BTreeMap<String, String>,
        enable_thoughts_proxy: bool,
        access: Option<AccessMode>,
    ) -> Result<Spawned, HarnessError> {
        let (exe, args) = self.resolve_program(block_on_install).await?;
        let mut cmd = Command::new(&exe);
        cmd.args(args);
        cmd.args(extra_args);
        child::configure(&mut cmd);
        crate::compose_child_path(&mut cmd, &exe);
        self.configure_adapter_environment(&mut cmd, &exe);
        if let Some(cwd) = cwd.filter(|c| !c.is_empty()) {
            cmd.current_dir(cwd);
        }
        self.registry_environment(&mut cmd);
        if self.spec.id == HarnessId::Antigravity {
            let effective_home = run_env
                .get("GEMINI_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .map(Ok)
                .unwrap_or_else(antigravity_paths::home)?;
            if is_unified_antigravity_cli(&exe) {
                ensure_antigravity_oauth_token(&effective_home);
                cmd.arg("--gemini-dir")
                    .arg(&effective_home)
                    .args(["--app-data-dir", "antigravity-acp"]);
                if access == Some(AccessMode::FullAccess) {
                    cmd.arg("--dangerously-skip-permissions");
                }
                cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "1");
                if antigravity_reads_token_file(&effective_home)
                    || antigravity_oauth_token_file(&effective_home).is_file()
                {
                    for &(key, value) in ANTIGRAVITY_FILE_STORAGE_ENV {
                        cmd.env(key, value);
                    }
                }
            } else if antigravity_reads_token_file(&effective_home) {
                cmd.env("AGY_ACP_FORCE_FILE_STORAGE", "1");
            }
            cmd.env("GEMINI_HOME", &effective_home);
            match noop_browser() {
                Ok(browser) => {
                    cmd.env("BROWSER", browser);
                }
                // an unsuppressed browser only matters if the server asks
                // for sign-in, which the prompt watchers then stop.
                Err(error) => {
                    tracing::warn!(%error, "Antigravity browser suppression is unavailable")
                }
            }
        }
        let scratch = self.adapter_scratch()?;
        if let Some(dir) = &scratch {
            dir.apply(&mut cmd);
        }
        let thoughts_proxy = if self.spec.id == HarnessId::Antigravity && enable_thoughts_proxy {
            match ccpa_thoughts::ThoughtsProxy::start(run_env).await {
                Ok(proxy) => proxy,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        "Antigravity CCPA thoughts proxy failed to start; running without thought summary injection"
                    );
                    None
                }
            }
        } else {
            None
        };
        crate::apply_run_env(&mut cmd, run_env);
        if let Some(proxy) = &thoughts_proxy {
            cmd.env(ccpa_thoughts::CCPA_BASE_URL_ENV, proxy.base_url());
            cmd.env(ccpa_thoughts::CLOUD_CODE_URL_ENV, proxy.base_url());
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let child = crate::process::spawn_agent(&mut cmd).map_err(|e| {
            let cwd = cwd.filter(|c| !c.is_empty()).map(std::path::Path::new);
            crate::executable::spawn_error(e, cwd, || crate::executable::binary_hint(&exe))
        })?;
        let mut child = Child::new(child);
        if !exits_on_stdin_eof(self.spec.id) {
            crate::process::ignores_stdin_eof(&mut child);
        }
        let stderr_tail = crate::StderrTail::default();
        let sign_in_prompted = CancellationToken::new();
        if let Some(stderr) = child.stderr.take() {
            let tail = stderr_tail.clone();
            let prompted = sign_in_prompted.clone();
            let harness = self.spec.id;
            tokio::spawn(async move {
                let mut lines = crate::lossy_lines::lossy_lines(stderr);
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(target: "zeron_harness::acp", "stderr: {line}");
                    tail.push(&line);
                    if is_sign_in_prompt(harness, &line) {
                        prompted.cancel();
                    }
                }
                tail.close();
            });
        }
        let guards = ChildGuards {
            _scratch: scratch,
            thoughts_proxy,
        };
        Ok((guards, child, stderr_tail, sign_in_prompted))
    }

    /// Short-lived discovery run for [`Harness::commands`]: initialize, scan
    /// the response, then try one unauthenticated `session/new` and wait
    /// briefly for `available_commands_update`. Best-effort — an agent that
    /// refuses sessions before login still surfaces whatever the handshake
    /// advertised.
    async fn discover_commands(
        &self,
        cwd: Option<&std::path::Path>,
    ) -> Result<Vec<SlashCommand>, HarnessError> {
        let (_guards, mut child, _stderr, sign_in_prompted) = self
            .spawn_agent(
                cwd.and_then(|p| p.to_str()),
                false,
                &[],
                None,
                &Default::default(),
                false,
                None,
            )
            .await?;
        let (client, mut incoming) = match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => {
                client_with_sign_in_prompt(stdin, stdout, self.spec.id, &sign_in_prompted)
            }
            _ => {
                child.shutdown(self.kill_grace).await;
                return Err(HarnessError::Protocol("agent child has no stdio".into()));
            }
        };
        let discovery = async {
            let init = client
                .request("initialize", initialize_params(self.spec.id))
                .await?;
            let mut commands = scan_available_commands(&init);
            {
                let cwd = cwd
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_else(crate::executable::home_or_current_dir);
                let session = client
                    .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
                    .await;
                if session.is_ok() {
                    // The update usually arrives within milliseconds of the
                    // session response; 2s bounds a quiet agent.
                    let deadline = tokio::time::sleep(Duration::from_secs(2));
                    tokio::pin!(deadline);
                    loop {
                        tokio::select! {
                            inc = incoming.recv() => match inc {
                                Some(Incoming::Notification { method, params })
                                    if method == "session/update" =>
                                {
                                    let update = params.get("update").cloned().unwrap_or(Value::Null);
                                    if update.get("sessionUpdate").and_then(Value::as_str)
                                        == Some("available_commands_update")
                                    {
                                        commands = parse_commands(update.get("availableCommands"));
                                        break;
                                    }
                                }
                                Some(Incoming::Request { id, .. }) => {
                                    client.respond_error(&id, -32601, "unsupported during discovery");
                                }
                                Some(_) => {}
                                None => break,
                            },
                            _ = &mut deadline => break,
                        }
                    }
                }
            }
            Ok::<Vec<SlashCommand>, HarnessError>(commands)
        };
        let discovery =
            unless_sign_in_prompted(discovery, &sign_in_prompted, self.spec.display_name);
        let result = tokio::time::timeout(self.model_discovery_timeout, discovery).await;
        client.close_stdin_for_teardown();
        child.shutdown(self.kill_grace).await;
        match result {
            Ok(inner) => inner,
            Err(_) => Err(HarnessError::Protocol("command discovery timed out".into())),
        }
    }

    /// One short-lived probe for the agent's real model list: initialize →
    /// `session/new`, then read the response's first-class `models`
    /// (SessionModelState) with the `model` config option as fallback. The
    /// wire is the source of truth — the spec's static catalog only enriches
    /// matching entries and names the pick when the agent advertises nothing.
    async fn discover_models(&self) -> Result<Vec<Model>, HarnessError> {
        // (A Cloud machine's credential keys for this agent: crate::catalog_env.)
        let env = crate::catalog_env::get(self.id());
        let (_guards, mut child, stderr_tail, sign_in_prompted) = self
            .spawn_agent(None, false, &[], None, &env, false, None)
            .await?;
        let (client, incoming) = match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => {
                client_with_sign_in_prompt(stdin, stdout, self.spec.id, &sign_in_prompted)
            }
            _ => {
                child.shutdown(self.kill_grace).await;
                return Err(HarnessError::Protocol("agent child has no stdio".into()));
            }
        };
        // Nothing here reads the incoming channel, yet the reader blocks on
        // it once full — before parsing the session/new response — and a
        // server request left unanswered can stall the agent. Drain it.
        let drain = tokio::spawn(drain_discovery_incoming(client.clone(), incoming));
        let discovery = async {
            client
                .request("initialize", initialize_params(self.spec.id))
                .await?;
            let cwd = crate::executable::home_or_current_dir();
            let session = client
                .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
                .await?;
            let mut models = models_from_session(&session, &(self.spec.models)());
            if self.spec.id == HarnessId::Hermes {
                hermes_names::fold_context_variants(&mut models);
                hermes_names::keep_runnable(&mut models);
                // (What a chat naming no model runs: `run`'s choice too.)
                let active = hermes_names::active_provider().await;
                let chosen = hermes_names::chosen_for_none(&session, active.as_deref());
                hermes_names::mark_default(&mut models, chosen.as_deref());
            }
            // Prompt-convention modes (Claude Ultrathink) extend any real
            // ladder — never an effort-less model's empty one.
            for model in &mut models {
                if !model.reasoning_levels.is_empty() {
                    for extra in self.spec.ladder_extras {
                        if !model.reasoning_levels.contains(extra) {
                            model.reasoning_levels.push(*extra);
                        }
                    }
                }
            }
            if self.spec.effort_in_model_id {
                models = group_effort_variants(models);
            }
            Ok::<Vec<Model>, HarnessError>(models)
        };
        let discovery =
            unless_sign_in_prompted(discovery, &sign_in_prompted, self.spec.display_name);
        let result = tokio::time::timeout(self.model_discovery_timeout, discovery).await;
        drain.abort();
        client.close_stdin_for_teardown();
        // Hermes's names come from a file, read on a blocking thread while
        // the agent shuts down: neither waits on the other, and no async
        // worker is held by file reads.
        let result = match result {
            Ok(Ok(models)) if self.spec.id == HarnessId::Hermes => {
                // (Named within a few seconds, or kept as they are: a slow
                // disk never holds up the model list.)
                let unnamed = models.clone();
                let naming = tokio::task::spawn_blocking(move || {
                    let mut models = models;
                    hermes_names::name_models(&mut models);
                    models
                });
                child.shutdown(self.kill_grace).await;
                match tokio::time::timeout(HERMES_NAMING_WAIT, naming).await {
                    Ok(Ok(models)) => Ok(Ok(models)),
                    Ok(Err(error)) => Ok(Err(HarnessError::Protocol(format!(
                        "naming Hermes models failed: {error}"
                    )))),
                    Err(_) => {
                        tracing::debug!("naming Hermes models took too long; models keep their ids");
                        Ok(Ok(unnamed))
                    }
                }
            }
            result => {
                child.shutdown(self.kill_grace).await;
                result
            }
        };
        match result {
            Ok(inner) => inner,
            Err(_) => {
                let mut error = format!(
                    "{} model discovery did not complete within {}s",
                    self.spec.display_name,
                    self.model_discovery_timeout.as_secs()
                );
                if let Some(stderr) = stderr_tail.snapshot() {
                    error.push_str("; stderr: ");
                    error.push_str(&stderr);
                }
                Err(HarnessError::Protocol(error))
            }
        }
    }
}

/// Map an advertised `thought_level` value id onto zeron's ladder.
fn reasoning_from_value(value: &str) -> Option<ReasoningLevel> {
    match norm_id(value).as_str() {
        "minimal" => Some(ReasoningLevel::Minimal),
        "low" => Some(ReasoningLevel::Low),
        "medium" => Some(ReasoningLevel::Medium),
        "high" => Some(ReasoningLevel::High),
        "xhigh" | "extrahigh" => Some(ReasoningLevel::XHigh),
        "max" => Some(ReasoningLevel::Max),
        "ultra" => Some(ReasoningLevel::Ultra),
        "ultracode" => Some(ReasoningLevel::Ultracode),
        "ultrathink" => Some(ReasoningLevel::Ultrathink),
        _ => None,
    }
}

/// Derive the model list a `session/new` response advertises. The `model`
/// config option's choices come FIRST, the legacy first-class `models` state
/// is only a fallback: the org adapters enumerate one `availableModels` entry
/// per model × effort combination on that deprecated surface (Zed dropped it
/// entirely), while their `configOptions` carry base model ids with effort as
/// a separate `thought_level` option. `[1m]`-suffixed long-context variants
/// collapse into the base model's Context Window trait, matching the static
/// catalogs. Traits come off the wire too — every select/boolean config
/// option outside mode/model/thought_level becomes a `ModelOption` — so
/// unmatched models keep fast mode etc.; the catalog only enriches matched
/// ids with label/description/per-model ladders.
fn models_from_session(session_response: &Value, catalog: &[Model]) -> Vec<Model> {
    let mut models = models_from_session_wire(session_response, catalog);
    for model in &mut models {
        split_provider_label(model);
    }
    models
}

/// A model an agent names `<provider>:<model>` and labels
/// `<Provider> · <model>` (Hermes: `anthropic:claude-fable-5.1`, "Anthropic ·
/// claude-fable-5.1"): its label is the model, and its provider rides on
/// `provider`, named as people say it (`openai-codex` → Codex, as for Pi and
/// OpenCode), else as the agent wrote it. The picker shows it beside the
/// name, like every agent that reaches models through several providers.
fn split_provider_label(model: &mut Model) {
    if model.provider.is_some() {
        return;
    }
    let Some((pid, _)) = model.id.split_once(':') else {
        return;
    };
    let Some((written, name)) = model.label.split_once(" \u{b7} ") else {
        return;
    };
    let (pid, written, name) = (pid.trim(), written.trim(), name.trim());
    if pid.is_empty() || written.is_empty() || name.is_empty() {
        return;
    }
    let known = crate::pi::provider_name(pid);
    // (A name the map only spelled out from the id reads worse than the
    // agent's own: keep the agent's then.)
    let spelled = pid
        .split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ");
    let provider_name = if known == spelled { written.to_owned() } else { known };
    model.label = name.to_owned();
    model.provider = Some(zeron_proto::ModelProvider {
        id: pid.to_owned(),
        name: provider_name,
    });
}

fn models_from_session_wire(session_response: &Value, catalog: &[Model]) -> Vec<Model> {
    let config_options = session_response
        .get("configOptions")
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default();

    let mut ladder: Vec<ReasoningLevel> = config_options
        .iter()
        .find(|o| o.get("category").and_then(Value::as_str) == Some("thought_level"))
        .and_then(|o| o.get("options").and_then(Value::as_array))
        .map(|opts| {
            opts.iter()
                .filter_map(|o| o.get("value").and_then(Value::as_str))
                .filter_map(reasoning_from_value)
                .collect()
        })
        .unwrap_or_default();
    ladder.sort_unstable();
    ladder.dedup();
    let wire_options: Vec<ModelOption> = config_options
        .iter()
        .filter_map(trait_from_config_option)
        .collect();
    // agy_acp_server 1.5+ exposes grouped model families in `configOptions[model]`
    // alongside only the *current* model's `thought_level` options (e.g. flash's
    // low/medium/high), while `models.availableModels` still lists every concrete
    // `<family>-<level>` variant. Recover each family's exact ladder from those
    // variants so models with extra levels (Neon/Hydrogen XHigh) keep them in the
    // picker instead of inheriting the default model's narrower ladder.
    let wire_variant_levels: std::collections::HashMap<String, Vec<ReasoningLevel>> =
        session_response
            .get("models")
            .and_then(|m| m.get("availableModels"))
            .and_then(Value::as_array)
            .map(|available| {
                let choices = available.iter().filter_map(|m| {
                    let id = m.get("modelId").and_then(Value::as_str)?;
                    let name = m.get("name").and_then(Value::as_str).unwrap_or(id);
                    Some((id, name))
                });
                effort_groups(choices)
                    .into_iter()
                    .filter(|group| !group.variants.is_empty())
                    .map(|group| {
                        let mut levels: Vec<ReasoningLevel> =
                            group.variants.into_iter().map(|(level, _)| level).collect();
                        levels.sort_unstable();
                        levels.dedup();
                        (group.id, levels)
                    })
                    .collect()
            })
            .unwrap_or_default();

    let exact = |id: &str| catalog.iter().find(|m| norm_id(&m.id) == norm_id(id));
    // Family-alias catalog row: the claude adapter advertises bare aliases
    // (`opus`, `sonnet`, `haiku`) meaning "the current generation" — match
    // them to the first (flagship-ordered) catalog row of that family so
    // the picker shows the curated label/ladder ("Opus 5.5") instead of the
    // terse alias. Alphabetic-only ids ONLY: versioned ids
    // (`gpt-5.2-codex`) must never fuzzy-match a foreign row.
    let alias = |id: &str| {
        let norm = norm_id(id);
        (!norm.is_empty() && norm.chars().all(|c| c.is_ascii_alphabetic()))
            .then(|| catalog.iter().find(|m| norm_id(&m.id).contains(&norm)))
            .flatten()
    };
    let build = |id: &str,
                 name: Option<&str>,
                 description: Option<&str>,
                 options: Vec<ModelOption>|
     -> Model {
        let exact = exact(id);
        let aliased = if exact.is_none() { alias(id) } else { None };
        let known = exact.or(aliased);
        // The wire name wins for real ids; an ALIAS row's terse wire name
        // ("Opus") loses to the curated family label/description.
        Model {
            default: false,
            id: id.to_owned(),
            label: aliased
                .map(|m| m.label.clone())
                .or_else(|| name.map(str::to_owned))
                .or_else(|| known.map(|m| m.label.clone()))
                .unwrap_or_else(|| id.to_owned()),
            provider: None,
            description: aliased
                .and_then(|m| m.description.clone())
                .or_else(|| description.map(str::to_owned))
                .or_else(|| known.and_then(|m| m.description.clone())),
            reasoning_levels: wire_variant_levels
                .get(id)
                .cloned()
                .or_else(|| {
                    known
                        .filter(|m| !m.reasoning_levels.is_empty())
                        .map(|m| m.reasoning_levels.clone())
                })
                .unwrap_or_else(|| ladder.clone()),
            options,
        }
    };

    let model_select: Vec<&Value> = config_options
        .iter()
        .find(|o| {
            o.get("category").and_then(Value::as_str) == Some("model")
                && o.get("id").and_then(Value::as_str) != Some("provider")
        })
        .and_then(|o| o.get("options").and_then(Value::as_array))
        .map(|opts| opts.iter().collect())
        .unwrap_or_default();
    if !model_select.is_empty() {
        let raw_ids: Vec<&str> = model_select
            .iter()
            .filter_map(|o| o.get("value").and_then(Value::as_str))
            .collect();
        // `default` is an ALIAS row (Claude Code's "Default (recommended)"),
        // duplicating whichever real model the CLI resolves it to — dropped
        // whenever a real row exists (it read as clutter in the picker, user
        // request). Send-side, a chat that saved `default` still matches the
        // advertised value exactly.
        let has_real = raw_ids.iter().any(|id| norm_id(id) != "default");
        return model_select
            .iter()
            .filter_map(|o| {
                let id = o.get("value").and_then(Value::as_str)?;
                if has_real && norm_id(id) == "default" {
                    return None;
                }
                let name = o.get("name").and_then(Value::as_str);
                let description = o.get("description").and_then(Value::as_str);
                let mut options = wire_options.clone();
                if let Some(base) = strip_context_hint(id) {
                    // A 1M variant with its bare base advertised too folds
                    // into THAT row's Context Window trait (added below).
                    if raw_ids.contains(&base) {
                        return None;
                    }
                    // Orphan 1M variant (`opus[1m]` with no bare `opus` —
                    // the CLI pins the 1M window): present it AS the base
                    // model with the trait defaulting to 1M, instead of a
                    // one-off "Opus (1M context)" row (user request). The
                    // send path recomposes the advertised id via
                    // `pick_model_value`'s compose/family fallback.
                    let mut window = crate::claude::catalog::context_window();
                    window.default_choice = "1m".into();
                    options.push(window);
                    return Some(build(
                        base,
                        name.map(strip_trailing_parenthetical)
                            .filter(|n| !n.is_empty()),
                        description,
                        options,
                    ));
                }
                if raw_ids
                    .iter()
                    .any(|raw| strip_context_hint(raw) == Some(id))
                {
                    options.push(crate::claude::catalog::context_window());
                }
                Some(build(id, name, description, options))
            })
            .collect();
    }

    // Legacy fallback for agents predating session config options. The
    // catalog's own option sets apply here — nothing arrives on the wire.
    session_response
        .get("models")
        .and_then(|m| m.get("availableModels"))
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            let id = m.get("modelId").and_then(Value::as_str)?;
            Some(build(
                id,
                m.get("name").and_then(Value::as_str),
                m.get("description").and_then(Value::as_str),
                exact(id).map(|k| k.options.clone()).unwrap_or_default(),
            ))
        })
        .collect()
}

/// A session config option surfaced as a Traits-dropdown section. Mode is
/// zeron's own (set from the run's access mode), model rides the model rows,
/// and thought_level is the Reasoning ladder — everything else the agent
/// advertises (fast mode, collaboration mode, agent persona, …) passes
/// through. `currentValue` doubles as the default: it is the state the
/// session opens in. Booleans render as an off/on select, mirroring the
/// catalogs (zeron never declares the boolean config capability, so adapters
/// send selects, but handle the shape defensively).
fn trait_from_config_option(option: &Value) -> Option<ModelOption> {
    if matches!(
        option.get("category").and_then(Value::as_str),
        Some("mode" | "model" | "thought_level")
    ) {
        return None;
    }
    let id = option.get("id").and_then(Value::as_str)?;
    let label = option.get("name").and_then(Value::as_str).unwrap_or(id);
    match option.get("type").and_then(Value::as_str)? {
        "select" => {
            let choices: Vec<ModelOptionChoice> = option
                .get("options")
                .and_then(Value::as_array)?
                .iter()
                .filter_map(|c| {
                    let id = c.get("value").and_then(Value::as_str)?;
                    Some(ModelOptionChoice {
                        id: id.to_owned(),
                        label: c
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or(id)
                            .to_owned(),
                    })
                })
                .collect();
            let default_choice = option
                .get("currentValue")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| choices.first().map(|c| c.id.clone()))?;
            (choices.len() > 1).then(|| ModelOption {
                id: id.to_owned(),
                label: label.to_owned(),
                choices,
                default_choice,
            })
        }
        "boolean" => Some(ModelOption {
            id: id.to_owned(),
            label: label.to_owned(),
            choices: vec![
                ModelOptionChoice {
                    id: "off".into(),
                    label: "Off".into(),
                },
                ModelOptionChoice {
                    id: "on".into(),
                    label: "On".into(),
                },
            ],
            default_choice: if option.get("currentValue") == Some(&Value::Bool(true)) {
                "on".into()
            } else {
                "off".into()
            },
        }),
        _ => None,
    }
}

#[async_trait]
impl Harness for AcpHarness {
    fn id(&self) -> HarnessId {
        self.spec.id
    }
    fn display_name(&self) -> &str {
        self.spec.display_name
    }
    fn authoritative_prompt_end(&self) -> bool {
        // ACP session/prompt owns the turn until its response. The engine's
        // quiet watchdog must not park a still-pending model request either.
        true
    }
    /// `session/cancel` settles the prompt `cancelled`; the agent process
    /// and its session take the next `session/prompt`.
    fn stops_turn_in_place(&self) -> bool {
        true
    }
    /// The default comparison plus the access the run resolves to: it
    /// ignores `auto_approve`, which makes a run full access.
    fn same_runtime(&self, live: &RunRequest, next: &RunRequest) -> bool {
        live.model == next.model
            && live.reasoning == next.reasoning
            && crate::same_model_options(&live.model_options, &next.model_options)
            && live.cwd == next.cwd
            && live.access == next.access
            && live.plan == next.plan
            && self.access_for(live) == self.access_for(next)
    }
    /// The session's model, effort and model options are selected over the
    /// protocol (`session/set_model`, `session/set_config_option`), so a
    /// change applies between turns without a new agent. Clearing one back
    /// to the agent's default cannot be expressed that way, and neither can
    /// a change of access mode: the permissions the agent asks for follow
    /// the session mode chosen at launch, so a new mode gets a new agent.
    fn reconfigures_in_place(&self, live: &RunRequest, next: &RunRequest) -> bool {
        // `access_for` below: for Grok an Auto/Full change is a different
        // `_meta` on the session, so it gets a new agent like any mode.
        live.cwd == next.cwd
            && self.access_for(next).is_some()
            && self.access_for(live) == self.access_for(next)
            && (next.model.is_some() || live.model.is_none())
            && (next.reasoning.is_some() || live.reasoning.is_none())
            && live
                .model_options
                .keys()
                .all(|key| next.model_options.contains_key(key))
    }

    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        self.spec.steering_mode
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        self.spec.reasoning_levels
    }
    /// Per agent (see `AcpAgentSpec::access_modes`). None of them advertises
    /// a plan session mode, so plan mode is not offered.
    fn access_modes(&self) -> &[AccessMode] {
        self.spec.access_modes
    }

    /// The agent's own CLI, not the adapter: `claude` counts as installed even
    /// when `claude-agent-acp` would arrive via npx, and an npx-reachable
    /// adapter does NOT count when the CLI itself is missing. Explicit
    /// executables (tests, `*_EXECUTABLE` overrides) always count.
    fn installed(&self) -> bool {
        // Overrides go through the same validation as `resolve_launch`, so an
        // override that points at nothing reports not-installed instead of an
        // agent that shows up in the composer and then fails to launch.
        if let Some(p) = &self.executable {
            return crate::executable::validate_native_override(p).is_ok();
        }
        if let HarnessId::Registry(agent) = self.spec.id {
            return crate::acp_registry::installed(agent);
        }
        if let Some(p) = std::env::var_os(self.spec.env_override)
            && !p.is_empty()
        {
            return crate::executable::validate_native_override(&PathBuf::from(p)).is_ok();
        }
        if self.installed_archive_entry().is_some() {
            return true;
        }
        if self.spec.id == HarnessId::Antigravity {
            self.find_server().is_some()
        } else {
            find_on_paths(self.spec.cli_executable, (self.spec.cli_extra_paths)()).is_some()
        }
    }

    fn executable_path(&self) -> Option<PathBuf> {
        if let (HarnessId::Registry(agent), None) = (self.spec.id, &self.executable) {
            return crate::acp_registry::record(agent).map(|r| r.program);
        }
        if self.spec.id == HarnessId::Antigravity {
            return match self.resolve_launch().ok()? {
                Launch::Program(program, _) => Some(program),
                Launch::Archive { entry, .. } => Some(entry),
                Launch::Managed { .. } => None,
            };
        }
        // Version checks and updates target the agent CLI when its transport differs.
        if self.spec.executable == self.spec.cli_executable {
            if let Some(path) = &self.executable {
                return Some(path.clone());
            }
            if let Some(path) = std::env::var_os(self.spec.env_override).filter(|p| !p.is_empty()) {
                return Some(PathBuf::from(path));
            }
        }
        find_on_paths(self.spec.cli_executable, (self.spec.cli_extra_paths)())
    }

    /// Devin refreshes through its native catalog command on each request.
    /// Other ACP agents use a fresh session probe, with the spec's static
    /// catalog as fallback when they advertise nothing or probing fails.
    fn model_context(&self) -> Result<Option<crate::ModelContext>, HarnessError> {
        let binary = match self.resolve_launch()? {
            // (A registry agent's own entry, not the Node.js that runs it.)
            Launch::Program(_, _) if let Some(path) = self.executable_path().filter(|_| self.spec.id.registry().is_some()) => path,
            Launch::Program(path, _) => path,
            Launch::Managed { pin, bin_name, .. } => {
                crate::adapter_install::installed_entry(&pin, bin_name)
                    .unwrap_or_else(|| PathBuf::from(format!("{}@{}", pin.name, pin.version)))
            }
            Launch::Archive { entry, .. } => entry,
        };
        let extra = if self.id() == HarnessId::Antigravity {
            let root = antigravity_paths::home()?.join("antigravity-acp");
            vec![
                root.join("settings.json"),
                root.join("oauth_creds.json"),
                root.join("google_accounts.json"),
                root.join("credentials.json"),
                root.join("auth.json"),
            ]
        } else {
            vec![]
        };
        crate::model_context::context(self.id(), &binary, &extra).map(Some)
    }
    fn fallback_models(&self) -> Vec<Model> {
        (self.spec.models)()
    }
    async fn model_catalog(&self, force: bool) -> Result<crate::ModelCatalog, HarnessError> {
        self.model_context()?.unwrap().log();
        self.models_cache
            .get_with_timeout(
                force,
                self.model_discovery_timeout * 3 + Duration::from_secs(1),
                || self.model_context().map(|c| c.unwrap().key()),
                || async {
                    if self.id() == HarnessId::Devin {
                        let (exe, _) = self.resolve_program(false).await?;
                        self.devin_models
                            .refresh(&exe, self.model_discovery_timeout)
                            .await
                    } else {
                        self.discover_models().await
                    }
                },
            )
            .await
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        self.resolve_launch()?;
        match self.model_catalog(true).await {
            Ok(catalog) => Ok(catalog.models),
            Err(error)
                if self.id() == HarnessId::Devin
                    || !crate::CatalogFailure::classify(&error).allows_stale() =>
            {
                Err(error)
            }
            Err(error) => {
                tracing::warn!(%error, source = "static", "Model discovery failed");
                Ok(self.fallback_models())
            }
        }
    }

    async fn skills(
        &self,
        cwd: &std::path::Path,
    ) -> Result<Option<Vec<zeron_proto::invocation::Skill>>, HarnessError> {
        if self.id() == HarnessId::Fx {
            return crate::skills::discover(self.id(), cwd).await.map(Some);
        }
        let (mut skills, commands) = tokio::try_join!(
            crate::skills::discover(self.id(), cwd),
            self.workspace_commands
                .get(cwd, self.discover_commands(Some(cwd))),
        )?;
        crate::skills::attach_advertised_commands(self.id(), &mut skills, &commands);
        Ok(Some(skills))
    }

    async fn commands(&self) -> Result<Vec<SlashCommand>, HarnessError> {
        let discovered = self
            .commands
            .get_or_try_init(|| self.discover_commands(None))
            .await
            .cloned();
        let skills = skill_commands(&(self.spec.skill_dirs)());
        let mut commands = match discovered {
            Ok(commands) => commands,
            Err(_) if !skills.is_empty() => Vec::new(),
            Err(error) => return Err(error),
        };
        commands.retain(|command| !self.spec.hidden_commands.contains(&command.name.as_str()));
        for skill in skills {
            if !commands.iter().any(|command| command.name == skill.name) {
                commands.push(skill);
            }
        }
        Ok(commands)
    }

    async fn commands_for(&self, cwd: &std::path::Path) -> Result<Vec<SlashCommand>, HarnessError> {
        let discovered = self
            .workspace_commands
            .get(cwd, self.discover_commands(Some(cwd)))
            .await;
        let skills = skill_commands(&(self.spec.skill_dirs)());
        let mut commands = match discovered {
            Ok(commands) => commands,
            Err(_) if !skills.is_empty() => Vec::new(),
            Err(error) => return Err(error),
        };
        commands.retain(|command| !self.spec.hidden_commands.contains(&command.name.as_str()));
        for skill in skills {
            if !commands.iter().any(|command| command.name == skill.name) {
                commands.push(skill);
            }
        }
        Ok(commands)
    }

    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.run_spawned(request, controls, None).await
    }

    /// An ACP agent asks no model anything until `session/prompt`: launched
    /// early, its process's own startup is done by the first message (the
    /// handshake, `initialize` and `session/new`, stays the run's: an agent's
    /// sign-in prompt belongs to a run the person sees).
    fn prewarms(&self) -> bool {
        true
    }

    async fn prewarm(&self, key: &str, request: RunRequest) -> Result<(), HarnessError> {
        self.discard_warm(key).await;
        let access = self.access_for(&request);
        // (Never an install on the way: a warm start only uses what's there.)
        let spawned = self
            .spawn_agent(
                Some(&request.cwd),
                false,
                &[],
                request.mcp.as_ref(),
                &request.env,
                true,
                access,
            )
            .await?;
        let warm = WarmAgent {
            cwd: request.cwd.clone(),
            mcp: request.mcp.clone(),
            env: request.env.clone(),
            access,
            spawned,
        };
        if let Some(old) = lock_warm(&self.warm).insert(key.to_owned(), warm) {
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
        let mut warm = lock_warm(&self.warm).remove(key);
        let access = self.access_for(&request);
        let alive = warm
            .as_mut()
            .is_some_and(|w| matches!(w.spawned.1.try_wait(), Ok(None)));
        let spawned = match warm {
            Some(w)
                if alive
                    && w.cwd == request.cwd
                    && w.mcp == request.mcp
                    && w.env == request.env
                    && w.access == access =>
            {
                Some(w.spawned)
            }
            Some(w) => {
                tracing::info!(target: "zeron_harness::acp", key, "warm start not used; starting afresh");
                spawn_retire(w, self.kill_grace);
                None
            }
            None => None,
        };
        self.run_spawned(request, controls, spawned).await
    }

    async fn discard_warm(&self, key: &str) {
        let warm = lock_warm(&self.warm).remove(key);
        if let Some(warm) = warm {
            retire_warm(warm, self.kill_grace).await;
        }
    }
}

impl AcpHarness {
    async fn run_spawned(
        &self,
        request: RunRequest,
        controls: RunControls,
        spawned: Option<Spawned>,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let access = self.access_for(&request).ok_or_else(|| {
            HarnessError::Protocol(format!(
                "{} cannot run in Auto or a stricter access mode. Choose another agent or explicitly select Full access.",
                self.spec.display_name
            ))
        })?;
        let (guards, mut child, stderr_tail, sign_in_prompted) = match spawned {
            Some(spawned) => spawned,
            None => {
                self.spawn_agent(
                    Some(&request.cwd),
                    true,
                    &[],
                    request.mcp.as_ref(),
                    &request.env,
                    true,
                    Some(access),
                )
                .await?
            }
        };
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| HarnessError::Protocol("agent child has no stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| HarnessError::Protocol("agent child has no stdout".into()))?;
        let (client, incoming) =
            client_with_sign_in_prompt(stdin, stdout, self.spec.id, &sign_in_prompted);
        let (event_tx, event_rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(256);
        let devin_catalog = if self.spec.id == HarnessId::Devin {
            let (exe, _) = self.resolve_program(false).await?;
            Some(DevinCatalog {
                catalog: self.devin_models.clone(),
                exe,
                timeout: self.model_discovery_timeout,
            })
        } else {
            None
        };
        let devin_selection = match (request.model.as_deref(), &devin_catalog) {
            (Some(model), Some(devin)) => {
                let selection = devin.selection(model, &request.model_options).await;
                if selection.is_none() && model == devin_models::FUSION {
                    let chosen = |key: &str| {
                        request
                            .model_options
                            .get(key)
                            .and_then(Value::as_str)
                            .unwrap_or("default")
                            .to_owned()
                    };
                    return Err(HarnessError::Protocol(format!(
                        "Devin Fusion does not offer lead {} with sidekick {}; pick another sidekick",
                        chosen("lead"),
                        chosen("sidekick")
                    )));
                }
                selection
            }
            _ => None,
        };
        let eligibility_home = if self.spec.id == HarnessId::Antigravity {
            request
                .env
                .get("GEMINI_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| antigravity_paths::home().ok())
        } else {
            None
        };
        tokio::spawn(run_session(Session {
            child,
            guards,
            client,
            incoming,
            event_tx,
            controls,
            access,
            request,
            harness: self.spec.id,
            agent_name: self.spec.display_name,
            prompt_transform: self.spec.prompt_transform,
            effort_values: self.spec.effort_values,
            prompt_complete_extension: self.spec.prompt_complete_extension,
            preempt_steers: self.spec.steering_mode == SteeringMode::StepBoundary,
            devin_selection,
            devin_catalog,
            resend_unstarted: self.spec.drops_unstarted_cancelled_prompt,
            prompt_stall: self.spec.prompt_stall,
            stall_hint: self.spec.stall_hint,
            effort_in_model_id: self.spec.effort_in_model_id,
            auth_method: self.spec.auth_method,
            sessions_root: self.sessions_root.clone(),
            interrupt_grace: self.interrupt_grace,
            kill_grace: self.kill_grace,
            handshake_timeout: self.handshake_timeout,
            stop_timeout: self.stop_timeout,
            session_load_timeout: self.session_load_timeout,
            stderr_tail,
            sign_in_prompted,
        }));

        let events = futures::stream::unfold(event_rx, |mut rx| async move {
            rx.recv().await.map(|ev| (ev, rx))
        })
        .boxed();
        Ok(if self.spec.id == HarnessId::Antigravity {
            antigravity_eligibility::explain_refusals(
                system_message::strip_system_message_echoes(events),
                eligibility_home,
            )
        } else {
            events
        })
    }
}

// ---------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------

struct Session {
    child: Child,
    guards: ChildGuards,
    client: RpcClient,
    incoming: mpsc::Receiver<Incoming>,
    event_tx: mpsc::Sender<Result<AgentEvent, HarnessError>>,
    controls: RunControls,
    request: RunRequest,
    /// The run's access mode as this agent honors it (`access_for`).
    access: AccessMode,
    harness: HarnessId,
    agent_name: &'static str,
    prompt_complete_extension: bool,
    /// Steers preempt the generation (descriptor: mid-turn steering).
    preempt_steers: bool,
    /// Devin: the requested model's catalog group (see `devin_models`).
    devin_selection: Option<devin_models::Selection>,
    /// Devin: the catalog a later model switch selects its group from.
    devin_catalog: Option<DevinCatalog>,
    /// See `AcpAgentSpec::drops_unstarted_cancelled_prompt`.
    resend_unstarted: bool,
    prompt_stall: Option<Duration>,
    stall_hint: &'static str,
    effort_in_model_id: bool,
    auth_method: Option<&'static str>,
    /// Sessions-root override for the subagent transcript tail (tests).
    sessions_root: Option<PathBuf>,
    prompt_transform: fn(Option<ReasoningLevel>, &str) -> String,
    effort_values: fn(Option<ReasoningLevel>, Option<&str>) -> Vec<&'static str>,
    interrupt_grace: Duration,
    kill_grace: Duration,
    handshake_timeout: Duration,
    stop_timeout: Duration,
    session_load_timeout: Duration,
    stderr_tail: crate::StderrTail,
    sign_in_prompted: CancellationToken,
}

/// Devin's model catalog, for selecting a model's group on the live session.
struct DevinCatalog {
    catalog: std::sync::Arc<devin_models::Catalog>,
    exe: PathBuf,
    timeout: Duration,
}

impl DevinCatalog {
    async fn selection(
        &self,
        model: &str,
        options: &serde_json::Map<String, Value>,
    ) -> Option<devin_models::Selection> {
        self.catalog
            .selection(&self.exe, self.timeout, model, options)
            .await
    }
}

/// How a session selects a run's model, effort, model options and session
/// mode.
#[derive(Clone, Copy)]
struct ConfigRules {
    harness: HarnessId,
    effort_in_model_id: bool,
    effort_values: fn(Option<ReasoningLevel>, Option<&str>) -> Vec<&'static str>,
    /// Fixed for the agent's life (see `reconfigures_in_place`).
    access: AccessMode,
}

fn initialize_params(harness: HarnessId) -> Value {
    let mut capabilities = json!({
        "fs": { "readTextFile": false, "writeTextFile": false },
        "terminal": false,
    });
    if harness == HarnessId::Devin {
        // Devin otherwise exposes only the parent's run_subagent call. This
        // unlocks lifecycle tags plus every nested message, thought, and tool
        // update, all of which DevinTracker can route. Do not advertise the
        // separate subagentControl extension: Zeron has no matching UI yet.
        capabilities["_meta"] = json!({ "cognition.ai/subagentSupport": true });
    }
    // No `_meta.clientType` here. Grok's is added only for an Auto run, by
    // `run_initialize_params`: a client type that can show a prompt turns
    // the actions its Auto-mode classifier blocks into permission requests,
    // which full access must never see.
    json!({
        "protocolVersion": 1,
        "clientInfo": {
            "name": "zeron",
            "title": "Zeron",
            "version": env!("CARGO_PKG_VERSION"),
        },
        // Declined: agents fall back to their own fs/terminal access, which
        // is what zeron wants — the working tree is the source of truth for
        // the diff pane, and commands belong to the agent's own sandbox.
        "clientCapabilities": capabilities,
    })
}

/// `initialize` params for a run under `access`. Grok in Auto is told its
/// client is an `extension`: a client type that can show a prompt is what
/// turns the actions its classifier blocks into `session/request_permission`
/// (carrying `_meta.autoReview` with the verdict and why) instead of a
/// refusal. Only Auto: in full access nothing is asked, and any other client
/// type is not wanted there. Verified on grok 1.0.89: with no client type
/// or `cli` a blocked action is a failed tool call ("Auto mode blocked this
/// action"), never a request.
fn run_initialize_params(harness: HarnessId, access: AccessMode) -> Value {
    let mut params = initialize_params(harness);
    if harness == HarnessId::Grok && access == AccessMode::Auto {
        params["_meta"] = json!({ "clientType": "extension" });
    }
    params
}

/// Grok Build's permission mode for a session, set on `session/new`,
/// `session/load` and `session/resume` alike so a restored session keeps the
/// run's mode (without it the user's `[ui] permission_mode` applies). Auto is
/// `autoMode`, which on a load also takes a session that was in always-approve
/// back to auto, provided the same request does not write `yoloMode`; full
/// access is `yoloMode`. Merged into any `_meta` already on the params. Other
/// agents' params are untouched.
fn with_permission_meta(harness: HarnessId, access: AccessMode, mut params: Value) -> Value {
    let meta = match (harness, access) {
        (HarnessId::Grok, AccessMode::Auto) => json!({ "autoMode": true }),
        (HarnessId::Grok, AccessMode::FullAccess) => json!({ "yoloMode": true }),
        _ => return params,
    };
    match params.get_mut("_meta").and_then(Value::as_object_mut) {
        Some(existing) => existing.extend(meta.as_object().cloned().unwrap_or_default()),
        None => params["_meta"] = meta,
    }
    params
}

/// `session/cancel` params. Grok treats a cancel carrying a user gesture as
/// a barrier against its stale background-task wake prompts until the next
/// real prompt; a bare cancel lets them restart the stopped work.
fn cancel_params(harness: HarnessId, session_id: &str) -> Value {
    let mut params = json!({ "sessionId": session_id });
    if harness == HarnessId::Grok {
        params["_meta"] = json!({ "cancelTrigger": "ctrl_c" });
    }
    params
}

/// `session/new` `mcpServers` for an injected server: ACP spells a stdio
/// server as name/command/args plus `[{name, value}]` env pairs. Empty when
/// the host injected nothing — the user's own servers come from the agent's
/// config, never from here.
#[cfg(test)]
fn acp_mcp_servers(mcp: Option<&zeron_proto::McpServer>) -> Vec<Value> {
    acp_session_mcp_servers(mcp, &[], false)
}

/// Whether the agent takes HTTP MCP servers in `session/new`
/// (`agentCapabilities.mcpCapabilities.http`).
fn takes_http_mcp(init: &Value) -> bool {
    init.pointer("/agentCapabilities/mcpCapabilities/http")
        .and_then(Value::as_bool)
        == Some(true)
}

/// [`acp_mcp_servers`] plus the plugins' native servers
/// ([`RunRequest::extra_mcp`]), Zeron's own first. With `http` (the agent
/// takes HTTP servers), Zeron's own is the engine's endpoint
/// (`{type: "http", name, url, headers: [{name, value}]}`) and no process
/// starts; otherwise its stdio command — the engine's `mcp-proxy`.
fn acp_session_mcp_servers(
    mcp: Option<&zeron_proto::McpServer>,
    extras: &[zeron_proto::McpServer],
    http: bool,
) -> Vec<Value> {
    let pairs = |map: &std::collections::BTreeMap<String, String>| {
        map.iter()
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect::<Vec<_>>()
    };
    mcp.into_iter()
        .chain(extras)
        .map(|mcp| match mcp.http.as_ref().filter(|_| http) {
            Some(endpoint) => json!({
                "type": "http",
                "name": mcp.name,
                "url": endpoint.url,
                "headers": pairs(&endpoint.headers),
            }),
            None => json!({
                "name": mcp.name,
                "command": mcp.command,
                "args": mcp.args,
                "env": pairs(&mcp.env),
            }),
        })
        .collect()
}

/// `initialize._meta.steering.supported` — the `_session/steering` extension
/// both org-maintained adapters advertise (not part of the v1 spec).
fn steering_supported(init: &Value) -> bool {
    init.get("_meta")
        .and_then(|m| m.get("steering"))
        .and_then(|s| s.get("supported"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Depth-limited scan for an `availableCommands` array anywhere in a response
/// (agents differ on where the handshake advertises them: top level, inside
/// `agentCapabilities`, or `_meta`).
fn scan_available_commands(value: &Value) -> Vec<SlashCommand> {
    fn scan(value: &Value, depth: u8) -> Option<&Value> {
        if depth == 0 {
            return None;
        }
        let obj = value.as_object()?;
        if let Some(cmds) = obj.get("availableCommands").filter(|c| c.is_array()) {
            return Some(cmds);
        }
        obj.values().find_map(|v| scan(v, depth - 1))
    }
    parse_commands(scan(value, 4))
}

fn new_message_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Rotate the assistant message id; returns (previous, next).
fn rotate(id: &mut String) -> (String, String) {
    let prev = std::mem::replace(id, new_message_id());
    (prev, id.clone())
}

async fn send(tx: &mpsc::Sender<Result<AgentEvent, HarnessError>>, ev: AgentEvent) -> bool {
    tx.send(Ok(ev)).await.is_ok()
}

/// Normalize an option/model-option id for matching across naming styles
/// (`fastMode` == `fast_mode` == `fast-mode`).
fn norm_id(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Whether a model id carries the 1M-context hint, in either spelling: the
/// display form `opus[1m]` or the SDK-id form `claude-opus-4-6-1m`.
fn context_hint_1m(id: &str) -> bool {
    id.contains("[1m]") || id.ends_with("-1m")
}

/// The id with a trailing long-context hint removed; `None` when it carries
/// none.
fn strip_context_hint(id: &str) -> Option<&str> {
    id.strip_suffix("[1m]").or_else(|| id.strip_suffix("-1m"))
}

/// A wire display name with its trailing parenthetical removed
/// ("Opus (1M context)" → "Opus") — a folded base row must not keep the
/// variant tag.
fn strip_trailing_parenthetical(name: &str) -> &str {
    match name.rfind(" (") {
        Some(at) if name.ends_with(')') => name[..at].trim_end(),
        _ => name,
    }
}

/// Pick the advertised model value for a requested model id. Agents differ in
/// what they advertise: full ids (`claude-opus-5`), SDK aliases
/// (`opus`, `sonnet`, `haiku` — the claude adapter), and long-context
/// variants in either hint spelling. Exact match first (with the 1M compose
/// when the run selects the 1M window), then a family-token fallback that
/// prefers a variant matching the requested context window.
fn pick_model_value(requested: &str, available: &[&str], window: Option<&str>) -> Option<String> {
    // The chosen window's variant when the agent lists one: `<model>[1m]` /
    // `<model>-1m` (Claude), `<model>-900k` (Hermes's Codex variants). The
    // default window has none, and runs the model itself.
    if let Some(window) = window
        .map(str::to_ascii_lowercase)
        .filter(|w| !w.is_empty())
    {
        for composed in [
            format!("{requested}[{window}]"),
            format!("{requested}-{window}"),
        ] {
            if available.contains(&composed.as_str()) {
                return Some(composed);
            }
        }
    }
    let context_1m = window.is_some_and(|w| w.eq_ignore_ascii_case("1m"));
    if available.contains(&requested) {
        return Some(requested.to_owned());
    }
    // Family fallback: "claude-opus-5" → "opus" matches "opus[1m]".
    let family = ["fable", "opus", "sonnet", "haiku", "gpt"]
        .into_iter()
        .find(|f| norm_id(requested).contains(f))?;
    let candidates: Vec<&&str> = available
        .iter()
        .filter(|v| norm_id(v).contains(family))
        .collect();
    candidates
        .iter()
        .find(|v| context_hint_1m(v) == context_1m)
        .or_else(|| candidates.first())
        .map(|v| (**v).to_owned())
}

/// Pick a first-class ACP model switch when the session uses the legacy
/// `models` state instead of a category=model config option. Grok Build 1.0.5
/// has exactly this shape and accepts the selected id through
/// `session/set_model`; treating its advertised models as config options makes
/// the picker look functional while every selection is silently ignored.
///
/// Config options remain preferred when present: org adapters can expose a
/// legacy `models` matrix alongside the canonical base-model config option.
fn first_class_model_change(
    session_response: &Value,
    requested: Option<&str>,
) -> Result<Option<String>, HarnessError> {
    let Some(requested) = requested else {
        return Ok(None);
    };
    let has_model_config = session_response
        .get("configOptions")
        .and_then(Value::as_array)
        .is_some_and(|options| {
            options.iter().any(|option| {
                option.get("type").and_then(Value::as_str) == Some("select")
                    && option.get("category").and_then(Value::as_str) == Some("model")
            })
        });
    if has_model_config {
        return Ok(None);
    }

    let Some(models) = session_response.get("models") else {
        return Ok(None);
    };
    let available: Vec<&str> = models
        .get("availableModels")
        .and_then(Value::as_array)
        .map(|models| models.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|model| model.get("modelId").and_then(Value::as_str))
        .collect();
    if available.is_empty() {
        return Ok(None);
    }
    if !available.contains(&requested) {
        return Err(HarnessError::Protocol(format!(
            "agent does not advertise requested model {requested}; available models: {}",
            available.join(", ")
        )));
    }
    if models.get("currentModelId").and_then(Value::as_str) == Some(requested) {
        return Ok(None);
    }
    Ok(Some(requested.to_owned()))
}

fn validate_config_model_selection(
    session_response: &Value,
    requested: Option<&str>,
    model_options: &serde_json::Map<String, Value>,
) -> Result<(), HarnessError> {
    let Some(requested) = requested else {
        return Ok(());
    };
    let Some(option) = session_response
        .get("configOptions")
        .and_then(Value::as_array)
        .and_then(|options| {
            options.iter().find(|option| {
                option.get("type").and_then(Value::as_str) == Some("select")
                    && option.get("category").and_then(Value::as_str) == Some("model")
            })
        })
    else {
        return Ok(());
    };
    let available: Vec<&str> = option
        .get("options")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|choice| choice.get("value").and_then(Value::as_str))
        .collect();
    let window = model_options.get("contextWindow").and_then(Value::as_str);
    if pick_model_value(requested, &available, window).is_some() {
        return Ok(());
    }
    Err(HarnessError::Protocol(format!(
        "agent does not advertise requested model {requested}; available models: {}",
        available.join(", ")
    )))
}

fn is_model_config_option(session_response: &Value, config_id: &str) -> bool {
    config_option_category(session_response, config_id) == Some("model")
}

fn config_option_category<'a>(session_response: &'a Value, config_id: &str) -> Option<&'a str> {
    session_response
        .get("configOptions")
        .and_then(Value::as_array)?
        .iter()
        .find(|option| option.get("id").and_then(Value::as_str) == Some(config_id))?
        .get("category")
        .and_then(Value::as_str)
}

/// Session mode values that approve everything themselves, the agent's own
/// full access.
const NO_PROMPT_MODES: [&str; 7] = [
    "bypassPermissions",
    "bypass_permissions",
    "bypass",
    "yolo",
    "agent-full-access",
    "danger-full-access",
    "full-access",
];

/// Session mode values that ask before acting, for a run that is not in full
/// access: Antigravity's `default` (its others are `auto_edit` and `yolo`).
const ASKING_MODES: [&str; 1] = ["default"];

/// The `session/set_config_option` calls a session response's `configOptions`
/// warrant for this run:
/// - the requested model (category `model`; a `contextWindow: "1m"` model
///   option composes the `<model>[1m]` id first, the CLI's own convention),
/// - the effort (category `thought_level`, first advertised value from the
///   spec's preference list),
/// - the session mode (category `mode`) for `access`: the no-prompts mode in
///   full access, an asking mode otherwise,
/// - any remaining `model_options` matched by normalized id — selects take
///   the choice id, booleans take `on`/`true` truthiness (fastMode, thinking).
///
/// Matched against advertised values and skipped when already current. Pure
/// so it's testable; the returned value is the request's flattened `value`
/// payload (select: `{"value": id}`, boolean: `{"type":"boolean","value": b}`).
fn config_option_sets(
    session_response: &Value,
    model: Option<&str>,
    efforts: &[&'static str],
    model_options: &serde_json::Map<String, Value>,
    access: AccessMode,
) -> Vec<(String, Value)> {
    let Some(options) = session_response
        .get("configOptions")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let window = model_options.get("contextWindow").and_then(Value::as_str);
    let mut sets = Vec::new();
    for option in options {
        let Some(config_id) = option.get("id").and_then(Value::as_str) else {
            continue;
        };
        let kind = option.get("type").and_then(Value::as_str).unwrap_or("");
        let category = option.get("category").and_then(Value::as_str);
        let current = option.get("currentValue");
        let available: Vec<&str> = option
            .get("options")
            .and_then(Value::as_array)
            .map(|a| a.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|o| o.get("value").and_then(Value::as_str))
            .collect();

        let wanted: Option<Value> = match (kind, category) {
            ("select", Some("model")) => model
                .and_then(|m| pick_model_value(m, &available, window))
                .map(Value::String),
            // Full access: unattended parity with the retired custom
            // adapters (claude bypassPermissions / codex approvalPolicy
            // never): pick the no-prompts mode when the agent offers one.
            // claude-agent-acp calls it `bypassPermissions`, codex-acp
            // `agent-full-access` (approvalPolicy "never" +
            // danger-full-access sandbox), Devin `bypass`. Cursor instead
            // exposes agent/plan/ask — those arrive as a Traits "Mode" option
            // and win when the run selected one.
            ("select", Some("mode")) if access.is_full_access() => model_options
                .get("mode")
                .and_then(Value::as_str)
                .filter(|c| available.contains(c))
                .or_else(|| NO_PROMPT_MODES.into_iter().find(|v| available.contains(v)))
                .map(|v| Value::String(v.to_owned())),
            // Any other mode keeps the agent asking, whatever else was
            // picked: its permissions are decided per tool call.
            ("select", Some("mode")) => ASKING_MODES
                .into_iter()
                .find(|v| available.contains(v))
                .map(|v| Value::String(v.to_owned())),
            ("select", Some("thought_level")) => efforts
                .iter()
                .find(|c| available.contains(*c))
                .map(|c| Value::String((*c).to_owned())),
            // Everything else: best-effort match against the run's
            // model-option selections by normalized id.
            _ => model_options.iter().find_map(|(opt_id, choice)| {
                if norm_id(opt_id) != norm_id(config_id) || opt_id == "contextWindow" {
                    return None;
                }
                match kind {
                    "select" => choice
                        .as_str()
                        .filter(|c| available.contains(c))
                        .map(|c| Value::String(c.to_owned())),
                    "boolean" => {
                        let on = choice == &Value::Bool(true)
                            || choice
                                .as_str()
                                .is_some_and(|c| c.eq_ignore_ascii_case("on"));
                        Some(Value::Bool(on))
                    }
                    _ => None,
                }
            }),
        };
        if let Some(value) = wanted
            && current != Some(&value)
        {
            let payload = match value {
                Value::Bool(b) => serde_json::json!({ "type": "boolean", "value": b }),
                other => serde_json::json!({ "value": other }),
            };
            sets.push((config_id.to_owned(), payload));
        }
    }
    sets
}

/// Per-agent subagent correlation: Devin maps tagged ACP updates inline
/// (`cognition.ai/subagent_*` lifecycle on ordinary `session/update`s),
/// Grok tails child transcripts from disk (inert for agents that never
/// emit its `subagent_*` extension). Both produce the same
/// [`AgentEvent::Subagent`] contract.
enum SubagentObserver {
    Devin(DevinTracker),
    Grok(SubagentTracker),
}

impl SubagentObserver {
    fn observe(&mut self, update: &Value) {
        match self {
            SubagentObserver::Devin(_) => {}
            SubagentObserver::Grok(tracker) => tracker.observe(update),
        }
    }

    fn finish_open(&mut self, status: DoneStatus) -> Vec<AgentEvent> {
        match self {
            SubagentObserver::Devin(tracker) => tracker.finish_open(status),
            SubagentObserver::Grok(_) => Vec::new(),
        }
    }
}

/// The events of one notification, session-filtered. `session/update` maps
/// per [`map_update`]; `_x.ai/session_notification` is grok's extension
/// channel — same `{sessionId, update}` envelope, but its updates (the
/// `subagent_*` lifecycle) render nothing directly. The subagent tracker sees
/// both first (spawn/finished correlation + transcript tails); its tagged
/// events flow from its own tasks, not this return value.
fn session_update_events(
    method: &str,
    params: &Value,
    session_id: &str,
    subagents: &mut SubagentObserver,
) -> Vec<AgentEvent> {
    if params.get("sessionId").and_then(Value::as_str) != Some(session_id) {
        return Vec::new();
    }
    let update = params.get("update").unwrap_or(&Value::Null);
    match method {
        "session/update" => match subagents {
            SubagentObserver::Devin(tracker) => tracker.map(update),
            _ => {
                subagents.observe(update);
                map_update(update)
            }
        },
        "_x.ai/session_notification" => {
            subagents.observe(update);
            Vec::new()
        }
        _ => Vec::new(),
    }
}

/// Per-turn token usage from a settled `session/prompt` response, when the
/// adapter attaches it (tolerant of both field spellings; absent → nothing).
fn usage_from_response(res: &Result<Value, HarnessError>) -> Option<AgentEvent> {
    let resp = res.as_ref().ok()?;
    // Grok settles usage on the response `_meta` (inputTokens/outputTokens —
    // verified live, 1.0.4); adapters used a first-class `usage` object.
    let usage = resp.get("usage").or_else(|| resp.get("_meta"))?;
    let count = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| usage.get(*k))
            .and_then(Value::as_u64)
    };
    let input = count(&["inputTokens", "input_tokens"]);
    let output = count(&["outputTokens", "output_tokens"]);
    (input.is_some() || output.is_some()).then(|| AgentEvent::Usage {
        input_tokens: input.unwrap_or(0),
        output_tokens: output.unwrap_or(0),
    })
}

/// Map a finished `session/prompt` result to the run's terminal status.
fn stop_outcome(
    res: &Result<Value, HarnessError>,
    interrupted: bool,
) -> (DoneStatus, Option<String>) {
    if interrupted {
        return (DoneStatus::Interrupted, None);
    }
    match res {
        Ok(resp) => match resp.get("stopReason").and_then(Value::as_str) {
            Some("cancelled") => (DoneStatus::Interrupted, None),
            Some("error") => (
                DoneStatus::Errored,
                Some("The agent failed to complete the turn.".to_owned()),
            ),
            Some("refusal") => (
                DoneStatus::Errored,
                Some("The agent refused to continue.".to_owned()),
            ),
            // end_turn / max_tokens / max_turn_requests: the turn ended;
            // partial output is already in the doc.
            _ => (DoneStatus::Completed, None),
        },
        Err(e) => (DoneStatus::Errored, Some(e.to_string())),
    }
}

/// One turn: `session/prompt` whose response (the `stopReason`) ends it.
/// `prompt_id` (agents with the prompt-complete extension) rides `_meta` so
/// the `_x.ai/session/prompt_complete` notification can be matched exactly —
/// grok echoes it back (verified live, 1.0.4).
fn prompt_turn(
    client: RpcClient,
    session_id: String,
    prompt: &PromptInput,
    prompt_id: Option<String>,
) -> BoxFuture<'static, Result<Value, HarnessError>> {
    let mut params = json!({
        "sessionId": session_id,
        "prompt": prompt.blocks(),
    });
    if let Some(id) = prompt_id {
        params["_meta"] = json!({ "promptId": id, "requestId": id });
    }
    // Written now, not on first poll: a steer's `session/cancel` issued in
    // the same loop iteration must reach the agent after this prompt.
    client.request_now("session/prompt", params)
}

/// A message bound for the agent: its text plus the image blocks inlined
/// with it — empty unless the agent advertises `promptCapabilities.image`;
/// the image paths also ride the text as refs either way.
#[derive(Clone, Default)]
struct PromptInput {
    text: String,
    images: Vec<Value>,
    instructions_attached: bool,
}

impl PromptInput {
    async fn new(
        text: String,
        attachments: &[String],
        inline_images: bool,
        instructions_attached: bool,
    ) -> Self {
        let images = if inline_images && !attachments.is_empty() {
            match crate::pi::load_images(attachments).await {
                Value::Array(images) => images,
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };
        Self {
            text,
            images,
            instructions_attached,
        }
    }

    fn blocks(&self) -> Vec<Value> {
        std::iter::once(json!({ "type": "text", "text": self.text }))
            .chain(self.images.iter().cloned())
            .collect()
    }

    /// Several queued messages delivered as one prompt.
    fn join(prompts: impl IntoIterator<Item = PromptInput>) -> Self {
        let mut texts = Vec::new();
        let mut images = Vec::new();
        let mut instructions_attached = false;
        for prompt in prompts {
            texts.push(prompt.text);
            images.extend(prompt.images);
            instructions_attached |= prompt.instructions_attached;
        }
        Self {
            text: texts.join("\n\n"),
            images,
            instructions_attached,
        }
    }
}

/// Answer a server→client request with full access. Permission requests are
/// auto-accepted with the agent's preferred allow option — parity with the
/// claude harness's bypassPermissions and the codex harness's approvalPolicy
/// "never". Everything else (fs, terminal, elicitation) was declined at
/// initialize, so a stray request gets method-not-found rather than wedging
/// the agent.
fn handle_server_request(
    client: &RpcClient,
    id: Value,
    method: &str,
    params: &Value,
) -> Vec<AgentEvent> {
    match method {
        "session/request_permission" => {
            let options: Vec<Value> = params
                .get("options")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            match preferred_allow_option(&options) {
                Some(option_id) => client.respond(
                    &id,
                    json!({ "outcome": { "outcome": "selected", "optionId": option_id } }),
                ),
                None => client.respond(&id, json!({ "outcome": { "outcome": "cancelled" } })),
            }
            Vec::new()
        }
        _ => {
            tracing::debug!(target: "zeron_harness::acp", "unhandled server request: {method}");
            client.respond_error(&id, -32601, &format!("unsupported method: {method}"));
            Vec::new()
        }
    }
}

type RequestInputFn = Box<
    dyn Fn(Vec<UserInputQuestion>) -> tokio::sync::oneshot::Receiver<Vec<UserInputAnswer>>
        + Send
        + Sync,
>;

/// A permission request is a QUESTION (not a tool permission) when any of
/// its options lacks an allow/reject kind — that's how the agent relays
/// user-facing choices (Claude's AskUserQuestion arrives this way through
/// the adapter). Every option carrying an allow/reject kind means a real
/// tool permission, which auto-accepts (unattended parity); kinds may
/// legitimately repeat — codex sends two `allow_always` options ("Allow for
/// Session" and a prefix-rule amendment) on every exec approval.
fn is_user_question(options: &[Value]) -> bool {
    options.iter().any(|option| {
        !matches!(
            option.get("kind").and_then(Value::as_str),
            Some("allow_once" | "allow_always" | "reject_once" | "reject_always")
        )
    })
}

/// Question-shaped permission requests still waiting on the user. ACP
/// requires the client to answer every pending permission request
/// `cancelled` once it cancels the prompt, so a stop or interrupt answers
/// them here instead of leaving the agent waiting on a dialog nobody sees.
#[derive(Default)]
struct PendingQuestions {
    /// Ids not yet answered; whoever removes an id answers it, exactly once.
    unanswered: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
    tasks: tokio::task::JoinSet<()>,
}

impl PendingQuestions {
    fn spawn(
        &mut self,
        client: RpcClient,
        id: Value,
        answer: impl std::future::Future<Output = Value> + Send + 'static,
    ) {
        while self.tasks.try_join_next().is_some() {}
        self.lock().push(id.clone());
        let unanswered = std::sync::Arc::clone(&self.unanswered);
        self.tasks.spawn(async move {
            let result = answer.await;
            let mut unanswered = unanswered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(index) = unanswered.iter().position(|pending| *pending == id) {
                unanswered.remove(index);
                client.respond(&id, result);
            }
        });
    }

    /// Answer every waiting question `cancelled` and drop its dialog.
    fn cancel_all(&mut self, client: &RpcClient) {
        self.tasks.abort_all();
        for id in std::mem::take(&mut *self.lock()) {
            client.respond(&id, json!({ "outcome": { "outcome": "cancelled" } }));
        }
    }

    /// Whether no user question or permission dialog is awaiting an answer.
    fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Value>> {
        self.unanswered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// [`handle_server_request`] where no one can be asked (setup, a control
/// call). A run that is not in full access is allowed only what its mode
/// covers; any other permission is refused, never allowed silently.
fn handle_server_request_unattended(
    client: &RpcClient,
    id: Value,
    method: &str,
    params: &Value,
    access: AccessMode,
) -> Vec<AgentEvent> {
    if method != "session/request_permission" || access.is_full_access() {
        return handle_server_request(client, id, method, params);
    }
    let options = permission_options(params);
    let allow = !is_user_question(&options) && permission::allowed_without_asking(access, params);
    client.respond(&id, permission::outcome(&options, allow));
    Vec::new()
}

fn permission_options(params: &Value) -> Vec<Value> {
    params
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The live-run request handler: in full access tool permissions
/// auto-accept like [`handle_server_request`]; otherwise what the run's
/// mode does not cover is asked of the person (see [`permission`]).
/// Question-shaped requests block on the engine's input bridge, answered
/// with the option whose name matches the chosen label. Either waits in a
/// subtask so the message loop keeps flowing, and a dropped resolver
/// degrades to a refusal or `cancelled` — never a silent allow.
#[allow(clippy::too_many_arguments)]
fn handle_server_request_live(
    client: &RpcClient,
    id: Value,
    method: &str,
    params: &Value,
    request_input: &std::sync::Arc<RequestInputFn>,
    session_id: &str,
    questions: &mut PendingQuestions,
    access: AccessMode,
    agent_name: &str,
) -> Vec<AgentEvent> {
    // A request for another session is refused. Not confirmed on grok
    // 1.0.89 whether a subagent's Auto-mode escalation is ever forwarded over
    // ACP (a probe saw none; the spawn itself escalated on the parent), so if
    // one is, it is refused here rather than asked about; accepting the ids
    // `GrokSubagentTracker` knows is the fix.
    if params
        .get("sessionId")
        .and_then(Value::as_str)
        .is_some_and(|id| id != session_id)
    {
        client.respond(&id, json!({"outcome": {"outcome": "cancelled"}}));
        return Vec::new();
    }
    if method != "session/request_permission" {
        return handle_server_request(client, id, method, params);
    }
    let options = permission_options(params);
    if !is_user_question(&options) {
        if access.is_full_access() {
            return handle_server_request(client, id, method, params);
        }
        if permission::allowed_without_asking(access, params) {
            client.respond(&id, permission::outcome(&options, true));
            return Vec::new();
        }
        let question = permission::question(agent_name, params);
        let request_input = std::sync::Arc::clone(request_input);
        questions.spawn(client.clone(), id, async move {
            let answers = (request_input)(vec![question.clone()])
                .await
                .unwrap_or_default();
            permission::outcome(&options, crate::approval::approved(&question, &answers))
        });
        return Vec::new();
    }
    let names: Vec<String> = options
        .iter()
        .map(|o| {
            o.get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    let question = UserInputQuestion {
        note: None,
        id: new_message_id(),
        header: "Agent question".into(),
        question: params
            .get("toolCall")
            .and_then(|t| t.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("The agent needs your input.")
            .to_owned(),
        options: names.clone(),
        prefill: None,
        multiline: false,
        multi_select: false,
    };
    let request_input = std::sync::Arc::clone(request_input);
    questions.spawn(client.clone(), id, async move {
        let answers = (request_input)(vec![question.clone()])
            .await
            .unwrap_or_default();
        let picked = answers
            .iter()
            .find(|a| a.question_id == question.id)
            .and_then(|a| a.labels.first())
            .and_then(|label| {
                options
                    .iter()
                    .find(|o| o.get("name").and_then(Value::as_str) == Some(label.as_str()))
            })
            .and_then(|o| o.get("optionId").and_then(Value::as_str));
        match picked {
            Some(option_id) => {
                json!({ "outcome": { "outcome": "selected", "optionId": option_id } })
            }
            None => json!({ "outcome": { "outcome": "cancelled" } }),
        }
    });
    Vec::new()
}

/// Where an agent that signs in from settings sends a signed-out run: the
/// provider's Accounts section, whose connect flow is the same for every agent.
fn not_signed_in(agent_name: &str) -> String {
    format!(
        "{agent_name} isn't signed in. Open Settings → Providers → {agent_name} and connect an account."
    )
}

fn is_sign_in_prompt(harness: HarnessId, line: &str) -> bool {
    harness == HarnessId::Antigravity
        && line.contains("Open the following link to authenticate the ACP server")
}

fn client_with_sign_in_prompt(
    stdin: ChildStdin,
    stdout: ChildStdout,
    harness: HarnessId,
    sign_in_prompted: &CancellationToken,
) -> (RpcClient, mpsc::Receiver<Incoming>) {
    if harness != HarnessId::Antigravity {
        return RpcClient::new(stdin, stdout);
    }
    let prompted = sign_in_prompted.clone();
    RpcClient::with_stdout_observer(stdin, stdout, Some(Box::new(move |_| prompted.cancel())))
}

async fn unless_sign_in_prompted<T>(
    work: impl std::future::Future<Output = Result<T, HarnessError>>,
    sign_in_prompted: &CancellationToken,
    agent_name: &str,
) -> Result<T, HarnessError> {
    tokio::select! {
        result = work => result,
        _ = sign_in_prompted.cancelled() => Err(HarnessError::Protocol(not_signed_in(agent_name))),
    }
}

#[cfg(not(windows))]
fn noop_browser() -> Result<String, HarnessError> {
    unix_noop_browser(
        &[Path::new("/usr/bin/true"), Path::new("/bin/true")],
        std::env::current_exe().ok().as_deref(),
    )
}

/// python's `webbrowser` splits `BROWSER` on `:` and then shell-splits each
/// entry. hosts without `true` (nixos, minimal containers) fall back to
/// zeron's own `--noop-browser` mode.
#[cfg(any(not(windows), test))]
fn unix_noop_browser(
    candidates: &[&Path],
    executable: Option<&Path>,
) -> Result<String, HarnessError> {
    if let Some(noop) = candidates.iter().find(|path| path.is_file()) {
        return Ok(format!("{} %s", noop.display()));
    }
    let executable = executable
        .and_then(Path::to_str)
        .ok_or_else(|| HarnessError::Protocol("No executable can suppress the browser".into()))?;
    if executable.contains([':', '\'', '%']) {
        return Err(HarnessError::Protocol(
            "The executable path cannot be used for browser suppression".into(),
        ));
    }
    Ok(format!("'{executable}' --noop-browser %s"))
}

#[cfg(windows)]
fn noop_browser() -> Result<String, HarnessError> {
    windows_noop_browser(&std::env::current_exe()?)
}

#[cfg(any(windows, test))]
fn windows_noop_browser(executable: &Path) -> Result<String, HarnessError> {
    let executable = executable.to_str().ok_or_else(|| {
        HarnessError::Protocol("Browser suppression requires a Unicode executable path".into())
    })?;
    if executable.contains([';', '"', '%']) {
        return Err(HarnessError::Protocol(
            "The executable path cannot be used for browser suppression".into(),
        ));
    }
    let executable = executable.replace('\\', "\\\\");
    Ok(format!("\"{executable}\" --noop-browser %s"))
}

/// How a resumed run restores its session: `session/load` replays the whole
/// transcript, `session/resume` only reattaches it. Each is used only when
/// advertised; Antigravity prefers resume because its load replays every
/// tool call, which on a long chat outlasts the handshake. An agent
/// declaring neither still gets a load attempt — a method-not-found refusal
/// falls back to a fresh session (see [`session_unrestorable`]).
fn restore_method(init: &Value, harness: HarnessId) -> &'static str {
    let capabilities = &init["agentCapabilities"];
    let load = capabilities["loadSession"].as_bool() == Some(true);
    let resume = !capabilities["sessionCapabilities"]["resume"].is_null();
    match (load, resume) {
        (true, true) if harness == HarnessId::Antigravity => "session/resume",
        (false, true) => "session/resume",
        _ => "session/load",
    }
}

/// Corrupted SQLite trajectory/checkpoint errors returned by Antigravity's
/// `localharness_external` when a session DB was torn mid-write (e.g. a kill
/// mid-turn). Narrow to explicit trajectory/SQLite corruption phrases so
/// transient network/auth/MCP errors remain retryable.
fn antigravity_session_corrupt(message: &str) -> bool {
    [
        "failed to setup trajectory",
        "failed to load/create db trajectory",
        "load trajectory",
        "donech for checkpoint",
        "file is not a database",
        "database disk image is malformed",
        "malformed database schema",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

fn resume_suggests_load(harness: HarnessId, error: &HarnessError) -> bool {
    harness == HarnessId::Antigravity
        && matches!(
            error,
            HarnessError::Protocol(message)
                if message.to_ascii_lowercase().contains("load it with session/load")
        )
}

/// `agy_acp_server` catches `AntigravityCancelledError` on `session/cancel`
/// and emits its exception message as an `agent_message_chunk` right before
/// settling `stopReason: "cancelled"`. Suppress that synthetic chunk whenever
/// a stop, steer-preempt, or interrupt is in flight so it never pollutes the
/// assistant's transcript.
fn is_synthetic_cancel_chunk(harness: HarnessId, event: &AgentEvent) -> bool {
    harness == HarnessId::Antigravity
        && matches!(
            event,
            AgentEvent::TextDelta { text }
                if text.trim() == "The request was cancelled by the client."
        )
}

/// Whether a failed restore means the agent no longer has a usable session, so
/// starting fresh loses nothing a retry would recover: ACP's
/// resource-not-found code, no restore method at all, a message that names the
/// session as missing ("Session not found" from Devin), or a corrupted
/// Antigravity trajectory database. A bare "not found" is not enough: a missing
/// MCP server command or model fails a load in the same words while the session
/// is fine. Grok is the one exception: for an unknown session its only answer
/// is a generic "Path not found." (FS_NOT_FOUND, verified on 1.0.46), and a
/// missing working directory cannot be the cause there — the agent was started
/// in it. Anything else — the load timing out, the agent exiting or its pipe
/// closing before an answer, any other refusal — keeps the session for the
/// next message.
fn session_unrestorable(harness: HarnessId, error: &HarnessError) -> bool {
    let HarnessError::Protocol(message) = error else {
        return false;
    };
    let message = message.to_ascii_lowercase();
    let says = |needles: &[&str]| needles.iter().any(|needle| message.contains(needle));
    says(&["(code -32002)", "(code -32601)"])
        || says(&["session not found", "unknown session", "no such session"])
        || (harness == HarnessId::Grok
            && message.contains("path not found")
            && message.contains("fs_not_found"))
        || (harness == HarnessId::Antigravity && antigravity_session_corrupt(&message))
}

/// `session/new`, or for a resumed run the advertised restore with a visible
/// fallback to a fresh session when the agent no longer has it (see
/// [`session_unrestorable`]); any other restore failure errors the run and
/// keeps the session. auth_required propagates so setup can sign in and
/// retry. Returns `(session_id, response, recovered_prompt)` where
/// `recovered_prompt` is populated from `turn_control` when falling back to a
/// fresh session so the agent receives the prior conversation history.
#[allow(clippy::too_many_arguments)]
async fn open_session(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    init: &Value,
    harness: HarnessId,
    request: &RunRequest,
    access: AccessMode,
    agent_name: &str,
    load_timeout: Duration,
    turn_control: &TurnControl,
    event_tx: &mpsc::Sender<Result<AgentEvent, HarnessError>>,
) -> Result<(String, Value, Option<String>), HarnessError> {
    let params = with_permission_meta(
        harness,
        access,
        json!({
            "cwd": request.cwd,
            "mcpServers": acp_session_mcp_servers(
                request.mcp.as_ref(),
                &request.extra_mcp,
                takes_http_mcp(init),
            ),
        }),
    );
    let mut fallback: Option<(String, HarnessError)> = None;
    if let Some(resume) = &request.resume {
        let method = restore_method(init, harness);
        let can_load = init["agentCapabilities"]["loadSession"].as_bool() == Some(true);
        let mut restore = params.clone();
        restore["sessionId"] = Value::String(resume.clone());
        let mut restored = if method == "session/load" {
            tokio::time::timeout(
                load_timeout,
                request_draining(client, incoming, access, method, restore.clone()),
            )
            .await
            .unwrap_or_else(|_| {
                Err(HarnessError::Protocol(format!(
                    "session/load: the history replay did not finish within {}s",
                    load_timeout.as_secs()
                )))
            })
        } else {
            request_draining(client, incoming, access, method, restore.clone()).await
        };
        // Antigravity's unified CLI returns a generic `-32603: Failed to read
        // session <id>; retry, or load it with session/load` from
        // `session/resume` for both missing and corrupt trajectory DBs (as well
        // as sessions needing full replay). Follow its hint with `session/load`
        // so healthy sessions still restore while missing (-32002) and corrupt
        // ("file is not a database") sessions report their exact cause.
        if method == "session/resume"
            && can_load
            && let Err(ref e) = restored
            && !is_auth_required(e)
            && !session_unrestorable(harness, e)
            && resume_suggests_load(harness, e)
        {
            tracing::debug!(
                target: "zeron_harness::acp",
                "session/resume suggested session/load ({e}); retrying with session/load"
            );
            restored = tokio::time::timeout(
                load_timeout,
                request_draining(client, incoming, access, "session/load", restore),
            )
            .await
            .unwrap_or_else(|_| {
                Err(HarnessError::Protocol(format!(
                    "session/load: the history replay did not finish within {}s",
                    load_timeout.as_secs()
                )))
            });
        }
        match restored {
            Ok(response) => return Ok((resume.clone(), response, None)),
            Err(e) if is_auth_required(&e) => return Err(e),
            // A slow or interrupted restore is retried by the next message;
            // starting fresh would replace the stored session for good.
            Err(e) if !session_unrestorable(harness, &e) => {
                return Err(HarnessError::Protocol(format!(
                    "{agent_name} could not restore session {resume}; the next message tries again: {e}"
                )));
            }
            // A missing/corrupted session falls back to a fresh one.
            Err(e) => {
                tracing::debug!(
                    target: "zeron_harness::acp",
                    "{method} failed (starting fresh): {e}"
                );
                fallback = Some((resume.clone(), e));
            }
        }
    }
    let new = request_draining(client, incoming, access, "session/new", params).await?;
    let session_id = new
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let recovered_prompt = if let Some((resume, e)) = fallback {
        let recovery = turn_control.take_recovery_prompt();
        let message = if recovery.is_some() {
            format!(
                "{agent_name} could not restore session {resume}; started a new session with prior conversation history: {e}"
            )
        } else {
            format!(
                "{agent_name} could not restore session {resume}; starting a new session without the previous context: {e}"
            )
        };
        let _ = send(event_tx, AgentEvent::Error { message }).await;
        recovery
    } else {
        None
    };
    Ok((session_id, new, recovered_prompt))
}

/// The sign-in a run may perform on its own after auth_required: the method
/// the agent itself names as its default (`_meta.defaultAuthMethodId` — Grok's
/// `cached_token`, which re-reads its stored login). Not just any advertised
/// method: the others open a browser sign-in nobody is watching. `Err` names
/// the kind of a method that cannot run here at all (terminal, env var).
fn run_auth_method(init: &Value) -> Result<Option<String>, String> {
    let Some(default) = init["_meta"]["defaultAuthMethodId"].as_str() else {
        return Ok(None);
    };
    let Some(method) = init["authMethods"]
        .as_array()
        .and_then(|methods| methods.iter().find(|m| m["id"].as_str() == Some(default)))
    else {
        return Ok(None);
    };
    match method["type"].as_str() {
        None | Some("agent") => Ok(Some(default.to_owned())),
        Some(kind) => Err(kind.replace('_', " ")),
    }
}

/// Answer auth_required once from the run itself (see [`run_auth_method`]),
/// so a login the agent can restore by itself does not fail the chat.
async fn authenticate_for_run(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    access: AccessMode,
    init: &Value,
    agent_name: &str,
    required: &HarnessError,
) -> Result<(), HarnessError> {
    let method = match run_auth_method(init) {
        Ok(Some(method)) => method,
        Ok(None) => return Err(HarnessError::Protocol(signed_out(agent_name, required))),
        Err(kind) => {
            return Err(HarnessError::Protocol(format!(
                "{agent_name} isn't signed in, and its sign-in ({kind}) can't run inside a \
                 chat. Sign in from a terminal, then send the message again."
            )));
        }
    };
    request_draining(
        client,
        incoming,
        access,
        "authenticate",
        json!({ "methodId": method }),
    )
    .await
    .map(|_| ())
    .map_err(|e| HarnessError::Protocol(signed_out(agent_name, &e)))
}

fn signed_out(agent_name: &str, error: &HarnessError) -> String {
    format!("{agent_name} isn't signed in: {error}")
}

/// acp reserves -32000 for auth_required.
fn is_auth_required(error: &HarnessError) -> bool {
    matches!(error, HarnessError::Protocol(message) if message.contains("(code -32000)"))
}

const EFFORT_SUFFIXES: [(&str, &str, ReasoningLevel); 6] = [
    ("-minimal", " (Minimal)", ReasoningLevel::Minimal),
    ("-low", " (Low)", ReasoningLevel::Low),
    ("-medium", " (Medium)", ReasoningLevel::Medium),
    ("-high", " (High)", ReasoningLevel::High),
    // Gemini 4 Neon and Hydrogen: agy_acp_server 1.2 labeled "(XHigh)",
    // 1.5+ labels "(Extra High)" with the same `-xhigh` variant id suffix.
    ("-xhigh", " (Extra High)", ReasoningLevel::XHigh),
    ("-xhigh", " (XHigh)", ReasoningLevel::XHigh),
];

/// one picker row: either a single advertised model, or the effort variants
/// of one model with the id the agent advertises for each level.
struct EffortGroup<'a> {
    id: String,
    label: &'a str,
    variants: Vec<(ReasoningLevel, &'a str)>,
}

/// group advertised `(id, name)` choices by their display name. antigravity
/// names every effort variant "<model> (Low|Medium|High)", but its ids don't
/// always follow (a signed-in account pairs `gemini-3.1-pro-low` with
/// `gemini-pro-agent` for High), so the name is the only reliable key. A
/// group's id is a variant id minus its level suffix, falling back to the
/// first variant's id; ids come from the wire alone, so discovery and run
/// time derive the same one.
fn effort_groups<'a>(
    choices: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<EffortGroup<'a>> {
    let mut groups: Vec<EffortGroup<'a>> = Vec::new();
    for (id, name) in choices {
        let variant = EFFORT_SUFFIXES.iter().find_map(|(_, label_suffix, level)| {
            name.strip_suffix(label_suffix).map(|base| (base, *level))
        });
        let Some((base, level)) = variant else {
            groups.push(EffortGroup {
                id: id.to_owned(),
                label: name,
                variants: Vec::new(),
            });
            continue;
        };
        match groups
            .iter_mut()
            .find(|group| !group.variants.is_empty() && group.label == base)
        {
            Some(group) => group.variants.push((level, id)),
            None => groups.push(EffortGroup {
                id: String::new(),
                label: base,
                variants: vec![(level, id)],
            }),
        }
    }
    for group in groups.iter_mut().filter(|group| !group.variants.is_empty()) {
        group.id = group
            .variants
            .iter()
            .find_map(|(_, id)| {
                EFFORT_SUFFIXES
                    .iter()
                    .find_map(|(id_suffix, _, _)| id.strip_suffix(id_suffix))
            })
            .unwrap_or(group.variants[0].1)
            .to_owned();
        group.variants.sort_by_key(|(level, _)| *level);
    }
    groups
}

/// fold effort variants into one row whose ladder lists the levels offered;
/// models without a level in their name pass through.
fn group_effort_variants(models: Vec<Model>) -> Vec<Model> {
    let groups = effort_groups(models.iter().map(|m| (m.id.as_str(), m.label.as_str())));
    groups
        .iter()
        .filter_map(|group| {
            let Some((_, first_id)) = group.variants.first() else {
                return models.iter().find(|m| m.id == group.id).cloned();
            };
            let first = models.iter().find(|m| m.id == *first_id)?;
            Some(Model {
                default: false,
                id: group.id.clone(),
                label: group.label.to_owned(),
                // variant descriptions only restate their thinking level
                provider: first.provider.clone(),
                description: None,
                reasoning_levels: group.variants.iter().map(|(level, _)| *level).collect(),
                options: first.options.clone(),
            })
        })
        .collect()
}

/// Resolve `(model, reasoning)` against an effort-variant agent's advertised
/// `configOptions[model]`:
/// - Direct hit on an advertised choice passes through untouched.
/// - On 1.2.x servers (suffixed choices like `gemini-4-neon-xhigh`), maps a
///   grouped family id (`gemini-4-neon` + `XHigh`) to the matching advertised
///   variant id (or the family's strongest level).
/// - On 1.5+ servers (grouped choices like `gemini-4-neon` + a separate
///   `thought_level` option), maps a saved legacy variant id
///   (`gemini-4-neon-xhigh`, or an alias listed in `models.availableModels`
///   such as `gemini-pro-agent`) back to its advertised family id and infers
///   its effort level when `reasoning` is unset.
fn resolve_effort_model(
    session_response: &Value,
    model: &str,
    reasoning: Option<ReasoningLevel>,
) -> (String, Option<ReasoningLevel>) {
    let choices: Vec<(&str, &str)> = session_response
        .get("configOptions")
        .and_then(Value::as_array)
        .and_then(|options| {
            options.iter().find(|o| {
                o.get("category").and_then(Value::as_str) == Some("model")
                    && o.get("id").and_then(Value::as_str) != Some("provider")
            })
        })
        .and_then(|o| o.get("options").and_then(Value::as_array))
        .map(|choices| {
            choices
                .iter()
                .filter_map(|c| {
                    let id = c.get("value").and_then(Value::as_str)?;
                    Some((id, c.get("name").and_then(Value::as_str).unwrap_or(id)))
                })
                .collect()
        })
        .unwrap_or_default();
    if choices.iter().any(|(id, _)| *id == model) {
        return (model.to_owned(), reasoning);
    }
    let groups = effort_groups(choices.iter().copied());
    if let Some(group) = groups.iter().find(|group| group.id == model) {
        let offered = |level: ReasoningLevel| {
            group
                .variants
                .iter()
                .find(|(variant_level, _)| *variant_level == level)
                .map(|(_, id)| (*id).to_owned())
        };
        let resolved = reasoning
            .and_then(offered)
            .or_else(|| {
                [
                    ReasoningLevel::High,
                    ReasoningLevel::Medium,
                    ReasoningLevel::Low,
                ]
                .into_iter()
                .find_map(offered)
            })
            .unwrap_or_else(|| model.to_owned());
        return (resolved, reasoning);
    }
    // Legacy saved variant id against a 1.5+ grouped `configOptions[model]`.
    if let Some((base, level)) = EFFORT_SUFFIXES.iter().find_map(|(id_suffix, _, level)| {
        model
            .strip_suffix(id_suffix)
            .filter(|base| choices.iter().any(|(id, _)| id == base))
            .map(|base| (base, *level))
    }) {
        return (base.to_owned(), reasoning.or(Some(level)));
    }
    if let Some(available) = session_response
        .get("models")
        .and_then(|m| m.get("availableModels"))
        .and_then(Value::as_array)
    {
        let wire_choices = available.iter().filter_map(|m| {
            let id = m.get("modelId").and_then(Value::as_str)?;
            let name = m.get("name").and_then(Value::as_str).unwrap_or(id);
            Some((id, name))
        });
        for group in effort_groups(wire_choices) {
            if choices.iter().any(|(id, _)| *id == group.id)
                && let Some((level, _)) = group.variants.iter().find(|(_, id)| *id == model)
            {
                return (group.id, reasoning.or(Some(*level)));
            }
        }
    }
    (model.to_owned(), reasoning)
}

/// the advertised variant id for a grouped model: the picked level when the
/// model offers it, else its strongest level. Ids the agent already
/// advertises (chats saved with a full variant id) pass through untouched.
#[cfg(test)]
fn effort_variant_id(
    session_response: &Value,
    model: &str,
    reasoning: Option<ReasoningLevel>,
) -> String {
    resolve_effort_model(session_response, model, reasoning).0
}

/// Await a setup request while draining incoming messages, so a `session/load`
/// whose replay outruns the incoming channel's capacity can't deadlock the
/// reader. Replayed `session/update`s are dropped (the doc already holds the
/// history); server requests are answered unattended under `access`.
async fn request_draining(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    access: AccessMode,
    method: &'static str,
    params: Value,
) -> Result<Value, HarnessError> {
    request_draining_with(client, incoming, access, method, params, None).await
}

/// A sign-in's page an agent asks for (ACP's `elicitation/create`, its `url`
/// mode): a web page, reported to `on_page` and accepted (the person asked
/// to sign in; the page is the app's to open, as any sign-in page); anything
/// else declined.
fn answer_elicitation(client: &RpcClient, id: &Value, params: &Value, on_page: &(dyn Fn(String) + Send + Sync)) {
    let url = params
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| u.starts_with("https://") && u.len() <= 4096 && !u.chars().any(char::is_whitespace));
    let known = params
        .get("elicitationId")
        .and_then(Value::as_str)
        .is_some_and(|e| !e.trim().is_empty() && e.len() <= 128);
    match url {
        Some(url) if known && params.get("mode").and_then(Value::as_str) == Some("url") => {
            on_page(url.to_owned());
            client.respond(id, json!({ "action": "accept" }));
        }
        _ => client.respond(id, json!({ "action": "decline" })),
    }
}

/// [`request_draining`], answering the agent's page requests
/// (`elicitation/create`) with `on_page` when given.
async fn request_draining_with(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    access: AccessMode,
    method: &'static str,
    params: Value,
    on_page: Option<&(dyn Fn(String) + Send + Sync)>,
) -> Result<Value, HarnessError> {
    let loading_session = matches!(method, "session/new" | "session/load" | "session/resume");
    let requested_session = params
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut metadata = VecDeque::new();
    let mut handle_incoming = |inc| match inc {
        Incoming::Request { id, method, params } if method == "elicitation/create" && on_page.is_some() => {
            if let Some(on_page) = on_page {
                answer_elicitation(client, &id, &params, on_page);
            }
        }
        Incoming::Request { id, method, params } => {
            if method == "session/request_permission"
                && params.get("sessionId").and_then(Value::as_str) != requested_session.as_deref()
            {
                client.respond(&id, json!({"outcome": {"outcome": "cancelled"}}));
            } else {
                handle_server_request_unattended(client, id, &method, &params, access);
            }
        }
        Incoming::Notification { method, params }
            if loading_session
                && method == "session/update"
                && matches!(
                    params["update"]["sessionUpdate"].as_str(),
                    Some(
                        "config_option_update"
                            | "available_commands_update"
                            | "current_mode_update"
                    )
                ) =>
        {
            if metadata.len() == 32 {
                metadata.pop_front();
            }
            metadata.push_back(params);
        }
        _ => {}
    };
    let mut fut = prompt_like_request(client.clone(), method, params);
    let res = loop {
        tokio::select! {
            res = &mut fut => break res,
            inc = incoming.recv() => match inc {
                Some(inc) => handle_incoming(inc),
                None => {
                    return Err(HarnessError::Protocol(format!(
                        "{method}: agent exited during setup"
                    )));
                }
            },
        }
    };
    // Responses resolve through the pending map, not the incoming queue, so
    // replay updates the reader forwarded BEFORE the response line may still
    // sit in the buffer — flush them now or they'd leak into the live turn.
    while let Ok(inc) = incoming.try_recv() {
        handle_incoming(inc);
    }
    // Keep config refreshes even when they race the session response. They
    // are session state, not replayed transcript, and dropping them can lose
    // the only notification advertising a newly released Devin model.
    res.map(|mut response| {
        let id = response
            .get("sessionId")
            .and_then(Value::as_str)
            .or(requested_session.as_deref());
        let id = id.map(str::to_owned);
        for params in metadata {
            if params["sessionId"].as_str() != id.as_deref() {
                continue;
            }
            let update = &params["update"];
            match update["sessionUpdate"].as_str() {
                Some("config_option_update") if update["configOptions"].is_array() => {
                    response["configOptions"] = update["configOptions"].clone();
                }
                Some("available_commands_update") if update["availableCommands"].is_array() => {
                    response["availableCommands"] = update["availableCommands"].clone();
                }
                Some("current_mode_update") if update["currentModeId"].is_string() => {
                    if !response["modes"].is_object() {
                        response["modes"] = json!({});
                    }
                    response["modes"]["currentModeId"] = update["currentModeId"].clone();
                }
                _ => {}
            }
        }
        response
    })
}

/// Discard a probe's notifications and refuse its server requests, like
/// command discovery does, until the probe drops the receiver's task.
async fn drain_discovery_incoming(client: RpcClient, mut incoming: mpsc::Receiver<Incoming>) {
    while let Some(inc) = incoming.recv().await {
        if let Incoming::Request { id, .. } = inc {
            client.respond_error(&id, -32601, "unsupported during discovery");
        }
    }
}

/// [`request_draining`] for a session control call (`set_model`,
/// `set_config_option`): the session loop is blocked while one waits, so an
/// agent that never answers must not hold off the run's stop or interrupt.
async fn control_request(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    access: AccessMode,
    method: &'static str,
    params: Value,
) -> Result<Value, HarnessError> {
    tokio::time::timeout(
        CONTROL_REQUEST_TIMEOUT,
        request_draining(client, incoming, access, method, params),
    )
    .await
    .unwrap_or_else(|_| {
        Err(HarnessError::Protocol(format!(
            "{method}: the agent did not answer within {}s",
            CONTROL_REQUEST_TIMEOUT.as_secs()
        )))
    })
}

fn prompt_like_request(
    client: RpcClient,
    method: &'static str,
    params: Value,
) -> BoxFuture<'static, Result<Value, HarnessError>> {
    Box::pin(async move { client.request(method, params).await })
}

/// Track tools to avoid prompting into an unowned self-continued turn.
fn track_open_tools(ev: &AgentEvent, open_tools: &mut std::collections::HashSet<String>) {
    match ev {
        AgentEvent::ToolCall { id, .. } => {
            open_tools.insert(id.clone());
        }
        AgentEvent::ToolResult { id, .. } => {
            open_tools.remove(id);
        }
        _ => {}
    }
}

/// A mid-turn `_session/steering` call. `idleBehavior: promptRequired`
/// covers the turn-ended race: the agent hands the text back instead of
/// firing an untracked turn.
fn steering_call_future(
    client: &RpcClient,
    session_id: &str,
    prompt: &PromptInput,
) -> BoxFuture<'static, Result<Value, HarnessError>> {
    let params = json!({
        "sessionId": session_id,
        "prompt": prompt.blocks(),
        "_meta": { "steering": { "idleBehavior": "promptRequired" } },
    });
    prompt_like_request(client.clone(), "_session/steering", params)
}

/// The per-run event loop: one task multiplexing agent messages, the pending
/// turn, the steering mailbox, the interrupt token, and consumer liveness.
/// Select `request`'s model, effort and model options on the session —
/// at its start, and again when a later message changes them. Returns the
/// session's options as they stand afterwards, which the next switch
/// compares against.
async fn select_session_config(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    rules: ConfigRules,
    session_id: &str,
    mut session_response: Value,
    request: &RunRequest,
    devin_selection: Option<devin_models::Selection>,
) -> Result<Value, HarnessError> {
    // Devin selects one advertised member of the requested model's group;
    // effort and speed baked into a saved id apply unless the run chose
    // its own.
    let mut request = request.clone();
    if rules.harness == HarnessId::Devin
        && let Some(model) = request.model.clone()
    {
        let selection = devin_selection.unwrap_or_default();
        let advertised = devin_models::wait_for_model(
            client,
            incoming,
            session_id,
            &mut session_response,
            &model,
            &selection.members,
            rules.access,
        )
        .await?;
        request.model = Some(advertised);
        if request.reasoning.is_none() {
            request.reasoning = selection.effort;
        }
        if selection.fast && !request.model_options.contains_key("speed") {
            request
                .model_options
                .insert("speed".into(), Value::String("fast".into()));
        }
    }
    if rules.harness == HarnessId::Fx {
        // fx can report ask while retaining a saved automatic policy. Always
        // write it before prompting, including after session/load.
        control_request(
            client,
            incoming,
            rules.access,
            "session/set_config_option",
            json!({"sessionId": session_id, "configId": "mode", "value": "ask"}),
        )
        .await?;
        if let Some(model) = request.model.as_deref() {
            control_request(
                client,
                incoming,
                rules.access,
                "session/set_config_option",
                json!({"sessionId": session_id, "configId": "model", "value": model}),
            )
            .await?;
        }
        // Both provider and model carry category=model. Only the model
        // selector should participate in model discovery/selection.
        if let Some(options) = session_response
            .get_mut("configOptions")
            .and_then(Value::as_array_mut)
        {
            options.retain(|option| option.get("id").and_then(Value::as_str) != Some("mode"));
            for option in options {
                if option.get("category").and_then(Value::as_str) == Some("model")
                    && option.get("id").and_then(Value::as_str) != Some("model")
                {
                    option["category"] = json!("other");
                }
            }
        }
    }
    // ACP has had two model-selection surfaces. Newer config-option agents
    // use category=model below; Grok Build currently advertises only the
    // first-class `models` state and requires `session/set_model`. Other
    // ACP clients follow the same split. Unlike the best-effort auxiliary options,
    // an explicit model switch is strict: prompting with a different
    // model than the picker shows is worse than surfacing the RPC error.
    let requested_model: Option<String> = match request.model.as_deref() {
        Some(model) if rules.effort_in_model_id => {
            let (resolved, inferred_reasoning) =
                resolve_effort_model(&session_response, model, request.reasoning);
            request.reasoning = inferred_reasoning;
            Some(resolved)
        }
        model => model.map(str::to_owned),
    };
    // Asked for none, Hermes runs its config's default, unless it can't run
    // that (its stock OpenRouter default under a ChatGPT login): then the
    // model its picker marks (`hermes_names::chosen_for_none`).
    let requested_model = match requested_model {
        None if rules.harness == HarnessId::Hermes => {
            let active = hermes_names::active_provider().await;
            hermes_names::chosen_for_none(&session_response, active.as_deref())
        }
        requested => requested,
    };
    if rules.harness == HarnessId::Antigravity {
        validate_config_model_selection(
            &session_response,
            requested_model.as_deref(),
            &request.model_options,
        )?;
    }
    if let Some(model) = first_class_model_change(&session_response, requested_model.as_deref())? {
        control_request(
            client,
            incoming,
            rules.access,
            "session/set_model",
            json!({
                "sessionId": session_id,
                "modelId": model,
            }),
        )
        .await
        .map_err(|error| {
            HarnessError::Protocol(format!("agent rejected model switch to {model}: {error}"))
        })?;
        // The next switch compares against the model now current.
        if let Some(models) = session_response.get_mut("models") {
            models["currentModelId"] = Value::String(model);
        }
    }
    // Apply the run's model + effort + model options through the
    // session's advertised config options. Best-effort for effort and
    // traits: a rejected auxiliary set is logged and the agent default
    // runs.
    let efforts = (rules.effort_values)(request.reasoning, request.model.as_deref());
    let mut options_snapshot = session_response;
    let mut sets = config_option_sets(
        &options_snapshot,
        requested_model.as_deref(),
        &efforts,
        &request.model_options,
        rules.access,
    );
    // Devin's and Antigravity 1.5+'s effort/speed choices depend on the
    // selected model: switch the model first, then choose them from the
    // updated `configOptions` it returns (e.g. flash lacks `xhigh`, which
    // only appears after switching to Neon or Hydrogen). Keep any mode switch
    // computed from the initial session state so a model-switch response that
    // omits or resets `mode.currentValue` can never skip leaving YOLO.
    let deferred = matches!(rules.harness, HarnessId::Devin | HarnessId::Antigravity)
        && sets
            .iter()
            .any(|(id, _)| is_model_config_option(&options_snapshot, id));
    let mut initial_mode_sets = Vec::new();
    if deferred {
        initial_mode_sets = sets
            .iter()
            .filter(|(id, _)| config_option_category(&options_snapshot, id) == Some("mode"))
            .cloned()
            .collect();
        sets.retain(|(id, _)| is_model_config_option(&options_snapshot, id));
    }
    let mut pass = 0;
    loop {
        for (config_id, payload) in std::mem::take(&mut sets) {
            let mut params = serde_json::Map::new();
            params.insert("sessionId".into(), session_id.into());
            params.insert("configId".into(), config_id.clone().into());
            if let Some(payload) = payload.as_object() {
                for (k, v) in payload {
                    params.insert(k.clone(), v.clone());
                }
            }
            match control_request(
                client,
                incoming,
                rules.access,
                "session/set_config_option",
                Value::Object(params),
            )
            .await
            {
                Ok(response) => {
                    if let Some(options) = response.get("configOptions") {
                        options_snapshot["configOptions"] = options.clone();
                    } else if let Some(value) = payload.get("value")
                        && let Some(option) = options_snapshot["configOptions"]
                            .as_array_mut()
                            .and_then(|options| {
                                options.iter_mut().find(|o| o["id"] == config_id.as_str())
                            })
                    {
                        // The next switch compares against the value now set.
                        option["currentValue"] = value.clone();
                    }
                }
                Err(e) => {
                    if matches!(
                        rules.harness,
                        HarnessId::Antigravity | HarnessId::Devin | HarnessId::Fx
                    ) && requested_model.is_some()
                        && is_model_config_option(&options_snapshot, &config_id)
                    {
                        return Err(HarnessError::Protocol(format!(
                            "agent rejected requested model {}: {e}",
                            requested_model.as_deref().unwrap_or_default()
                        )));
                    }
                    // Left in a mode that approves on its own, a run that
                    // asks would never see a permission: it must not start.
                    if !rules.access.is_full_access()
                        && config_option_category(&options_snapshot, &config_id) == Some("mode")
                    {
                        return Err(HarnessError::Protocol(format!(
                            "agent rejected session mode {} for {}: {e}",
                            payload["value"],
                            rules.access.label()
                        )));
                    }
                    tracing::debug!(
                        target: "zeron_harness::acp",
                        "session/set_config_option {config_id}={payload} rejected (agent default runs): {e}"
                    );
                }
            }
        }
        pass += 1;
        if !deferred || pass > 1 {
            break;
        }
        sets = config_option_sets(
            &options_snapshot,
            requested_model.as_deref(),
            &efforts,
            &request.model_options,
            rules.access,
        );
        sets.retain(|(id, _)| !is_model_config_option(&options_snapshot, id));
        for mode_set in std::mem::take(&mut initial_mode_sets) {
            if !sets.iter().any(|(id, _)| id == &mode_set.0) {
                sets.push(mode_set);
            }
        }
    }
    Ok(options_snapshot)
}

async fn run_session(session: Session) {
    let Session {
        // Locals drop in reverse binding order: reap the child before cleanup.
        guards,
        mut child,
        client,
        mut incoming,
        event_tx,
        controls,
        mut request,
        access,
        harness,
        agent_name,
        prompt_complete_extension,
        preempt_steers,
        devin_selection,
        devin_catalog,
        resend_unstarted,
        prompt_stall,
        stall_hint,
        effort_in_model_id,
        auth_method,
        sessions_root,
        prompt_transform,
        effort_values,
        interrupt_grace,
        kill_grace,
        handshake_timeout,
        stop_timeout,
        session_load_timeout,
        stderr_tail,
        sign_in_prompted,
    } = session;
    let RunControls {
        realtime: _,
        execution_lease: _execution_lease,
        request_input,
        mut steering,
        interrupt,
        turn: turn_control,
    } = controls;
    let request_input = std::sync::Arc::new(request_input);
    let rules = ConfigRules {
        harness,
        effort_in_model_id,
        effort_values,
        access,
    };

    // ---- handshake + session (interruptible) ------------------------------
    let setup = async {
        let init = client
            .request("initialize", run_initialize_params(harness, access))
            .await?;
        let steer_ext = steering_supported(&init);
        let init_commands = scan_available_commands(&init);
        let inline_images =
            init["agentCapabilities"]["promptCapabilities"]["image"].as_bool() == Some(true);

        // auth_required gets one sign-in and retry; agents that sign in
        // from Settings never start a sign-in mid-chat and point there.
        let mut authenticated = false;
        let (session_id, session_response, recovered_prompt) = loop {
            match open_session(
                &client,
                &mut incoming,
                &init,
                harness,
                &request,
                access,
                agent_name,
                session_load_timeout,
                &turn_control,
                &event_tx,
            )
            .await
            {
                Err(e) if is_auth_required(&e) && auth_method.is_some() => {
                    return Err(HarnessError::Protocol(not_signed_in(agent_name)));
                }
                Err(e) if is_auth_required(&e) && !authenticated => {
                    authenticated = true;
                    authenticate_for_run(&client, &mut incoming, access, &init, agent_name, &e)
                        .await?;
                }
                Err(e) if is_auth_required(&e) => {
                    return Err(HarnessError::Protocol(signed_out(agent_name, &e)));
                }
                other => break other?,
            }
        };
        if session_id.is_empty() {
            return Err(HarnessError::Protocol(
                "session/new returned no sessionId".into(),
            ));
        }
        let session_commands = scan_available_commands(&session_response);
        let init_commands = if session_commands.is_empty() {
            init_commands
        } else {
            session_commands
        };
        let session_options = select_session_config(
            &client,
            &mut incoming,
            rules,
            &session_id,
            session_response,
            &request,
            devin_selection.clone(),
        )
        .await?;
        Ok::<(String, bool, bool, Vec<SlashCommand>, Value, Option<String>), HarnessError>((
            session_id,
            steer_ext,
            inline_images,
            init_commands,
            session_options,
            recovered_prompt,
        ))
    };
    let mut setup_exit = None;
    let mut setup_drain_deadline = None;
    let setup_budget = if request.resume.is_some() {
        handshake_timeout + session_load_timeout
    } else {
        handshake_timeout
    };
    // Scoped: the setup future borrows `incoming` until it is dropped.
    let res = {
        let setup = unless_sign_in_prompted(setup, &sign_in_prompted, agent_name);
        tokio::pin!(setup);
        let handshake_deadline = tokio::time::sleep(setup_budget);
        tokio::pin!(handshake_deadline);
        loop {
            tokio::select! {
                res = &mut setup => break res,
                // A hung handshake (agent waiting on a login it can never get, a
                // wedged adapter) used to spin "Working" forever — the false
                // "thinking for 2+ minutes then nothing" class of report. Bound it
                // and say what was reached.
                _ = &mut handshake_deadline => {
                    break Err(HarnessError::Protocol(format!(
                        "{agent_name} did not complete the ACP handshake within {}s \
                         (the agent may be waiting for a login — try running it once \
                         in a terminal)",
                        setup_budget.as_secs()
                    )));
                }
                // A crash mid-handshake must not sit out the whole bound: a
                // descendant holding stdout open keeps the requests pending. Same
                // short drain as the main loop for frames already written.
                status = child.wait(), if setup_exit.is_none() => {
                    setup_exit = Some(status.ok());
                    child.request_group_shutdown();
                    setup_drain_deadline = Some(tokio::time::Instant::now() + Duration::from_millis(200));
                }
                _ = tokio::time::sleep_until(setup_drain_deadline.unwrap_or_else(tokio::time::Instant::now)),
                    if setup_drain_deadline.is_some() =>
                {
                    break Err(HarnessError::Protocol(format!(
                        "{agent_name} exited during the ACP handshake"
                    )));
                }
                _ = interrupt.cancelled() => {
                    let _ = event_tx
                        .send(Ok(AgentEvent::Done {
                            status: DoneStatus::Interrupted,
                            result: None,
                            error: None,
                            session_id: None,
                        }))
                        .await;
                    client.close_stdin_for_teardown();
                    child.shutdown(kill_grace).await;
                    return;
                }
            }
        }
    };
    let (
        session_id,
        steer_ext,
        inline_images,
        init_commands,
        mut session_options,
        recovered_prompt,
    ) = match res {
        Ok(v) => v,
        Err(e) => {
            // A child that dies before the handshake used to surface only
            // the RPC-side symptom ("transport closed") — its exit status
            // and stderr, both already in hand, were dropped, leaving
            // startup crashes undiagnosable (user report). When the child
            // is already gone, give the reader task a beat to drain the
            // pipe, then append the crash text; the Done carrying it is
            // journaled, so the cause survives for later inspection. A
            // still-live child (the timeout) contributes its stderr tail.
            let exited = match setup_exit {
                Some(status) => Some(status),
                None => match child.try_wait() {
                    Ok(Some(status)) => {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        Some(Some(status))
                    }
                    _ => None,
                },
            };
            let error = match exited {
                Some(status) => {
                    stderr_tail.wait_closed().await;
                    format!(
                        "{e}; {}",
                        crate::crash_message(agent_name, status, &stderr_tail)
                    )
                }
                None => match stderr_tail.snapshot() {
                    Some(tail) => format!("{e}; stderr: {tail}"),
                    None => e.to_string(),
                },
            };
            tracing::warn!(target: "zeron_harness::acp", %error, "agent setup failed");
            let _ = event_tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Errored,
                    result: None,
                    error: Some(error),
                    // A resumed run that never got going still owns the
                    // session it was restoring; the next message retries it.
                    session_id: request.resume.clone(),
                }))
                .await;
            client.close_stdin_for_teardown();
            child.shutdown(kill_grace).await;
            return;
        }
    };

    let mut assistant_message_id = new_message_id();
    if !send(
        &event_tx,
        AgentEvent::SessionStarted {
            harness,
            model: request.model.clone().unwrap_or_default(),
            tools: Vec::new(),
            cwd: request.cwd.clone(),
            session_id: session_id.clone(),
            assistant_message_id: assistant_message_id.clone(),
        },
    )
    .await
    {
        client.close_stdin_for_teardown();
        child.shutdown(kill_grace).await;
        return;
    }
    if !init_commands.is_empty()
        && !send(
            &event_tx,
            AgentEvent::AvailableCommands {
                commands: init_commands,
            },
        )
        .await
    {
        client.close_stdin_for_teardown();
        child.shutdown(kill_grace).await;
        return;
    }

    // Subagent correlation + transcript tails: Devin carries nested updates
    // on ACP itself; everything else gets the Grok tracker (inert without
    // Grok's subagent lifecycle extension).
    let mut subagents = if harness == HarnessId::Devin {
        SubagentObserver::Devin(DevinTracker::default())
    } else {
        SubagentObserver::Grok(SubagentTracker::new(
            session_id.clone(),
            event_tx.clone(),
            sessions_root,
        ))
    };

    // ---- main loop --------------------------------------------------------
    // Prompt-completion settlement state (the prompt-complete extension):
    // one prompt is outstanding at a time, identified by `current_prompt_id`;
    // settled ids are remembered so a STALE `prompt_complete` (a late replay
    // of an already-settled prompt) can never settle a newer turn.
    let mut prompt_seq: u64 = 1;
    let mut current_prompt_id = prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
    let mut completed_prompts: VecDeque<String> = VecDeque::new();
    // `ZERON_ACP_PROMPT_STALL_MS` overrides the spec's bound; 0 disables.
    let prompt_stall: Option<Duration> = match std::env::var("ZERON_ACP_PROMPT_STALL_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        Some(0) => None,
        Some(ms) => Some(Duration::from_millis(ms)),
        None => prompt_stall,
    };
    let mut prompt_stall_deadline: Option<tokio::time::Instant> =
        prompt_stall.map(|d| tokio::time::Instant::now() + d);
    let mut ccpa_activity = guards
        .thoughts_proxy
        .as_ref()
        .map(ccpa_thoughts::ThoughtsProxy::subscribe_activity);
    // The prompt in flight (re-sent by a preempt when the agent drops an
    // unstarted cancelled prompt). When an unrestorable resumed session fell
    // back to a fresh one, send the host's transcript-wrapped recovery prompt.
    let mut prompt_instructions = crate::PromptInstructions::new(
        harness,
        request.system_instructions.as_deref(),
        request.resume.as_deref(),
        recovered_prompt.is_some(),
    );
    prompt_instructions.bind_session_id(&session_id);
    let raw_initial_prompt = recovered_prompt.as_deref().unwrap_or(&request.prompt);
    let (initial_prompt, initial_instructions_attached) = prompt_instructions.prepare(
        raw_initial_prompt,
        crate::starts_with_slash_command(raw_initial_prompt),
    );
    let mut current_prompt = PromptInput::new(
        prompt_transform(request.reasoning, &initial_prompt),
        &request.attachments,
        inline_images,
        initial_instructions_attached,
    )
    .await;
    let mut turn: Option<BoxFuture<'static, Result<Value, HarnessError>>> = Some({
        prompt_turn(
            client.clone(),
            session_id.clone(),
            &current_prompt,
            current_prompt_id.clone(),
        )
    });
    // Steers waiting for the turn boundary (agents without the extension, or
    // extension steers that lost the turn-end race).
    let mut queued_steers: VecDeque<PromptInput> = VecDeque::new();
    // The in-flight `_session/steering` call (text + response future), plus
    // followers awaiting their turn. Polled from the main select so the loop
    // keeps draining `incoming` while the agent responds — awaiting inline
    // deadlocks against a full incoming channel when the agent floods
    // updates (the reader blocks on the channel and never parses the
    // steering response).
    let mut steering_call: Option<(PromptInput, BoxFuture<'static, Result<Value, HarnessError>>)> =
        None;
    let mut steer_backlog: VecDeque<PromptInput> = VecDeque::new();
    let mut steering_open = true;
    // Immediate steering for agents without a mid-turn steering extension:
    // a steer cancels the current generation (never a running tool — it
    // waits for open tools to finish) and the cancelled turn continues as the
    // steer's prompt in the same session, the way Codex `turn/steer` behaves.
    let mut preempt_pending = false;
    let mut preempt_sent = false;
    // When a steer-preempt cancel goes unanswered (bound by `stop_timeout`).
    let mut preempt_deadline: Option<tokio::time::Instant> = None;
    // The prompt (`prompt_seq`) that last showed progress (text, thought,
    // tool or plan). Pi and Devin keep a prompt cancelled before that in
    // their history; Grok drops it, so its preempt re-sends the text.
    let mut progress_seq: u64 = 0;
    let mut interrupted = false;
    let mut interrupt_sent = false;
    // A turn stop (`TurnControl::stop_turn`) in flight: `session/cancel`
    // ends the prompt and the session stays up for the next one.
    let mut stopping = false;
    // When a stop in flight gives up on the agent (see DEFAULT_STOP_TIMEOUT).
    let mut stop_deadline: Option<tokio::time::Instant> = None;
    let mut questions = PendingQuestions::default();
    let mut done_current = false;
    let mut done_after_interrupt = false;
    let mut escalation_target = None;
    let mut escalation_deadline = None;
    let mut escalation_signal = Signal::Term;
    // Starved-turn recovery (2026-08-12 stuck-Working incident): a
    // `session/prompt` sent while the agent runs a SELF-CONTINUED turn (a
    // background-task re-invocation no prompt started) starves —
    // claude-agent-acp does not track turns it did not start, so the merged
    // turn's result is never attributed to the pending prompt (reproduced
    // against 0.66.0; the prompt's TEXT still reaches the model, queued by
    // the CLI). The tell is protocol evidence, not timing: a steering call
    // answered `promptRequired`/`noRunningTurn` while OUR prompt is
    // outstanding means the adapter has no turn that could ever settle it.
    // A short grace covers the true turn-end race (its response lands within
    // milliseconds); past it, the dead prompt is closed out with a Done and
    // the queued steer is promoted to a fresh turn.
    const STARVE_GRACE: Duration = Duration::from_secs(2);
    let mut starve_deadline: Option<tokio::time::Instant> = None;
    // Silence is not a turn boundary: completed tools, text, and usage may
    // all precede a slow model request. Keep the prompt future alive until
    // its response (or an authoritative completion extension) arrives.
    // ZERON_ACP_QUIET_SETTLE_MS is intentionally no longer honored (#296).
    let mut last_update_at = tokio::time::Instant::now();
    let mut open_tools: std::collections::HashSet<String> = std::collections::HashSet::new();
    // PREVENTION, ahead of all the recovery above: never send a
    // `session/prompt` into a session that is visibly mid SELF-CONTINUED
    // turn — that prompt's reply is what the adapter drops (the verified
    // starve). Visibly busy = an open tool call, or stream traffic within
    // BUSY_RECENT, with no prompt of ours outstanding. The discipline is
    // Zed's, verified against the real adapter: `session/cancel` the
    // unowned turn, give it CANCEL_FLUSH to die and drain, then prompt.
    // This makes the interactive path starve-free; the settle layers below
    // remain for the notification race a client cannot see coming.
    const BUSY_RECENT: Duration = Duration::from_secs(3);
    const CANCEL_FLUSH: Duration = Duration::from_secs(2);
    let mut cancel_flush_deadline: Option<tokio::time::Instant> = None;
    // When our last prompt settled. Only traffic arriving past it (and past
    // the settled turn's own trailing frames) is an unowned turn: counting
    // the tail of our own turn as "busy" cancelled an idle session for every
    // prompt sent within BUSY_RECENT of the last one — and an idle-session
    // cancel is not harmless (Hermes 0.20 fails the next prompt with an
    // internal error).
    const OWN_TAIL: Duration = Duration::from_millis(500);
    let mut prompt_settled_at: Option<tokio::time::Instant> = None;
    // Messages that change the model, effort or options: the session takes a
    // change only between turns, so one sent mid-turn waits here — and the
    // messages after it in the mailbox wait behind it — until the session is
    // quiet. `released` hands the next one to the steering branch.
    let mut deferred: VecDeque<crate::SteerMessage> = VecDeque::new();
    let mut released: Option<crate::SteerMessage> = None;
    macro_rules! quiet {
        () => {
            turn.is_none()
                && cancel_flush_deadline.is_none()
                && queued_steers.is_empty()
                && steering_call.is_none()
                && steer_backlog.is_empty()
                && open_tools.is_empty()
                && !(last_update_at.elapsed() < BUSY_RECENT
                    && prompt_settled_at.is_none_or(|settled| last_update_at > settled + OWN_TAIL))
        };
    }

    let mut child_exit = None;
    let mut exit_drain_deadline = None;
    'main: loop {
        tokio::select! {
            _ = sign_in_prompted.cancelled() => {
                if !interrupted && !done_current {
                    done_current = true;
                    let _ = send(&event_tx, AgentEvent::Done {
                        status: DoneStatus::Errored,
                        result: None,
                        error: Some(not_signed_in(agent_name)),
                        session_id: Some(session_id.clone()),
                    }).await;
                }
                break 'main;
            },
            status = child.wait(), if child_exit.is_none() => {
                escalation_deadline = None;
                child_exit = Some(status.ok());
                child.request_group_shutdown();
                // Descendants can hold stdout open after an adapter crash.
                // Drain already-written frames, but never wait on them forever.
                exit_drain_deadline = Some(tokio::time::Instant::now() + Duration::from_millis(200));
            },
            _ = tokio::time::sleep_until(exit_drain_deadline.unwrap_or_else(tokio::time::Instant::now)),
                if exit_drain_deadline.is_some() => break 'main,

            res = async { turn.as_mut().expect("guarded by if").await }, if turn.is_some() => {
                turn = None;
                stop_deadline = None;
                preempt_deadline = None;
                if res.is_err() && client.is_closed() {
                    break 'main;
                }
                if res.is_ok() && std::mem::take(&mut current_prompt.instructions_attached) {
                    prompt_instructions.acknowledge_sent(true);
                }
                prompt_settled_at = Some(tokio::time::Instant::now());
                // The settled prompt's tool calls are over with it; a tool
                // still reported open would read as an unowned turn.
                open_tools.clear();
                starve_deadline = None;
                prompt_stall_deadline = None;
                if let Some(id) = current_prompt_id.take() {
                    completed_prompts.push_back(id);
                    while completed_prompts.len() > 32 {
                        completed_prompts.pop_front();
                    }
                }
                // Settle an in-flight `_session/steering` call BEFORE closing
                // the turn: its response rides the same stdout as the prompt
                // response, so by now it is (nearly always) already parsed —
                // the select just hadn't polled it yet. Deciding it here keeps
                // the ordering deterministic: an injection that landed in this
                // turn emits its Steered boundary now, ahead of the drained
                // tail and the Done (a Steered AFTER Done re-armed the
                // consumer with no next turn — the stranded-Working bug); a
                // rejected/unsettled call redelivers as the next turn. The
                // timeout guards the flooded-incoming edge (reader blocked on
                // a full channel never parses the response): past it the call
                // is abandoned and the steer redelivered.
                if let Some((text, mut fut)) = steering_call.take() {
                    let outcome = match tokio::time::timeout(
                        Duration::from_millis(1000),
                        &mut fut,
                    )
                    .await
                    {
                        Ok(Ok(resp)) => resp
                            .get("outcome")
                            .and_then(Value::as_str)
                            .unwrap_or("injected")
                            .to_owned(),
                        Ok(Err(_)) | Err(_) => "promptRequired".to_owned(),
                    };
                    if interrupted || stopping {
                        // Winding down; abandoned like any queued steer.
                    } else if outcome != "promptRequired" {
                        prompt_instructions.acknowledge_sent(text.instructions_attached);
                        let (prev, next) = rotate(&mut assistant_message_id);
                        if !send(
                            &event_tx,
                            AgentEvent::Steered {
                                assistant_message_id: Some(prev),
                                next_assistant_message_id: Some(next),
                            },
                        )
                        .await
                        {
                            break 'main;
                        }
                    } else {
                        queued_steers.push_back(text);
                    }
                    // Followers waiting on the settled call have no live turn
                    // to inject into anymore: boundary delivery.
                    while let Some(next_text) = steer_backlog.pop_front() {
                        queued_steers.push_back(next_text);
                    }
                }
                // Updates streamed before the prompt response are already
                // queued in stdout order — fold them into the turn before
                // closing it (responses bypass the incoming queue).
                let mut consumer_gone = false;
                while let Ok(inc) = incoming.try_recv() {
                    match inc {
                        Incoming::Notification { method, params } => {
                            let events =
                                session_update_events(&method, &params, &session_id, &mut subagents);
                            for ev in events {
                                if (preempt_sent
                                    || stopping
                                    || interrupted
                                    || cancel_flush_deadline.is_some())
                                    && is_synthetic_cancel_chunk(harness, &ev)
                                {
                                    continue;
                                }
                                if !send(&event_tx, ev).await {
                                    consumer_gone = true;
                                    break;
                                }
                            }
                        }
                        Incoming::Request { id, method, params } => {
                            for ev in handle_server_request_live(
                                &client,
                                id,
                                &method,
                                &params,
                                &request_input,
                                &session_id, &mut questions,
                                access, agent_name,
                            ) {
                                if !send(&event_tx, ev).await {
                                    consumer_gone = true;
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                    if consumer_gone {
                        break;
                    }
                }
                if consumer_gone {
                    break 'main;
                }
                let (prev, _next) = rotate(&mut assistant_message_id);
                if !send(
                    &event_tx,
                    AgentEvent::AssistantMessageCompleted { assistant_message_id: prev },
                )
                .await
                {
                    break 'main;
                }
                // Per-turn token usage, when the adapter settles the prompt
                // with it (claude-agent-acp and codex-acp both do).
                if let Some(usage) = usage_from_response(&res)
                    && !send(&event_tx, usage).await
                {
                    break 'main;
                }
                // A steer preempted this turn: the session lives on and the
                // steers continue it below, so there is no turn end to report.
                let stopped = std::mem::take(&mut stopping);
                let preempted = std::mem::take(&mut preempt_sent)
                    && !interrupted
                    && !stopped
                    && res.is_ok()
                    && !queued_steers.is_empty();
                preempt_pending = false;
                if !preempted {
                    let (status, mut error) = stop_outcome(&res, interrupted || stopped);
                    if !interrupted
                        && auth_method.is_some()
                        && res.as_ref().is_err_and(is_auth_required)
                    {
                        error = Some(not_signed_in(agent_name));
                    }
                    done_current = true;
                    if interrupted {
                        done_after_interrupt = true;
                    }
                    if !send(
                        &event_tx,
                        AgentEvent::Done {
                            status,
                            result: None,
                            error,
                            session_id: Some(session_id.clone()),
                        },
                    )
                    .await
                    {
                        break 'main;
                    }
                    if interrupted || (res.is_err() && !stopped) {
                        break 'main;
                    }
                }
                // Persistent session: queued steers become the next prompt —
                // all of them at once, each confirmed by its own Steered
                // boundary; otherwise stay alive for the mailbox — the caller
                // owns teardown (mirrors the codex harness).
                if !queued_steers.is_empty() {
                    let mut prompts = Vec::with_capacity(queued_steers.len() + 1);
                    if preempted && resend_unstarted && progress_seq != prompt_seq {
                        prompts.push(std::mem::take(&mut current_prompt));
                    }
                    while let Some(steer) = queued_steers.pop_front() {
                        let (prev, next) = rotate(&mut assistant_message_id);
                        if !send(
                            &event_tx,
                            AgentEvent::Steered {
                                assistant_message_id: Some(prev),
                                next_assistant_message_id: Some(next),
                            },
                        )
                        .await
                        {
                            break 'main;
                        }
                        prompts.push(steer);
                    }
                    done_current = false;
                    open_tools.clear();
                    last_update_at = tokio::time::Instant::now();
                    prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    current_prompt = PromptInput::join(prompts);
                    turn = Some(prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        &current_prompt,
                        current_prompt_id.clone(),
                    ));
                } else if !steering_open {
                    break 'main;
                }
            },

            inc = incoming.recv() => match inc {
                Some(Incoming::Notification { method, params }) => {
                    if params.get("sessionId").and_then(Value::as_str).is_some_and(|id| id != session_id) {
                        continue;
                    }
                    last_update_at = tokio::time::Instant::now();
                    // Wire traffic is a sign of life for the prompt-stall
                    // watchdog — EXCEPT session boilerplate: opencode emits
                    // available_commands_update right after session/new on
                    // every session, including ones whose provider is down
                    // (where it then retries the provider stream forever
                    // with nothing further on the wire — verified live,
                    // 1.18.18). One such frame must not disarm the watchdog
                    // for the whole turn; only turn progress counts.
                    let boilerplate = method == "session/update"
                        && matches!(
                            params
                                .get("update")
                                .and_then(|u| u.get("sessionUpdate"))
                                .and_then(Value::as_str),
                            Some("available_commands_update")
                                | Some("config_option_update")
                                | Some("current_mode_update")
                        );
                    if !boilerplate && harness != HarnessId::Antigravity {
                        prompt_stall_deadline = None;
                    }
                    if method == "session/update" {
                        match params
                            .get("update")
                            .and_then(|u| u.get("sessionUpdate"))
                            .and_then(Value::as_str)
                        {
                            Some("agent_message_chunk")
                            | Some("agent_thought_chunk")
                            | Some("tool_call")
                            | Some("tool_call_update")
                            | Some("plan") => progress_seq = prompt_seq,
                            _ => {}
                        }
                    }
                    // `_x.ai/session/prompt_complete` — the AUTHORITATIVE
                    // turn end for agents advertising it (grok): the
                    // `session/prompt` RPC can hang after the turn really
                    // finished. Settle through the SAME response arm by
                    // swapping the in-flight future for the synthesized
                    // response; the abandoned RPC future drains in the
                    // background and its late result is discarded. Guards:
                    // session match, an outstanding prompt, and an exact
                    // prompt-id match (a stale replay of an already-settled
                    // prompt must never settle a newer turn; grok echoes the
                    // `_meta.promptId` we mint — verified live, 1.0.4).
                    if prompt_complete_extension
                        && method == "_x.ai/session/prompt_complete"
                        && !interrupted
                        && turn.is_some()
                        && params.get("sessionId").and_then(Value::as_str)
                            == Some(session_id.as_str())
                    {
                        let pid = params
                            .get("promptId")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        let stale = pid.as_deref().is_some_and(|p| {
                            completed_prompts.iter().any(|c| c == p)
                        }) || (pid.is_some() && pid != current_prompt_id);
                        if !stale {
                            let stop = params
                                .get("stopReason")
                                .and_then(Value::as_str)
                                .unwrap_or("end_turn")
                                .to_owned();
                            if let Some(old) = turn.take() {
                                tokio::spawn(async move {
                                    let _ = old.await;
                                });
                            }
                            turn = Some(Box::pin(async move {
                                Ok(json!({ "stopReason": stop }))
                            }));
                        }
                    }
                    // Other notifications (other sessions, agent noise) are
                    // tolerated by design.
                    let events =
                        session_update_events(&method, &params, &session_id, &mut subagents);
                    let mut saw_turn_progress = false;
                    for ev in events {
                        track_open_tools(&ev, &mut open_tools);
                        if (preempt_sent
                            || stopping
                            || interrupted
                            || cancel_flush_deadline.is_some())
                            && is_synthetic_cancel_chunk(harness, &ev)
                        {
                            continue;
                        }
                        if is_turn_progress_event(&ev) {
                            saw_turn_progress = true;
                        }
                        if !send(&event_tx, ev).await {
                            break 'main;
                        }
                    }
                    // Only genuine non-boilerplate turn progress for the active
                    // prompt proves the provider accepted its instructions.
                    if turn.is_some()
                        && !boilerplate
                        && saw_turn_progress
                        && progress_seq == prompt_seq
                        && std::mem::take(&mut current_prompt.instructions_attached)
                    {
                        prompt_instructions.acknowledge_sent(true);
                    }
                    // Antigravity keeps a sliding stall watchdog across the whole
                    // turn whenever no local tool or user question is open, so a
                    // post-tool wedge cannot spin Working forever while long tool
                    // executions and permission prompts remain unpenalized.
                    if harness == HarnessId::Antigravity && !boilerplate && turn.is_some() {
                        prompt_stall_deadline = if open_tools.is_empty() && questions.is_empty() {
                            prompt_stall.map(|d| tokio::time::Instant::now() + d)
                        } else {
                            None
                        };
                    }
                    // A waiting steer preempts once no tool is open and the
                    // agent is generating again.
                    if preempt_pending
                        && !preempt_sent
                        && turn.is_some()
                        && open_tools.is_empty()
                    {
                        client.notify("session/cancel", Some(cancel_params(harness, &session_id)));
                        preempt_sent = true;
                        preempt_deadline = Some(tokio::time::Instant::now() + stop_timeout);
                    }
                }
                Some(Incoming::Request { id, method, params }) => {
                    prompt_stall_deadline = None;
                    for ev in handle_server_request_live(
                        &client,
                        id,
                        &method,
                        &params,
                        &request_input,
                        &session_id, &mut questions,
                        access, agent_name,
                    ) {
                        if !send(&event_tx, ev).await {
                            break 'main;
                        }
                    }
                }
                Some(Incoming::Eof) | None => {
                    // The turn ends via a request RESPONSE, which races EOF
                    // through a different channel than notifications: an agent
                    // exiting right after its final response must read as a
                    // clean finish, not a crash. The response (if any) is
                    // already resolved by the reader before it sends Eof.
                    // Only a RESOLVED response is a clean finish; a request
                    // failed by the reader's EOF cleanup falls through to the
                    // crash-message bookkeeping below (stderr tail intact).
                    if let Some(mut fut) = turn.take()
                        && let Ok(res @ Ok(_)) =
                            tokio::time::timeout(Duration::from_millis(50), &mut fut).await
                    {
                        if std::mem::take(&mut current_prompt.instructions_attached) {
                            prompt_instructions.acknowledge_sent(true);
                        }
                        let (prev, _next) = rotate(&mut assistant_message_id);
                        let _ = send(
                            &event_tx,
                            AgentEvent::AssistantMessageCompleted { assistant_message_id: prev },
                        )
                        .await;
                        if let Some(usage) = usage_from_response(&res) {
                            let _ = send(&event_tx, usage).await;
                        }
                        let (status, error) = stop_outcome(&res, interrupted);
                        done_current = true;
                        if interrupted {
                            done_after_interrupt = true;
                        }
                        let _ = send(
                            &event_tx,
                            AgentEvent::Done {
                                status,
                                result: None,
                                error,
                                session_id: Some(session_id.clone()),
                            },
                        )
                        .await;
                    }
                    break 'main;
                }
            },

            res = async { steering_call.as_mut().expect("guarded by if").1.as_mut().await },
                if steering_call.is_some() =>
            {
                let (text, _) = steering_call.take().expect("guarded by if");
                let outcome = match &res {
                    Ok(resp) => resp
                        .get("outcome")
                        .and_then(Value::as_str)
                        .unwrap_or("injected")
                        .to_owned(),
                    Err(e) => {
                        tracing::debug!(
                            target: "zeron_harness::acp",
                            "_session/steering failed (redelivering): {e}"
                        );
                        // Failed calls redeliver like a lost turn-end race.
                        "promptRequired".to_owned()
                    }
                };
                if interrupted || stopping {
                    // The run is winding down, or its turn stopping: the
                    // steer is abandoned like any queued steer.
                } else if outcome != "promptRequired" {
                    prompt_instructions.acknowledge_sent(text.instructions_attached);
                    // Injected into a live turn → a Steered boundary. But if
                    // the turn ended while the call was in flight, the
                    // injection was consumed by THAT turn — its output
                    // already streamed and the turn's Done already closed the
                    // segment. Emitting Steered after that Done re-armed the
                    // consumer (parked session → Working) with no next turn
                    // and no Done ever coming — the stranded-Working /
                    // eternal-timer bug. Post-turn: nothing left to do.
                    if turn.is_some() {
                        // The injection proves the turn is LIVE: any settle
                        // deadline armed by an earlier noRunningTurn reply
                        // is no longer valid.
                        starve_deadline = None;
                        // Pre-injection updates can still sit in `incoming`
                        // (responses bypass that queue): drain them into the
                        // CURRENT segment first, or text the agent streamed
                        // before the injection landed folds after the split —
                        // the transcript attributes it to the reply-to-steer.
                        let mut consumer_gone = false;
                        while let Ok(inc) = incoming.try_recv() {
                            match inc {
                                Incoming::Notification { method, params } => {
                                    let events =
                                        session_update_events(&method, &params, &session_id, &mut subagents);
                                    for ev in events {
                                        if (preempt_sent
                                            || stopping
                                            || interrupted
                                            || cancel_flush_deadline.is_some())
                                            && is_synthetic_cancel_chunk(harness, &ev)
                                        {
                                            continue;
                                        }
                                        if !send(&event_tx, ev).await {
                                            consumer_gone = true;
                                            break;
                                        }
                                    }
                                }
                                Incoming::Request { id, method, params } => {
                                    for ev in handle_server_request_live(
                                        &client,
                                        id,
                                        &method,
                                        &params,
                                        &request_input,
                                &session_id, &mut questions,
                                access, agent_name,
                                    ) {
                                        if !send(&event_tx, ev).await {
                                            consumer_gone = true;
                                            break;
                                        }
                                    }
                                }
                                _ => {}
                            }
                            if consumer_gone {
                                break;
                            }
                        }
                        if consumer_gone {
                            break 'main;
                        }
                        let (prev, next) = rotate(&mut assistant_message_id);
                        if !send(
                            &event_tx,
                            AgentEvent::Steered {
                                assistant_message_id: Some(prev),
                                next_assistant_message_id: Some(next),
                            },
                        )
                        .await
                        {
                            break 'main;
                        }
                    }
                } else if turn.is_some() {
                    // Raced the turn end: redeliver at the boundary the
                    // loop is about to hit. `noRunningTurn` is stronger —
                    // the adapter says nothing is running while our prompt
                    // is still outstanding: the starved-turn signature. Arm
                    // the grace deadline; if the prompt's response does not
                    // land first, the recovery arm below settles the dead
                    // turn and promotes this steer.
                    if res
                        .as_ref()
                        .ok()
                        .and_then(|r| r.get("reason"))
                        .and_then(Value::as_str)
                        == Some("noRunningTurn")
                    {
                        tracing::warn!(
                            target: "zeron_harness::acp",
                            "steering answered noRunningTurn with a prompt \
                             outstanding; arming starved-turn recovery"
                        );
                        starve_deadline =
                            Some(tokio::time::Instant::now() + STARVE_GRACE);
                    }
                    queued_steers.push_back(text);
                } else {
                    // The turn ended while the call was in flight and its
                    // boundary already passed — the steer becomes the next
                    // turn directly.
                    let (prev, next) = rotate(&mut assistant_message_id);
                    if !send(
                        &event_tx,
                        AgentEvent::Steered {
                            assistant_message_id: Some(prev),
                            next_assistant_message_id: Some(next),
                        },
                    )
                    .await
                    {
                        break 'main;
                    }
                    done_current = false;
                    open_tools.clear();
                    last_update_at = tokio::time::Instant::now();
                    prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    current_prompt = text;
                    turn = Some(prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        &current_prompt,
                        current_prompt_id.clone(),
                    ));
                }
                while let Some(next_text) = steer_backlog.pop_front() {
                    if turn.is_some() && !interrupted {
                        let fut = steering_call_future(&client, &session_id, &next_text);
                        steering_call = Some((next_text, fut));
                        break;
                    }
                    // No live turn to inject into: boundary delivery.
                    queued_steers.push_back(next_text);
                }
            },

            // Busy-session cancel flushed (see BUSY_RECENT/CANCEL_FLUSH
            // above): the unowned self-continued turn had its cancel and a
            // drain window; the queued steer becomes a fresh prompt on a
            // now-idle agent.
            _ = tokio::time::sleep_until(
                cancel_flush_deadline.unwrap_or_else(tokio::time::Instant::now)
            ), if cancel_flush_deadline.is_some() && !interrupted => {
                cancel_flush_deadline = None;
                if turn.is_none()
                    && let Some(text) = queued_steers.pop_front()
                {
                    let (prev, next) = rotate(&mut assistant_message_id);
                    if !send(
                        &event_tx,
                        AgentEvent::Steered {
                            assistant_message_id: Some(prev),
                            next_assistant_message_id: Some(next),
                        },
                    )
                    .await
                    {
                        break 'main;
                    }
                    done_current = false;
                    open_tools.clear();
                    last_update_at = tokio::time::Instant::now();
                    prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    current_prompt = text;
                    turn = Some(prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        &current_prompt,
                        current_prompt_id.clone(),
                    ));
                } else if turn.is_none() && !steering_open {
                    // Mailbox closed while the flush waited: nothing left.
                    break 'main;
                }
            },

            // Explicit noRunningTurn from the steering extension proves
            // the adapter has no running turn. After a grace for its racing
            // response, recover the stranded prompt. Silence, tool results,
            // and usage updates must never arm this recovery.
            _ = tokio::time::sleep_until(
                starve_deadline.unwrap_or_else(tokio::time::Instant::now)
            ), if starve_deadline.is_some() && turn.is_some() && !interrupted => {
                starve_deadline = None;
                tracing::warn!(
                    target: "zeron_harness::acp",
                    "prompt response missing past turn-end evidence; settling \
                     the dead turn (and promoting any queued steer)"
                );
                // Drop the dead future: a response that somehow arrives later
                // resolves a closed channel harmlessly.
                turn = None;
                stop_deadline = None;
                let (prev, _next) = rotate(&mut assistant_message_id);
                if !send(
                    &event_tx,
                    AgentEvent::AssistantMessageCompleted { assistant_message_id: prev },
                )
                .await
                {
                    break 'main;
                }
                done_current = true;
                if !send(
                    &event_tx,
                    AgentEvent::Done {
                        status: if std::mem::take(&mut stopping) {
                            DoneStatus::Interrupted
                        } else {
                            DoneStatus::Completed
                        },
                        result: None,
                        error: None,
                        session_id: Some(session_id.clone()),
                    },
                )
                .await
                {
                    break 'main;
                }
                if let Some(text) = queued_steers.pop_front() {
                    let (prev, next) = rotate(&mut assistant_message_id);
                    if !send(
                        &event_tx,
                        AgentEvent::Steered {
                            assistant_message_id: Some(prev),
                            next_assistant_message_id: Some(next),
                        },
                    )
                    .await
                    {
                        break 'main;
                    }
                    done_current = false;
                    open_tools.clear();
                    last_update_at = tokio::time::Instant::now();
                    prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    current_prompt = text;
                    turn = Some(prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        &current_prompt,
                        current_prompt_id.clone(),
                    ));
                } else if !steering_open {
                    // Mirror the normal turn-settled exit: mailbox closed
                    // and nothing left to run — the session is over.
                    break 'main;
                }
            },

            _ = tokio::time::sleep(Duration::from_millis(100)),
                if released.is_none() && !deferred.is_empty() && !interrupted && quiet!() =>
            {
                released = deferred.pop_front();
            },

            steer = async {
                match released.take() {
                    Some(msg) => Some(msg),
                    None => steering.recv().await,
                }
            }, if (released.is_some() || (steering_open && deferred.is_empty())) && !interrupted => match steer {
                Some(msg) => {
                    if msg.config.is_some() && !quiet!() {
                        deferred.push_back(msg);
                        continue 'main;
                    }
                    if let Some(next) = msg.config.as_deref() {
                        let selection = match (&devin_catalog, next.model.as_deref()) {
                            (Some(devin), Some(model)) => {
                                devin.selection(model, &next.model_options).await
                            }
                            _ => None,
                        };
                        // Awaited inline, so a stop or an interrupt must
                        // still get through while the agent answers.
                        let applied = tokio::select! {
                            res = select_session_config(
                                &client,
                                &mut incoming,
                                rules,
                                &session_id,
                                session_options.clone(),
                                next,
                                selection,
                            ) => Some(res),
                            _ = interrupt.cancelled() => {
                                interrupt_sent = true;
                                interrupted = true;
                                None
                            }
                            _ = turn_control.stop_requested() => None,
                        };
                        let Some(applied) = applied else {
                            if interrupted {
                                // Idle between turns, like the interrupt arm.
                                break 'main;
                            }
                            // The stopped message never started its turn;
                            // whatever it already switched is re-compared
                            // against the old snapshot on the next change.
                            deferred.clear();
                            released = None;
                            done_current = true;
                            if !send(&event_tx, AgentEvent::Done {
                                status: DoneStatus::Interrupted,
                                result: None,
                                error: None,
                                session_id: Some(session_id.clone()),
                            }).await {
                                break 'main;
                            }
                            continue 'main;
                        };
                        match applied {
                            Ok(options) => {
                                session_options = options;
                                request.model = next.model.clone();
                                request.reasoning = next.reasoning;
                                request.model_options = next.model_options.clone();
                            }
                            Err(e) => {
                                // The message cannot run as it was sent.
                                let (prev, next) = rotate(&mut assistant_message_id);
                                let message = e.to_string();
                                done_current = true;
                                if !send(&event_tx, AgentEvent::Steered {
                                    assistant_message_id: Some(prev),
                                    next_assistant_message_id: Some(next),
                                }).await
                                    || !send(&event_tx, AgentEvent::Error { message: message.clone() }).await
                                    || !send(&event_tx, AgentEvent::Done {
                                        status: DoneStatus::Errored,
                                        result: None,
                                        error: Some(message),
                                        session_id: Some(session_id.clone()),
                                    }).await
                                {
                                    break 'main;
                                }
                                continue 'main;
                            }
                        }
                    }
                    // Same transform as the initial prompt: Claude's
                    // Ultrathink prefix rides every steer too, plus any
                    // deferred `<zeron_cli>` instructions if turn 1 was a command.
                    let (delivered, steer_instructions_attached) = prompt_instructions.prepare(
                        &msg.prompt,
                        crate::starts_with_slash_command(&msg.prompt),
                    );
                    let prompt = PromptInput::new(
                        prompt_transform(request.reasoning, &delivered),
                        &msg.attachments,
                        inline_images,
                        steer_instructions_attached,
                    )
                    .await;
                    if turn.is_none() && cancel_flush_deadline.is_some() {
                        // A busy-session cancel is already in flight: this
                        // steer lines up behind it and dispatches at flush.
                        queued_steers.push_back(prompt);
                    } else if turn.is_none()
                        && (!open_tools.is_empty()
                            || (last_update_at.elapsed() < BUSY_RECENT
                                && prompt_settled_at
                                    .is_none_or(|settled| last_update_at > settled + OWN_TAIL)))
                    {
                        // Mid self-continued turn (see BUSY_RECENT above):
                        // cancel it rather than prompt into the starve.
                        //
                        tracing::info!(
                            target: "zeron_harness::acp",
                            "steer into a self-continuing session; cancelling \
                             the unowned turn before prompting"
                        );
                        client.notify("session/cancel", Some(cancel_params(harness, &session_id)));
                        queued_steers.push_back(prompt);
                        cancel_flush_deadline =
                            Some(tokio::time::Instant::now() + CANCEL_FLUSH);
                    } else if turn.is_none() {
                        // Idle between turns: a steer is simply the next turn.
                        let (prev, next) = rotate(&mut assistant_message_id);
                        if !send(
                            &event_tx,
                            AgentEvent::Steered {
                                assistant_message_id: Some(prev),
                                next_assistant_message_id: Some(next),
                            },
                        )
                        .await
                        {
                            break 'main;
                        }
                        done_current = false;
                        open_tools.clear();
                        last_update_at = tokio::time::Instant::now();
                        prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    current_prompt = prompt;
                    turn = Some(prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        &current_prompt,
                        current_prompt_id.clone(),
                    ));
                    } else if steer_ext {
                        // Mid-turn injection via the `_session/steering`
                        // extension: start the call, resolved by its own
                        // select branch. One call in flight at a time;
                        // followers wait in the backlog.
                        if steering_call.is_some() {
                            steer_backlog.push_back(prompt);
                        } else {
                            let fut = steering_call_future(&client, &session_id, &prompt);
                            steering_call = Some((prompt, fut));
                        }
                    } else {
                        // No extension: preempt the generation and continue
                        // the turn with this steer (see `preempt_pending`).
                        queued_steers.push_back(prompt);
                        preempt_pending = preempt_steers;
                        if preempt_pending
                            && !preempt_sent
                            && open_tools.is_empty()
                        {
                            client.notify("session/cancel", Some(cancel_params(harness, &session_id)));
                            preempt_sent = true;
                            preempt_deadline = Some(tokio::time::Instant::now() + stop_timeout);
                        }
                    }
                }
                None => {
                    steering_open = false;
                    if turn.is_none() && queued_steers.is_empty() {
                        break 'main;
                    }
                }
            },

            // End the prompt in flight, not the agent: `session/cancel`
            // settles it `cancelled` and the session takes the next prompt
            // (background work the agent holds keeps running). Steers still
            // waiting for this turn's end go with it.
            _ = turn_control.stop_requested(), if !interrupted => {
                queued_steers.clear();
                steer_backlog.clear();
                // A steer still in flight goes with the turn too: its answer
                // (promptRequired, once the turn is cancelled) would queue it
                // again and run the cancelled message after all.
                steering_call = None;
                deferred.clear();
                released = None;
                preempt_pending = false;
                preempt_deadline = None;
                if turn.is_some() {
                    stopping = true;
                    stop_deadline = Some(tokio::time::Instant::now() + stop_timeout);
                    if !preempt_sent {
                        client.notify("session/cancel", Some(cancel_params(harness, &session_id)));
                    }
                    questions.cancel_all(&client);
                } else {
                    // Between turns: nothing to cancel. Settle the stop so the
                    // host sees the turn over.
                    done_current = true;
                    if !send(&event_tx, AgentEvent::Done {
                        status: DoneStatus::Interrupted,
                        result: None,
                        error: None,
                        session_id: Some(session_id.clone()),
                    }).await {
                        break 'main;
                    }
                }
            },

            _ = interrupt.cancelled(), if !interrupt_sent => {
                interrupt_sent = true;
                interrupted = true;
                if turn.is_some() {
                    client.notify("session/cancel", Some(cancel_params(harness, &session_id)));
                    questions.cancel_all(&client);
                    // Escalate if the agent doesn't wind down (stopReason
                    // "cancelled") within the grace periods.
                    if let Some(pid) = crate::process::signal_target(&child) {
                        escalation_target = Some(pid);
                        escalation_deadline = Some(tokio::time::Instant::now() + interrupt_grace);
                    }
                } else {
                    // Idle between turns: nothing to cancel — the terminal
                    // bookkeeping below still guarantees Done { Interrupted }.
                    break 'main;
                }
            },

            // The stop's cancel went unanswered: the agent is wedged on it
            // (the stall watchdog is off once traffic arrived; only an
            // interrupt escalates). Close the turn as stopped and retire the
            // process; the next message restores the session in a fresh one.
            _ = tokio::time::sleep_until(stop_deadline.unwrap_or_else(tokio::time::Instant::now)),
                if stop_deadline.is_some() && !interrupted =>
            {
                stop_deadline = None;
                if turn.is_some() && stopping {
                    tracing::warn!(
                        target: "zeron_harness::acp",
                        "{agent_name} did not settle a stopped turn within {}s; retiring the process",
                        stop_timeout.as_secs()
                    );
                    let (prev, _next) = rotate(&mut assistant_message_id);
                    let _ = send(
                        &event_tx,
                        AgentEvent::AssistantMessageCompleted { assistant_message_id: prev },
                    )
                    .await;
                    // Wind down like an interrupt: open subagents settle
                    // Interrupted, then the terminal bookkeeping sends the
                    // turn's Done { Interrupted }.
                    interrupted = true;
                    break 'main;
                }
            },

            // A steer's preempt cancel went unanswered: retire the wedged
            // process with Done { Errored } (NOT Interrupted!) so the engine
            // re-dispatches the unconfirmed steer in a fresh process once
            // `child.shutdown` finishes reaping this one.
            _ = tokio::time::sleep_until(preempt_deadline.unwrap_or_else(tokio::time::Instant::now)),
                if preempt_deadline.is_some() && !interrupted && !stopping =>
            {
                preempt_deadline = None;
                if turn.is_some() && preempt_sent {
                    tracing::warn!(
                        target: "zeron_harness::acp",
                        "{agent_name} did not settle a steer-preempt cancel within {}s; retiring the process",
                        stop_timeout.as_secs()
                    );
                    let (prev, _next) = rotate(&mut assistant_message_id);
                    let _ = send(
                        &event_tx,
                        AgentEvent::AssistantMessageCompleted { assistant_message_id: prev },
                    )
                    .await;
                    done_current = true;
                    let _ = send(
                        &event_tx,
                        AgentEvent::Done {
                            status: DoneStatus::Errored,
                            result: None,
                            error: Some(format!(
                                "{agent_name} did not cancel the current turn in time to apply the steer; retiring the process."
                            )),
                            session_id: Some(session_id.clone()),
                        },
                    )
                    .await;
                    break 'main;
                }
            },

            // Antigravity CCPA liveness heartbeat: any LLM request start or
            // streaming SSE chunk through the loopback thoughts proxy (including
            // subagents, workflows, and post-timer wakeups) proves the server is
            // actively working even while ACP stdout is quiet.
            changed = async {
                match ccpa_activity.as_mut() {
                    Some(rx) => rx.changed().await,
                    None => std::future::pending().await,
                }
            }, if ccpa_activity.is_some() => {
                if changed.is_err() {
                    ccpa_activity = None;
                } else if harness == HarnessId::Antigravity
                    && turn.is_some()
                    && open_tools.is_empty()
                    && questions.is_empty()
                {
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                }
            },

            // Prompt-stall watchdog: a prompt was sent and NOTHING has come
            // back on the wire at all (or for Antigravity, total silence past
            // the bound with no open tools, user questions, CCPA HTTP activity,
            // or active background tasks). Surface a visible error instead of
            // indefinite Working.
            _ = tokio::time::sleep_until(
                prompt_stall_deadline.unwrap_or_else(tokio::time::Instant::now),
            ), if prompt_stall_deadline.is_some()
                && turn.is_some()
                && open_tools.is_empty()
                && questions.is_empty()
                && !interrupted
                && !stopping
                && !preempt_sent =>
            {
                if harness == HarnessId::Antigravity
                    && antigravity_has_active_background_task(&request.env, &session_id).await
                {
                    tracing::debug!(
                        target: "zeron_harness::acp",
                        %session_id,
                        "deferring Antigravity prompt-stall watchdog while a background task is active"
                    );
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    continue;
                }
                let message = if progress_seq == prompt_seq {
                    format!(
                        "{agent_name} stopped responding mid-turn \
                         (no wire activity for {}s). {}",
                        prompt_stall.map(|d| d.as_secs()).unwrap_or(0),
                        stall_hint,
                    )
                } else {
                    format!(
                        "{agent_name} did not respond to the prompt at all \
                         (no wire activity for {}s). {}",
                        prompt_stall.map(|d| d.as_secs()).unwrap_or(0),
                        stall_hint,
                    )
                };
                let _ = send(&event_tx, AgentEvent::Error { message }).await;
                done_current = true;
                let _ = send(
                    &event_tx,
                    AgentEvent::Done {
                        status: DoneStatus::Errored,
                        result: None,
                        error: Some(format!(
                            "{agent_name} is unresponsive — the run was closed."
                        )),
                        session_id: Some(session_id.clone()),
                    },
                )
                .await;
                break 'main;
            },

            // Keep escalation in the owner task: it cannot outlive child.wait()
            // or signal a pid after the child has been reaped.
            _ = tokio::time::sleep_until(escalation_deadline.unwrap_or_else(tokio::time::Instant::now)),
                if escalation_deadline.is_some() => {
                // Once signal escalation starts, a late prompt response no longer
                // owns this turn (including any usage attached to that response).
                turn = None;
                if let Some(target) = &escalation_target {
                    send_signal(target, escalation_signal);
                }
                escalation_deadline = match escalation_signal {
                    Signal::Term => {
                        escalation_signal = Signal::Kill;
                        Some(tokio::time::Instant::now() + kill_grace)
                    }
                    Signal::Kill => None,
                };
            },

            _ = event_tx.closed() => break 'main,
        }
    }

    // A vanished Devin process cannot send subagent_completed. Settle every
    // open nested transcript before the parent's terminal Done.
    let subagent_status = if interrupted {
        DoneStatus::Interrupted
    } else {
        DoneStatus::Errored
    };
    for event in subagents.finish_open(subagent_status) {
        if !send(&event_tx, event).await {
            break;
        }
    }

    // Terminal bookkeeping: never end the stream without a Done unless the
    // consumer already hung up.
    if !event_tx.is_closed() {
        if interrupted && !done_after_interrupt {
            let _ = event_tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                    result: None,
                    error: None,
                    session_id: Some(session_id.clone()),
                }))
                .await;
        } else if !interrupted && !done_current {
            // A child killed mid-turn must not read as a silent success.
            let status = match child_exit {
                Some(status) => status,
                None => tokio::time::timeout(Duration::from_millis(200), child.wait())
                    .await
                    .ok()
                    .and_then(Result::ok),
            };
            child.request_group_shutdown();
            stderr_tail.wait_closed().await;
            let _ = event_tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Errored,
                    result: None,
                    error: Some(crate::crash_message(agent_name, status, &stderr_tail)),
                    session_id: Some(session_id.clone()),
                }))
                .await;
        }
    }

    client.close_stdin_for_teardown();
    child.shutdown(kill_grace).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_browser_suppression_falls_back_to_zerons_noop_mode() {
        let present = std::env::current_exe().unwrap();
        assert_eq!(
            unix_noop_browser(&[Path::new("/missing/true"), &present], None).unwrap(),
            format!("{} %s", present.display())
        );
        let missing = [
            Path::new("/missing/usr/bin/true"),
            Path::new("/missing/bin/true"),
        ];
        assert_eq!(
            unix_noop_browser(&missing, Some(Path::new("/opt/My Apps/zeron"))).unwrap(),
            "'/opt/My Apps/zeron' --noop-browser %s"
        );
        for path in ["/opt/a:b/zeron", "/opt/it's/zeron", "/opt/100%s/zeron"] {
            assert!(
                unix_noop_browser(&missing, Some(Path::new(path))).is_err(),
                "{path}"
            );
        }
        assert!(unix_noop_browser(&missing, None).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn signed_release_must_report_the_registry_version() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let server = dir.path().join("agy_acp_server.par");
        std::fs::write(
            &server,
            "#!/bin/sh\necho 'Built from changelist 1 based on //depot/branches/agy_acp_server_release_branch/973763860.1'\necho 'Build label: 1.2.0'\n",
        )
        .unwrap();
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
        confirm_reported_version(&server, "1.2.0").await.unwrap();
        let error = confirm_reported_version(&server, "9.9.9")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("contains 1.2.0"), "{error}");

        std::fs::write(&server, "#!/bin/sh\necho 'agy 9.9.9'\n").unwrap();
        let error = confirm_reported_version(&server, "9.9.9")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no build label"), "{error}");
    }

    #[test]
    fn antigravity_build_version_reads_the_label_not_the_branch() {
        let legacy = "Built from changelist 975248206 based on //depot/branches/agy_acp_server_release_branch/973763860.1/google3\nBuild label: agy_acp_server_1.1.1";
        assert_eq!(antigravity_build_version(legacy).as_deref(), Some("1.1.1"));
        assert_eq!(
            antigravity_build_version("Build label: 1.2.1\nBuild platform: darwin_arm64")
                .as_deref(),
            Some("1.2.1")
        );
        assert_eq!(
            antigravity_build_version("1.5.15\n").as_deref(),
            Some("1.5.15")
        );
        assert_eq!(antigravity_build_version("Build label: nightly"), None);
        assert_eq!(antigravity_build_version("Built on Sep 2"), None);
        assert_eq!(antigravity_build_version("agy 9.9.9"), None);
    }

    #[test]
    fn is_unified_antigravity_cli_distinguishes_cli_from_legacy_server() {
        assert!(is_unified_antigravity_cli(Path::new("/opt/antigravity")));
        assert!(is_unified_antigravity_cli(Path::new("C:\\bin\\antigravity.exe")));
        assert!(is_unified_antigravity_cli(Path::new("/usr/local/bin/agy")));
        assert!(is_unified_antigravity_cli(Path::new("/tmp/cli_linux_x64")));
        assert!(!is_unified_antigravity_cli(Path::new("/opt/agy_acp_server.par")));
        assert!(!is_unified_antigravity_cli(Path::new("C:\\bin\\agy_acp_server.exe")));
        assert!(!is_unified_antigravity_cli(Path::new("/tmp/fake-antigravity-acp.sh")));
    }

    #[test]
    fn windows_browser_suppression_quotes_the_executable_path() {
        let command = windows_noop_browser(Path::new(r"C:\Program Files\Zeron\zeron.exe"))
            .expect("browser command");
        assert_eq!(
            command,
            r#""C:\\Program Files\\Zeron\\zeron.exe" --noop-browser %s"#
        );
        for path in [r"C:\semi;colon\zeron.exe", r"C:\percent%s\zeron.exe"] {
            assert!(windows_noop_browser(Path::new(path)).is_err());
        }
    }

    #[test]
    fn antigravity_discovery_budget_covers_cold_start_without_changing_handshake() {
        let harness = AcpHarness::antigravity();
        assert_eq!(harness.model_discovery_timeout, Duration::from_secs(90));
        assert_eq!(harness.handshake_timeout, Duration::from_secs(120));
        assert_eq!(
            AcpHarness::grok().model_discovery_timeout,
            Duration::from_secs(10)
        );
    }

    fn all_antigravity_auth_methods() -> Value {
        json!({
            "authMethods": [
                {"id": "oauth-personal"},
                {"id": "oauth-business"},
                {"id": "agent-platform"},
                {"id": "gemini-api-key"}
            ]
        })
    }

    fn settings_holding(body: &str) -> (tempfile::TempDir, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("antigravity-acp");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, body).unwrap();
        (home, path)
    }

    /// Zeron's Antigravity reads the token file once it holds a Google login
    /// (a sign-in through Zeron), and the Keychain otherwise.
    #[test]
    fn antigravity_reads_its_token_file_once_it_holds_a_google_login() {
        let home = tempfile::tempdir().unwrap();
        assert!(!antigravity_reads_token_file(home.path()));
        let file = antigravity_token_file(home.path());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}").unwrap();
        assert!(!antigravity_reads_token_file(home.path()), "no login in it");
        std::fs::write(&file, r#"{"refresh_token":"","client_id":"c"}"#).unwrap();
        assert!(!antigravity_reads_token_file(home.path()));
        std::fs::write(&file, r#"{"refresh_token":"grt","client_id":"c"}"#).unwrap();
        assert!(antigravity_reads_token_file(home.path()));

        // Zero-friction migration from legacy acp_token.json to antigravity-oauth-token.
        ensure_antigravity_oauth_token(home.path());
        let migrated: Value = serde_json::from_slice(
            &std::fs::read(antigravity_oauth_token_file(home.path())).unwrap(),
        )
        .unwrap();
        assert_eq!(migrated["auth_method"], "consumer");
        assert_eq!(migrated["token"]["refresh_token"], "grt");
        assert_eq!(migrated["token"]["access_token"], "expired");

        // Deleting legacy file leaves unified file recognized.
        std::fs::remove_file(&file).unwrap();
        assert!(antigravity_reads_token_file(home.path()));
    }

    /// A sign-in into a home of its own reads that home's method, never this
    /// computer's (a live home set to Gemini Enterprise would otherwise turn
    /// a Google sign-in into an Enterprise one).
    #[test]
    fn a_sign_in_into_its_own_home_reads_that_homes_method() {
        let live = Path::new("/live/.gemini");
        assert_eq!(signs_in_to(&[], Some(live)).as_deref(), Some(live));
        let env = vec![
            ("GEMINI_HOME".to_string(), "/tmp/first".into()),
            ("AGY_ACP_FORCE_FILE_STORAGE".to_string(), "1".into()),
            ("GEMINI_HOME".to_string(), "/tmp/.login-1".into()),
        ];
        assert_eq!(
            signs_in_to(&env, Some(live)).as_deref(),
            Some(Path::new("/tmp/.login-1"))
        );
        assert_eq!(signs_in_to(&[], None), None);
    }

    #[test]
    fn antigravity_sign_in_preserves_an_advertised_configured_method() {
        let initialized = all_antigravity_auth_methods();
        assert_eq!(
            sign_in_auth_method(
                &initialized,
                "oauth-personal",
                Some(&ConfiguredAuthMethod::new("oauth-business".into()))
            )
            .unwrap(),
            "oauth-business"
        );
        assert_eq!(
            sign_in_auth_method(&initialized, "oauth-personal", None).unwrap(),
            "oauth-personal"
        );
    }

    #[test]
    fn antigravity_sign_in_refuses_to_replace_an_unavailable_configured_method() {
        let initialized = json!({
            "authMethods": [{"id": "oauth-personal"}]
        });
        let error = sign_in_auth_method(
            &initialized,
            "oauth-personal",
            Some(&ConfiguredAuthMethod::new("oauth-business".into())),
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("configured auth method oauth-business")
        );
    }

    #[test]
    fn antigravity_sign_in_resolves_the_vertex_ai_alias() {
        assert_eq!(
            sign_in_auth_method(
                &all_antigravity_auth_methods(),
                "oauth-personal",
                Some(&ConfiguredAuthMethod::new("vertex-ai".into()))
            )
            .unwrap(),
            "agent-platform"
        );
    }

    #[test]
    fn antigravity_sign_in_still_refuses_an_unknown_configured_method() {
        let error = sign_in_auth_method(
            &all_antigravity_auth_methods(),
            "oauth-personal",
            Some(&ConfiguredAuthMethod::new("totally-made-up".into())),
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("configured auth method totally-made-up")
        );
    }

    #[test]
    fn antigravity_settings_reader_accepts_plain_json() {
        let (_home, path) = settings_holding(r#"{"auth": {"type": "oauth-business"}}"#);
        assert_eq!(
            configured_auth_method_in(&path)
                .unwrap()
                .unwrap()
                .configured,
            "oauth-business"
        );
    }

    #[test]
    fn antigravity_settings_reader_accepts_hjson() {
        let (_home, path) = settings_holding(
            "{\n  // the account this machine signs in with\n  auth: {\n    type: gemini-api-key\n  }\n}\n",
        );
        let method = configured_auth_method_in(&path).unwrap().unwrap();
        assert_eq!(method.configured, "gemini-api-key");
        assert_eq!(method.canonical, "gemini-api-key");
    }

    #[test]
    fn antigravity_settings_reader_canonicalizes_vertex_ai() {
        let (_home, path) = settings_holding(r#"{"auth": {"type": "vertex-ai"}}"#);
        let method = configured_auth_method_in(&path).unwrap().unwrap();
        assert_eq!(method.configured, "vertex-ai");
        assert_eq!(method.canonical, "agent-platform");
    }

    #[test]
    fn antigravity_settings_reader_reports_no_method_when_unset() {
        let (_home, empty) = settings_holding("{}");
        assert!(configured_auth_method_in(&empty).unwrap().is_none());

        let (_home, blank) = settings_holding(r#"{"auth": {"type": ""}}"#);
        assert!(configured_auth_method_in(&blank).unwrap().is_none());

        let (missing, _) = settings_holding("{}");
        let absent = missing.path().join("nowhere").join("settings.json");
        assert!(configured_auth_method_in(&absent).unwrap().is_none());
    }

    #[test]
    fn antigravity_home_expands_a_home_relative_gemini_home() {
        let home = tempfile::tempdir().unwrap();
        let expanded =
            antigravity_paths::expand_user(Path::new("~/gemini-home"), Some(home.path())).unwrap();
        assert_eq!(expanded, home.path().join("gemini-home"));

        assert_eq!(
            antigravity_paths::expand_user(Path::new("~"), Some(home.path())).unwrap(),
            home.path()
        );
        assert_eq!(
            antigravity_paths::expand_user(Path::new("/absolute/gemini"), Some(home.path()))
                .unwrap(),
            Path::new("/absolute/gemini")
        );
        assert!(antigravity_paths::expand_user(Path::new("~/gemini"), None).is_err());
    }

    #[test]
    fn antigravity_home_relative_settings_still_resolve_the_configured_method() {
        let home = tempfile::tempdir().unwrap();
        let gemini_home =
            antigravity_paths::expand_user(Path::new("~/.gemini"), Some(home.path())).unwrap();
        let dir = gemini_home.join("antigravity-acp");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{"auth": {"type": "oauth-business"}}"#,
        )
        .unwrap();

        let method = configured_auth_method_in(&dir.join("settings.json"))
            .unwrap()
            .unwrap();
        assert_eq!(method.canonical, "oauth-business");
    }

    fn selected_auth_in_home(gemini_home: &Path) -> String {
        let configured =
            configured_auth_method_in(&gemini_home.join("antigravity-acp").join("settings.json"))
                .unwrap();
        sign_in_auth_method(
            &all_antigravity_auth_methods(),
            "oauth-personal",
            configured.as_ref(),
        )
        .unwrap()
    }

    fn write_business_auth(gemini_home: &Path) {
        let settings = gemini_home.join("antigravity-acp");
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(
            settings.join("settings.json"),
            r#"{"auth":{"type":"oauth-business"}}"#,
        )
        .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_named_home_settings_preserve_business_auth() {
        let (username, real_home) = antigravity_paths::passwd_entry(None).unwrap();
        let directory = tempfile::tempdir_in(&real_home).unwrap();
        write_business_auth(directory.path());
        let path =
            PathBuf::from(format!("~{username}")).join(directory.path().file_name().unwrap());
        let unrelated_home = tempfile::tempdir().unwrap();
        let resolved = antigravity_paths::resolve_home(
            Some(&path),
            Some(unrelated_home.path()),
            unrelated_home.path(),
        )
        .unwrap();
        assert_eq!(resolved, directory.path());
        assert_eq!(selected_auth_in_home(&resolved), "oauth-business");
    }

    #[test]
    fn antigravity_relative_home_settings_use_the_child_working_directory() {
        let parent_cwd = tempfile::tempdir().unwrap();
        let child_cwd = tempfile::tempdir().unwrap();
        let relative = Path::new("relative-gemini-home");
        write_business_auth(&child_cwd.path().join(relative));
        assert!(!parent_cwd.path().join(relative).exists());
        let resolved = antigravity_paths::resolve_home(
            Some(relative),
            Some(child_cwd.path()),
            child_cwd.path(),
        )
        .unwrap();
        assert_eq!(resolved, child_cwd.path().join(relative));
        assert_eq!(selected_auth_in_home(&resolved), "oauth-business");
        let command_home = parent_cwd.path().join(&resolved);
        assert_eq!(selected_auth_in_home(&command_home), "oauth-business");
    }

    #[test]
    fn antigravity_empty_home_fails_before_auth_selection() {
        let child_cwd = tempfile::tempdir().unwrap();
        assert!(
            antigravity_paths::resolve_home(
                Some(Path::new("")),
                Some(child_cwd.path()),
                child_cwd.path(),
            )
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_unknown_named_home_fails_before_auth_selection() {
        let cwd = tempfile::tempdir().unwrap();
        let path = PathBuf::from(format!("~zeron-missing-{}", uuid::Uuid::new_v4()));
        assert!(
            antigravity_paths::resolve_home(Some(&path), Some(cwd.path()), cwd.path()).is_err()
        );
    }

    #[test]
    fn antigravity_sign_in_accepts_the_configured_method_url() {
        assert_eq!(
            sign_in_url("Continue at https://business.example.test/login?id=7."),
            Some("https://business.example.test/login?id=7".into())
        );
        assert_eq!(
            sign_in_url("Open http://127.0.0.1:8080/callback"),
            Some("http://127.0.0.1:8080/callback".into())
        );
    }

    /// runs in a child process, since installs resolve through the
    /// process-wide `ZERON_ADAPTERS_DIR`.
    #[cfg(any(unix, windows))]
    #[test]
    fn antigravity_launches_the_newest_trusted_install_and_prunes_the_rest() {
        let Ok(adapters) = std::env::var("ZERON_TEST_AGY_ADAPTERS") else {
            let root = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "acp::tests::antigravity_launches_the_newest_trusted_install_and_prunes_the_rest",
                    "--nocapture",
                ])
                .env("ZERON_ADAPTERS_DIR", root.path())
                .env("ZERON_TEST_AGY_ADAPTERS", root.path())
                .env("PATH", root.path().join("bin"))
                .env("ZERON_NO_LOGIN_SHELL", "1")
                .env_remove("ANTIGRAVITY_ACP_EXECUTABLE")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        };
        let (Some(current), Some(legacy)) = (antigravity_archive(), antigravity_legacy_archive())
        else {
            return;
        };
        let root = PathBuf::from(adapters).join(ANTIGRAVITY_ARCHIVE_NAME);
        let install_entry = |version: &str, marker: &str, entry_name: &str| {
            let dir = root.join(version);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(crate::adapter_install::OK_MARKER), marker).unwrap();
            let server = dir.join(entry_name);
            std::fs::write(&server, "").unwrap();
            server
        };
        let install = |version: &str, marker: &str| install_entry(version, marker, antigravity_entry());
        let harness = AcpHarness::antigravity();
        assert!(!harness.installed());

        let legacy_server = install_entry(legacy.version, legacy.sha512, legacy.entry);
        assert!(harness.installed());
        assert_eq!(harness.executable_path(), Some(legacy_server.clone()));
        assert!(is_managed_antigravity_server(&legacy_server));
        assert!(!harness.uses_unified_antigravity_cli());
        // Earlier pinned legacy builds stay trusted until superseded.
        if let Some(previous) = antigravity_previous_archive() {
            let previous_server = install_entry(previous.version, previous.sha512, previous.entry);
            assert_eq!(harness.executable_path(), Some(previous_server));
        }
        if let Some(legacy_150) = antigravity_legacy_1_5_0_archive() {
            let legacy_150_server =
                install_entry(legacy_150.version, legacy_150.sha512, legacy_150.entry);
            assert_eq!(harness.executable_path(), Some(legacy_150_server));
        }

        let current_server = install_entry(current.version, current.sha512, current.entry);
        install("9.0.0", "tampered");
        install("9.1.0", "manifest-sha512:not-a-valid-hex-digest");
        install("not-a-version", ANTIGRAVITY_SIGNED_MARKER);
        assert_eq!(harness.executable_path(), Some(current_server.clone()));
        assert!(harness.uses_unified_antigravity_cli());
        assert!(!is_managed_antigravity_server(&legacy_server));

        let signed_server = install("99.0.0", ANTIGRAVITY_SIGNED_MARKER);
        let sha512_marker = format!("{ANTIGRAVITY_SHA512_MARKER_PREFIX}{}", "a".repeat(128));
        let sha512_server = install("98.0.0", &sha512_marker);
        let newest = if crate::code_signature::SUPPORTED {
            signed_server
        } else {
            sha512_server
        };
        assert_eq!(harness.executable_path(), Some(newest.clone()));
        assert!(is_managed_antigravity_server(&newest));

        #[cfg(unix)]
        let mut running = {
            let mut command = std::process::Command::new("/bin/sh");
            command
                .args(["-c", "while :; do /bin/sleep 0.1; done"])
                .arg(&legacy_server);
            command
        };
        #[cfg(windows)]
        let mut running = {
            let system = std::env::var_os("SystemRoot").unwrap();
            std::fs::copy(
                Path::new(&system).join("System32").join("PING.EXE"),
                &legacy_server,
            )
            .unwrap();
            let mut command = std::process::Command::new(&legacy_server);
            command.args(["-n", "60", "127.0.0.1"]);
            command
        };
        let mut running = running
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        prune_superseded_antigravity_installs();
        assert!(legacy_server.is_file(), "a running server is kept");
        assert_eq!(current_server.is_file(), newest == current_server);
        assert!(newest.is_file());
        assert!(
            root.join("9.0.0").is_dir(),
            "untrusted installs are left alone"
        );
        assert!(
            root.join("9.1.0").is_dir(),
            "malformed sha512 markers are left alone"
        );
        assert!(root.join("not-a-version").is_dir());

        running.kill().unwrap();
        running.wait().unwrap();
        // windows can hold an exited image's mapping for a moment
        for _ in 0..50 {
            prune_superseded_antigravity_installs();
            if !legacy_server.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!legacy_server.exists());
        assert_eq!(harness.executable_path(), Some(newest));
        let leftovers: Vec<_> = std::fs::read_dir(root.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".trash-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    /// downloads google's real archive. run with
    /// `ZERON_TEST_AGY_LIVE_SIGNED=1 ZERON_ADAPTERS_DIR=<empty dir>`.
    #[tokio::test]
    async fn antigravity_live_release_is_refused_when_it_misreports_its_version() {
        if std::env::var_os("ZERON_TEST_AGY_LIVE_SIGNED").is_none() {
            return;
        }
        let pin = antigravity_archive().unwrap();
        // google's signed archive, listed under a version it does not contain
        let release = AntigravityRelease {
            version: "9.9.9".into(),
            archive_url: Some(pin.url.to_owned()),
            sha512: Some(pin.sha512.to_owned()),
        };
        assert!(release.installable());
        let error = install_antigravity_release(&release).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("contains {}", pin.version)),
            "{error}"
        );
        assert!(trusted_antigravity_installs().is_empty());
        let adapters = crate::adapter_install::adapters_root().unwrap();
        assert!(
            !adapters
                .join(ANTIGRAVITY_ARCHIVE_NAME)
                .join("9.9.9")
                .exists()
        );
    }

    #[test]
    fn antigravity_manifest_release_accepts_only_google_hosted_artifacts() {
        let manifest = |version: &str, url: &str, sha512: Option<&str>| {
            let mut body = json!({"version": version, "url": url});
            if let Some(sha512) = sha512 {
                body["sha512"] = json!(sha512);
            }
            body
        };
        let url = if cfg!(windows) {
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.0-12345/windows-x64/cli_windows_x64.exe"
        } else {
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.0-12345/linux-x64/cli_linux_x64.tar.gz"
        };
        let release_without_sha = antigravity_release(&manifest("1.6.0", url, None)).unwrap();
        assert_eq!(release_without_sha.version, "1.6.0");
        assert_eq!(release_without_sha.archive_url.as_deref(), Some(url));
        assert_eq!(release_without_sha.sha512, None);
        assert_eq!(
            release_without_sha.installable(),
            crate::code_signature::SUPPORTED
        );

        let upper_digest = "A1B2C3D4".repeat(16);
        let release_with_sha =
            antigravity_release(&manifest("1.6.0", url, Some(&upper_digest))).unwrap();
        assert_eq!(
            release_with_sha.sha512.as_deref(),
            Some(upper_digest.to_ascii_lowercase().as_str())
        );
        assert!(
            release_with_sha.installable(),
            "a Google-hosted artifact with a valid SHA-512 is installable on every platform"
        );

        let bad_sha =
            antigravity_release(&manifest("1.6.0", url, Some("not-a-sha512"))).unwrap();
        assert_eq!(bad_sha.sha512, None);
        assert_eq!(bad_sha.installable(), crate::code_signature::SUPPORTED);

        for rejected in [
            "http://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.0-1/linux-x64/cli_linux_x64.tar.gz",
            "https://storage.googleapis.com.evil.test/antigravity-public/antigravity-cli/1.6.0-1/linux-x64/cli_linux_x64.tar.gz",
            "https://storage.googleapis.com:8443/antigravity-public/antigravity-cli/1.6.0-1/linux-x64/cli_linux_x64.tar.gz",
            "https://user@storage.googleapis.com/antigravity-public/antigravity-cli/1.6.0-1/linux-x64/cli_linux_x64.tar.gz",
            "https://storage.googleapis.com/other-bucket/antigravity-cli/1.6.0-1/linux-x64/cli_linux_x64.tar.gz",
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.0-1/linux-x64/cli_linux_x64.tar.gz?token=1",
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.0-1/linux-x64/other.tar.gz",
            "https://example.com/antigravity-public/antigravity-cli/1.6.0-1/linux-x64/cli_linux_x64.tar.gz",
        ] {
            let release =
                antigravity_release(&manifest("1.6.0", rejected, Some(&upper_digest))).unwrap();
            assert_eq!(release.archive_url, None, "{rejected}");
            assert_eq!(release.sha512, None, "{rejected}");
            assert!(!release.installable(), "{rejected}");
        }

        assert!(antigravity_release(&manifest("latest", url, None)).is_none());
        assert!(antigravity_release(&manifest("../1.6.0", url, None)).is_none());

        if let Some(pin) = antigravity_archive() {
            let pinned = antigravity_release(&json!({"version": pin.version})).unwrap();
            assert!(
                pinned.installable(),
                "the pinned digest needs no manifest URL"
            );
        }
    }

    #[test]
    fn antigravity_install_target_prefers_newer_registry_release_and_falls_back_cleanly() {
        let Some(pin) = antigravity_archive() else {
            return;
        };
        let url = "https://storage.googleapis.com/antigravity-public/antigravity-cli/9.9.9-1/linux-x64/cli_linux_x64.tar.gz";
        let newer = AntigravityRelease {
            version: "9.9.9".into(),
            archive_url: Some(url.into()),
            sha512: Some("a".repeat(128)),
        };
        assert_eq!(
            select_antigravity_install_target(Some(newer.clone()), Some(pin)),
            Some(AntigravityInstallTarget::Registry(newer))
        );

        let older = AntigravityRelease {
            version: "1.0.0".into(),
            archive_url: Some(url.into()),
            sha512: Some("a".repeat(128)),
        };
        assert_eq!(
            select_antigravity_install_target(Some(older), Some(pin)),
            Some(AntigravityInstallTarget::Fallback(pin))
        );

        let uninstallable = AntigravityRelease {
            version: "9.9.9".into(),
            archive_url: None,
            sha512: None,
        };
        assert_eq!(
            select_antigravity_install_target(Some(uninstallable), Some(pin)),
            Some(AntigravityInstallTarget::Fallback(pin))
        );

        assert_eq!(
            select_antigravity_install_target(None, Some(pin)),
            Some(AntigravityInstallTarget::Fallback(pin))
        );
        assert_eq!(select_antigravity_install_target(None, None), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn antigravity_paste_login_complete_surfaces_stdout_failure_without_leaking_url() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let gemini_home = dir.path().join("gemini");
        std::fs::create_dir_all(&gemini_home).unwrap();

        let write_script = |name: &str, body: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };

        let exe = write_script(
            "antigravity",
            r#"printf 'Open this link in a browser to log in with Google:\n\n  https://accounts.google.com/o/oauth2/auth?client_id=cid&state=oauth-secret-state-999\n\nThen paste the authorization code:\n'
read -r pasted
printf 'Exchanging authorization code...\nError: invalid_grant: code has expired\n'
exit 1"#,
        );
        let paste = AcpHarness::antigravity()
            .with_executable(&exe)
            .start_antigravity_paste_login(&gemini_home)
            .await
            .unwrap();
        assert_eq!(
            paste.url(),
            "https://accounts.google.com/o/oauth2/auth?client_id=cid&state=oauth-secret-state-999"
        );
        let err = paste.complete("4/0A-bad-code").await.unwrap_err().to_string();
        assert!(
            err.contains("Exchanging authorization code...")
                && err.contains("Error: invalid_grant: code has expired"),
            "expected multi-line stdout failure in error, got: {err}"
        );
        assert!(
            !err.contains("oauth-secret-state-999") && !err.contains("accounts.google.com"),
            "OAuth URL/state leaked into error: {err}"
        );

        let post_url_and_pre_stderr = write_script(
            "agy_post_url",
            r#"printf 'WARN: pre-paste stderr warning\n' >&2
printf 'https://accounts.google.com/o/oauth2/auth?client_id=cid&state=oauth-secret-state-999\nThen paste the authorization code:\n'
read -r pasted
printf 'Post "https://oauth2.googleapis.com/token?code=secret": dial timeout\n'
exit 1"#,
        );
        let paste = AcpHarness::antigravity()
            .with_executable(&post_url_and_pre_stderr)
            .start_antigravity_paste_login(&gemini_home)
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while paste.stderr_tail.snapshot().as_deref() != Some("WARN: pre-paste stderr warning") {
            assert!(
                tokio::time::Instant::now() < deadline,
                "pre-paste stderr warning did not arrive"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let err = paste.complete("4/0A-bad-code").await.unwrap_err().to_string();
        assert!(
            err.contains(r#"Post "https://oauth2.googleapis.com/token?…": dial timeout"#),
            "expected redacted post-paste stdout URL error, got: {err}"
        );
        assert!(
            !err.contains("secret") && !err.contains("WARN: pre-paste stderr warning"),
            "query param or pre-paste stderr leaked into error: {err}"
        );
        assert!(
            !err.contains("oauth-secret-state-999") && !err.contains("accounts.google.com"),
            "OAuth URL/state leaked into error: {err}"
        );

        let early_exit = write_script(
            "agy_early_exit",
            r#"printf 'https://accounts.google.com/o/oauth2/auth?client_id=cid&state=oauth-secret-state-999\n'
printf 'local callback listener failed: address already in use\n' >&2
exit 1"#,
        );
        let mut paste = AcpHarness::antigravity()
            .with_executable(&early_exit)
            .start_antigravity_paste_login(&gemini_home)
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while paste.child.try_wait().unwrap().is_none() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "early-exit child stayed alive"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let err = paste.complete("4/0A-bad-code").await.unwrap_err().to_string();
        assert!(
            err.contains("local callback listener failed: address already in use"),
            "expected real error on early exit, got: {err}"
        );
        assert!(
            !err.contains("Broken pipe"),
            "unexpected Broken pipe error on early exit: {err}"
        );

        let silent_fail = write_script(
            "agy",
            r#"printf 'https://accounts.google.com/o/oauth2/auth?client_id=cid&state=oauth-secret-state-999\nThen paste the authorization code:\n'
read -r pasted
exit 1"#,
        );
        let paste = AcpHarness::antigravity()
            .with_executable(&silent_fail)
            .start_antigravity_paste_login(&gemini_home)
            .await
            .unwrap();
        let err = paste.complete("4/0A-bad-code").await.unwrap_err().to_string();
        assert!(
            err.contains("exit status"),
            "expected exit status fallback, got: {err}"
        );
        assert!(
            !err.contains("Then paste the authorization code"),
            "pre-paste prompt leaked into error: {err}"
        );
        assert!(
            !err.contains("oauth-secret-state-999") && !err.contains("accounts.google.com"),
            "OAuth URL/state leaked into error: {err}"
        );

        let startup_fail = write_script(
            "cli_startup_fail",
            r#"printf 'failed to initialize oauth client\n'
exit 1"#,
        );
        let err = AcpHarness::antigravity()
            .with_executable(&startup_fail)
            .start_antigravity_paste_login(&gemini_home)
            .await
            .err()
            .expect("startup failure")
            .to_string();
        assert!(
            err.contains("failed to initialize oauth client"),
            "expected stdout startup error, got: {err}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn antigravity_spawn_agent_sets_force_file_token_storage_when_token_file_exists() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let gemini_home = dir.path().join("gemini");
        let token_path = antigravity_oauth_token_file(&gemini_home);
        std::fs::create_dir_all(token_path.parent().unwrap()).unwrap();
        std::fs::write(
            &token_path,
            r#"{"token":{"access_token":"at","token_type":"Bearer","refresh_token":"1//rt","expiry":"2099-01-01T00:00:00Z"},"auth_method":"consumer"}"#,
        )
        .unwrap();

        let exe = dir.path().join("antigravity");
        std::fs::write(
            &exe,
            r#"#!/bin/sh
while read -r line; do
  id=$(printf '%s' "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"_meta":{"forceFileTokenStorage":"%s","sshConnection":"%s"}}}\n' \
        "$id" "$AGY_CLI_FORCE_FILE_TOKEN_STORAGE" "$SSH_CONNECTION" ;;
  esac
done
"#,
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

        let harness = AcpHarness::antigravity().with_executable(&exe);
        let mut env = std::collections::BTreeMap::new();
        env.insert(
            "GEMINI_HOME".to_owned(),
            gemini_home.to_string_lossy().into_owned(),
        );
        let (_guards, mut child, _stderr_tail, _prompted) = harness
            .spawn_agent(None, false, &[], None, &env, false, None)
            .await
            .unwrap();
        let (client, _incoming) =
            RpcClient::new(child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let init = client
            .request("initialize", initialize_params(HarnessId::Antigravity))
            .await
            .unwrap();
        client.close_stdin_for_teardown();
        child.shutdown(harness.kill_grace).await;

        assert_eq!(
            init["_meta"]["forceFileTokenStorage"],
            json!("1"),
            "spawn_agent must set AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1 when antigravity-oauth-token exists: {init}"
        );
        assert_eq!(
            init["_meta"]["sshConnection"],
            json!(ANTIGRAVITY_SSH_FILE_STORAGE_VALUE)
        );
    }

    #[test]
    fn restore_prefers_what_the_agent_advertises() {
        let init = |load: bool, resume: bool| {
            let mut capabilities = json!({ "loadSession": load });
            if resume {
                capabilities["sessionCapabilities"] = json!({ "resume": {} });
            }
            json!({ "agentCapabilities": capabilities })
        };
        assert_eq!(
            restore_method(&init(true, true), HarnessId::Grok),
            "session/load"
        );
        assert_eq!(
            restore_method(&init(true, true), HarnessId::Antigravity),
            "session/resume"
        );
        assert_eq!(
            restore_method(&init(false, true), HarnessId::Grok),
            "session/resume"
        );
        assert_eq!(
            restore_method(&init(true, false), HarnessId::Antigravity),
            "session/load"
        );
        // Undeclared: a load attempt, whose refusal starts fresh.
        assert_eq!(
            restore_method(&json!({}), HarnessId::Hermes),
            "session/load"
        );
    }

    #[test]
    fn only_a_missing_session_is_unrestorable() {
        let error = |message: &str| HarnessError::Protocol(format!("session/load: {message}"));
        // Grok 1.0.46's answer for an unknown session id.
        let grok_missing = r#"Path not found. (code -32603): {"detail":"No such file or directory (os error 2)","code":"FS_NOT_FOUND"}"#;
        assert!(session_unrestorable(HarnessId::Grok, &error(grok_missing)));
        // From another agent the same words say nothing about the session.
        assert!(!session_unrestorable(
            HarnessId::Devin,
            &error(grok_missing)
        ));
        for missing in [
            // Devin 3000.11 for an unknown session id.
            r#"Session not found (code -32016): {"cognition.ai/errorKind":"session_not_found"}"#,
            "Resource not found (code -32002)",
            "Method not found (code -32601)",
            "unknown session (code -32602)",
        ] {
            assert!(
                session_unrestorable(HarnessId::Devin, &error(missing)),
                "{missing}"
            );
        }
        for kept in [
            "the history replay did not finish within 90s",
            "app-server exited before responding",
            "app-server stdin closed: Broken pipe",
            "agent exited during setup",
            "session store is locked (code -32603)",
            "Invalid params (code -32602)",
            // A load fails in these words while the session is fine.
            "MCP server command not found: zeron (code -32603)",
            "model not found: grok-9 (code -32603)",
            "Path not found. (code -32603)",
        ] {
            for harness in [HarnessId::Grok, HarnessId::Devin, HarnessId::Hermes] {
                assert!(!session_unrestorable(harness, &error(kept)), "{kept}");
            }
        }
    }

    #[test]
    fn a_run_signs_in_only_with_the_agents_own_default_method() {
        // Grok 1.0.46's initialize.
        let grok = json!({
            "authMethods": [
                { "id": "cached_token", "name": "cached_token" },
                { "id": "grok.com", "name": "Grok" },
            ],
            "_meta": { "defaultAuthMethodId": "cached_token" },
        });
        assert_eq!(run_auth_method(&grok), Ok(Some("cached_token".into())));
        // Devin advertises only a browser login and names no default.
        let devin = json!({
            "authMethods": [{ "id": "devin-browser", "name": "Log in with browser" }],
        });
        assert_eq!(run_auth_method(&devin), Ok(None));
        // A default that is not advertised is not trusted either.
        let stale = json!({ "authMethods": [], "_meta": { "defaultAuthMethodId": "gone" } });
        assert_eq!(run_auth_method(&stale), Ok(None));
        for (kind, named) in [("terminal", "terminal"), ("env_var", "env var")] {
            let init = json!({
                "authMethods": [{ "id": "m", "name": "M", "type": kind }],
                "_meta": { "defaultAuthMethodId": "m" },
            });
            assert_eq!(run_auth_method(&init), Err(named.to_owned()));
        }
    }

    #[test]
    fn grok_cancel_carries_the_gesture_and_others_stay_bare() {
        assert_eq!(
            cancel_params(HarnessId::Grok, "s"),
            json!({ "sessionId": "s", "_meta": { "cancelTrigger": "ctrl_c" } })
        );
        assert_eq!(
            cancel_params(HarnessId::Devin, "s"),
            json!({ "sessionId": "s" })
        );
        // No client type: it would turn Grok's classifier denials into
        // permission requests (see `initialize_params`).
        assert!(initialize_params(HarnessId::Grok).get("_meta").is_none());
        assert!(initialize_params(HarnessId::Hermes).get("_meta").is_none());
    }

    #[test]
    fn grok_offers_auto_and_full_access_only() {
        assert_eq!(
            AcpHarness::grok().access_modes(),
            &[AccessMode::Auto, AccessMode::FullAccess]
        );
    }

    #[test]
    fn only_grok_in_auto_names_a_client_type() {
        let auto = run_initialize_params(HarnessId::Grok, AccessMode::Auto);
        assert_eq!(auto["_meta"], json!({ "clientType": "extension" }));
        for access in [AccessMode::FullAccess, AccessMode::Supervised] {
            assert_eq!(
                run_initialize_params(HarnessId::Grok, access),
                initialize_params(HarnessId::Grok)
            );
        }
        for harness in [HarnessId::Hermes, HarnessId::Devin, HarnessId::Cursor] {
            assert_eq!(
                run_initialize_params(harness, AccessMode::Auto),
                initialize_params(harness)
            );
        }
    }

    #[test]
    fn grok_session_params_carry_the_permission_mode() {
        let base = json!({ "cwd": "/w", "mcpServers": [] });
        let auto = with_permission_meta(HarnessId::Grok, AccessMode::Auto, base.clone());
        assert_eq!(auto["_meta"], json!({ "autoMode": true }));
        let full = with_permission_meta(HarnessId::Grok, AccessMode::FullAccess, base.clone());
        assert_eq!(full["_meta"], json!({ "yoloMode": true }));
        // An Auto restore never writes `yoloMode` (see the resume-only
        // integration test for the restore requests themselves).
        assert!(auto["_meta"].get("yoloMode").is_none());
        // Merged with an existing `_meta`, not replacing it.
        let merged = with_permission_meta(
            HarnessId::Grok,
            AccessMode::Auto,
            json!({ "cwd": "/w", "_meta": { "other": 1 } }),
        );
        assert_eq!(merged["_meta"], json!({ "other": 1, "autoMode": true }));
        // Everything else is byte-for-byte unchanged.
        for harness in [HarnessId::Devin, HarnessId::Hermes, HarnessId::Codex] {
            for access in [AccessMode::Auto, AccessMode::FullAccess] {
                assert_eq!(with_permission_meta(harness, access, base.clone()), base);
            }
        }
    }

    #[test]
    fn devin_initialize_enables_only_the_supported_subagent_stream() {
        let devin = initialize_params(HarnessId::Devin);
        let meta = &devin["clientCapabilities"]["_meta"];
        assert_eq!(meta["cognition.ai/subagentSupport"], true);
        assert!(meta.get("cognition.ai/subagentControl").is_none());

        let grok = initialize_params(HarnessId::Grok);
        assert!(grok["clientCapabilities"].get("_meta").is_none());
    }

    #[test]
    fn steering_capability_reads_initialize_meta() {
        assert!(steering_supported(&json!({
            "protocolVersion": 1,
            "_meta": { "steering": { "supported": true } },
        })));
        assert!(!steering_supported(&json!({ "protocolVersion": 1 })));
        assert!(!steering_supported(&json!({
            "_meta": { "steering": { "supported": false } },
        })));
    }

    #[test]
    fn config_option_sets_map_model_effort_and_model_options() {
        let response = json!({
            "sessionId": "s-1",
            "configOptions": [
                {
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "claude-sonnet-5",
                    "options": [
                        { "value": "claude-sonnet-5", "name": "Sonnet 5" },
                        { "value": "claude-opus-5", "name": "Opus 5" },
                        { "value": "claude-opus-5[1m]", "name": "Opus 5 (1M)" },
                    ],
                },
                {
                    "id": "effort",
                    "name": "Reasoning effort",
                    "category": "thought_level",
                    "type": "select",
                    "currentValue": "high",
                    "options": [
                        { "value": "low", "name": "Low" },
                        { "value": "medium", "name": "Medium" },
                        { "value": "high", "name": "High" },
                        { "value": "max", "name": "Max" },
                    ],
                },
                {
                    "id": "fast_mode",
                    "name": "Fast mode",
                    "category": "model_config",
                    "type": "boolean",
                    "currentValue": false,
                },
            ],
        });
        let no_opts = serde_json::Map::new();
        let full = AccessMode::FullAccess;
        // Model switch + effort preference list; fastMode untouched without a
        // model-option selection.
        assert_eq!(
            config_option_sets(
                &response,
                Some("claude-opus-5"),
                &["medium"],
                &no_opts,
                full
            ),
            vec![
                ("model".to_owned(), json!({ "value": "claude-opus-5" })),
                ("effort".to_owned(), json!({ "value": "medium" })),
            ]
        );
        // Effort preference order: first ADVERTISED candidate wins.
        assert_eq!(
            config_option_sets(&response, None, &["xhigh", "max"], &no_opts, full),
            vec![("effort".to_owned(), json!({ "value": "max" }))]
        );
        // contextWindow=1m composes the [1m] model id; fastMode=on matches the
        // boolean option across naming styles (fastMode vs fast_mode).
        let mut opts = serde_json::Map::new();
        opts.insert("contextWindow".into(), json!("1m"));
        opts.insert("fastMode".into(), json!("on"));
        assert_eq!(
            config_option_sets(&response, Some("claude-opus-5"), &["high"], &opts, full),
            vec![
                ("model".to_owned(), json!({ "value": "claude-opus-5[1m]" })),
                (
                    "fast_mode".to_owned(),
                    json!({ "type": "boolean", "value": true })
                ),
            ]
        );
        // Already-current values and unadvertised models set nothing.
        assert_eq!(
            config_option_sets(
                &response,
                Some("claude-sonnet-5"),
                &["high"],
                &no_opts,
                full
            ),
            Vec::new()
        );
        assert_eq!(
            config_option_sets(&response, Some("gpt-5.6-sol"), &[], &no_opts, full),
            Vec::new()
        );
        // No configOptions advertised → nothing to set.
        assert_eq!(
            config_option_sets(
                &json!({"sessionId": "s"}),
                Some("x"),
                &["high"],
                &no_opts,
                full
            ),
            Vec::new()
        );
    }

    #[test]
    fn first_class_models_use_session_set_model_without_config_option() {
        let response = json!({
            "models": {
                "currentModelId": "grok-4.6",
                "availableModels": [
                    { "modelId": "grok-4.6", "name": "Grok 4.6" },
                    { "modelId": "grok-4.5", "name": "Grok 4.5" },
                ],
            },
        });
        assert_eq!(
            first_class_model_change(&response, Some("grok-4.5")).unwrap(),
            Some("grok-4.5".into())
        );
        assert_eq!(
            first_class_model_change(&response, Some("grok-4.6")).unwrap(),
            None
        );
        assert!(first_class_model_change(&response, Some("unknown")).is_err());
    }

    #[test]
    fn model_config_option_takes_precedence_over_legacy_models_state() {
        let response = json!({
            "models": {
                "currentModelId": "gpt-5.6-sol low",
                "availableModels": [
                    { "modelId": "gpt-5.6-sol low", "name": "GPT-5.6-Sol (low)" },
                ],
            },
            "configOptions": [{
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "gpt-5.6-sol",
                "options": [
                    { "value": "gpt-5.6-sol", "name": "GPT-5.6-Sol" },
                    { "value": "gpt-5.6-terra", "name": "GPT-5.6-Terra" },
                ],
            }],
        });
        assert_eq!(
            first_class_model_change(&response, Some("gpt-5.6-terra")).unwrap(),
            None
        );
    }

    #[test]
    fn models_prefer_the_model_config_option_over_legacy_available_models() {
        // codex-acp shape: the legacy models state enumerates model × effort,
        // the config options carry base ids + a separate thought_level select.
        let response = json!({
            "sessionId": "s-1",
            "models": {
                "currentModelId": "gpt-5.6-sol low",
                "availableModels": [
                    { "modelId": "gpt-5.6-sol low", "name": "GPT-5.6-Sol (low)" },
                    { "modelId": "gpt-5.6-sol medium", "name": "GPT-5.6-Sol (medium)" },
                    { "modelId": "gpt-5.6-terra low", "name": "GPT-5.6-Terra (low)" },
                ],
            },
            "configOptions": [
                {
                    "id": "mode",
                    "name": "Mode",
                    "category": "mode",
                    "type": "select",
                    "currentValue": "agent",
                    "options": [
                        { "value": "read-only", "name": "Read Only" },
                        { "value": "agent", "name": "Agent" },
                        { "value": "agent-full-access", "name": "Agent (full access)" },
                    ],
                },
                {
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "gpt-5.6-sol",
                    "options": [
                        { "value": "gpt-5.6-sol", "name": "GPT-5.6-Sol", "description": "Frontier" },
                        { "value": "gpt-5.6-terra", "name": "GPT-5.6-Terra" },
                    ],
                },
                {
                    "id": "reasoning_effort",
                    "name": "Reasoning effort",
                    "category": "thought_level",
                    "type": "select",
                    "currentValue": "medium",
                    "options": [
                        { "value": "low", "name": "Low" },
                        { "value": "medium", "name": "Medium" },
                        { "value": "high", "name": "High" },
                    ],
                },
                {
                    "id": "fast-mode",
                    "name": "Fast mode",
                    "category": "model_config",
                    "type": "select",
                    "currentValue": "off",
                    "options": [
                        { "value": "off", "name": "Off" },
                        { "value": "on", "name": "On" },
                    ],
                },
            ],
        });
        let models = models_from_session(&response, &crate::codex::catalog::static_models());
        // Two base models — never one row per effort variant.
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["gpt-5.6-sol", "gpt-5.6-terra"]
        );
        // Catalog match keeps the curated per-model ladder; wire wins on
        // label/description.
        assert_eq!(models[0].label, "GPT-5.6-Sol");
        assert_eq!(models[0].description.as_deref(), Some("Frontier"));
        assert!(models[0].reasoning_levels.contains(&ReasoningLevel::Ultra));
        // Wire config options become traits; mode/model/thought_level do not.
        assert_eq!(
            models[0]
                .options
                .iter()
                .map(|o| o.id.as_str())
                .collect::<Vec<_>>(),
            vec!["fast-mode"]
        );
        assert_eq!(models[0].options[0].default_choice, "off");
    }

    #[test]
    fn grok_thought_levels_order_from_lowest_to_highest() {
        let response = json!({
            "sessionId": "s-1",
            "configOptions": [
                {
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "grok-4.7",
                    "options": [
                        { "value": "grok-4.7", "name": "Grok 4.7" },
                        { "value": "grok-4.7-build-fast", "name": "Grok 4.7 Fast" },
                        { "value": "grok-4.6", "name": "Grok 4.6" },
                        { "value": "grok-4.5", "name": "Grok 4.5" },
                    ],
                },
                {
                    "id": "reasoning_effort",
                    "name": "Reasoning Effort",
                    "category": "thought_level",
                    "type": "select",
                    "currentValue": "xhigh",
                    "options": [
                        { "value": "xhigh", "name": "Extra High" },
                        { "value": "high", "name": "High" },
                        { "value": "medium", "name": "Medium" },
                        { "value": "low", "name": "Low" },
                    ],
                },
            ],
        });
        let models = models_from_session(&response, &(grok_spec().models)());
        let ladders = models
            .iter()
            .map(|m| (m.id.as_str(), m.reasoning_levels.clone()))
            .collect::<Vec<_>>();
        let ascending = vec![
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
            ReasoningLevel::XHigh,
        ];
        assert_eq!(
            ladders,
            vec![
                ("grok-4.7", ascending.clone()),
                ("grok-4.7-build-fast", ascending.clone()),
                ("grok-4.6", ascending),
                (
                    "grok-4.5",
                    vec![
                        ReasoningLevel::Low,
                        ReasoningLevel::Medium,
                        ReasoningLevel::High,
                    ],
                ),
            ]
        );
    }

    /// Hermes names a model `<provider>:<model>` and labels it `<Provider> ·
    /// <model>`: the picker gets the model as its name and the provider
    /// apart, named as people say it; a provider the map doesn't know keeps
    /// the agent's own wording. A label without the shape stays as it is.
    #[test]
    fn a_provider_glued_to_a_models_label_rides_apart() {
        let response = json!({
            "sessionId": "s-1",
            "configOptions": [
                {
                    "id": "model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "anthropic:claude-fable-5.1",
                    "options": [
                        { "value": "anthropic:claude-fable-5.1", "name": "Anthropic \u{b7} claude-fable-5.1" },
                        { "value": "openai-codex:gpt-6-luna", "name": "ChatGPT or Codex Subscription \u{b7} gpt-6-luna" },
                        { "value": "nous-portal:hermes-4-405b", "name": "Nous Portal Plus \u{b7} hermes-4-405b" },
                        { "value": "local-model", "name": "Local Model" },
                    ],
                },
            ],
        });
        let models = models_from_session(&response, &[]);
        let row = |id: &str| models.iter().find(|m| m.id == id).unwrap_or_else(|| panic!("{id}"));
        let fable = row("anthropic:claude-fable-5.1");
        assert_eq!(fable.label, "claude-fable-5.1");
        assert_eq!(fable.provider.as_ref().map(|p| (p.id.as_str(), p.name.as_str())), Some(("anthropic", "Anthropic")));
        let luna = row("openai-codex:gpt-6-luna");
        assert_eq!(luna.label, "gpt-6-luna");
        assert_eq!(luna.provider.as_ref().map(|p| p.name.as_str()), Some("Codex"));
        let nous = row("nous-portal:hermes-4-405b");
        assert_eq!(nous.provider.as_ref().map(|p| p.name.as_str()), Some("Nous Portal Plus"));
        let plain = row("local-model");
        assert_eq!(plain.label, "Local Model");
        assert!(plain.provider.is_none());
    }

    #[test]
    fn model_1m_variants_collapse_into_a_context_window_trait() {
        let response = json!({
            "sessionId": "s-1",
            "configOptions": [
                {
                    "id": "model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "claude-sonnet-5",
                    "options": [
                        { "value": "claude-sonnet-5", "name": "Sonnet 5" },
                        { "value": "claude-sonnet-5[1m]", "name": "Sonnet 5 (1M)" },
                        // SDK-id hint spelling collapses too.
                        { "value": "claude-opus-4-6", "name": "Opus 4.6" },
                        { "value": "claude-opus-4-6-1m", "name": "Opus 4.6 (1M)" },
                        { "value": "claude-haiku-4-5", "name": "Haiku 4.5" },
                    ],
                },
            ],
        });
        let models = models_from_session(&response, &[]);
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["claude-sonnet-5", "claude-opus-4-6", "claude-haiku-4-5"]
        );
        assert!(models[0].options.iter().any(|o| o.id == "contextWindow"));
        assert!(models[1].options.iter().any(|o| o.id == "contextWindow"));
        assert!(models[2].options.is_empty());
    }

    #[test]
    fn default_alias_drops_and_orphan_1m_variants_fold_to_their_base() {
        // The real claude adapter advertises a `default` alias row plus
        // `opus[1m]` with NO bare `opus` (the CLI pins the 1M window).
        // Both made the picker read like a settings dump (user report):
        // `default` duplicates a real model, and the orphan 1M variant now
        // presents AS its base model with the Context Window trait pinned
        // to 1M.
        let response = json!({
            "sessionId": "s-1",
            "configOptions": [{
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "claude-fable-5[1m]",
                "options": [
                    { "value": "default", "name": "Default (recommended)" },
                    { "value": "opus[1m]", "name": "Opus (1M context)" },
                    { "value": "claude-fable-5[1m]", "name": "Fable 5" },
                    { "value": "sonnet", "name": "Sonnet" },
                    { "value": "haiku", "name": "Haiku" },
                ],
            }],
        });
        let models = models_from_session(&response, &[]);
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["opus", "claude-fable-5", "sonnet", "haiku"]
        );
        // The folded rows keep a de-parenthesized wire name (no catalog
        // here) and carry the 1M-pinned window trait.
        assert_eq!(models[0].label, "Opus");
        let window = models[0].options.iter().find(|o| o.id == "contextWindow");
        assert_eq!(window.map(|o| o.default_choice.as_str()), Some("1m"));
        assert!(
            models[1]
                .options
                .iter()
                .any(|o| o.id == "contextWindow" && o.default_choice == "1m")
        );
        // The bare aliases stay untouched.
        assert!(models[2].options.is_empty());
        assert!(models[3].options.is_empty());
    }

    #[test]
    fn claude_aliases_enrich_from_the_curated_catalog() {
        // Same wire shape, WITH the claude catalog: bare aliases pick up the
        // flagship row's curated label/description/ladder, versioned ids
        // keep their wire name.
        let response = json!({
            "sessionId": "s-1",
            "configOptions": [{
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "default",
                "options": [
                    { "value": "default", "name": "Default (recommended)" },
                    { "value": "opus[1m]", "name": "Opus (1M context)" },
                    { "value": "fable", "name": "Fable" },
                    { "value": "sonnet", "name": "Sonnet" },
                    { "value": "haiku", "name": "Haiku" },
                ],
            }],
        });
        let models = models_from_session(&response, &crate::claude::catalog::static_models());
        assert_eq!(
            models.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
            vec!["Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5"]
        );
        // The alias rows carry the catalog's per-model ladders.
        assert!(
            models[1]
                .reasoning_levels
                .contains(&ReasoningLevel::Ultracode)
        );
        // Haiku 5.5, unlike Haiku 4.5, takes an effort.
        assert!(models[3].reasoning_levels.contains(&ReasoningLevel::XHigh));
        // Versioned ids never fuzzy-match: a foreign id passes through.
        let foreign = json!({
            "sessionId": "s-1",
            "configOptions": [{
                "id": "model", "category": "model", "type": "select",
                "options": [{ "value": "claude-opus-9-mini", "name": "Opus 9 Mini" }],
            }],
        });
        let models = models_from_session(&foreign, &crate::claude::catalog::static_models());
        assert_eq!(models[0].label, "Opus 9 Mini");
    }

    #[test]
    fn models_fall_back_to_legacy_state_with_catalog_options() {
        let response = json!({
            "sessionId": "s-1",
            "models": {
                "availableModels": [
                    { "modelId": "gpt-5.6-sol", "name": "GPT-5.6-Sol" },
                    { "modelId": "gpt-x", "name": "GPT-X" },
                ],
            },
        });
        let models = models_from_session(&response, &crate::codex::catalog::static_models());
        assert_eq!(models.len(), 2);
        // Catalog-matched id keeps the curated options on the legacy path…
        assert!(models[0].options.iter().any(|o| o.id == "serviceTier"));
        // …unknown ids get none.
        assert!(models[1].options.is_empty());
    }

    #[test]
    fn codex_exec_approval_options_are_not_a_question() {
        // codex-acp's real exec-approval shape: two allow_always entries (the
        // session allow + a prefix-rule amendment). Must auto-accept.
        let options = vec![
            json!({ "optionId": "allow_once", "name": "Allow Once", "kind": "allow_once" }),
            json!({ "optionId": "allow_always", "name": "Allow for Session", "kind": "allow_always" }),
            json!({ "optionId": "allow_prefix", "name": "Allow Commands Starting With `cargo test`", "kind": "allow_always" }),
            json!({ "optionId": "reject", "name": "Reject", "kind": "reject_once" }),
        ];
        assert!(!is_user_question(&options));
        // AskUserQuestion relays choices without allow/reject kinds.
        let question = vec![
            json!({ "optionId": "a", "name": "Blue" }),
            json!({ "optionId": "b", "name": "Green" }),
        ];
        assert!(is_user_question(&question));
        let mixed = vec![
            json!({ "optionId": "a", "name": "Proceed", "kind": "allow_once" }),
            json!({ "optionId": "b", "name": "Другое", "kind": "other" }),
        ];
        assert!(is_user_question(&mixed));
    }

    #[test]
    fn mode_config_option_prefers_a_no_prompt_mode_per_adapter_naming() {
        let codex = json!({
            "sessionId": "s-1",
            "configOptions": [{
                "id": "mode",
                "category": "mode",
                "type": "select",
                "currentValue": "agent",
                "options": [
                    { "value": "read-only" },
                    { "value": "agent" },
                    { "value": "agent-full-access" },
                ],
            }],
        });
        let no_opts = serde_json::Map::new();
        let full = AccessMode::FullAccess;
        assert_eq!(
            config_option_sets(&codex, None, &[], &no_opts, full),
            vec![("mode".to_owned(), json!({ "value": "agent-full-access" }))]
        );
    }

    #[test]
    fn mode_config_option_keeps_a_run_that_asks_in_the_asking_mode() {
        // agy_acp_server's mode select.
        let antigravity = |current: &str| {
            json!({
                "sessionId": "agy-1",
                "configOptions": [{
                    "id": "mode",
                    "category": "mode",
                    "type": "select",
                    "currentValue": current,
                    "options": [
                        { "value": "default" },
                        { "value": "auto_edit" },
                        { "value": "yolo" },
                    ],
                }],
            })
        };
        let mut opts = serde_json::Map::new();
        // A saved Traits pick never overrides the access mode.
        opts.insert("mode".into(), json!("yolo"));
        let sets =
            |current, access| config_option_sets(&antigravity(current), None, &[], &opts, access);
        let mode = |value: &str| vec![("mode".to_owned(), json!({ "value": value }))];
        assert_eq!(sets("default", AccessMode::FullAccess), mode("yolo"));
        for access in [AccessMode::Supervised, AccessMode::AutoAcceptEdits] {
            assert_eq!(sets("default", access), Vec::new(), "{access:?}");
            assert_eq!(sets("yolo", access), mode("default"), "{access:?}");
            assert_eq!(sets("auto_edit", access), mode("default"), "{access:?}");
        }
    }

    fn antigravity_signed_in_catalog() -> Value {
        json!({
            "configOptions": [{
                "id": "model",
                "category": "model",
                "type": "select",
                "options": [
                    {"value": "gemini-3.7-flash-high", "name": "Gemini 3.7 Flash (High)"},
                    {"value": "gemini-3.7-flash-medium", "name": "Gemini 3.7 Flash (Medium)"},
                    {"value": "gemini-3.7-flash-low", "name": "Gemini 3.7 Flash (Low)"},
                    {"value": "gemini-pro-agent", "name": "Gemini 3.1 Pro (High)"},
                    {"value": "gemini-3.1-pro-low", "name": "Gemini 3.1 Pro (Low)"},
                    {"value": "gemini-legacy", "name": "Gemini Legacy"}
                ]
            }]
        })
    }

    #[test]
    fn effort_variants_group_by_name_even_when_ids_disagree() {
        let models = models_from_session(&antigravity_signed_in_catalog(), &[]);
        let rows: Vec<(String, String, Vec<ReasoningLevel>)> = group_effort_variants(models)
            .into_iter()
            .map(|m| (m.id, m.label, m.reasoning_levels))
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    "gemini-3.7-flash".into(),
                    "Gemini 3.7 Flash".into(),
                    vec![
                        ReasoningLevel::Low,
                        ReasoningLevel::Medium,
                        ReasoningLevel::High
                    ]
                ),
                (
                    "gemini-3.1-pro".into(),
                    "Gemini 3.1 Pro".into(),
                    vec![ReasoningLevel::Low, ReasoningLevel::High]
                ),
                ("gemini-legacy".into(), "Gemini Legacy".into(), vec![]),
            ]
        );
    }

    /// agy_acp_server 1.2.1 signed in on a Cloud machine (wire capture): the
    /// Gemini 4 family beside 3.8 Flash, each in its own efforts, and the
    /// session opening on 3.8 Flash. Every family reaches the picker.
    #[test]
    fn antigravity_1_2_lists_every_gemini_4_family() {
        let names = [
            ("gemini-4-neon", "Gemini 4 Neon", &["high", "xhigh", "medium", "low"][..]),
            ("gemini-4-carbon", "Gemini 4 Carbon", &["medium", "high", "low"][..]),
            ("gemini-4-argon", "Gemini 4 Argon", &["medium", "high", "low"][..]),
            ("gemini-4-hydrogen", "Gemini 4 Hydrogen", &["high", "xhigh", "medium", "low"][..]),
            ("gemini-3.8-flash", "Gemini 3.8 Flash", &["high", "medium", "low"][..]),
        ];
        let title = |e: &str| if e == "xhigh" { "XHigh".to_owned() } else { format!("{}{}", e[..1].to_uppercase(), &e[1..]) };
        let options: Vec<Value> = names
            .iter()
            .flat_map(|(id, name, efforts)| efforts.iter().map(move |e| json!({"value": format!("{id}-{e}"), "name": format!("{name} ({})", title(e))})))
            .collect();
        let live = json!({
            "models": {
                "currentModelId": "gemini-3.8-flash-high",
                "availableModels": options.iter().map(|o| json!({"modelId": o["value"], "name": o["name"], "description": o["value"]})).collect::<Vec<_>>(),
            },
            "configOptions": [
                {"id": "model", "category": "model", "type": "select", "currentValue": "gemini-3.8-flash-high", "options": options},
                {"id": "mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default", "name": "Default"}]}
            ]
        });
        let models = models_from_session(&live, &(antigravity_spec().models)());
        let rows: Vec<(String, Vec<ReasoningLevel>)> =
            group_effort_variants(models).into_iter().map(|m| (m.id, m.reasoning_levels)).collect();
        use ReasoningLevel::{High, Low, Medium, XHigh};
        assert_eq!(
            rows,
            [
                ("gemini-4-neon".to_owned(), vec![Low, Medium, High, XHigh]),
                ("gemini-4-carbon".to_owned(), vec![Low, Medium, High]),
                ("gemini-4-argon".to_owned(), vec![Low, Medium, High]),
                ("gemini-4-hydrogen".to_owned(), vec![Low, Medium, High, XHigh]),
                ("gemini-3.8-flash".to_owned(), vec![Low, Medium, High]),
            ]
        );
        // A pick of XHigh runs that variant; one a model lacks, its strongest.
        assert_eq!(effort_variant_id(&live, "gemini-4-neon", Some(XHigh)), "gemini-4-neon-xhigh");
        assert_eq!(effort_variant_id(&live, "gemini-4-carbon", Some(XHigh)), "gemini-4-carbon-high");
    }

    /// the pinned server fetches a signed-in account's flash list
    /// dynamically, so a newer flagship than the static catalog knows about can
    /// arrive on the wire; it has to reach the picker on its own merits rather
    /// than be filtered down to the ids we happen to have curated.
    #[test]
    fn antigravity_surfaces_a_newer_flash_the_live_catalog_advertises() {
        let live = json!({
            "configOptions": [{
                "id": "model",
                "category": "model",
                "type": "select",
                "options": [
                    {"value": "gemini-3.8-flash-high", "name": "Gemini 3.8 Flash (High)"},
                    {"value": "gemini-3.8-flash-medium", "name": "Gemini 3.8 Flash (Medium)"},
                    {"value": "gemini-3.8-flash-low", "name": "Gemini 3.8 Flash (Low)"},
                    {"value": "gemini-3.7-flash-high", "name": "Gemini 3.7 Flash (High)"},
                    {"value": "gemini-3.7-flash-medium", "name": "Gemini 3.7 Flash (Medium)"},
                    {"value": "gemini-3.7-flash-low", "name": "Gemini 3.7 Flash (Low)"},
                    {"value": "gemini-pro-agent", "name": "Gemini 3.1 Pro (High)"},
                    {"value": "gemini-3.1-pro-low", "name": "Gemini 3.1 Pro (Low)"}
                ]
            }]
        });
        let models = models_from_session(&live, &(antigravity_spec().models)());
        let rows: Vec<(String, String, Vec<ReasoningLevel>)> = group_effort_variants(models)
            .into_iter()
            .map(|m| (m.id, m.label, m.reasoning_levels))
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    "gemini-3.8-flash".into(),
                    "Gemini 3.8 Flash".into(),
                    vec![
                        ReasoningLevel::Low,
                        ReasoningLevel::Medium,
                        ReasoningLevel::High
                    ]
                ),
                (
                    "gemini-3.7-flash".into(),
                    "Gemini 3.7 Flash".into(),
                    vec![
                        ReasoningLevel::Low,
                        ReasoningLevel::Medium,
                        ReasoningLevel::High
                    ]
                ),
                (
                    "gemini-3.1-pro".into(),
                    "Gemini 3.1 Pro".into(),
                    vec![ReasoningLevel::Low, ReasoningLevel::High]
                ),
            ]
        );
        assert_eq!(
            effort_variant_id(&live, "gemini-3.8-flash", Some(ReasoningLevel::Medium)),
            "gemini-3.8-flash-medium"
        );
    }

    /// the offline list is what an unreachable or signed-out server falls back
    /// to, so it stays at what the pinned archive itself bundles. a newer
    /// flash belongs here only once that pin advertises it.
    #[test]
    fn antigravity_static_fallback_stays_on_the_pinned_servers_models() {
        let fallback: Vec<(String, Vec<ReasoningLevel>)> = (antigravity_spec().models)()
            .into_iter()
            .map(|m| (m.id, m.reasoning_levels))
            .collect();
        assert_eq!(
            fallback,
            vec![
                (
                    "gemini-3.7-flash".into(),
                    vec![
                        ReasoningLevel::Low,
                        ReasoningLevel::Medium,
                        ReasoningLevel::High
                    ]
                ),
                (
                    "gemini-3.1-pro".into(),
                    vec![ReasoningLevel::Low, ReasoningLevel::High]
                ),
            ]
        );
    }

    #[test]
    fn effort_variant_id_resolves_the_advertised_id_for_each_level() {
        let catalog = antigravity_signed_in_catalog();
        let id = |model, reasoning| effort_variant_id(&catalog, model, reasoning);
        assert_eq!(
            id("gemini-3.1-pro", Some(ReasoningLevel::High)),
            "gemini-pro-agent"
        );
        assert_eq!(
            id("gemini-3.1-pro", Some(ReasoningLevel::Low)),
            "gemini-3.1-pro-low"
        );
        assert_eq!(
            id("gemini-3.1-pro", Some(ReasoningLevel::Medium)),
            "gemini-pro-agent"
        );
        assert_eq!(id("gemini-3.1-pro", None), "gemini-pro-agent");
        assert_eq!(
            id("gemini-3.7-flash", Some(ReasoningLevel::Medium)),
            "gemini-3.7-flash-medium"
        );
        assert_eq!(
            id("gemini-pro-agent", Some(ReasoningLevel::Low)),
            "gemini-pro-agent"
        );
        assert_eq!(
            id("gemini-legacy", Some(ReasoningLevel::High)),
            "gemini-legacy"
        );
        assert_eq!(id("unknown-model", None), "unknown-model");
    }

    #[test]
    fn skills_list_from_their_frontmatter_first_folder_winning() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let skill = |dir: &std::path::Path, folder: &str, text: &str| {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join("SKILL.md"), text).unwrap();
        };
        skill(
            first.path(),
            "animate",
            "---\nname: animate\ndescription: Build an animation. Use when asked to animate.\n---\n# body",
        );
        skill(
            first.path(),
            "brandkit",
            "---\nname: \"brandkit\"\ndescription: >\n  Brand boards and\n  logo systems\n---\n",
        );
        skill(
            first.path(),
            "no-name",
            "---\ndescription: missing name\n---\n",
        );
        std::fs::create_dir_all(first.path().join("empty-folder")).unwrap();
        skill(
            second.path(),
            "animate",
            "---\nname: animate\ndescription: shadowed duplicate\n---\n",
        );
        skill(
            second.path(),
            "zeta",
            "---\nname: zeta\ndescription: Last one\n---\n",
        );

        let commands = skill_commands(&[
            first.path().to_path_buf(),
            PathBuf::from("/nonexistent/skills"),
            second.path().to_path_buf(),
        ]);
        let listed: Vec<(&str, &str)> = commands
            .iter()
            .map(|c| (c.name.as_str(), c.description.as_str()))
            .collect();
        assert_eq!(
            listed,
            vec![
                ("animate", "Build an animation."),
                ("brandkit", "Brand boards and logo systems"),
                ("zeta", "Last one"),
            ]
        );
    }

    #[test]
    fn command_scan_finds_nested_advertisements() {
        let init = json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "_meta": {
                    "availableCommands": [
                        { "name": "compact", "description": "Compact the session" },
                    ],
                },
            },
        });
        let commands = scan_available_commands(&init);
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "compact");
        assert!(scan_available_commands(&json!({ "protocolVersion": 1 })).is_empty());
    }

    fn antigravity_1_5_session_response() -> Value {
        json!({
            "sessionId": "agy-150",
            "configOptions": [
                {
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "gemini-3.8-flash",
                    "options": [
                        { "value": "gemini-3.8-flash", "name": "Gemini 3.8 Flash" },
                        { "value": "gemini-4-neon", "name": "Gemini 4 Neon" },
                        { "value": "gemini-4-hydrogen", "name": "Gemini 4 Hydrogen" },
                        { "value": "gemini-4-carbon", "name": "Gemini 4 Carbon" },
                        { "value": "gemini-4-argon", "name": "Gemini 4 Argon" },
                        { "value": "gemini-3.1-pro", "name": "Gemini 3.1 Pro" }
                    ]
                },
                {
                    "id": "thinking_level",
                    "name": "Thinking Level",
                    "category": "thought_level",
                    "type": "select",
                    "currentValue": "high",
                    "options": [
                        { "value": "low", "name": "Low" },
                        { "value": "medium", "name": "Medium" },
                        { "value": "high", "name": "High" }
                    ]
                },
                {
                    "id": "mode",
                    "name": "Session Mode",
                    "category": "mode",
                    "type": "select",
                    "currentValue": "default",
                    "options": [
                        { "value": "default", "name": "Default" },
                        { "value": "auto_edit", "name": "Auto Edit" },
                        { "value": "yolo", "name": "YOLO" }
                    ]
                }
            ],
            "models": {
                "currentModelId": "gemini-3.8-flash-high",
                "availableModels": [
                    { "modelId": "gemini-3.8-flash-low", "name": "Gemini 3.8 Flash (Low)" },
                    { "modelId": "gemini-3.8-flash-medium", "name": "Gemini 3.8 Flash (Medium)" },
                    { "modelId": "gemini-3.8-flash-high", "name": "Gemini 3.8 Flash (High)" },
                    { "modelId": "gemini-4-neon-low", "name": "Gemini 4 Neon (Low)" },
                    { "modelId": "gemini-4-neon-medium", "name": "Gemini 4 Neon (Medium)" },
                    { "modelId": "gemini-4-neon-high", "name": "Gemini 4 Neon (High)" },
                    { "modelId": "gemini-4-neon-xhigh", "name": "Gemini 4 Neon (Extra High)" },
                    { "modelId": "gemini-4-hydrogen-low", "name": "Gemini 4 Hydrogen (Low)" },
                    { "modelId": "gemini-4-hydrogen-medium", "name": "Gemini 4 Hydrogen (Medium)" },
                    { "modelId": "gemini-4-hydrogen-high", "name": "Gemini 4 Hydrogen (High)" },
                    { "modelId": "gemini-4-hydrogen-xhigh", "name": "Gemini 4 Hydrogen (Extra High)" },
                    { "modelId": "gemini-4-carbon-low", "name": "Gemini 4 Carbon (Low)" },
                    { "modelId": "gemini-4-carbon-medium", "name": "Gemini 4 Carbon (Medium)" },
                    { "modelId": "gemini-4-carbon-high", "name": "Gemini 4 Carbon (High)" },
                    { "modelId": "gemini-4-argon-low", "name": "Gemini 4 Argon (Low)" },
                    { "modelId": "gemini-4-argon-medium", "name": "Gemini 4 Argon (Medium)" },
                    { "modelId": "gemini-4-argon-high", "name": "Gemini 4 Argon (High)" },
                    { "modelId": "gemini-pro-agent", "name": "Gemini 3.1 Pro (High)" },
                    { "modelId": "gemini-3.1-pro-low", "name": "Gemini 3.1 Pro (Low)" }
                ]
            }
        })
    }

    #[test]
    fn antigravity_1_5_discovers_per_model_effort_levels_from_available_models() {
        let models = models_from_session_wire(&antigravity_1_5_session_response(), &[]);
        let levels = |id: &str| {
            models
                .iter()
                .find(|m| m.id == id)
                .unwrap_or_else(|| panic!("missing model {id}: {models:?}"))
                .reasoning_levels
                .clone()
        };
        assert_eq!(
            levels("gemini-4-neon"),
            vec![
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High,
                ReasoningLevel::XHigh,
            ]
        );
        assert_eq!(
            levels("gemini-4-hydrogen"),
            vec![
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High,
                ReasoningLevel::XHigh,
            ]
        );
        for id in ["gemini-3.8-flash", "gemini-4-carbon", "gemini-4-argon"] {
            assert_eq!(
                levels(id),
                vec![
                    ReasoningLevel::Low,
                    ReasoningLevel::Medium,
                    ReasoningLevel::High,
                ],
                "unexpected levels for {id}"
            );
        }
        assert_eq!(
            levels("gemini-3.1-pro"),
            vec![ReasoningLevel::Low, ReasoningLevel::High]
        );
    }

    #[test]
    fn antigravity_1_5_maps_legacy_variant_ids_and_infers_effort() {
        let session = antigravity_1_5_session_response();
        assert_eq!(
            resolve_effort_model(&session, "gemini-4-neon-xhigh", None),
            ("gemini-4-neon".into(), Some(ReasoningLevel::XHigh))
        );
        assert_eq!(
            resolve_effort_model(&session, "gemini-4-neon-xhigh", Some(ReasoningLevel::Low)),
            ("gemini-4-neon".into(), Some(ReasoningLevel::Low))
        );
        assert_eq!(
            resolve_effort_model(&session, "gemini-pro-agent", None),
            ("gemini-3.1-pro".into(), Some(ReasoningLevel::High))
        );
        assert_eq!(
            resolve_effort_model(&session, "gemini-4-neon", Some(ReasoningLevel::XHigh)),
            ("gemini-4-neon".into(), Some(ReasoningLevel::XHigh))
        );
        let (unknown, level) = resolve_effort_model(&session, "unknown-model", None);
        assert_eq!(unknown, "unknown-model");
        assert_eq!(level, None);
        assert!(
            validate_config_model_selection(&session, Some(&unknown), &Default::default()).is_err()
        );
    }

    #[test]
    fn antigravity_session_unrestorable_matches_corrupt_trajectory_db_but_keeps_transient_errors() {
        for corrupt in [
            "session/resume failed (code -32603): failed to setup trajectory: file is not a database",
            "session/resume failed (code -32603): failed to load/create db trajectory",
            "session/load failed (code -32603): doneCh for checkpoint never closed",
            "session/resume failed (code -32603): sqlite3: database disk image is malformed",
            "session/resume failed (code -32603): malformed database schema (steps)",
            "session/resume failed (code -32603): failed to load trajectory from store",
        ] {
            assert!(
                session_unrestorable(HarnessId::Antigravity, &HarnessError::Protocol(corrupt.into())),
                "expected unrestorable: {corrupt}"
            );
        }
        for retryable in [
            "session/resume failed (code -32000): Authentication required",
            "session/resume timed out after 30s",
            "session/resume failed (code -32603): connection reset by peer",
            "session/resume failed (code -32603): MCP server failed to start",
        ] {
            assert!(
                !session_unrestorable(
                    HarnessId::Antigravity,
                    &HarnessError::Protocol(retryable.into())
                ),
                "expected retryable: {retryable}"
            );
        }
        assert!(!session_unrestorable(
            HarnessId::Antigravity,
            &HarnessError::Io(std::io::Error::other("broken pipe"))
        ));
        let load_hint = HarnessError::Protocol(
            "session/resume: Failed to read session abc; retry, or load it with session/load (code -32603)"
                .into(),
        );
        assert!(resume_suggests_load(HarnessId::Antigravity, &load_hint));
        assert!(!resume_suggests_load(HarnessId::Grok, &load_hint));
        assert!(!resume_suggests_load(
            HarnessId::Antigravity,
            &HarnessError::Protocol("session/resume: connection reset by peer".into()),
        ));
    }

    #[test]
    fn antigravity_synthetic_cancel_chunk_detection() {
        let cancel = AgentEvent::TextDelta {
            text: "The request was cancelled by the client.\n".into(),
        };
        let real = AgentEvent::TextDelta {
            text: "Here is the answer.".into(),
        };
        assert!(is_synthetic_cancel_chunk(HarnessId::Antigravity, &cancel));
        assert!(!is_synthetic_cancel_chunk(HarnessId::Antigravity, &real));
        assert!(!is_synthetic_cancel_chunk(HarnessId::Grok, &cancel));
        assert!(!is_synthetic_cancel_chunk(HarnessId::Devin, &cancel));
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn setup_retains_bounded_session_metadata_before_response() {
    let mut child = Command::new(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-robust-acp.py"),
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .kill_on_drop(true)
    .spawn()
    .unwrap();
    let (client, mut incoming) =
        RpcClient::new(child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        request_draining(
            &client,
            &mut incoming,
            AccessMode::FullAccess,
            "session/new",
            json!({}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result["availableCommands"][0]["name"], "early");
    assert_eq!(result["configOptions"], json!([]));
    assert_eq!(result["modes"]["currentModeId"], "plan");
    child.kill().await.unwrap();
}

#[cfg(all(test, unix))]
#[test]
fn explicit_program_launches_do_not_get_archive_scratch_roots() {
    let harness = AcpHarness::antigravity().with_executable(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-antigravity-acp.sh"),
    );
    assert!(harness.adapter_scratch().unwrap().is_none());
}

#[cfg(test)]
mod mcp_injection_tests {
    use super::*;

    #[test]
    fn acp_mcp_servers_spell_env_as_name_value_pairs_and_default_empty() {
        assert!(acp_mcp_servers(None).is_empty());
        let mcp = zeron_proto::McpServer {
            name: "zeron".into(),
            command: "/opt/zeron/zeron".into(),
            args: vec!["mcp".into()],
            env: [("ZERON_IPC_PORT".to_owned(), "27654".to_owned())]
                .into_iter()
                .collect(),
            http: None,
        };
        let servers = acp_mcp_servers(Some(&mcp));
        assert_eq!(
            servers,
            vec![json!({
                "name": "zeron",
                "command": "/opt/zeron/zeron",
                "args": ["mcp"],
                "env": [{ "name": "ZERON_IPC_PORT", "value": "27654" }],
            })]
        );
    }
    #[test]
    fn acp_session_mcp_servers_list_plugin_servers_after_zeron() {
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
            args: vec![],
            env: [("FOCUS".to_owned(), "1".to_owned())].into_iter().collect(),
            http: None,
        };
        let servers = acp_session_mcp_servers(Some(&zeron), std::slice::from_ref(&extra), false);
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0]["name"], "zeron");
        assert_eq!(
            servers[1],
            json!({
                "name": "plugin-focus",
                "command": "/data/plugins/.loaded/focus/0123/bin/server",
                "args": [],
                "env": [{ "name": "FOCUS", "value": "1" }],
            })
        );
        assert_eq!(acp_session_mcp_servers(None, &[extra], false).len(), 1);
    }

    /// An agent that takes HTTP servers gets the engine's endpoint for
    /// Zeron's own (no process); one that doesn't gets the stdio proxy.
    #[test]
    fn zeron_s_server_is_http_only_where_the_agent_takes_it() {
        let zeron = zeron_proto::McpServer {
            name: "zeron".into(),
            command: "/opt/zeron/zeron-engine".into(),
            args: vec!["mcp-proxy".into()],
            env: [("ZERON_MCP_TOKEN".to_owned(), "t".to_owned())].into_iter().collect(),
            http: Some(zeron_proto::McpHttp {
                url: "http://127.0.0.1:4321/mcp".into(),
                headers: [("Authorization".to_owned(), "Bearer t".to_owned())]
                    .into_iter()
                    .collect(),
            }),
        };
        let http = acp_session_mcp_servers(Some(&zeron), &[], true);
        assert_eq!(http[0]["type"], "http");
        assert_eq!(http[0]["url"], "http://127.0.0.1:4321/mcp");
        assert_eq!(http[0]["headers"], json!([{ "name": "Authorization", "value": "Bearer t" }]));
        let stdio = acp_session_mcp_servers(Some(&zeron), &[], false);
        assert_eq!(stdio[0]["command"], "/opt/zeron/zeron-engine");
        assert_eq!(stdio[0]["args"], json!(["mcp-proxy"]));
        assert!(stdio[0].get("type").is_none());
        let init = json!({ "agentCapabilities": { "mcpCapabilities": { "http": true } } });
        assert!(takes_http_mcp(&init));
        assert!(!takes_http_mcp(&json!({ "agentCapabilities": {} })));
    }

    #[test]
    fn only_genuine_turn_progress_events_acknowledge_prompt_instructions() {
        assert!(is_turn_progress_event(&AgentEvent::TextDelta {
            text: "hi".into(),
        }));
        assert!(is_turn_progress_event(&AgentEvent::ReasoningDelta {
            text: "thinking".into(),
        }));
        assert!(is_turn_progress_event(&AgentEvent::ToolCall {
            id: "t1".into(),
            call: zeron_proto::ToolCall::Exec {
                command: "ls".into(),
            },
        }));
        assert!(is_turn_progress_event(&AgentEvent::ToolResult {
            id: "t1".into(),
            output: Some("ok".into()),
            is_error: false,
            exit_code: Some(0),
            diff: None,
            preview_paths: Vec::new(),
            image_payloads: Vec::new(),
        }));
        // Empty deltas and non-progress events must NOT acknowledge.
        assert!(!is_turn_progress_event(&AgentEvent::TextDelta {
            text: String::new(),
        }));
        assert!(!is_turn_progress_event(&AgentEvent::ReasoningDelta {
            text: String::new(),
        }));
        assert!(!is_turn_progress_event(&AgentEvent::AssistantMessageCompleted {
            assistant_message_id: "m1".into(),
        }));
    }
}

/// True only when an emitted [`AgentEvent`] represents genuine active-turn
/// execution progress (non-empty text/reasoning or tool execution), so empty
/// or boilerplate session notifications never prematurely acknowledge prompt
/// instructions.
fn is_turn_progress_event(ev: &AgentEvent) -> bool {
    match ev {
        AgentEvent::TextDelta { text } | AgentEvent::ReasoningDelta { text } => !text.is_empty(),
        AgentEvent::ToolCall { .. } | AgentEvent::ToolResult { .. } => true,
        _ => false,
    }
}
