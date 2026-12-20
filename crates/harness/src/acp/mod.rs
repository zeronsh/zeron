mod antigravity_eligibility;
mod antigravity_paths;
mod ccpa_thoughts;
mod devin_models;
mod hermes_names;
const HERMES_NAMING_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
pub(crate) mod normalize;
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
use normalize::{map_update_with_kinds, parse_commands, preferred_allow_option};
use subagent::SubagentTracker;
use subagent_devin::DevinTracker;

const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_MODEL_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(10);
const ANTIGRAVITY_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(90);
const CONTROL_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const SESSION_LOAD_TIMEOUT: Duration = Duration::from_secs(90);
const DEFAULT_STOP_TIMEOUT: Duration = Duration::from_secs(12);

struct AcpAgentSpec {
    id: HarnessId,
    display_name: &'static str,
    executable: &'static str,
    env_override: &'static str,
    args: &'static [&'static str],
    npm_package: Option<&'static str>,
    archive: Option<crate::archive_install::ArchivePin>,
    extra_paths: fn() -> Vec<PathBuf>,
    cli_executable: &'static str,
    cli_extra_paths: fn() -> Vec<PathBuf>,
    install_hint: &'static str,
    models: fn() -> Vec<Model>,
    steering_mode: SteeringMode,
    reasoning_levels: &'static [ReasoningLevel],
    prompt_transform: fn(Option<ReasoningLevel>, &str) -> String,
    effort_values: fn(Option<ReasoningLevel>, Option<&str>) -> Vec<&'static str>,
    ladder_extras: &'static [ReasoningLevel],
    prompt_complete_extension: bool,
    prompt_stall: Option<Duration>,
    stall_hint: &'static str,
    effort_in_model_id: bool,
    auth_method: Option<&'static str>,
    skill_dirs: fn() -> Vec<PathBuf>,
    hidden_commands: &'static [&'static str],
    drops_unstarted_cancelled_prompt: bool,
    access_modes: &'static [AccessMode],
}

const FULL_ACCESS_ONLY: &[AccessMode] = &[AccessMode::FullAccess];

fn identity_transform(_reasoning: Option<ReasoningLevel>, text: &str) -> String {
    text.to_owned()
}

pub(crate) fn find_on_paths(exe: &str, extra: Vec<PathBuf>) -> Option<PathBuf> {
    crate::executable::find_on_paths(exe, extra)
}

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
        ReasoningLevel::Ultra
        | ReasoningLevel::Persistent
        | ReasoningLevel::Ultracode
        | ReasoningLevel::Ultrathink => {
            vec!["ultra", "max", "high"]
        }
    }
}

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

fn exits_on_stdin_eof(id: HarnessId) -> bool {
    !matches!(id, HarnessId::Grok | HarnessId::Hermes)
}

fn grok_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Grok,
        display_name: "Grok",
        executable: "grok",
        env_override: "GROK_EXECUTABLE",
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
        steering_mode: SteeringMode::StepBoundary,
        reasoning_levels: &[
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
        ],
        prompt_transform: identity_transform,
        effort_values: default_effort_values,
        ladder_extras: &[],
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
        access_modes: &[AccessMode::Auto, AccessMode::FullAccess],
    }
}

fn devin_install_paths() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = crate::executable::home_dir() {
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
        steering_mode: SteeringMode::StepBoundary,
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
        access_modes: FULL_ACCESS_ONLY,
    }
}

fn registry_spec(agent: zeron_proto::RegistryAgent, name: &str) -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Registry(agent),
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
        steering_mode: SteeringMode::TurnBoundary,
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
        access_modes: FULL_ACCESS_ONLY,
    }
}

fn antigravity_archive() -> Option<crate::archive_install::ArchivePin> {
    let (url, entry, sha512) = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.24-5270640559783936/darwin-arm/cli_mac_arm64.tar.gz",
            "antigravity",
            "5cb17fd5932e686d715b87eb4a5b901d8d23a3350aad73210f4e1ec8efdce9058a0d2401084598eecfea6bd074b0efac2c5ae874a56ea3552d4af96091197e28",
        )
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.24-5270640559783936/darwin-x64/cli_mac_x64.tar.gz",
            "antigravity",
            "144b130be74edece35dea9d2fc08acfcd23094303b1eacb975e33af3abd95a2faafdc4069db358ff5a5a9d9226e8aaec62dc0d37e8b5887f956872563fddb3b4",
        )
    } else if cfg!(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_env = "musl"
    )) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.24-5270640559783936/linux-x64-musl/cli_linux_x64_musl.tar.gz",
            "antigravity",
            "d9e82be2b396e938571f02a44bc246b6ba0ac78a1ed82ee92ff9df103a9b0952f85bf3a7b21cfa98596d7ca79810c6508e92c3ff526464e25d2df92175965ecd",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.24-5270640559783936/linux-x64/cli_linux_x64.tar.gz",
            "antigravity",
            "00366289579d1e30e65a8b98ffff59ede938f3c2faf0b216701e2c78f0e9b71406026a93fced86aec98746e52f4c509cf7f5a2a96831d0441de1f34da1e20fe4",
        )
    } else if cfg!(all(
        target_os = "linux",
        target_arch = "aarch64",
        target_env = "musl"
    )) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.24-5270640559783936/linux-arm-musl/cli_linux_arm64_musl.tar.gz",
            "antigravity",
            "c67ba1b47c889d766116e95446e8d063ea57570d2dc3c10c157116ba3e306fefb939ae09c68efe62f93fd55cd50f61b23306607ceaa7326e43d2e61717679124",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.24-5270640559783936/linux-arm/cli_linux_arm64.tar.gz",
            "antigravity",
            "5349ccec3d7bafc36cbdd06237a190717c24df57288cbcc26636fec4b9d2f366ff7337cc1c64c50e028ad251de2a48e1b83baaa0682fba7921e5e3149936186c",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.24-5270640559783936/windows-x64/cli_windows_x64.exe",
            "antigravity.exe",
            "44165c2727647fdbb726cfc9198e34b96cde4d0c710f5300c5561cb357525432c864b07938cc4e08808fd91ebf98da1d4f223364de44c819b90481f4b8210ff9",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.24-5270640559783936/windows-arm/cli_windows_arm64.exe",
            "antigravity.exe",
            "2e688c387408e52818d8a9f73042f985ec564491aad7842096a59d746d1c8ee3928a5c3ba051bdc10b1abb43a3f9121d52609cf481b3f924ab69320a23fff816",
        )
    } else {
        return None;
    };
    Some(crate::archive_install::ArchivePin {
        name: "antigravity-acp",
        version: "1.5.24",
        url,
        entry,
        sha512,
    })
}

fn antigravity_legacy_1_5_15_archive() -> Option<crate::archive_install::ArchivePin> {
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

pub const ANTIGRAVITY_MANIFEST_BASE_URL: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";

const ANTIGRAVITY_SIGNED_MARKER: &str = "google-code-signature";

const ANTIGRAVITY_SHA512_MARKER_PREFIX: &str = "manifest-sha512:";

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

fn trusted_antigravity_installs() -> Vec<(semver::Version, PathBuf)> {
    let pins: Vec<_> = [
        antigravity_archive(),
        antigravity_legacy_1_5_15_archive(),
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

pub fn is_managed_antigravity_server(executable: &Path) -> bool {
    newest_antigravity_install().is_some_and(|(_, entry)| entry == executable)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityRelease {
    pub version: String,
    archive_url: Option<String>,
    sha512: Option<String>,
}

impl AntigravityRelease {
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

pub fn antigravity_build_version(output: &str) -> Option<String> {
    if let Some(version) = output
        .lines()
        .find_map(|line| line.trim().strip_prefix("Build label: "))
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

pub fn can_install(harness: HarnessId) -> bool {
    harness == HarnessId::Antigravity && antigravity_manifest_target().is_some()
}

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

pub(crate) fn antigravity_skill_dirs() -> Vec<PathBuf> {
    antigravity_paths::home()
        .map(|home| {
            vec![
                home.join("skills"),
                home.join("config").join("skills"),
                home.join("antigravity-cli").join("skills"),
            ]
        })
        .unwrap_or_default()
}

const ANTIGRAVITY_AUTH_ALIASES: &[(&str, &str)] = &[("vertex-ai", "agent-platform")];

struct ConfiguredAuthMethod {
    configured: String,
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

pub fn antigravity_home() -> Result<PathBuf, HarnessError> {
    antigravity_paths::home()
}

fn signs_in_to(env: &[(String, std::ffi::OsString)], live: Option<&Path>) -> Option<PathBuf> {
    env.iter()
        .rev()
        .find(|(key, _)| key == "GEMINI_HOME")
        .filter(|(_, home)| !home.is_empty())
        .and_then(|(_, home)| {
            antigravity_paths::resolve_override(Some(home.as_os_str()))
                .ok()
                .or_else(|| Some(PathBuf::from(home)))
        })
        .or_else(|| live.map(Path::to_path_buf))
}

fn resolve_antigravity_home(
    run_env: &std::collections::BTreeMap<String, String>,
) -> Result<PathBuf, HarnessError> {
    let override_home = run_env
        .get("GEMINI_HOME")
        .filter(|v| !v.is_empty())
        .map(std::ffi::OsStr::new);
    antigravity_paths::resolve_override(override_home)
}

pub const ANTIGRAVITY_SSH_FILE_STORAGE_VALUE: &str = "127.0.0.1 0 127.0.0.1 0";

pub const ANTIGRAVITY_FORCE_FILE_TOKEN_STORAGE_ENV: &str = "AGY_CLI_FORCE_FILE_TOKEN_STORAGE";

pub fn antigravity_oauth_token_file(home: &Path) -> PathBuf {
    home.join("antigravity-acp").join("antigravity-oauth-token")
}

pub fn antigravity_token_file(home: &Path) -> PathBuf {
    home.join("antigravity-acp").join("acp_token.json")
}

fn json_has_nonempty_str(value: &Value, pointer: &str) -> bool {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
}

fn json_has_valid_access_token(value: &Value, pointer: &str) -> bool {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty() && s != "expired")
}

pub fn parse_antigravity_expiry(raw: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Some(dt.with_timezone(&chrono::Utc));
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(naive.and_utc());
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S") {
        return Some(naive.and_utc());
    }
    None
}

fn json_expiry_is_elapsed(value: &Value, pointer: &str) -> bool {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .and_then(parse_antigravity_expiry)
        .is_some_and(|expiry| expiry <= chrono::Utc::now())
}

fn antigravity_unified_token_doc_usable(doc: &Value) -> bool {
    if json_has_nonempty_str(doc, "/token/refresh_token") {
        return true;
    }
    json_has_valid_access_token(doc, "/token/access_token")
        && !json_expiry_is_elapsed(doc, "/token/expiry")
}

fn antigravity_legacy_token_doc_usable(token: &Value) -> bool {
    if json_has_nonempty_str(token, "/refresh_token") {
        return true;
    }
    (json_has_valid_access_token(token, "/token")
        || json_has_valid_access_token(token, "/access_token"))
        && !json_expiry_is_elapsed(token, "/expiry")
}

fn canonical_lock_key(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut missing = Vec::new();
    let mut cur = path;
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            missing.push(name.to_os_string());
        }
        if let Ok(mut canon) = std::fs::canonicalize(parent) {
            for part in missing.into_iter().rev() {
                canon.push(part);
            }
            return canon;
        }
        cur = parent;
    }
    path.to_path_buf()
}

pub fn with_antigravity_token_lock<R>(
    home: &Path,
    f: impl FnOnce() -> R,
) -> std::io::Result<R> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};

    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let dir = home.join("antigravity-acp");
    std::fs::create_dir_all(&dir)?;

    let canonical = canonical_lock_key(&dir);
    let mem_lock = {
        let mut map = LOCKS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(
            map.entry(canonical)
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    };
    let _mem_guard = mem_lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let lock_path = dir.join(".token.lock");
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(&lock_path)?;
    file.lock()?;
    let _file_guard = file;

    Ok(f())
}

pub fn antigravity_reads_unified_token_file(home: &Path) -> bool {
    std::fs::read(antigravity_oauth_token_file(home))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|doc| antigravity_unified_token_doc_usable(&doc))
}

pub fn antigravity_reads_legacy_token_file(home: &Path) -> bool {
    std::fs::read(antigravity_token_file(home))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|token| antigravity_legacy_token_doc_usable(&token))
}

pub fn antigravity_reads_token_file(home: &Path) -> bool {
    antigravity_reads_unified_token_file(home) || antigravity_reads_legacy_token_file(home)
}

fn ensure_antigravity_oauth_token_locked(home: &Path) {
    if antigravity_reads_unified_token_file(home) {
        return;
    }
    let dest = antigravity_oauth_token_file(home);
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

pub fn ensure_antigravity_oauth_token(home: &Path) -> std::io::Result<()> {
    with_antigravity_token_lock(home, || ensure_antigravity_oauth_token_locked(home))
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

pub fn antigravity_saved_auth_method(home: &Path) -> Option<String> {
    configured_auth_method_in(&home.join("antigravity-acp").join("settings.json"))
        .ok()
        .flatten()
        .map(|method| method.canonical)
}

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
    let Some(home) = resolve_antigravity_home(run_env).ok() else {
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

fn first_sentence(text: &str) -> String {
    let text = text.trim();
    match text.find(". ") {
        Some(end) => text[..=end].to_owned(),
        None => text.to_owned(),
    }
}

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
        steering_mode: SteeringMode::StepBoundary,
        reasoning_levels: &[],
        prompt_transform: identity_transform,
        effort_values: default_effort_values,
        ladder_extras: &[],
        prompt_complete_extension: false,
        prompt_stall: Some(Duration::from_secs(330)),
        stall_hint: "Antigravity stopped responding. Send your message again to resume.",
        effort_in_model_id: true,
        auth_method: Some("oauth-personal"),
        skill_dirs: antigravity_skill_dirs,
        hidden_commands: &[],
        drops_unstarted_cancelled_prompt: false,
        access_modes: &AccessMode::WITH_AUTO,
    }
}

const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(330);
const SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default)]
pub struct SignInOptions {
    pub browser: Option<PathBuf>,
    pub method: Option<String>,
    pub env: Vec<(String, std::ffi::OsString)>,
    pub url_filter: Option<fn(&str) -> bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInProgress {
    OpenBrowser(String),
    Output(String),
}

pub const NEEDS_TERMINAL: &str = "needs a terminal: ";

#[derive(Debug, Clone, PartialEq, Eq)]
enum AuthMethod {
    Agent(String),
    Terminal {
        command: Option<String>,
        args: Vec<String>,
        env: Vec<(String, String)>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistrySignIn {
    pub signed_in: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub can_sign_out: bool,
    pub methods: Vec<AuthMethodInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthMethodInfo {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub kind: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vars: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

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

fn still_signed_out(error: &HarnessError) -> bool {
    let text = error.to_string().to_ascii_lowercase();
    text.contains("-32000")
        || text.contains("auth_required")
        || text.contains("authentication required")
        || text.contains("not logged in")
        || text.contains("please log in")
}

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

pub struct AcpHarness {
    spec: AcpAgentSpec,
    executable: Option<PathBuf>,
    sessions_root: Option<PathBuf>,
    interrupt_grace: Duration,
    kill_grace: Duration,
    handshake_timeout: Duration,
    stop_timeout: Duration,
    session_load_timeout: Duration,
    model_discovery_timeout: Duration,
    commands: tokio::sync::OnceCell<Vec<SlashCommand>>,
    models_cache: crate::catalog::Catalog,
    workspace_commands: crate::skills::CommandDiscovery,
    devin_models: std::sync::Arc<devin_models::Catalog>,
    warm: std::sync::Mutex<std::collections::HashMap<String, WarmAgent>>,
}

struct WarmAgent {
    cwd: String,
    mcp: Option<zeron_proto::McpServer>,
    env: std::collections::BTreeMap<String, String>,
    access: Option<AccessMode>,
    spawned: Spawned,
}

pub struct AntigravityPasteLogin {
    child: crate::process::Child,
    stdin: Option<ChildStdin>,
    url: String,
    stderr_tail: crate::StderrTail,
    kill_grace: Duration,
}

impl AntigravityPasteLogin {
    pub fn url(&self) -> &str {
        &self.url
    }

    pub async fn complete(mut self, code: &str) -> Result<(), HarnessError> {
        use tokio::io::AsyncWriteExt;
        let trimmed = code.trim();
        if trimmed.is_empty() {
            self.cancel().await;
            return Err(HarnessError::Protocol("authorization code is empty".into()));
        }
        if let Some(mut stdin) = self.stdin.take() {
            stdin
                .write_all(format!("{trimmed}\n").as_bytes())
                .await
                .map_err(|e| {
                    HarnessError::Protocol(format!("failed sending authorization code to Antigravity: {e}"))
                })?;
            let _ = stdin.flush().await;
            drop(stdin);
        }
        let status = match tokio::time::timeout(Duration::from_secs(60), self.child.wait()).await {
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
        };
        if status.success() {
            Ok(())
        } else {
            let detail = match self.stderr_tail.snapshot() {
                Some(tail) if !tail.is_empty() => crate::redact::redact_output(&tail),
                _ => format!("exit status {status}"),
            };
            Err(HarnessError::Protocol(format!(
                "Antigravity sign-in failed: {detail}"
            )))
        }
    }

    pub async fn cancel(mut self) {
        drop(self.stdin.take());
        shutdown_child(&mut self.child, self.kill_grace).await;
    }
}

struct ChildGuards {
    _scratch: Option<ScratchDir>,
    thoughts_proxy: Option<ccpa_thoughts::ThoughtsProxy>,
    unified_antigravity_cli: bool,
}

type Spawned = (ChildGuards, Child, crate::StderrTail, CancellationToken);

fn lock_warm<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

async fn retire_warm(warm: WarmAgent, kill_grace: Duration) {
    let (guards, mut child, _, _) = warm.spawned;
    drop(child.stdin.take());
    child.shutdown(kill_grace).await;
    drop(guards);
}

fn spawn_retire(warm: WarmAgent, kill_grace: Duration) {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            handle.spawn(retire_warm(warm, kill_grace));
        }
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

    fn access_for(&self, request: &RunRequest) -> Option<AccessMode> {
        if request.auto_approve {
            Some(AccessMode::FullAccess)
        } else {
            request.access.honored_by(self.spec.access_modes)
        }
    }

    pub fn devin() -> Self {
        Self::with_spec(devin_spec())
    }

    pub fn grok() -> Self {
        Self::with_spec(grok_spec())
    }

    pub fn fx() -> Self {
        Self::with_spec(fx_spec())
    }

    pub fn hermes() -> Self {
        Self::with_spec(hermes_spec())
    }

    pub fn registry(agent: zeron_proto::RegistryAgent, name: &str) -> Self {
        Self::with_spec(registry_spec(agent, name))
    }

    pub fn antigravity() -> Self {
        Self::with_spec(antigravity_spec())
            .with_model_discovery_timeout(ANTIGRAVITY_DISCOVERY_TIMEOUT)
    }

    pub fn uses_unified_antigravity_cli(&self) -> bool {
        self.spec.id == HarnessId::Antigravity
            && self
                .executable_path()
                .is_some_and(|path| is_unified_antigravity_cli(&path))
    }

    pub async fn start_antigravity_paste_login(
        &self,
        gemini_home: &Path,
    ) -> Result<AntigravityPasteLogin, HarnessError> {
        let (exe, _) = self.resolve_program(false).await?;
        let effective_home =
            antigravity_paths::resolve_override(Some(gemini_home.as_os_str()))
                .unwrap_or_else(|_| gemini_home.to_path_buf());
        let mut cmd = Command::new(&exe);
        cmd.args(["acp", "--login", "--disable-telemetry"]);
        crate::compose_child_path(&mut cmd, &exe);
        self.configure_adapter_environment(&mut cmd, &exe);
        if let Some(home) = crate::executable::home_dir() {
            cmd.current_dir(home);
        }
        self.configure_antigravity_cli(&mut cmd, &exe, &effective_home, None, true)
            .await?;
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
        let stderr_tail = crate::StderrTail::default();
        let (url_tx, mut url_rx) = mpsc::channel::<String>(4);

        let spawn_reader = |reader: Option<Box<dyn tokio::io::AsyncRead + Unpin + Send>>,
                            tx: mpsc::Sender<String>,
                            tail: Option<crate::StderrTail>| {
            if let Some(stream) = reader {
                tokio::spawn(async move {
                    let mut lines = crate::lossy_lines::lossy_lines(stream);
                    while let Ok(Some(line)) = lines.next_line().await {
                        if let Some(t) = &tail {
                            t.push(&line);
                        }
                        if let Some(url) = sign_in_url(&line) {
                            let _ = tx.try_send(url);
                        }
                    }
                    if let Some(t) = &tail {
                        t.close();
                    }
                });
            }
        };
        spawn_reader(
            stdout.map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
            url_tx.clone(),
            None,
        );
        spawn_reader(
            stderr.map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
            url_tx,
            Some(stderr_tail.clone()),
        );

        let url = match tokio::time::timeout(Duration::from_secs(30), url_rx.recv()).await {
            Ok(Some(url)) => url,
            Ok(None) => {
                shutdown_child(&mut child, self.kill_grace).await;
                let detail = match stderr_tail.snapshot() {
                    Some(tail) if !tail.is_empty() => crate::redact::redact_output(&tail),
                    _ => "Antigravity exited before printing a sign-in URL".to_owned(),
                };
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
            stderr_tail,
            kill_grace: self.kill_grace,
        })
    }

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
        env.insert(
            "SSH_CONNECTION".into(),
            ANTIGRAVITY_SSH_FILE_STORAGE_VALUE.into(),
        );
        env.insert(ANTIGRAVITY_FORCE_FILE_TOKEN_STORAGE_ENV.into(), "1".into());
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

    pub async fn sign_out(&self) -> Result<(), HarnessError> {
        let home = crate::executable::home_dir().map(|p| p.to_string_lossy().into_owned());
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
        let flow = unless_sign_in_prompted(flow, &sign_in_prompted, self.spec.display_name);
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
        let effective_gemini_home = (self.spec.id == HarnessId::Antigravity)
            .then(|| signs_in_to(&env, gemini_home.as_deref()))
            .flatten();
        let configured_method = effective_gemini_home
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
        let user_home = crate::executable::home_dir();
        if let Some(home) = &user_home {
            cmd.current_dir(home);
        }
        if let Some(home) = &effective_gemini_home {
            self.configure_antigravity_cli(&mut cmd, &exe, home, None, false)
                .await?;
        }
        self.registry_environment(&mut cmd);
        if let Some(browser) = browser {
            cmd.env("BROWSER", browser);
        }
        for (key, value) in env {
            if key == "GEMINI_HOME"
                && let Some(home) = &effective_gemini_home
            {
                cmd.env(key, home);
            } else {
                cmd.env(key, value);
            }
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
            crate::executable::spawn_error(e, user_home.as_deref(), || {
                crate::executable::binary_hint(&exe)
            })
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
        params["clientCapabilities"]["auth"] = json!({ "terminal": true });
        params["clientCapabilities"]["_meta"]["terminal-auth"] = json!(true);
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
                                _ => Ok(()),
                            }
                        }
                        Err(error) => Err(error),
                    };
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

    pub fn with_executable(mut self, path: impl Into<PathBuf>) -> Self {
        self.executable = Some(path.into());
        self
    }

    #[doc(hidden)]
    pub fn with_sessions_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.sessions_root = Some(root.into());
        self
    }

    pub fn with_graces(mut self, interrupt_grace: Duration, kill_grace: Duration) -> Self {
        self.interrupt_grace = interrupt_grace;
        self.kill_grace = kill_grace;
        self
    }

    pub fn with_handshake_timeout(mut self, timeout: Duration) -> Self {
        self.handshake_timeout = timeout;
        self
    }

    #[doc(hidden)]
    pub fn with_stop_timeout(mut self, timeout: Duration) -> Self {
        self.stop_timeout = timeout;
        self
    }

    #[doc(hidden)]
    pub fn with_session_load_timeout(mut self, timeout: Duration) -> Self {
        self.session_load_timeout = timeout;
        self
    }

    #[doc(hidden)]
    pub fn with_model_discovery_timeout(mut self, timeout: Duration) -> Self {
        self.model_discovery_timeout = timeout;
        self
    }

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

    pub async fn cli_command(&self, args: &[&str]) -> Result<Command, HarnessError> {
        let (exe, mut launch_args) = self.resolve_program(false).await?;
        let spec_args: Vec<String> = self.spec.args.iter().map(|a| a.to_string()).collect();
        let server_args = self.antigravity_launch_args(&exe, &spec_args);
        if launch_args.ends_with(&server_args) {
            launch_args.truncate(launch_args.len() - server_args.len());
        } else {
            let prefix = launch_args.len().saturating_sub(self.spec.args.len());
            launch_args.truncate(prefix);
        }
        let mut cmd = Command::new(&exe);
        cmd.args(launch_args).args(args);
        crate::compose_child_path(&mut cmd, &exe);
        Ok(cmd)
    }

    async fn configure_antigravity_cli(
        &self,
        cmd: &mut Command,
        exe: &Path,
        effective_home: &Path,
        access: Option<AccessMode>,
        force_file_storage: bool,
    ) -> Result<(), HarnessError> {
        if is_unified_antigravity_cli(exe) {
            let home_for_lock = effective_home.to_path_buf();
            let reads_token_file = tokio::task::spawn_blocking(move || {
                with_antigravity_token_lock(&home_for_lock, || {
                    ensure_antigravity_oauth_token_locked(&home_for_lock);
                    antigravity_reads_unified_token_file(&home_for_lock)
                })
            })
            .await
            .map_err(|err| {
                HarnessError::Protocol(format!("antigravity token preparation failed: {err}"))
            })??;
            cmd.arg("--gemini-dir")
                .arg(effective_home)
                .args(["--app-data-dir", "antigravity-acp"]);
            if access == Some(AccessMode::FullAccess) {
                cmd.arg("--dangerously-skip-permissions");
            }
            cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "1");
            if force_file_storage || reads_token_file {
                cmd.env("SSH_CONNECTION", ANTIGRAVITY_SSH_FILE_STORAGE_VALUE)
                    .env(ANTIGRAVITY_FORCE_FILE_TOKEN_STORAGE_ENV, "1");
            } else if std::env::var("SSH_CONNECTION").as_deref()
                == Ok(ANTIGRAVITY_SSH_FILE_STORAGE_VALUE)
            {
                cmd.env_remove("SSH_CONNECTION")
                    .env_remove(ANTIGRAVITY_FORCE_FILE_TOKEN_STORAGE_ENV);
            }
        } else if force_file_storage || antigravity_reads_legacy_token_file(effective_home) {
            cmd.env("AGY_ACP_FORCE_FILE_STORAGE", "1");
        }
        cmd.env("GEMINI_HOME", effective_home);
        Ok(())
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
        let mut effective_antigravity_home = None;
        if self.spec.id == HarnessId::Antigravity {
            let effective_home = resolve_antigravity_home(run_env)?;
            self.configure_antigravity_cli(&mut cmd, &exe, &effective_home, access, false)
                .await?;
            effective_antigravity_home = Some(effective_home);
            match noop_browser() {
                Ok(browser) => {
                    cmd.env("BROWSER", browser);
                }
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
        if let Some(home) = &effective_antigravity_home {
            cmd.env("GEMINI_HOME", home);
        }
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
            unified_antigravity_cli: self.spec.id == HarnessId::Antigravity
                && is_unified_antigravity_cli(&exe),
        };
        Ok((guards, child, stderr_tail, sign_in_prompted))
    }

    async fn discover_commands(
        &self,
        cwd: Option<&std::path::Path>,
    ) -> Result<Vec<SlashCommand>, HarnessError> {
        let env = crate::catalog_env::get(self.id());
        let (_guards, mut child, _stderr, sign_in_prompted) = self
            .spawn_agent(
                cwd.and_then(|p| p.to_str()),
                false,
                &[],
                None,
                &env,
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

    async fn discover_models(&self) -> Result<Vec<Model>, HarnessError> {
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
                let active = hermes_names::active_provider().await;
                let chosen = hermes_names::chosen_for_none(&session, active.as_deref());
                hermes_names::mark_default(&mut models, chosen.as_deref());
            }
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
        let result = match result {
            Ok(Ok(models)) if self.spec.id == HarnessId::Hermes => {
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

fn reasoning_from_value(value: &str) -> Option<ReasoningLevel> {
    match norm_id(value).as_str() {
        "minimal" => Some(ReasoningLevel::Minimal),
        "low" => Some(ReasoningLevel::Low),
        "medium" => Some(ReasoningLevel::Medium),
        "high" => Some(ReasoningLevel::High),
        "xhigh" | "extrahigh" => Some(ReasoningLevel::XHigh),
        "max" => Some(ReasoningLevel::Max),
        "ultra" => Some(ReasoningLevel::Ultra),
        "persistent" => Some(ReasoningLevel::Persistent),
        "ultracode" => Some(ReasoningLevel::Ultracode),
        "ultrathink" => Some(ReasoningLevel::Ultrathink),
        _ => None,
    }
}

fn models_from_session(session_response: &Value, catalog: &[Model]) -> Vec<Model> {
    let mut models = models_from_session_wire(session_response, catalog);
    for model in &mut models {
        split_provider_label(model);
    }
    models
}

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

fn flatten_select_options(option: &Value) -> Vec<(Option<(&str, &str)>, &Value)> {
    let Some(arr) = option.get("options").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        if let Some(nested) = item.get("options").and_then(Value::as_array) {
            let group = item.get("group").and_then(Value::as_str).map(|gid| {
                let gname = item.get("name").and_then(Value::as_str).unwrap_or(gid);
                (gid, gname)
            });
            for child in nested {
                out.push((group, child));
            }
        } else {
            out.push((None, item));
        }
    }
    out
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
        .map(|o| {
            flatten_select_options(o)
                .into_iter()
                .filter_map(|(_, item)| item.get("value").and_then(Value::as_str))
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

    let model_select: Vec<(Option<(&str, &str)>, &Value)> = config_options
        .iter()
        .find(|o| {
            o.get("category").and_then(Value::as_str) == Some("model")
                && o.get("id").and_then(Value::as_str) != Some("provider")
        })
        .map(flatten_select_options)
        .unwrap_or_default();
    if !model_select.is_empty() {
        let with_group = |mut model: Model, group: Option<(&str, &str)>| -> Model {
            if model.provider.is_none()
                && let Some((gid, gname)) = group
            {
                model.provider = Some(zeron_proto::ModelProvider {
                    id: gid.to_owned(),
                    name: gname.to_owned(),
                });
            }
            model
        };
        let raw_ids: Vec<&str> = model_select
            .iter()
            .filter_map(|(_, o)| o.get("value").and_then(Value::as_str))
            .collect();
        let has_real = raw_ids.iter().any(|id| norm_id(id) != "default");
        return model_select
            .into_iter()
            .filter_map(|(group, o)| {
                let id = o.get("value").and_then(Value::as_str)?;
                if has_real && norm_id(id) == "default" {
                    return None;
                }
                let name = o.get("name").and_then(Value::as_str);
                let description = o.get("description").and_then(Value::as_str);
                let mut options = wire_options.clone();
                if let Some(base) = strip_context_hint(id) {
                    if raw_ids.contains(&base) {
                        return None;
                    }
                    let mut window = crate::claude::catalog::context_window();
                    window.default_choice = "1m".into();
                    options.push(window);
                    return Some(with_group(
                        build(
                            base,
                            name.map(strip_trailing_parenthetical)
                                .filter(|n| !n.is_empty()),
                            description,
                            options,
                        ),
                        group,
                    ));
                }
                if raw_ids
                    .iter()
                    .any(|raw| strip_context_hint(raw) == Some(id))
                {
                    options.push(crate::claude::catalog::context_window());
                }
                Some(with_group(build(id, name, description, options), group))
            })
            .collect();
    }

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
            let choices: Vec<ModelOptionChoice> = flatten_select_options(option)
                .into_iter()
                .filter_map(|(_, c)| {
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
        true
    }
    fn stops_turn_in_place(&self) -> bool {
        true
    }
    fn same_runtime(&self, live: &RunRequest, next: &RunRequest) -> bool {
        live.model == next.model
            && live.reasoning == next.reasoning
            && crate::same_model_options(&live.model_options, &next.model_options)
            && live.cwd == next.cwd
            && live.access == next.access
            && live.plan == next.plan
            && live.system_instructions == next.system_instructions
            && live.mcp == next.mcp
            && live.extra_mcp == next.extra_mcp
            && self.access_for(live) == self.access_for(next)
    }
    fn reconfigures_in_place(&self, live: &RunRequest, next: &RunRequest) -> bool {
        live.cwd == next.cwd
            && live.plan == next.plan
            && live.system_instructions == next.system_instructions
            && live.mcp == next.mcp
            && live.extra_mcp == next.extra_mcp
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
    fn access_modes(&self) -> &[AccessMode] {
        self.spec.access_modes
    }

    fn installed(&self) -> bool {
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

    fn model_context(&self) -> Result<Option<crate::ModelContext>, HarnessError> {
        let binary = match self.resolve_launch()? {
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
                        self.discover_models().await.map_err(|error| {
                            if is_auth_required(&error) {
                                HarnessError::NotSignedIn(signed_out(self.display_name(), &error))
                            } else {
                                error
                            }
                        })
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
        let (skills, commands) = tokio::join!(
            crate::skills::discover(self.id(), cwd),
            self.workspace_commands
                .get(cwd, self.discover_commands(Some(cwd))),
        );
        let mut skills = skills?;
        match commands {
            Ok(commands) => {
                crate::skills::attach_advertised_commands(self.id(), &mut skills, &commands);
            }
            Err(error) => {
                tracing::debug!(
                    target: "zeron_harness::acp",
                    harness = ?self.id(),
                    %error,
                    "command discovery failed during skill scan; returning local skills only"
                );
            }
        }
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

    fn prewarms(&self) -> bool {
        true
    }

    async fn prewarm(&self, key: &str, request: RunRequest) -> Result<(), HarnessError> {
        self.discard_warm(key).await;
        let access = self.access_for(&request);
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
            resolve_antigravity_home(&request.env).ok()
        } else {
            None
        };
        let concurrent_prompt_steer = guards.unified_antigravity_cli;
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
            concurrent_prompt_steer,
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

struct Session {
    child: Child,
    guards: ChildGuards,
    client: RpcClient,
    incoming: mpsc::Receiver<Incoming>,
    event_tx: mpsc::Sender<Result<AgentEvent, HarnessError>>,
    controls: RunControls,
    request: RunRequest,
    access: AccessMode,
    harness: HarnessId,
    agent_name: &'static str,
    prompt_complete_extension: bool,
    preempt_steers: bool,
    concurrent_prompt_steer: bool,
    devin_selection: Option<devin_models::Selection>,
    devin_catalog: Option<DevinCatalog>,
    resend_unstarted: bool,
    prompt_stall: Option<Duration>,
    stall_hint: &'static str,
    effort_in_model_id: bool,
    auth_method: Option<&'static str>,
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

#[derive(Clone, Copy)]
struct ConfigRules {
    harness: HarnessId,
    effort_in_model_id: bool,
    effort_values: fn(Option<ReasoningLevel>, Option<&str>) -> Vec<&'static str>,
    access: AccessMode,
}

fn initialize_params(harness: HarnessId) -> Value {
    let mut capabilities = json!({
        "fs": { "readTextFile": false, "writeTextFile": false },
        "terminal": false,
    });
    if harness == HarnessId::Devin {
        capabilities["_meta"] = json!({ "cognition.ai/subagentSupport": true });
    }
    json!({
        "protocolVersion": 1,
        "clientInfo": {
            "name": "zeron",
            "title": "Zeron",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "clientCapabilities": capabilities,
    })
}

fn run_initialize_params(harness: HarnessId, access: AccessMode) -> Value {
    let mut params = initialize_params(harness);
    if harness == HarnessId::Grok && access == AccessMode::Auto {
        params["_meta"] = json!({ "clientType": "extension" });
    }
    params
}

fn antigravity_supports_system_prompt_append(init: &Value, harness: HarnessId) -> bool {
    harness == HarnessId::Antigravity
        && init
            .pointer("/agentCapabilities/_meta/antigravity/systemPrompt/append")
            .and_then(Value::as_bool)
            == Some(true)
}

fn with_antigravity_system_prompt(
    init: &Value,
    harness: HarnessId,
    system_instructions: Option<&str>,
    mut params: Value,
) -> Value {
    if !antigravity_supports_system_prompt_append(init, harness) {
        return params;
    }
    let Some(append) = system_instructions.map(str::trim).filter(|s| !s.is_empty()) else {
        return params;
    };
    let meta = params
        .as_object_mut()
        .and_then(|obj| {
            obj.entry("_meta")
                .or_insert_with(|| json!({}))
                .as_object_mut()
        });
    if let Some(meta) = meta {
        let agy = meta
            .entry("antigravity")
            .or_insert_with(|| json!({}))
            .as_object_mut();
        if let Some(agy) = agy {
            agy.insert("systemPrompt".into(), json!({ "append": append }));
        }
    }
    params
}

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

fn cancel_params(harness: HarnessId, session_id: &str) -> Value {
    let mut params = json!({ "sessionId": session_id });
    if harness == HarnessId::Grok {
        params["_meta"] = json!({ "cancelTrigger": "ctrl_c" });
    }
    params
}

#[cfg(test)]
fn acp_mcp_servers(mcp: Option<&zeron_proto::McpServer>) -> Vec<Value> {
    acp_session_mcp_servers(mcp, &[], false)
}

fn takes_http_mcp(init: &Value) -> bool {
    init.pointer("/agentCapabilities/mcpCapabilities/http")
        .and_then(Value::as_bool)
        == Some(true)
}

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

fn steering_supported(init: &Value) -> bool {
    init.get("_meta")
        .and_then(|m| m.get("steering"))
        .and_then(|s| s.get("supported"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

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

fn rotate(id: &mut String) -> (String, String) {
    let prev = std::mem::replace(id, new_message_id());
    (prev, id.clone())
}

async fn send(tx: &mpsc::Sender<Result<AgentEvent, HarnessError>>, ev: AgentEvent) -> bool {
    tx.send(Ok(ev)).await.is_ok()
}

fn norm_id(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn context_hint_1m(id: &str) -> bool {
    id.contains("[1m]") || id.ends_with("-1m")
}

fn strip_context_hint(id: &str) -> Option<&str> {
    id.strip_suffix("[1m]").or_else(|| id.strip_suffix("-1m"))
}

fn strip_trailing_parenthetical(name: &str) -> &str {
    match name.rfind(" (") {
        Some(at) if name.ends_with(')') => name[..at].trim_end(),
        _ => name,
    }
}

fn pick_model_value(requested: &str, available: &[&str], window: Option<&str>) -> Option<String> {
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
    let available: Vec<&str> = flatten_select_options(option)
        .into_iter()
        .filter_map(|(_, choice)| choice.get("value").and_then(Value::as_str))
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

const NO_PROMPT_MODES: [&str; 7] = [
    "bypassPermissions",
    "bypass_permissions",
    "bypass",
    "yolo",
    "agent-full-access",
    "danger-full-access",
    "full-access",
];

const ASKING_MODES: [&str; 1] = ["default"];

fn config_option_sets(
    harness: HarnessId,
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
        let available: Vec<&str> = flatten_select_options(option)
            .into_iter()
            .filter_map(|(_, o)| o.get("value").and_then(Value::as_str))
            .collect();

        let wanted: Option<Value> = match (kind, category) {
            ("select", Some("model")) => model
                .and_then(|m| pick_model_value(m, &available, window))
                .map(Value::String),
            ("select", Some("mode")) if access.is_full_access() => model_options
                .get("mode")
                .and_then(Value::as_str)
                .filter(|c| available.contains(c))
                .or_else(|| NO_PROMPT_MODES.into_iter().find(|v| available.contains(v)))
                .map(|v| Value::String(v.to_owned())),
            ("select", Some("mode"))
                if access == AccessMode::Auto && harness == HarnessId::Antigravity =>
            {
                ["auto"]
                    .into_iter()
                    .chain(ASKING_MODES)
                    .find(|v| available.contains(v))
                    .map(|v| Value::String(v.to_owned()))
            }
            ("select", Some("mode")) => ASKING_MODES
                .into_iter()
                .find(|v| available.contains(v))
                .map(|v| Value::String(v.to_owned())),
            ("select", Some("thought_level")) => efforts
                .iter()
                .find(|c| available.contains(*c))
                .map(|c| Value::String((*c).to_owned())),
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

enum SubagentObserver {
    Devin(DevinTracker),
    Grok {
        tracker: SubagentTracker,
        tool_kinds: std::collections::HashMap<String, String>,
    },
}

impl SubagentObserver {
    fn observe(&mut self, update: &Value) {
        match self {
            SubagentObserver::Devin(_) => {}
            SubagentObserver::Grok { tracker, .. } => tracker.observe(update),
        }
    }

    fn finish_open(&mut self, status: DoneStatus) -> Vec<AgentEvent> {
        match self {
            SubagentObserver::Devin(tracker) => tracker.finish_open(status),
            SubagentObserver::Grok { .. } => Vec::new(),
        }
    }
}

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
            SubagentObserver::Grok {
                tracker,
                tool_kinds,
            } => {
                tracker.observe(update);
                map_update_with_kinds(update, tool_kinds)
            }
        },
        "_x.ai/session_notification" => {
            subagents.observe(update);
            Vec::new()
        }
        _ => Vec::new(),
    }
}

fn usage_from_value(resp: &Value) -> Option<AgentEvent> {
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

fn usage_from_response(res: &Result<Value, HarnessError>) -> Option<AgentEvent> {
    usage_from_value(res.as_ref().ok()?)
}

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
            _ => (DoneStatus::Completed, None),
        },
        Err(e) => (DoneStatus::Errored, Some(e.to_string())),
    }
}

fn is_cancelled_prompt_error(err: &HarnessError) -> bool {
    let HarnessError::Protocol(msg) = err else {
        return false;
    };
    let lower = msg.to_ascii_lowercase();
    lower.contains("cancel") || lower.contains("-32800")
}

fn prompt_turn(
    client: RpcClient,
    session_id: String,
    prompt: &PromptInput,
    prompt_id: Option<String>,
) -> (i64, BoxFuture<'static, Result<Value, HarnessError>>) {
    let mut params = json!({
        "sessionId": session_id,
        "prompt": prompt.blocks(),
    });
    if let Some(id) = prompt_id {
        params["_meta"] = json!({ "promptId": id, "requestId": id });
    }
    client.request_now_with_barrier("session/prompt", params)
}

#[derive(Clone, Default)]
struct PromptInput {
    text: String,
    images: Vec<Value>,
    instructions_attached: bool,
    prepared: bool,
    turn_gen: Option<u64>,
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
            prepared: true,
            turn_gen: None,
        }
    }

    async fn raw(
        text: String,
        attachments: &[String],
        inline_images: bool,
        turn_gen: Option<u64>,
    ) -> Self {
        let mut input = Self::new(text, attachments, inline_images, false).await;
        input.prepared = false;
        input.turn_gen = turn_gen;
        input
    }

    fn prepare(
        &mut self,
        prompt_instructions: &mut crate::PromptInstructions,
        prompt_transform: fn(Option<ReasoningLevel>, &str) -> String,
        reasoning: Option<ReasoningLevel>,
    ) {
        if self.prepared {
            return;
        }
        let (delivered, attached) = prompt_instructions.prepare(
            &self.text,
            crate::starts_with_slash_command(&self.text),
        );
        self.text = prompt_transform(reasoning, &delivered);
        self.instructions_attached = attached;
        self.prepared = true;
    }

    fn blocks(&self) -> Vec<Value> {
        std::iter::once(json!({ "type": "text", "text": self.text }))
            .chain(self.images.iter().cloned())
            .collect()
    }

    fn join_prepared(
        prompts: impl IntoIterator<Item = PromptInput>,
        prompt_instructions: &mut crate::PromptInstructions,
        prompt_transform: fn(Option<ReasoningLevel>, &str) -> String,
        reasoning: Option<ReasoningLevel>,
    ) -> Self {
        let mut items: Vec<PromptInput> = prompts.into_iter().collect();
        let any_prepared_attached = items
            .iter()
            .any(|p| p.prepared && p.instructions_attached);
        let mut attached_here = false;
        for item in &mut items {
            if item.prepared {
                continue;
            }
            if any_prepared_attached || attached_here {
                item.text = prompt_transform(reasoning, &item.text);
                item.prepared = true;
            } else {
                item.prepare(prompt_instructions, prompt_transform, reasoning);
                attached_here |= item.instructions_attached;
            }
        }
        let mut texts = Vec::new();
        let mut images = Vec::new();
        let mut instructions_attached = false;
        let mut turn_gen: Option<u64> = None;
        for prompt in items {
            texts.push(prompt.text);
            images.extend(prompt.images);
            instructions_attached |= prompt.instructions_attached;
            turn_gen = match (turn_gen, prompt.turn_gen) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
        }
        Self {
            text: texts.join("\n\n"),
            images,
            instructions_attached,
            prepared: true,
            turn_gen,
        }
    }
}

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

fn is_user_question(options: &[Value]) -> bool {
    options.iter().any(|option| {
        !matches!(
            option.get("kind").and_then(Value::as_str),
            Some("allow_once" | "allow_always" | "reject_once" | "reject_always")
        )
    })
}

#[derive(Default)]
struct PendingQuestions {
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

    fn cancel_all(&mut self, client: &RpcClient) {
        self.tasks.abort_all();
        for id in std::mem::take(&mut *self.lock()) {
            client.respond(&id, json!({ "outcome": { "outcome": "cancelled" } }));
        }
    }

    fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Value>> {
        self.unanswered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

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

fn is_synthetic_cancel_chunk(harness: HarnessId, event: &AgentEvent) -> bool {
    harness == HarnessId::Antigravity
        && matches!(
            event,
            AgentEvent::TextDelta { text }
                if text.trim() == "The request was cancelled by the client."
        )
}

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
    let params = with_antigravity_system_prompt(
        init,
        harness,
        request.system_instructions.as_deref(),
        with_permission_meta(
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
        ),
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
            Err(e) if !session_unrestorable(harness, &e) => {
                return Err(HarnessError::Protocol(format!(
                    "{agent_name} could not restore session {resume}; the next message tries again: {e}"
                )));
            }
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

fn is_auth_required(error: &HarnessError) -> bool {
    matches!(error, HarnessError::Protocol(message) if message.contains("(code -32000)"))
}

const EFFORT_SUFFIXES: [(&str, &str, ReasoningLevel); 6] = [
    ("-minimal", " (Minimal)", ReasoningLevel::Minimal),
    ("-low", " (Low)", ReasoningLevel::Low),
    ("-medium", " (Medium)", ReasoningLevel::Medium),
    ("-high", " (High)", ReasoningLevel::High),
    ("-xhigh", " (Extra High)", ReasoningLevel::XHigh),
    ("-xhigh", " (XHigh)", ReasoningLevel::XHigh),
];

struct EffortGroup<'a> {
    id: String,
    label: &'a str,
    variants: Vec<(ReasoningLevel, &'a str)>,
}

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
                provider: first.provider.clone(),
                description: None,
                reasoning_levels: group.variants.iter().map(|(level, _)| *level).collect(),
                options: first.options.clone(),
            })
        })
        .collect()
}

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
        .map(|o| {
            flatten_select_options(o)
                .into_iter()
                .filter_map(|(_, c)| {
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

#[cfg(test)]
fn effort_variant_id(
    session_response: &Value,
    model: &str,
    reasoning: Option<ReasoningLevel>,
) -> String {
    resolve_effort_model(session_response, model, reasoning).0
}

async fn request_draining(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    access: AccessMode,
    method: &'static str,
    params: Value,
) -> Result<Value, HarnessError> {
    request_draining_with(client, incoming, access, method, params, None).await
}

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
    while let Ok(inc) = incoming.try_recv() {
        handle_incoming(inc);
    }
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

async fn drain_discovery_incoming(client: RpcClient, mut incoming: mpsc::Receiver<Incoming>) {
    while let Some(inc) = incoming.recv().await {
        if let Incoming::Request { id, .. } = inc {
            client.respond_error(&id, -32601, "unsupported during discovery");
        }
    }
}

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

#[derive(Default)]
struct ClosedTools {
    set: std::collections::HashSet<String>,
    order: VecDeque<String>,
}

impl ClosedTools {
    const CAP: usize = 256;

    fn contains(&self, id: &str) -> bool {
        self.set.contains(id)
    }

    fn insert(&mut self, id: String) {
        if self.set.insert(id.clone()) {
            self.order.push_back(id);
            while self.order.len() > Self::CAP {
                if let Some(old) = self.order.pop_front() {
                    self.set.remove(&old);
                }
            }
        }
    }
}

struct SupersededPrompt {
    instructions_attached: bool,
    had_progress: bool,
}

#[derive(Clone, Copy)]
struct PendingSteerCutover {
    predecessor_rpc_id: i64,
    predecessor_settled: bool,
}

fn keep_after_stop(item_gen: Option<u64>, target_gen: Option<u64>) -> bool {
    matches!((item_gen, target_gen), (Some(g), Some(t)) if g > t)
}

fn note_stopped_gen(stopped_through_gen: &mut Option<u64>, generation: u64) {
    *stopped_through_gen = Some(stopped_through_gen.map_or(generation, |prev| prev.max(generation)));
}

fn is_stopped_steer(item_gen: Option<u64>, stopped_through_gen: Option<u64>) -> bool {
    matches!((item_gen, stopped_through_gen), (Some(g), Some(cutoff)) if g <= cutoff)
}

#[allow(clippy::too_many_arguments)]
fn filter_queues_after_stop(
    target: Option<u64>,
    turn_control: &crate::TurnControl,
    queued_steers: &mut VecDeque<PromptInput>,
    steer_backlog: &mut VecDeque<PromptInput>,
    steering_call: &mut Option<(PromptInput, BoxFuture<'static, Result<Value, HarnessError>>)>,
    deferred: &mut VecDeque<crate::SteerMessage>,
    deferred_check_deadline: &mut Option<tokio::time::Instant>,
    released: &mut Option<crate::SteerMessage>,
) -> bool {
    let mut dropped_any = false;
    let before_queued = queued_steers.len();
    queued_steers.retain(|p| keep_after_stop(p.turn_gen, target));
    dropped_any |= queued_steers.len() != before_queued;
    let before_backlog = steer_backlog.len();
    steer_backlog.retain(|p| keep_after_stop(p.turn_gen, target));
    dropped_any |= steer_backlog.len() != before_backlog;
    if let Some((text, _)) = steering_call.take() {
        if keep_after_stop(text.turn_gen, target) {
            queued_steers.push_back(text);
        } else {
            dropped_any = true;
        }
    }
    let mut kept_deferred = VecDeque::new();
    while let Some(d) = deferred.pop_front() {
        if keep_after_stop(
            turn_control.peek_steer_gen(d.message_id.as_deref()),
            target,
        ) {
            kept_deferred.push_back(d);
        } else {
            let _ = turn_control.take_steer_gen(d.message_id.as_deref());
            dropped_any = true;
        }
    }
    *deferred = kept_deferred;
    if deferred.is_empty() {
        *deferred_check_deadline = None;
    }
    if let Some(r) = released.take() {
        if keep_after_stop(
            turn_control.peek_steer_gen(r.message_id.as_deref()),
            target,
        ) {
            *released = Some(r);
        } else {
            let _ = turn_control.take_steer_gen(r.message_id.as_deref());
            dropped_any = true;
        }
    }
    dropped_any
}

fn update_opens_tool(method: &str, params: &Value) -> bool {
    if method != "session/update" {
        return false;
    }
    params
        .get("update")
        .and_then(|u| u.get("sessionUpdate"))
        .and_then(Value::as_str)
        == Some("tool_call")
}

fn track_open_tools(
    ev: &AgentEvent,
    opens_tool: bool,
    open_tools: &mut std::collections::HashSet<String>,
    closed_tools: &mut ClosedTools,
) {
    match ev {
        AgentEvent::ToolCall { id, .. }
            if opens_tool
                && !id.is_empty()
                && id != zeron_proto::LIVE_PLAN_TOOL_ID
                && !closed_tools.contains(id) =>
        {
            open_tools.insert(id.clone());
        }
        AgentEvent::ToolResult { id, .. }
            if !id.is_empty() && id != zeron_proto::LIVE_PLAN_TOOL_ID =>
        {
            closed_tools.insert(id.clone());
            open_tools.remove(id);
        }
        _ => {}
    }
}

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

async fn select_session_config(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    rules: ConfigRules,
    session_id: &str,
    mut session_response: Value,
    request: &RunRequest,
    devin_selection: Option<devin_models::Selection>,
) -> Result<Value, HarnessError> {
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
    let requested_model: Option<String> = match request.model.as_deref() {
        Some(model) if rules.effort_in_model_id => {
            let (resolved, inferred_reasoning) =
                resolve_effort_model(&session_response, model, request.reasoning);
            request.reasoning = inferred_reasoning;
            Some(resolved)
        }
        model => model.map(str::to_owned),
    };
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
        if let Some(models) = session_response.get_mut("models") {
            models["currentModelId"] = Value::String(model);
        }
    }
    let efforts = (rules.effort_values)(request.reasoning, request.model.as_deref());
    let mut options_snapshot = session_response;
    let mut sets = config_option_sets(
        rules.harness,
        &options_snapshot,
        requested_model.as_deref(),
        &efforts,
        &request.model_options,
        rules.access,
    );
    let deferred = matches!(
        rules.harness,
        HarnessId::Devin | HarnessId::Antigravity | HarnessId::Registry(_)
    ) && sets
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
            rules.harness,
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
        concurrent_prompt_steer,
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
    if concurrent_prompt_steer {
        turn_control.enable_generation_scoped_stop();
    }
    let request_input = std::sync::Arc::new(request_input);
    let rules = ConfigRules {
        harness,
        effort_in_model_id,
        effort_values,
        access,
    };

    let setup = async {
        let init = client
            .request("initialize", run_initialize_params(harness, access))
            .await?;
        let steer_ext = steering_supported(&init);
        let init_commands = scan_available_commands(&init);
        let inline_images =
            init["agentCapabilities"]["promptCapabilities"]["image"].as_bool() == Some(true);
        let native_system_prompt = antigravity_supports_system_prompt_append(&init, harness);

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
        Ok::<(String, bool, bool, bool, Vec<SlashCommand>, Value, Option<String>), HarnessError>((
            session_id,
            steer_ext,
            inline_images,
            native_system_prompt,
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
    let res = {
        let setup = unless_sign_in_prompted(setup, &sign_in_prompted, agent_name);
        tokio::pin!(setup);
        let handshake_deadline = tokio::time::sleep(setup_budget);
        tokio::pin!(handshake_deadline);
        loop {
            tokio::select! {
                res = &mut setup => break res,
                _ = &mut handshake_deadline => {
                    break Err(HarnessError::Protocol(format!(
                        "{agent_name} did not complete the ACP handshake within {}s \
                         (the agent may be waiting for a login — try running it once \
                         in a terminal)",
                        setup_budget.as_secs()
                    )));
                }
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
        native_system_prompt,
        init_commands,
        mut session_options,
        recovered_prompt,
    ) = match res {
        Ok(v) => v,
        Err(e) => {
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

    let mut subagents = if harness == HarnessId::Devin {
        SubagentObserver::Devin(DevinTracker::default())
    } else {
        SubagentObserver::Grok {
            tracker: SubagentTracker::new(
                session_id.clone(),
                event_tx.clone(),
                sessions_root,
            ),
            tool_kinds: std::collections::HashMap::new(),
        }
    };

    let mut prompt_seq: u64 = 1;
    let mut current_prompt_id = prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
    let mut completed_prompts: VecDeque<String> = VecDeque::new();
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
    let mut prompt_instructions = crate::PromptInstructions::new(
        harness,
        (!native_system_prompt)
            .then_some(request.system_instructions.as_deref())
            .flatten(),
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
    let (initial_rpc_id, initial_turn) = prompt_turn(
        client.clone(),
        session_id.clone(),
        &current_prompt,
        current_prompt_id.clone(),
    );
    let mut current_rpc_id: Option<i64> = Some(initial_rpc_id);
    let mut current_rpc_barrier: Option<(i64, Result<Value, String>)> = None;
    let mut turn: Option<BoxFuture<'static, Result<Value, HarnessError>>> = Some(initial_turn);
    let mut turn_gen: u64 = 1;
    turn_control.set_turn_gen(turn_gen);
    let mut completed_turn_gen: u64 = 0;
    let mut stopped_through_gen: Option<u64> = None;
    let mut superseded_prompts: std::collections::HashMap<i64, SupersededPrompt> =
        std::collections::HashMap::new();
    let mut pending_steer_cutover: Option<PendingSteerCutover> = None;
    let mut queued_steers: VecDeque<PromptInput> = VecDeque::new();
    let mut steering_call: Option<(PromptInput, BoxFuture<'static, Result<Value, HarnessError>>)> =
        None;
    let mut steer_backlog: VecDeque<PromptInput> = VecDeque::new();
    let mut steering_open = true;
    let mut preempt_pending = false;
    let mut preempt_sent = false;
    let mut preempt_deadline: Option<tokio::time::Instant> = None;
    let mut progress_seq: u64 = 0;
    let mut interrupted = false;
    let mut interrupt_sent = false;
    let mut stopping = false;
    let mut stop_deadline: Option<tokio::time::Instant> = None;
    let mut questions = PendingQuestions::default();
    let mut done_current = false;
    let mut done_after_interrupt = false;
    let mut escalation_target = None;
    let mut escalation_deadline = None;
    let mut escalation_signal = Signal::Term;
    const STARVE_GRACE: Duration = Duration::from_secs(2);
    let mut starve_deadline: Option<tokio::time::Instant> = None;
    let mut last_update_at = tokio::time::Instant::now();
    let mut open_tools: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut carried_over_tools: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut current_prompt_tools: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut closed_tools = ClosedTools::default();
    const BUSY_RECENT: Duration = Duration::from_secs(3);
    const CANCEL_FLUSH: Duration = Duration::from_secs(2);
    let mut cancel_flush_deadline: Option<tokio::time::Instant> = None;
    const OWN_TAIL: Duration = Duration::from_millis(500);
    let mut prompt_settled_at: Option<tokio::time::Instant> = None;
    let mut deferred: VecDeque<crate::SteerMessage> = VecDeque::new();
    let mut deferred_check_deadline: Option<tokio::time::Instant> = None;
    let mut released: Option<crate::SteerMessage> = None;
    macro_rules! quiet {
        () => {
            turn.is_none()
                && superseded_prompts.is_empty()
                && pending_steer_cutover.is_none()
                && cancel_flush_deadline.is_none()
                && queued_steers.is_empty()
                && steering_call.is_none()
                && steer_backlog.is_empty()
                && open_tools.is_empty()
                && !(last_update_at.elapsed() < BUSY_RECENT
                    && prompt_settled_at.is_none_or(|settled| last_update_at > settled + OWN_TAIL))
        };
    }
    macro_rules! dispatch_concurrent_steer {
        ($main:lifetime, $next_prompt:expr) => {{
            let mut next_prompt: PromptInput = $next_prompt;
            if interrupt.is_cancelled() {
                interrupt_sent = true;
                interrupted = true;
                client.notify("session/cancel", Some(cancel_params(harness, &session_id)));
                questions.cancel_all(&client);
                if let Some(pid) = crate::process::signal_target(&child) {
                    escalation_target = Some(pid);
                    escalation_deadline = Some(tokio::time::Instant::now() + interrupt_grace);
                }
                continue $main;
            }
            if turn_control.take_pending_stop_for(turn_gen) {
                note_stopped_gen(&mut stopped_through_gen, turn_gen);
                let target = Some(turn_gen);
                superseded_prompts.clear();
                pending_steer_cutover = None;
                filter_queues_after_stop(
                    target,
                    &turn_control,
                    &mut queued_steers,
                    &mut steer_backlog,
                    &mut steering_call,
                    &mut deferred,
                    &mut deferred_check_deadline,
                    &mut released,
                );
                // Preserve a steer that was already stamped for a later generation
                // (sent after Stop) so it runs immediately once Stop settles.
                if keep_after_stop(next_prompt.turn_gen, target) {
                    queued_steers.push_front(next_prompt);
                }
                preempt_pending = false;
                preempt_deadline = None;
                stopping = true;
                stop_deadline = Some(tokio::time::Instant::now() + stop_timeout);
                client.notify("session/cancel", Some(cancel_params(harness, &session_id)));
                questions.cancel_all(&client);
                continue $main;
            }
            if let Some(_prev_turn) = turn.take() {
                carried_over_tools.extend(open_tools.iter().cloned());
                current_prompt_tools.clear();
                let prev_attached = std::mem::take(&mut current_prompt.instructions_attached);
                let prev_had_progress = progress_seq == prompt_seq;
                if let Some(prev_rpc_id) = current_rpc_id.take() {
                    if let Some((barrier_id, outcome)) = current_rpc_barrier.take()
                        && barrier_id == prev_rpc_id
                    {
                        // Predecessor's ResponseBarrier was already consumed before this steer
                        // won select! Reconcile predecessor ack/usage now and initialize the
                        // cutover as already settled so replacement progress emits Steered.
                        let cancelled_before_progress = outcome
                            .as_ref()
                            .ok()
                            .and_then(|r| r.get("stopReason"))
                            .and_then(Value::as_str)
                            == Some("cancelled")
                            && !prev_had_progress;
                        if outcome.is_ok() && !cancelled_before_progress && prev_attached {
                            prompt_instructions.acknowledge_sent(true);
                        }
                        if let Ok(ref resp) = outcome
                            && let Some(usage) = usage_from_value(resp)
                            && !send(&event_tx, usage).await
                        {
                            break $main;
                        }
                        pending_steer_cutover = Some(PendingSteerCutover {
                            predecessor_rpc_id: prev_rpc_id,
                            predecessor_settled: true,
                        });
                    } else {
                        superseded_prompts.insert(
                            prev_rpc_id,
                            SupersededPrompt {
                                instructions_attached: prev_attached,
                                had_progress: prev_had_progress,
                            },
                        );
                        pending_steer_cutover = Some(PendingSteerCutover {
                            predecessor_rpc_id: prev_rpc_id,
                            predecessor_settled: false,
                        });
                    }
                } else {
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
                        break $main;
                    }
                }
            }
            preempt_pending = preempt_steers && !queued_steers.is_empty();
            done_current = false;
            last_update_at = tokio::time::Instant::now();
            prompt_seq += 1;
            current_prompt_id = prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
            prompt_stall_deadline = if open_tools.is_empty() && questions.is_empty() {
                prompt_stall.map(|d| tokio::time::Instant::now() + d)
            } else {
                None
            };
            next_prompt.prepare(&mut prompt_instructions, prompt_transform, request.reasoning);
            current_prompt = next_prompt;
            let (rpc_id, next_turn) = prompt_turn(
                client.clone(),
                session_id.clone(),
                &current_prompt,
                current_prompt_id.clone(),
            );
            current_rpc_id = Some(rpc_id);
            current_rpc_barrier = None;
            turn = Some(next_turn);
        }};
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
                exit_drain_deadline = Some(tokio::time::Instant::now() + Duration::from_millis(200));
            },
            _ = tokio::time::sleep_until(exit_drain_deadline.unwrap_or_else(tokio::time::Instant::now)),
                if exit_drain_deadline.is_some() => break 'main,

            res = async { turn.as_mut().expect("guarded by if").await }, if turn.is_some() => {
                turn = None;
                current_rpc_id = None;
                current_rpc_barrier = None;
                stop_deadline = None;
                preempt_deadline = None;
                if res.is_err() && client.is_closed() {
                    break 'main;
                }
                // Reconcile any Stop targeting the settling generation BEFORE emitting Done,
                // confirming cutovers, or advancing turn_gen so a normal response winning select
                // cannot promote pre-Stop queued steers into the next generation.
                if !interrupted && !stopping && turn_control.take_pending_stop_for(turn_gen) {
                    stopping = true;
                    note_stopped_gen(&mut stopped_through_gen, turn_gen);
                    superseded_prompts.clear();
                    pending_steer_cutover = None;
                    filter_queues_after_stop(
                        Some(turn_gen),
                        &turn_control,
                        &mut queued_steers,
                        &mut steer_backlog,
                        &mut steering_call,
                        &mut deferred,
                        &mut deferred_check_deadline,
                        &mut released,
                    );
                }
                let cancelled_before_progress = res
                    .as_ref()
                    .ok()
                    .and_then(|r| r.get("stopReason"))
                    .and_then(Value::as_str)
                    == Some("cancelled")
                    && progress_seq != prompt_seq;
                if res.is_ok()
                    && !cancelled_before_progress
                    && std::mem::take(&mut current_prompt.instructions_attached)
                {
                    prompt_instructions.acknowledge_sent(true);
                }
                prompt_settled_at = Some(tokio::time::Instant::now());
                starve_deadline = None;
                prompt_stall_deadline = None;
                if let Some(id) = current_prompt_id.take() {
                    completed_prompts.push_back(id);
                    while completed_prompts.len() > 32 {
                        completed_prompts.pop_front();
                    }
                }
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
                    } else if !is_stopped_steer(text.turn_gen, stopped_through_gen) {
                        queued_steers.push_back(text);
                    }
                    while let Some(next_text) = steer_backlog.pop_front() {
                        if !is_stopped_steer(next_text.turn_gen, stopped_through_gen) {
                            queued_steers.push_back(next_text);
                        }
                    }
                }
                let replacement_rejected = match &res {
                    Err(err) => !is_cancelled_prompt_error(err),
                    Ok(resp) => resp.get("stopReason").and_then(Value::as_str) == Some("error"),
                };
                let had_unconfirmed_cutover = pending_steer_cutover.is_some();
                let mut consumer_gone = false;
                while let Ok(inc) = incoming.try_recv() {
                    match inc {
                        Incoming::Notification { method, params } => {
                            if params
                                .get("sessionId")
                                .and_then(Value::as_str)
                                .is_some_and(|id| id != session_id)
                            {
                                continue;
                            }
                            let opens_tool = update_opens_tool(&method, &params);
                            let predecessor_still_active =
                                pending_steer_cutover.is_some_and(|c| !c.predecessor_settled);
                            let events =
                                session_update_events(&method, &params, &session_id, &mut subagents);
                            for ev in events {
                                let attributable = match &ev {
                                    AgentEvent::ToolCall { id, .. } => {
                                        if id == zeron_proto::LIVE_PLAN_TOOL_ID {
                                            true
                                        } else if opens_tool {
                                            let is_new = !carried_over_tools.contains(id)
                                                && !closed_tools.contains(id);
                                            if is_new && !predecessor_still_active && !id.is_empty()
                                            {
                                                current_prompt_tools.insert(id.clone());
                                            }
                                            is_new
                                        } else {
                                            current_prompt_tools.contains(id)
                                        }
                                    }
                                    AgentEvent::ToolResult { id, .. } => {
                                        id == zeron_proto::LIVE_PLAN_TOOL_ID
                                            || current_prompt_tools.contains(id)
                                    }
                                    _ => true,
                                };
                                track_open_tools(&ev, opens_tool, &mut open_tools, &mut closed_tools);
                                if let AgentEvent::ToolResult { id, .. } = &ev {
                                    carried_over_tools.remove(id);
                                    current_prompt_tools.remove(id);
                                }
                                if (preempt_sent
                                    || stopping
                                    || interrupted
                                    || cancel_flush_deadline.is_some())
                                    && is_synthetic_cancel_chunk(harness, &ev)
                                {
                                    continue;
                                }
                                if attributable
                                    && !stopping
                                    && !interrupted
                                    && !replacement_rejected
                                    && pending_steer_cutover
                                        .as_ref()
                                        .is_some_and(|c| c.predecessor_settled)
                                    && is_turn_progress_event(&ev)
                                {
                                    pending_steer_cutover = None;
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
                                        consumer_gone = true;
                                        break;
                                    }
                                }
                                if !send(&event_tx, ev).await {
                                    consumer_gone = true;
                                    break;
                                }
                            }
                        }
                        Incoming::Request { id, method, params } => {
                            if (preempt_sent || stopping || interrupted)
                                && method == "session/request_permission"
                                && params
                                    .get("sessionId")
                                    .and_then(Value::as_str)
                                    .is_none_or(|sid| sid == session_id)
                            {
                                client.respond(&id, json!({ "outcome": { "outcome": "cancelled" } }));
                            } else {
                                let req_tool_id = params
                                    .get("toolCall")
                                    .and_then(|t| t.get("toolCallId"))
                                    .and_then(Value::as_str);
                                let req_attributable = method == "session/request_permission"
                                    && params
                                        .get("sessionId")
                                        .and_then(Value::as_str)
                                        .is_none_or(|sid| sid == session_id)
                                    && req_tool_id.is_none_or(|tid| {
                                        !carried_over_tools.contains(tid)
                                            && !closed_tools.contains(tid)
                                    });
                                if req_attributable
                                    && !stopping
                                    && !interrupted
                                    && !replacement_rejected
                                    && pending_steer_cutover
                                        .as_ref()
                                        .is_some_and(|c| c.predecessor_settled)
                                {
                                    pending_steer_cutover = None;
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
                                        consumer_gone = true;
                                        break;
                                    }
                                }
                                for ev in handle_server_request_live(
                                    &client,
                                    id,
                                    &method,
                                    &params,
                                    &request_input,
                                    &session_id,
                                    &mut questions,
                                    access,
                                    agent_name,
                                ) {
                                    if !send(&event_tx, ev).await {
                                        consumer_gone = true;
                                        break;
                                    }
                                }
                            }
                        }
                        Incoming::ResponseBarrier { id: rpc_id, outcome } => {
                            if let Some(sup) = superseded_prompts.remove(&rpc_id) {
                                let cancelled_before_progress = outcome
                                    .as_ref()
                                    .ok()
                                    .and_then(|r| r.get("stopReason"))
                                    .and_then(Value::as_str)
                                    == Some("cancelled")
                                    && !sup.had_progress;
                                if outcome.is_ok()
                                    && !cancelled_before_progress
                                    && sup.instructions_attached
                                {
                                    prompt_instructions.acknowledge_sent(true);
                                }
                                if let Ok(ref resp) = outcome
                                    && let Some(usage) = usage_from_value(resp)
                                    && !send(&event_tx, usage).await
                                {
                                    consumer_gone = true;
                                }
                            }
                            if !consumer_gone
                                && let Some(cutover) = pending_steer_cutover.as_mut()
                                && cutover.predecessor_rpc_id == rpc_id
                            {
                                cutover.predecessor_settled = true;
                                carried_over_tools.extend(open_tools.iter().cloned());
                            }
                        }
                        _ => {}
                    }
                    if consumer_gone {
                        break;
                    }
                }
                carried_over_tools.extend(open_tools.drain());
                current_prompt_tools.clear();
                if consumer_gone {
                    break 'main;
                }
                if !stopping && !interrupted && !replacement_rejected {
                    if pending_steer_cutover.take().is_some() {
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
                } else {
                    pending_steer_cutover = None;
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
                if let Some(usage) = usage_from_response(&res)
                    && !send(&event_tx, usage).await
                {
                    break 'main;
                }
                let stopped = std::mem::take(&mut stopping);
                queued_steers.retain(|p| !is_stopped_steer(p.turn_gen, stopped_through_gen));
                let preempted = std::mem::take(&mut preempt_sent)
                    && !interrupted
                    && !stopped
                    && (res.is_ok() || res.as_ref().is_err_and(is_cancelled_prompt_error))
                    && !queued_steers.is_empty();
                preempt_pending = false;
                if !preempted {
                    // Any superseded RPC that never answered before the replacement
                    // completed must not pin quiet!() false forever.
                    superseded_prompts.clear();
                    let (status, mut error) = stop_outcome(&res, interrupted || stopped);
                    if !interrupted
                        && auth_method.is_some()
                        && res.as_ref().is_err_and(is_auth_required)
                    {
                        error = Some(not_signed_in(agent_name));
                    }
                    done_current = true;
                    completed_turn_gen = turn_gen;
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
                    if interrupted
                        || ((res.is_err() || (replacement_rejected && had_unconfirmed_cutover))
                            && !stopped)
                    {
                        break 'main;
                    }
                }
                queued_steers.retain(|p| !is_stopped_steer(p.turn_gen, stopped_through_gen));
                if !queued_steers.is_empty() {
                    if !preempted {
                        turn_gen += 1;
                        turn_control.set_turn_gen(turn_gen);
                        if turn_control.take_pending_stop_for(turn_gen) {
                            note_stopped_gen(&mut stopped_through_gen, turn_gen);
                            queued_steers.retain(|p| keep_after_stop(p.turn_gen, Some(turn_gen)));
                            while let Some(next_text) = steer_backlog.pop_front() {
                                if keep_after_stop(next_text.turn_gen, Some(turn_gen)) {
                                    queued_steers.push_back(next_text);
                                }
                            }
                            done_current = true;
                            completed_turn_gen = turn_gen;
                            if !send(
                                &event_tx,
                                AgentEvent::Done {
                                    status: DoneStatus::Interrupted,
                                    result: None,
                                    error: None,
                                    session_id: Some(session_id.clone()),
                                },
                            )
                            .await
                            {
                                break 'main;
                            }
                            if !queued_steers.is_empty() {
                                cancel_flush_deadline = Some(tokio::time::Instant::now());
                            }
                            continue 'main;
                        }
                    }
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
                    carried_over_tools.extend(open_tools.drain());
                    current_prompt_tools.clear();
                    last_update_at = tokio::time::Instant::now();
                    prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    current_prompt = PromptInput::join_prepared(
                        prompts,
                        &mut prompt_instructions,
                        prompt_transform,
                        request.reasoning,
                    );
                    let (rpc_id, next_turn) = prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        &current_prompt,
                        current_prompt_id.clone(),
                    );
                    current_rpc_id = Some(rpc_id);
                    current_rpc_barrier = None;
                    turn = Some(next_turn);
                } else if !steering_open {
                    break 'main;
                }
            },

            inc = incoming.recv() => match inc {
                Some(Incoming::Notification { method, params }) => {
                    if params.get("sessionId").and_then(Value::as_str).is_some_and(|id| id != session_id) {
                        continue;
                    }
                    let boilerplate = method == "session/update"
                        && matches!(
                            params
                                .get("update")
                                .and_then(|u| u.get("sessionUpdate"))
                                .and_then(Value::as_str),
                            Some("available_commands_update")
                                | Some("config_option_update")
                                | Some("current_mode_update")
                                | Some("usage_update")
                                | Some("session_info_update")
                        );
                    if !boilerplate {
                        last_update_at = tokio::time::Instant::now();
                    }
                    if !boilerplate && harness != HarnessId::Antigravity {
                        prompt_stall_deadline = None;
                    }
                    let predecessor_still_active =
                        pending_steer_cutover.is_some_and(|c| !c.predecessor_settled);
                    if method == "session/update" {
                        let update = params.get("update");
                        let update_kind = update
                            .and_then(|u| u.get("sessionUpdate"))
                            .and_then(Value::as_str);
                        let tool_call_id = update
                            .and_then(|u| u.get("toolCallId"))
                            .and_then(Value::as_str);
                        let tool_belongs_to_current = match update_kind {
                            Some("tool_call") => tool_call_id.is_some_and(|id| {
                                id == zeron_proto::LIVE_PLAN_TOOL_ID
                                    || (!carried_over_tools.contains(id)
                                        && !closed_tools.contains(id))
                            }),
                            Some("tool_call_update") => tool_call_id.is_some_and(|id| {
                                id == zeron_proto::LIVE_PLAN_TOOL_ID
                                    || current_prompt_tools.contains(id)
                            }),
                            _ => false,
                        };
                        match update_kind {
                            Some("agent_message_chunk")
                            | Some("agent_thought_chunk")
                            | Some("plan") => {
                                if let Some(PendingSteerCutover {
                                    predecessor_rpc_id,
                                    predecessor_settled: false,
                                }) = pending_steer_cutover
                                {
                                    if let Some(sup) =
                                        superseded_prompts.get_mut(&predecessor_rpc_id)
                                    {
                                        sup.had_progress = true;
                                    }
                                } else {
                                    progress_seq = prompt_seq;
                                }
                            }
                            Some("tool_call") | Some("tool_call_update") => {
                                if let Some(PendingSteerCutover {
                                    predecessor_rpc_id,
                                    predecessor_settled: false,
                                }) = pending_steer_cutover
                                {
                                    if let Some(sup) =
                                        superseded_prompts.get_mut(&predecessor_rpc_id)
                                    {
                                        sup.had_progress = true;
                                    }
                                } else if tool_belongs_to_current {
                                    progress_seq = prompt_seq;
                                }
                            }
                            _ => {}
                        }
                    }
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
                    let opens_tool = update_opens_tool(&method, &params);
                    let events =
                        session_update_events(&method, &params, &session_id, &mut subagents);
                    let mut saw_turn_progress = false;
                    let mut cutover_confirmed_now = false;
                    for ev in events {
                        let attributable = match &ev {
                            AgentEvent::ToolCall { id, .. } => {
                                if id == zeron_proto::LIVE_PLAN_TOOL_ID {
                                    true
                                } else if opens_tool {
                                    let is_new = !carried_over_tools.contains(id)
                                        && !closed_tools.contains(id);
                                    if is_new && !predecessor_still_active && !id.is_empty() {
                                        current_prompt_tools.insert(id.clone());
                                    }
                                    is_new
                                } else {
                                    current_prompt_tools.contains(id)
                                }
                            }
                            AgentEvent::ToolResult { id, .. } => {
                                id == zeron_proto::LIVE_PLAN_TOOL_ID
                                    || current_prompt_tools.contains(id)
                            }
                            _ => true,
                        };
                        track_open_tools(&ev, opens_tool, &mut open_tools, &mut closed_tools);
                        if let AgentEvent::ToolResult { id, .. } = &ev {
                            carried_over_tools.remove(id);
                            current_prompt_tools.remove(id);
                        }
                        if (preempt_sent
                            || stopping
                            || interrupted
                            || cancel_flush_deadline.is_some())
                            && is_synthetic_cancel_chunk(harness, &ev)
                        {
                            continue;
                        }
                        if attributable && is_turn_progress_event(&ev) {
                            saw_turn_progress = true;
                            if !stopping
                                && !interrupted
                                && pending_steer_cutover
                                    .as_ref()
                                    .is_some_and(|c| c.predecessor_settled)
                            {
                                pending_steer_cutover = None;
                                cutover_confirmed_now = true;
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
                        }
                        if !send(&event_tx, ev).await {
                            break 'main;
                        }
                    }
                    if turn.is_some() && !boilerplate && saw_turn_progress {
                        if let Some(PendingSteerCutover {
                            predecessor_rpc_id,
                            predecessor_settled: false,
                        }) = pending_steer_cutover
                        {
                            if let Some(sup) = superseded_prompts.get_mut(&predecessor_rpc_id) {
                                sup.had_progress = true;
                                if std::mem::take(&mut sup.instructions_attached) {
                                    prompt_instructions.acknowledge_sent(true);
                                }
                            }
                        } else if progress_seq == prompt_seq
                            && std::mem::take(&mut current_prompt.instructions_attached)
                        {
                            prompt_instructions.acknowledge_sent(true);
                        }
                    }
                    if cutover_confirmed_now
                        && turn.is_some()
                        && concurrent_prompt_steer
                        && !open_tools.is_empty()
                        && !stopping
                        && !interrupted
                        && !preempt_sent
                        && pending_steer_cutover.is_none()
                    {
                        queued_steers
                            .retain(|p| !is_stopped_steer(p.turn_gen, stopped_through_gen));
                        if let Some(next_prompt) = queued_steers.pop_front() {
                            dispatch_concurrent_steer!('main, next_prompt);
                        }
                    }
                    if harness == HarnessId::Antigravity && !boilerplate && turn.is_some() {
                        prompt_stall_deadline = if open_tools.is_empty() && questions.is_empty() {
                            prompt_stall.map(|d| tokio::time::Instant::now() + d)
                        } else {
                            None
                        };
                    }
                    if preempt_pending
                        && !preempt_sent
                        && turn.is_some()
                        && open_tools.is_empty()
                        && !queued_steers.is_empty()
                    {
                        client.notify("session/cancel", Some(cancel_params(harness, &session_id)));
                        questions.cancel_all(&client);
                        preempt_sent = true;
                        preempt_deadline = Some(tokio::time::Instant::now() + stop_timeout);
                    }
                }
                Some(Incoming::Request { id, method, params }) => {
                    prompt_stall_deadline = None;
                    if (preempt_sent || stopping || interrupted)
                        && method == "session/request_permission"
                        && params
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .is_none_or(|sid| sid == session_id)
                    {
                        client.respond(&id, json!({ "outcome": { "outcome": "cancelled" } }));
                    } else {
                        let req_tool_id = params
                            .get("toolCall")
                            .and_then(|t| t.get("toolCallId"))
                            .and_then(Value::as_str);
                        let req_attributable = method == "session/request_permission"
                            && params
                                .get("sessionId")
                                .and_then(Value::as_str)
                                .is_none_or(|sid| sid == session_id)
                            && req_tool_id.is_none_or(|tid| {
                                !carried_over_tools.contains(tid) && !closed_tools.contains(tid)
                            });
                        let mut cutover_confirmed_now = false;
                        if req_attributable
                            && !stopping
                            && !interrupted
                            && pending_steer_cutover
                                .as_ref()
                                .is_some_and(|c| c.predecessor_settled)
                        {
                            pending_steer_cutover = None;
                            cutover_confirmed_now = true;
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
                        for ev in handle_server_request_live(
                            &client,
                            id,
                            &method,
                            &params,
                            &request_input,
                            &session_id,
                            &mut questions,
                            access,
                            agent_name,
                        ) {
                            if !send(&event_tx, ev).await {
                                break 'main;
                            }
                        }
                        if cutover_confirmed_now
                            && turn.is_some()
                            && concurrent_prompt_steer
                            && !open_tools.is_empty()
                            && !stopping
                            && !interrupted
                            && !preempt_sent
                            && pending_steer_cutover.is_none()
                        {
                            queued_steers
                                .retain(|p| !is_stopped_steer(p.turn_gen, stopped_through_gen));
                            if let Some(next_prompt) = queued_steers.pop_front() {
                                dispatch_concurrent_steer!('main, next_prompt);
                            }
                        }
                    }
                }
                Some(Incoming::ResponseBarrier { id: rpc_id, outcome }) => {
                    if current_rpc_id == Some(rpc_id) {
                        current_rpc_barrier = Some((rpc_id, outcome));
                    } else {
                        if let Some(sup) = superseded_prompts.remove(&rpc_id) {
                            let cancelled_before_progress = outcome
                                .as_ref()
                                .ok()
                                .and_then(|r| r.get("stopReason"))
                                .and_then(Value::as_str)
                                == Some("cancelled")
                                && !sup.had_progress;
                            if outcome.is_ok()
                                && !cancelled_before_progress
                                && sup.instructions_attached
                            {
                                prompt_instructions.acknowledge_sent(true);
                            }
                            if let Ok(ref resp) = outcome
                                && let Some(usage) = usage_from_value(resp)
                                && !send(&event_tx, usage).await
                            {
                                break 'main;
                            }
                        }
                        if !stopping
                            && !interrupted
                            && let Some(cutover) = pending_steer_cutover.as_mut()
                            && cutover.predecessor_rpc_id == rpc_id
                        {
                            cutover.predecessor_settled = true;
                            carried_over_tools.extend(open_tools.iter().cloned());
                        }
                    }
                }
                Some(Incoming::Eof) | None => {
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
                        "promptRequired".to_owned()
                    }
                };
                if interrupted || stopping {
                } else if outcome != "promptRequired" {
                    prompt_instructions.acknowledge_sent(text.instructions_attached);
                    if turn.is_some() {
                        starve_deadline = None;
                        let mut consumer_gone = false;
                        while let Ok(inc) = incoming.try_recv() {
                            match inc {
                                Incoming::Notification { method, params } => {
                                    if params
                                        .get("sessionId")
                                        .and_then(Value::as_str)
                                        .is_some_and(|id| id != session_id)
                                    {
                                        continue;
                                    }
                                    let opens_tool = update_opens_tool(&method, &params);
                                    let events =
                                        session_update_events(&method, &params, &session_id, &mut subagents);
                                    for ev in events {
                                        track_open_tools(&ev, opens_tool, &mut open_tools, &mut closed_tools);
                                        if let AgentEvent::ToolResult { id, .. } = &ev {
                                            carried_over_tools.remove(id);
                                        }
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
                    if !is_stopped_steer(text.turn_gen, stopped_through_gen) {
                        queued_steers.push_back(text);
                    }
                } else {
                    if is_stopped_steer(text.turn_gen, stopped_through_gen) {
                        queued_steers
                            .retain(|p| !is_stopped_steer(p.turn_gen, stopped_through_gen));
                        while let Some(next_text) = steer_backlog.pop_front() {
                            if !is_stopped_steer(next_text.turn_gen, stopped_through_gen) {
                                queued_steers.push_back(next_text);
                            }
                        }
                        if !queued_steers.is_empty() {
                            cancel_flush_deadline = Some(tokio::time::Instant::now());
                        }
                        continue 'main;
                    }
                    turn_gen += 1;
                    turn_control.set_turn_gen(turn_gen);
                    if turn_control.take_pending_stop_for(turn_gen) {
                        note_stopped_gen(&mut stopped_through_gen, turn_gen);
                        if keep_after_stop(text.turn_gen, Some(turn_gen)) {
                            queued_steers.push_front(text);
                        }
                        queued_steers.retain(|p| keep_after_stop(p.turn_gen, Some(turn_gen)));
                        while let Some(next_text) = steer_backlog.pop_front() {
                            if keep_after_stop(next_text.turn_gen, Some(turn_gen)) {
                                queued_steers.push_back(next_text);
                            }
                        }
                        done_current = true;
                        completed_turn_gen = turn_gen;
                        if !send(&event_tx, AgentEvent::Done {
                            status: DoneStatus::Interrupted,
                            result: None,
                            error: None,
                            session_id: Some(session_id.clone()),
                        }).await {
                            break 'main;
                        }
                        if !queued_steers.is_empty() {
                            cancel_flush_deadline = Some(tokio::time::Instant::now());
                        }
                        continue 'main;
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
                    done_current = false;
                    carried_over_tools.extend(open_tools.drain());
                    current_prompt_tools.clear();
                    last_update_at = tokio::time::Instant::now();
                    prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    let mut text = text;
                    text.prepare(&mut prompt_instructions, prompt_transform, request.reasoning);
                    current_prompt = text;
                    let (rpc_id, next_turn) = prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        &current_prompt,
                        current_prompt_id.clone(),
                    );
                    current_rpc_id = Some(rpc_id);
                    current_rpc_barrier = None;
                    turn = Some(next_turn);
                }
                while let Some(mut next_text) = steer_backlog.pop_front() {
                    if is_stopped_steer(next_text.turn_gen, stopped_through_gen) {
                        continue;
                    }
                    if turn.is_some() && !interrupted {
                        next_text.prepare(
                            &mut prompt_instructions,
                            prompt_transform,
                            request.reasoning,
                        );
                        let fut = steering_call_future(&client, &session_id, &next_text);
                        steering_call = Some((next_text, fut));
                        break;
                    }
                    queued_steers.push_back(next_text);
                }
            },

            _ = tokio::time::sleep_until(
                cancel_flush_deadline.unwrap_or_else(tokio::time::Instant::now)
            ), if cancel_flush_deadline.is_some() && !interrupted => {
                cancel_flush_deadline = None;
                queued_steers.retain(|p| !is_stopped_steer(p.turn_gen, stopped_through_gen));
                if turn.is_none()
                    && let Some(mut text) = queued_steers.pop_front()
                {
                    turn_gen += 1;
                    turn_control.set_turn_gen(turn_gen);
                    if turn_control.take_pending_stop_for(turn_gen) {
                        note_stopped_gen(&mut stopped_through_gen, turn_gen);
                        if keep_after_stop(text.turn_gen, Some(turn_gen)) {
                            queued_steers.push_front(text);
                        }
                        queued_steers.retain(|p| keep_after_stop(p.turn_gen, Some(turn_gen)));
                        while let Some(next_text) = steer_backlog.pop_front() {
                            if keep_after_stop(next_text.turn_gen, Some(turn_gen)) {
                                queued_steers.push_back(next_text);
                            }
                        }
                        done_current = true;
                        completed_turn_gen = turn_gen;
                        if !send(&event_tx, AgentEvent::Done {
                            status: DoneStatus::Interrupted,
                            result: None,
                            error: None,
                            session_id: Some(session_id.clone()),
                        }).await {
                            break 'main;
                        }
                        if !queued_steers.is_empty() {
                            cancel_flush_deadline = Some(tokio::time::Instant::now());
                        }
                        continue 'main;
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
                    done_current = false;
                    carried_over_tools.extend(open_tools.drain());
                    current_prompt_tools.clear();
                    last_update_at = tokio::time::Instant::now();
                    prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    text.prepare(&mut prompt_instructions, prompt_transform, request.reasoning);
                    current_prompt = text;
                    let (rpc_id, next_turn) = prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        &current_prompt,
                        current_prompt_id.clone(),
                    );
                    current_rpc_id = Some(rpc_id);
                    current_rpc_barrier = None;
                    turn = Some(next_turn);
                } else if turn.is_none() && !steering_open {
                    break 'main;
                }
            },

            _ = tokio::time::sleep_until(
                starve_deadline.unwrap_or_else(tokio::time::Instant::now)
            ), if starve_deadline.is_some() && turn.is_some() && !interrupted => {
                starve_deadline = None;
                tracing::warn!(
                    target: "zeron_harness::acp",
                    "prompt response missing past turn-end evidence; settling \
                     the dead turn (and promoting any queued steer)"
                );
                turn = None;
                current_rpc_id = None;
                current_rpc_barrier = None;
                stop_deadline = None;
                if !stopping && turn_control.take_pending_stop_for(turn_gen) {
                    stopping = true;
                    note_stopped_gen(&mut stopped_through_gen, turn_gen);
                    filter_queues_after_stop(
                        Some(turn_gen),
                        &turn_control,
                        &mut queued_steers,
                        &mut steer_backlog,
                        &mut steering_call,
                        &mut deferred,
                        &mut deferred_check_deadline,
                        &mut released,
                    );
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
                superseded_prompts.clear();
                pending_steer_cutover = None;
                carried_over_tools.extend(open_tools.drain());
                current_prompt_tools.clear();
                done_current = true;
                completed_turn_gen = turn_gen;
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
                queued_steers.retain(|p| !is_stopped_steer(p.turn_gen, stopped_through_gen));
                if let Some(mut text) = queued_steers.pop_front() {
                    turn_gen += 1;
                    turn_control.set_turn_gen(turn_gen);
                    if turn_control.take_pending_stop_for(turn_gen) {
                        note_stopped_gen(&mut stopped_through_gen, turn_gen);
                        if keep_after_stop(text.turn_gen, Some(turn_gen)) {
                            queued_steers.push_front(text);
                        }
                        queued_steers.retain(|p| keep_after_stop(p.turn_gen, Some(turn_gen)));
                        while let Some(next_text) = steer_backlog.pop_front() {
                            if keep_after_stop(next_text.turn_gen, Some(turn_gen)) {
                                queued_steers.push_back(next_text);
                            }
                        }
                        done_current = true;
                        completed_turn_gen = turn_gen;
                        if !send(&event_tx, AgentEvent::Done {
                            status: DoneStatus::Interrupted,
                            result: None,
                            error: None,
                            session_id: Some(session_id.clone()),
                        }).await {
                            break 'main;
                        }
                        if !queued_steers.is_empty() {
                            cancel_flush_deadline = Some(tokio::time::Instant::now());
                        }
                        continue 'main;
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
                    done_current = false;
                    carried_over_tools.extend(open_tools.drain());
                    current_prompt_tools.clear();
                    last_update_at = tokio::time::Instant::now();
                    prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    text.prepare(&mut prompt_instructions, prompt_transform, request.reasoning);
                    current_prompt = text;
                    let (rpc_id, next_turn) = prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        &current_prompt,
                        current_prompt_id.clone(),
                    );
                    current_rpc_id = Some(rpc_id);
                    current_rpc_barrier = None;
                    turn = Some(next_turn);
                } else if !steering_open {
                    break 'main;
                }
            },

            _ = tokio::time::sleep_until(
                deferred_check_deadline.unwrap_or_else(tokio::time::Instant::now)
            ), if released.is_none() && !deferred.is_empty() && deferred_check_deadline.is_some() && !interrupted =>
            {
                if quiet!() {
                    released = deferred.pop_front();
                    deferred_check_deadline = (!deferred.is_empty())
                        .then(|| tokio::time::Instant::now() + Duration::from_millis(100));
                } else {
                    deferred_check_deadline =
                        Some(tokio::time::Instant::now() + Duration::from_millis(100));
                }
            },

            steer = async {
                match released.take() {
                    Some(msg) => Some(msg),
                    None => steering.recv().await,
                }
            }, if (released.is_some() || (steering_open && deferred.is_empty())) && !interrupted => match steer {
                Some(msg) => {
                    if is_stopped_steer(
                        turn_control.peek_steer_gen(msg.message_id.as_deref()),
                        stopped_through_gen,
                    ) {
                        let _ = turn_control.take_steer_gen(msg.message_id.as_deref());
                        continue 'main;
                    }
                    if msg.config.is_some() && !quiet!() {
                        deferred.push_back(msg);
                        if deferred_check_deadline.is_none() {
                            deferred_check_deadline =
                                Some(tokio::time::Instant::now() + Duration::from_millis(100));
                        }
                        continue 'main;
                    }
                    let msg_turn_gen = turn_control.take_steer_gen(msg.message_id.as_deref());
                    if let Some(next) = msg.config.as_deref() {
                        let selection = match (&devin_catalog, next.model.as_deref()) {
                            (Some(devin), Some(model)) => {
                                devin.selection(model, &next.model_options).await
                            }
                            _ => None,
                        };
                        enum ConfigWait {
                            Applied(Result<Value, HarnessError>),
                            Interrupted,
                            Stopped,
                        }
                        let wait_outcome = tokio::select! {
                            res = select_session_config(
                                &client,
                                &mut incoming,
                                rules,
                                &session_id,
                                session_options.clone(),
                                next,
                                selection,
                            ) => ConfigWait::Applied(res),
                            _ = interrupt.cancelled() => {
                                interrupt_sent = true;
                                interrupted = true;
                                ConfigWait::Interrupted
                            }
                            _ = async {
                                loop {
                                    let target = turn_control.stop_requested_for().await;
                                    let matches_this = target.is_none_or(|g| {
                                        msg_turn_gen.map_or(g > completed_turn_gen, |mg| g >= mg)
                                    });
                                    if matches_this {
                                        break;
                                    }
                                }
                            } => ConfigWait::Stopped,
                        };
                        let applied = match wait_outcome {
                            ConfigWait::Applied(res) => res,
                            ConfigWait::Interrupted => break 'main,
                            ConfigWait::Stopped if !concurrent_prompt_steer => {
                                deferred.clear();
                                deferred_check_deadline = None;
                                released = None;
                                done_current = true;
                                if !send(
                                    &event_tx,
                                    AgentEvent::Done {
                                        status: DoneStatus::Interrupted,
                                        result: None,
                                        error: None,
                                        session_id: Some(session_id.clone()),
                                    },
                                )
                                .await
                                {
                                    break 'main;
                                }
                                continue 'main;
                            }
                            ConfigWait::Stopped => {
                                done_current = true;
                                // An in-flight session/set_config_option or session/set_model RPC
                                // was abandoned mid-flight and may still be applied by the child.
                                // Retire the child cleanly after reporting Done(Interrupted) so no
                                // subsequent prompt can run under a drifted model or config.
                                let _ = send(
                                    &event_tx,
                                    AgentEvent::Done {
                                        status: DoneStatus::Interrupted,
                                        result: None,
                                        error: None,
                                        session_id: Some(session_id.clone()),
                                    },
                                )
                                .await;
                                break 'main;
                            }
                        };
                        match applied {
                            Ok(options) => {
                                session_options = options;
                                request.model = next.model.clone();
                                request.reasoning = next.reasoning;
                                request.model_options = next.model_options.clone();
                            }
                            Err(e) => {
                                let (prev, next) = rotate(&mut assistant_message_id);
                                let message = e.to_string();
                                done_current = true;
                                turn_gen += 1;
                                turn_control.set_turn_gen(turn_gen);
                                completed_turn_gen = turn_gen;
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
                    let mut prompt = PromptInput::raw(
                        msg.prompt,
                        &msg.attachments,
                        inline_images,
                        msg_turn_gen,
                    )
                    .await;
                    if turn.is_none() && cancel_flush_deadline.is_some() {
                        queued_steers.push_back(prompt);
                    } else if turn.is_none()
                        && (!open_tools.is_empty()
                            || (last_update_at.elapsed() < BUSY_RECENT
                                && prompt_settled_at
                                    .is_none_or(|settled| last_update_at > settled + OWN_TAIL)))
                    {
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
                        turn_gen += 1;
                        turn_control.set_turn_gen(turn_gen);
                        if turn_control.take_pending_stop_for(turn_gen) {
                            note_stopped_gen(&mut stopped_through_gen, turn_gen);
                            if keep_after_stop(prompt.turn_gen, Some(turn_gen)) {
                                queued_steers.push_back(prompt);
                            }
                            done_current = true;
                            completed_turn_gen = turn_gen;
                            if !send(&event_tx, AgentEvent::Done {
                                status: DoneStatus::Interrupted,
                                result: None,
                                error: None,
                                session_id: Some(session_id.clone()),
                            }).await {
                                break 'main;
                            }
                            if !queued_steers.is_empty() {
                                cancel_flush_deadline = Some(tokio::time::Instant::now());
                            }
                            continue 'main;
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
                        done_current = false;
                        carried_over_tools.extend(open_tools.drain());
                        current_prompt_tools.clear();
                        last_update_at = tokio::time::Instant::now();
                        prompt_seq += 1;
                        current_prompt_id =
                            prompt_complete_extension.then(|| format!("zeron-p{prompt_seq}"));
                        prompt_stall_deadline =
                            prompt_stall.map(|d| tokio::time::Instant::now() + d);
                        prompt.prepare(
                            &mut prompt_instructions,
                            prompt_transform,
                            request.reasoning,
                        );
                        current_prompt = prompt;
                        let (rpc_id, next_turn) = prompt_turn(
                            client.clone(),
                            session_id.clone(),
                            &current_prompt,
                            current_prompt_id.clone(),
                        );
                        current_rpc_id = Some(rpc_id);
                        current_rpc_barrier = None;
                        turn = Some(next_turn);
                    } else if steer_ext {
                        if steering_call.is_some() {
                            steer_backlog.push_back(prompt);
                        } else {
                            prompt.prepare(
                                &mut prompt_instructions,
                                prompt_transform,
                                request.reasoning,
                            );
                            let fut = steering_call_future(&client, &session_id, &prompt);
                            steering_call = Some((prompt, fut));
                        }
                    } else if concurrent_prompt_steer
                        && !open_tools.is_empty()
                        && !stopping
                        && !preempt_sent
                        && pending_steer_cutover.is_none()
                    {
                        // Preserve strict FIFO ordering with the engine's routed_steers ledger:
                        // never let a newly arriving steer overtake older messages already in
                        // `queued_steers`.
                        queued_steers
                            .retain(|p| !is_stopped_steer(p.turn_gen, stopped_through_gen));
                        queued_steers.push_back(prompt);
                        let next_prompt = queued_steers.pop_front().expect("just pushed");
                        dispatch_concurrent_steer!('main, next_prompt);
                    } else {
                        queued_steers.push_back(prompt);
                        preempt_pending = preempt_steers;
                        if preempt_pending
                            && !preempt_sent
                            && open_tools.is_empty()
                        {
                            client.notify("session/cancel", Some(cancel_params(harness, &session_id)));
                            questions.cancel_all(&client);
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

            target_gen = turn_control.stop_requested_for(), if !interrupted => {
                if turn.is_some() {
                    if let Some(g) = target_gen
                        && g != turn_gen
                    {
                        if g > turn_gen {
                            continue 'main;
                        }
                        note_stopped_gen(&mut stopped_through_gen, g);
                        if current_prompt.turn_gen.is_none_or(|pg| pg > g) {
                            continue 'main;
                        }
                    }
                } else if let Some(g) = target_gen && g <= completed_turn_gen {
                    note_stopped_gen(&mut stopped_through_gen, g);
                    continue 'main;
                }
                if let Some(g) = target_gen {
                    note_stopped_gen(&mut stopped_through_gen, g);
                } else if turn.is_some() {
                    note_stopped_gen(&mut stopped_through_gen, turn_gen);
                }
                superseded_prompts.clear();
                pending_steer_cutover = None;
                let dropped_any = filter_queues_after_stop(
                    target_gen,
                    &turn_control,
                    &mut queued_steers,
                    &mut steer_backlog,
                    &mut steering_call,
                    &mut deferred,
                    &mut deferred_check_deadline,
                    &mut released,
                );
                let had_cancel_flush = cancel_flush_deadline.take().is_some();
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
                    if let Some(target) = target_gen {
                        if !dropped_any
                            && !had_cancel_flush
                            && released.is_none()
                            && deferred.is_empty()
                        {
                            while let Ok(msg) = steering.try_recv() {
                                let g = turn_control.peek_steer_gen(msg.message_id.as_deref());
                                if keep_after_stop(g, Some(target)) {
                                    released = Some(msg);
                                    break;
                                }
                                let _ = turn_control.take_steer_gen(msg.message_id.as_deref());
                            }
                        }
                        turn_gen = turn_gen.max(target);
                        turn_control.set_turn_gen(turn_gen);
                    }
                    while let Some(next_text) = steer_backlog.pop_front() {
                        if !is_stopped_steer(next_text.turn_gen, stopped_through_gen) {
                            queued_steers.push_back(next_text);
                        }
                    }
                    if !open_tools.is_empty() {
                        client.notify("session/cancel", Some(cancel_params(harness, &session_id)));
                    }
                    done_current = true;
                    completed_turn_gen = turn_gen;
                    if !send(&event_tx, AgentEvent::Done {
                        status: DoneStatus::Interrupted,
                        result: None,
                        error: None,
                        session_id: Some(session_id.clone()),
                    }).await {
                        break 'main;
                    }
                    if !queued_steers.is_empty() {
                        cancel_flush_deadline = Some(tokio::time::Instant::now());
                    }
                }
            },

            _ = interrupt.cancelled(), if !interrupt_sent => {
                superseded_prompts.clear();
                pending_steer_cutover = None;
                deferred.clear();
                deferred_check_deadline = None;
                interrupt_sent = true;
                interrupted = true;
                if turn.is_some() {
                    client.notify("session/cancel", Some(cancel_params(harness, &session_id)));
                    questions.cancel_all(&client);
                    if let Some(pid) = crate::process::signal_target(&child) {
                        escalation_target = Some(pid);
                        escalation_deadline = Some(tokio::time::Instant::now() + interrupt_grace);
                    }
                } else {
                    break 'main;
                }
            },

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
                    interrupted = true;
                    break 'main;
                }
            },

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

            _ = tokio::time::sleep_until(escalation_deadline.unwrap_or_else(tokio::time::Instant::now)),
                if escalation_deadline.is_some() => {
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

        ensure_antigravity_oauth_token(home.path()).unwrap();
        let migrated: Value = serde_json::from_slice(
            &std::fs::read(antigravity_oauth_token_file(home.path())).unwrap(),
        )
        .unwrap();
        assert_eq!(migrated["auth_method"], "consumer");
        assert_eq!(migrated["token"]["refresh_token"], "grt");
        assert_eq!(migrated["token"]["access_token"], "expired");

        std::fs::remove_file(&file).unwrap();
        assert!(antigravity_reads_token_file(home.path()));

        // Cloud Runner writes access-token-only files without a refresh_token (no expiry or future expiry).
        std::fs::write(
            antigravity_oauth_token_file(home.path()),
            r#"{"token":{"access_token":"ya29.cloud","refresh_token":""},"auth_method":"consumer"}"#,
        )
        .unwrap();
        assert!(antigravity_reads_token_file(home.path()));
        std::fs::write(
            antigravity_oauth_token_file(home.path()),
            r#"{"token":{"access_token":"ya29.cloud","refresh_token":"","expiry":"2099-01-01T00:00:00Z"},"auth_method":"consumer"}"#,
        )
        .unwrap();
        assert!(antigravity_reads_token_file(home.path()));

        // Explicitly elapsed access-only credentials must NOT force file storage / block Keychain,
        // and migration must overwrite them when a valid legacy refresh_token exists.
        std::fs::write(
            antigravity_oauth_token_file(home.path()),
            r#"{"token":{"access_token":"ya29.stale","refresh_token":"","expiry":"2020-01-01T00:00:00Z"},"auth_method":"consumer"}"#,
        )
        .unwrap();
        assert!(!antigravity_reads_unified_token_file(home.path()));
        assert!(!antigravity_reads_token_file(home.path()));

        // Legacy access-only file with explicitly elapsed expiry is also unusable.
        std::fs::write(
            &file,
            r#"{"token":"ya29.legacy-stale","refresh_token":"","expiry":"2020-01-01T00:00:00"}"#,
        )
        .unwrap();
        assert!(!antigravity_reads_legacy_token_file(home.path()));
        assert!(!antigravity_reads_token_file(home.path()));

        // Migration replaces an elapsed access-only unified file when a valid legacy refresh_token exists.
        std::fs::write(&file, r#"{"refresh_token":"grt-migrated","client_id":"c"}"#).unwrap();
        ensure_antigravity_oauth_token(home.path()).unwrap();
        let replaced: Value = serde_json::from_slice(
            &std::fs::read(antigravity_oauth_token_file(home.path())).unwrap(),
        )
        .unwrap();
        assert_eq!(replaced["token"]["refresh_token"], "grt-migrated");
        assert!(antigravity_reads_unified_token_file(home.path()));
        std::fs::remove_file(&file).unwrap();

        // Empty, corrupt, or expired-sentinel-only files must NOT force file storage / block Keychain.
        std::fs::write(
            antigravity_oauth_token_file(home.path()),
            r#"{"token":{"access_token":"expired","refresh_token":""},"auth_method":"consumer"}"#,
        )
        .unwrap();
        assert!(!antigravity_reads_token_file(home.path()));
        std::fs::write(antigravity_oauth_token_file(home.path()), "not json").unwrap();
        assert!(!antigravity_reads_token_file(home.path()));
    }

    #[test]
    fn with_antigravity_token_lock_creates_lock_dir_and_propagates_lock_errors() {
        // 1. Fresh home without `antigravity-acp` still creates and acquires `.token.lock`.
        let fresh_home = tempfile::tempdir().unwrap();
        let lock_path = fresh_home.path().join("antigravity-acp").join(".token.lock");
        assert!(!lock_path.parent().unwrap().exists());
        let ran = with_antigravity_token_lock(fresh_home.path(), || {
            assert!(lock_path.is_file(), ".token.lock must exist while locked");
            let probe = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&lock_path)
                .unwrap();
            assert!(
                matches!(
                    probe.try_lock(),
                    Err(std::fs::TryLockError::WouldBlock)
                ),
                "OS file lock must be held even when antigravity-acp did not exist beforehand"
            );
            true
        })
        .expect("fresh home lock succeeds");
        assert!(ran);

        // 2. When `.token.lock` cannot be opened (e.g. it is a directory), the lock returns Err
        //    and never executes the closure or mutates token files.
        let blocked_home = tempfile::tempdir().unwrap();
        let acp_dir = blocked_home.path().join("antigravity-acp");
        std::fs::create_dir_all(acp_dir.join(".token.lock")).unwrap();
        std::fs::write(
            antigravity_token_file(blocked_home.path()),
            r#"{"refresh_token":"1//should-not-migrate","client_id":"c"}"#,
        )
        .unwrap();
        let mut closure_ran = false;
        let err = with_antigravity_token_lock(blocked_home.path(), || {
            closure_ran = true;
        })
        .expect_err("unopenable .token.lock must fail");
        assert!(!closure_ran, "closure must not run without the lock ({err})");
        assert!(
            ensure_antigravity_oauth_token(blocked_home.path()).is_err(),
            "migration must propagate lock error"
        );
        assert!(
            !antigravity_oauth_token_file(blocked_home.path()).exists(),
            "token file must not be created when lock acquisition fails"
        );

        // 3. When `antigravity-acp` is a regular file, create_dir_all fails and closure never runs.
        let file_collision_home = tempfile::tempdir().unwrap();
        std::fs::write(file_collision_home.path().join("antigravity-acp"), "blocker").unwrap();
        let mut collision_ran = false;
        assert!(
            with_antigravity_token_lock(file_collision_home.path(), || {
                collision_ran = true;
            })
            .is_err()
        );
        assert!(!collision_ran);
    }

    #[test]
    fn antigravity_archive_pins_1_5_24_and_retains_1_5_15_legacy_pin() {
        if let Some(pin) = antigravity_archive() {
            assert_eq!(pin.version, "1.5.24");
            assert!(is_sha512_hex(pin.sha512), "invalid sha512: {}", pin.sha512);
            assert!(is_google_release_url(pin.url), "invalid url: {}", pin.url);
        }
        if let Some(legacy) = antigravity_legacy_1_5_15_archive() {
            assert_eq!(legacy.version, "1.5.15");
            assert!(is_sha512_hex(legacy.sha512));
        }
    }

    #[test]
    fn antigravity_1_5_24_auto_mode_and_native_system_prompt_helpers() {
        let session = json!({
            "configOptions": [{
                "id": "mode",
                "category": "mode",
                "type": "select",
                "currentValue": "default",
                "options": [
                    {"value": "default"},
                    {"value": "accept-edits"},
                    {"value": "auto"},
                    {"value": "plan"}
                ]
            }]
        });
        assert_eq!(
            config_option_sets(
                HarnessId::Antigravity,
                &session,
                None,
                &[],
                &serde_json::Map::new(),
                AccessMode::Auto
            ),
            vec![("mode".into(), json!({ "value": "auto" }))]
        );
        assert_eq!(
            config_option_sets(
                HarnessId::Antigravity,
                &session,
                None,
                &[],
                &serde_json::Map::new(),
                AccessMode::Supervised
            ),
            vec![]
        );
        let grok_session = json!({
            "configOptions": [{
                "id": "mode",
                "category": "mode",
                "type": "select",
                "currentValue": "auto",
                "options": [{"value": "default"}, {"value": "auto"}]
            }]
        });
        assert_eq!(
            config_option_sets(
                HarnessId::Grok,
                &grok_session,
                None,
                &[],
                &serde_json::Map::new(),
                AccessMode::Auto
            ),
            vec![("mode".into(), json!({ "value": "default" }))]
        );

        let init_with_append = json!({
            "agentCapabilities": {
                "_meta": {
                    "antigravity": {
                        "systemPrompt": { "append": true }
                    }
                }
            }
        });
        let base = json!({ "cwd": "/tmp", "mcpServers": [] });
        let enriched = with_antigravity_system_prompt(
            &init_with_append,
            HarnessId::Antigravity,
            Some("use zeron cli"),
            base.clone(),
        );
        assert_eq!(
            enriched.pointer("/_meta/antigravity/systemPrompt/append"),
            Some(&json!("use zeron cli"))
        );
        assert_eq!(
            with_antigravity_system_prompt(
                &json!({ "agentCapabilities": {} }),
                HarnessId::Antigravity,
                Some("use zeron cli"),
                base.clone(),
            ),
            base
        );
    }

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

    #[tokio::test]
    async fn antigravity_live_release_is_refused_when_it_misreports_its_version() {
        if std::env::var_os("ZERON_TEST_AGY_LIVE_SIGNED").is_none() {
            return;
        }
        let pin = antigravity_archive().unwrap();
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
        assert_eq!(
            restore_method(&json!({}), HarnessId::Hermes),
            "session/load"
        );
    }

    #[test]
    fn only_a_missing_session_is_unrestorable() {
        let error = |message: &str| HarnessError::Protocol(format!("session/load: {message}"));
        let grok_missing = r#"Path not found. (code -32603): {"detail":"No such file or directory (os error 2)","code":"FS_NOT_FOUND"}"#;
        assert!(session_unrestorable(HarnessId::Grok, &error(grok_missing)));
        assert!(!session_unrestorable(
            HarnessId::Devin,
            &error(grok_missing)
        ));
        for missing in [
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
        let grok = json!({
            "authMethods": [
                { "id": "cached_token", "name": "cached_token" },
                { "id": "grok.com", "name": "Grok" },
            ],
            "_meta": { "defaultAuthMethodId": "cached_token" },
        });
        assert_eq!(run_auth_method(&grok), Ok(Some("cached_token".into())));
        let devin = json!({
            "authMethods": [{ "id": "devin-browser", "name": "Log in with browser" }],
        });
        assert_eq!(run_auth_method(&devin), Ok(None));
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
        assert!(auto["_meta"].get("yoloMode").is_none());
        let merged = with_permission_meta(
            HarnessId::Grok,
            AccessMode::Auto,
            json!({ "cwd": "/w", "_meta": { "other": 1 } }),
        );
        assert_eq!(merged["_meta"], json!({ "other": 1, "autoMode": true }));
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
        assert_eq!(
            config_option_sets(
                HarnessId::ClaudeCode,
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
        assert_eq!(
            config_option_sets(
                HarnessId::ClaudeCode,
                &response,
                None,
                &["xhigh", "max"],
                &no_opts,
                full
            ),
            vec![("effort".to_owned(), json!({ "value": "max" }))]
        );
        let mut opts = serde_json::Map::new();
        opts.insert("contextWindow".into(), json!("1m"));
        opts.insert("fastMode".into(), json!("on"));
        assert_eq!(
            config_option_sets(
                HarnessId::ClaudeCode,
                &response,
                Some("claude-opus-5"),
                &["high"],
                &opts,
                full
            ),
            vec![
                ("model".to_owned(), json!({ "value": "claude-opus-5[1m]" })),
                (
                    "fast_mode".to_owned(),
                    json!({ "type": "boolean", "value": true })
                ),
            ]
        );
        assert_eq!(
            config_option_sets(
                HarnessId::ClaudeCode,
                &response,
                Some("claude-sonnet-5"),
                &["high"],
                &no_opts,
                full
            ),
            Vec::new()
        );
        assert_eq!(
            config_option_sets(
                HarnessId::ClaudeCode,
                &response,
                Some("gpt-5.6-sol"),
                &[],
                &no_opts,
                full
            ),
            Vec::new()
        );
        assert_eq!(
            config_option_sets(
                HarnessId::ClaudeCode,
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
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["gpt-5.6-sol", "gpt-5.6-terra"]
        );
        assert_eq!(models[0].label, "GPT-5.6-Sol");
        assert_eq!(models[0].description.as_deref(), Some("Frontier"));
        assert!(models[0].reasoning_levels.contains(&ReasoningLevel::Ultra));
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
        assert_eq!(models[0].label, "Opus");
        let window = models[0].options.iter().find(|o| o.id == "contextWindow");
        assert_eq!(window.map(|o| o.default_choice.as_str()), Some("1m"));
        assert!(
            models[1]
                .options
                .iter()
                .any(|o| o.id == "contextWindow" && o.default_choice == "1m")
        );
        assert!(models[2].options.is_empty());
        assert!(models[3].options.is_empty());
    }

    #[test]
    fn claude_aliases_enrich_from_the_curated_catalog() {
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
        assert!(
            models[1]
                .reasoning_levels
                .contains(&ReasoningLevel::Ultracode)
        );
        assert!(models[3].reasoning_levels.contains(&ReasoningLevel::XHigh));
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
        assert!(models[0].options.iter().any(|o| o.id == "serviceTier"));
        assert!(models[1].options.is_empty());
    }

    #[test]
    fn codex_exec_approval_options_are_not_a_question() {
        let options = vec![
            json!({ "optionId": "allow_once", "name": "Allow Once", "kind": "allow_once" }),
            json!({ "optionId": "allow_always", "name": "Allow for Session", "kind": "allow_always" }),
            json!({ "optionId": "allow_prefix", "name": "Allow Commands Starting With `cargo test`", "kind": "allow_always" }),
            json!({ "optionId": "reject", "name": "Reject", "kind": "reject_once" }),
        ];
        assert!(!is_user_question(&options));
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
            config_option_sets(HarnessId::Codex, &codex, None, &[], &no_opts, full),
            vec![("mode".to_owned(), json!({ "value": "agent-full-access" }))]
        );
    }

    #[test]
    fn mode_config_option_keeps_a_run_that_asks_in_the_asking_mode() {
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
        opts.insert("mode".into(), json!("yolo"));
        let sets = |current, access| {
            config_option_sets(
                HarnessId::Antigravity,
                &antigravity(current),
                None,
                &[],
                &opts,
                access,
            )
        };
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
        assert_eq!(effort_variant_id(&live, "gemini-4-neon", Some(XHigh)), "gemini-4-neon-xhigh");
        assert_eq!(effort_variant_id(&live, "gemini-4-carbon", Some(XHigh)), "gemini-4-carbon-high");
    }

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

    #[test]
    fn grouped_config_options_discover_models_and_providers() {
        let session = json!({
            "configOptions": [
                {
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "[\"provider-a\",\"alpha/model-fast\"]",
                    "options": [
                        {
                            "group": "provider-a",
                            "name": "Provider A",
                            "options": [
                                {
                                    "value": "[\"provider-a\",\"alpha/model-fast\"]",
                                    "name": "DeepSeek V4 Flash"
                                },
                                {
                                    "value": "[\"provider-a\",\"beta/model-pro\"]",
                                    "name": "GPT 6.2 Sol"
                                }
                            ]
                        }
                    ]
                },
                {
                    "id": "reasoning_effort",
                    "name": "Reasoning effort",
                    "category": "thought_level",
                    "type": "select",
                    "currentValue": "high",
                    "options": [
                        { "value": "off", "name": "Off" },
                        { "value": "low", "name": "Low" },
                        { "value": "high", "name": "High" },
                        { "value": "max", "name": "Max" }
                    ]
                }
            ]
        });
        let models = models_from_session(&session, &[]);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "[\"provider-a\",\"alpha/model-fast\"]");
        assert_eq!(models[0].label, "DeepSeek V4 Flash");
        assert_eq!(
            models[0].provider,
            Some(zeron_proto::ModelProvider {
                id: "provider-a".into(),
                name: "Provider A".into(),
            })
        );
        assert_eq!(
            models[0].reasoning_levels,
            vec![ReasoningLevel::Low, ReasoningLevel::High, ReasoningLevel::Max]
        );
        assert_eq!(models[1].id, "[\"provider-a\",\"beta/model-pro\"]");
        assert_eq!(
            models[1].provider,
            Some(zeron_proto::ModelProvider {
                id: "provider-a".into(),
                name: "Provider A".into(),
            })
        );
    }

    #[test]
    fn grouped_config_options_validate_and_select_model() {
        let session = json!({
            "configOptions": [
                {
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "[\"deepseek-official\",\"deepseek-v4-flash\"]",
                    "options": [
                        {
                            "group": "provider-a",
                            "name": "Provider A",
                            "options": [
                                {
                                    "value": "[\"provider-a\",\"alpha/model-fast\"]",
                                    "name": "DeepSeek V4 Flash"
                                }
                            ]
                        }
                    ]
                },
                {
                    "id": "reasoning_effort",
                    "name": "Reasoning effort",
                    "category": "thought_level",
                    "type": "select",
                    "currentValue": "low",
                    "options": [
                        { "value": "low", "name": "Low" },
                        { "value": "high", "name": "High" }
                    ]
                }
            ]
        });
        let opts = serde_json::Map::new();
        let requested = "[\"provider-a\",\"alpha/model-fast\"]";
        assert!(validate_config_model_selection(&session, Some(requested), &opts).is_ok());
        let agent = zeron_proto::RegistryAgent::new("example.agent").expect("valid registry id");
        let sets = config_option_sets(
            HarnessId::Registry(agent),
            &session,
            Some(requested),
            &["high"],
            &opts,
            AccessMode::FullAccess,
        );
        assert_eq!(
            sets,
            vec![
                ("model".to_owned(), json!({ "value": requested })),
                ("reasoning_effort".to_owned(), json!({ "value": "high" })),
            ]
        );
    }
}

fn is_turn_progress_event(ev: &AgentEvent) -> bool {
    match ev {
        AgentEvent::TextDelta { text } | AgentEvent::ReasoningDelta { text } => !text.is_empty(),
        AgentEvent::ToolCall { .. } | AgentEvent::ToolResult { .. } => true,
        _ => false,
    }
}
