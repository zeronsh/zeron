use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use zeron_proto::{
    AgentAccount, AgentAccountWarning, AgentAccountsSnapshot, AgentAuthKind, AgentLoginMode,
    AgentLoginPoll, AgentLoginStart, AgentLoginStatus, AgentUsageWindow, CodexResetCredit,
    CodexResetCredits, CodexResetOutcome, HarnessId,
};

use crate::repos::home_dir;
use crate::sign_in_catalog::CatalogPublisher;
use crate::{EngineError, new_id, now_ms};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayedCallback {
    pub status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
}

mod codex_homes;
mod limit_switch;
mod api_keys;
mod muse;
mod pins;
#[cfg(test)]
pub(crate) use limit_switch::fixtures as limit_fixtures;
pub use limit_switch::{FRESH_USAGE_MS, LimitSwitch, account_label, headroom, pick_switch_account};
mod oauth;
mod registry_login;
#[cfg(test)]
mod provider_tests;
pub(crate) use api_keys::{HERMES_KEY_TIMEOUT, key_name, name_holds_key};
pub use muse::MuseRunEnvironment;
pub use pins::{ChatPin, PinHook, PinRunEnvironment};
mod stores;
mod usage;

const CLAUDE_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const CLAUDE_REDIRECT: &str = "https://console.anthropic.com/oauth/code/callback";
const CLAUDE_SCOPES: &str = "org:create_api_key user:profile user:inference";
const CLAUDE_TOKEN_URL: &str = "https://console.anthropic.com/v1/oauth/token";
const CLAUDE_PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";
const CLAUDE_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const CLAUDE_LOOPBACK_AUTHORIZE_URL: &str = "https://claude.com/cai/oauth/authorize";
const CLAUDE_LOOPBACK_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const CLAUDE_LOOPBACK_SUCCESS_URL: &str =
    "https://platform.claude.com/oauth/code/success?app=claude-code";
const CLAUDE_LOOPBACK_SCOPES: &str = "org:create_api_key user:profile user:inference \
     user:sessions:claude_code user:mcp_servers user:file_upload user:plugins";
const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const CODEX_RESET_CREDITS_URL: &str =
    "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits";
const CODEX_CONSUME_RESET_URL: &str =
    "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits/consume";
const CURSOR_CURRENT_PERIOD_USAGE: &str = "aiserver.v1.DashboardService/GetCurrentPeriodUsage";
const CURSOR_SAND_USAGE: &str = "aiserver.v1.DashboardService/GetSandUsageStatus";
const CURSOR_DEFAULT_BACKEND: &str = "https://api2.cursor.sh";

const CLAUDE_SHARED_CREDENTIAL_KEYS: &[&str] = &[
    "mcpOAuth",
    "mcpOAuthClientConfig",
    "mcpXaaIdp",
    "mcpXaaIdpConfig",
    "pluginSecrets",
];

const FORCED_MIN_INTERVAL: Duration = Duration::from_secs(30);
const CLAUDE_REFRESH_LOCK_WAIT: Duration = Duration::from_secs(45);
const CLAUDE_CREDENTIALS_TTL: Duration = Duration::from_secs(10);
const FLOW_TTL: Duration = Duration::from_secs(15 * 60);
const HTTP_TIMEOUT: Duration = Duration::from_secs(8);

const IDENTITY_RETRY: Duration = Duration::from_secs(5 * 60);
const MAX_IDENTITY_CACHE_ENTRIES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClaudeCredentialOwnership {
    Verified,
    Mismatch,
    Unverified,
}

#[cfg(test)]
static BEFORE_CREATE_NEW_COMMIT: Mutex<Option<Box<dyn FnOnce() + Send>>> = Mutex::new(None);

#[cfg(test)]
static BEFORE_EXISTING_WRITE_COMMIT: Mutex<Option<Box<dyn FnOnce() -> bool + Send>>> =
    Mutex::new(None);

#[cfg(test)]
static CREATE_NEW_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone)]
enum IdentityLookup {
    Known(String, SlotProfile, Option<String>),
    Failed(Instant),
}

#[derive(Debug, Clone)]
pub struct AgentAccountsConfig {
    pub data_dir: PathBuf,
    pub claude_config_dir: PathBuf,
    pub claude_config_file: PathBuf,
    pub codex_home: PathBuf,
    pub cursor_sdk_auth_file: PathBuf,
    pub claude_keychain_service: Option<String>,
    pub antigravity_home: Option<PathBuf>,
    pub antigravity_keychain: bool,
    pub grok_home: PathBuf,
    pub devin_credentials_file: PathBuf,
    pub opencode_auth_file: PathBuf,
    pub pi_agent_dir: PathBuf,
    pub hermes_home: PathBuf,
    pub muse_config_root: PathBuf,
}

impl AgentAccountsConfig {
    pub fn detect(data_dir: &Path) -> Self {
        let env_dir = |name: &str| {
            std::env::var_os(name)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        };
        let claude_dir = env_dir("CLAUDE_CONFIG_DIR");
        let claude_config_file = match &claude_dir {
            Some(dir) => dir.join(".claude.json"),
            None => home_dir().join(".claude.json"),
        };
        let keychain = cfg!(target_os = "macos") && !crate::runner::is_cloud_platform();
        Self {
            data_dir: data_dir.to_path_buf(),
            claude_keychain_service: keychain
                .then(|| claude_keychain_service(claude_dir.as_deref())),
            claude_config_dir: claude_dir.unwrap_or_else(|| home_dir().join(".claude")),
            claude_config_file,
            codex_home: env_dir("CODEX_HOME").unwrap_or_else(|| home_dir().join(".codex")),
            cursor_sdk_auth_file: home_dir().join(".cursor").join("sdk").join("auth.json"),
            antigravity_home: zeron_harness::acp::antigravity_home().ok(),
            antigravity_keychain: keychain
                && std::env::var_os("AGY_ACP_FORCE_FILE_STORAGE")
                    .is_none_or(|v| !matches!(v.to_str(), Some("1" | "true"))),
            grok_home: stores::default_grok_home(),
            devin_credentials_file: stores::default_devin_credentials_file(),
            opencode_auth_file: stores::default_opencode_auth_file(),
            pi_agent_dir: stores::default_pi_agent_dir(),
            hermes_home: stores::default_hermes_home(),
            muse_config_root: std::env::var_os("XDG_CONFIG_HOME")
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home_dir().join(".config")),
        }
    }

    #[doc(hidden)]
    pub fn isolated(root: &Path) -> Self {
        Self {
            data_dir: root.join("data"),
            claude_config_dir: root.join("claude"),
            claude_config_file: root.join("claude.json"),
            codex_home: root.join("codex"),
            cursor_sdk_auth_file: root.join("cursor-sdk").join("auth.json"),
            claude_keychain_service: None,
            antigravity_home: Some(root.join("gemini")),
            antigravity_keychain: false,
            grok_home: root.join("grok"),
            devin_credentials_file: root.join("devin").join("credentials.toml"),
            opencode_auth_file: root.join("opencode").join("auth.json"),
            pi_agent_dir: root.join("pi"),
            hermes_home: root.join("hermes"),
            muse_config_root: root.join("xdg-config"),
        }
    }

    fn claude_creds_file(&self) -> PathBuf {
        self.claude_config_dir.join(".credentials.json")
    }

    fn codex_auth_file(&self) -> PathBuf {
        self.codex_home.join("auth.json")
    }

    fn root_dir(&self) -> PathBuf {
        self.data_dir.join("agent-accounts")
    }

    fn private_root(&self) -> std::io::Result<PathBuf> {
        let root = self.root_dir();
        private_dir(&root)?;
        Ok(root)
    }

    fn usage_cache_file(&self) -> PathBuf {
        self.root_dir().join("usage-cache.json")
    }
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => {}
            Err(err) => return Err(err),
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

fn claude_keychain_service(config_dir: Option<&Path>) -> String {
    match config_dir {
        None => "Claude Code-credentials".to_string(),
        Some(dir) => {
            let digest = Sha256::digest(dir.to_string_lossy().as_bytes());
            format!(
                "Claude Code-credentials-{}",
                &crate::repos::hex(&digest)[..8]
            )
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SlotProfile {
    email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    organization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<String>,
    auth_kind: AgentAuthKind,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Slot {
    id: String,
    harness: HarnessId,
    account_key: String,
    profile: SlotProfile,
    credentials: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claude_config: Option<serde_json::Value>,
    saved_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    created_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    store_key: Option<String>,
    /// Cursor only: the Cursor user the slot's key belongs to, learned from
    /// the session its usage probe exchanges the key for. Its account key
    /// may be the key's own digest (a store that names no email), so this
    /// is what tells a re-login of the same account from another account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    credentials_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_fingerprint: Option<String>,
}

#[derive(Debug, Clone)]
struct Detected {
    account_key: String,
    profile: SlotProfile,
    credentials: Option<serde_json::Value>,
    claude_config: Option<serde_json::Value>,
    store_key: Option<String>,
    identity_known: bool,
    credentials_verified: bool,
}

impl Detected {
    fn known(account_key: String, profile: SlotProfile, credentials: serde_json::Value) -> Self {
        Self {
            account_key,
            profile,
            credentials: Some(credentials),
            claude_config: None,
            store_key: None,
            identity_known: true,
            credentials_verified: false,
        }
    }

    fn keyed(mut self, store_key: &str) -> Self {
        self.store_key = Some(store_key.to_string());
        self
    }
}

pub type CaptureSink = Arc<
    dyn Fn(serde_json::Value) -> futures::future::BoxFuture<'static, Result<(), String>>
        + Send
        + Sync,
>;

enum LoginFlow {
    Claude {
        verifier: String,
        state: String,
        started_at: Instant,
        capture: Option<CaptureSink>,
    },
    Spawned {
        harness: HarnessId,
        child: Arc<Mutex<Option<zeron_harness::process::Child>>>,
        home: PathBuf,
        completion: SpawnedCompletion,
        started_at: Instant,
        output: Arc<Mutex<String>>,
        exit: Arc<Mutex<Option<Option<i32>>>>,
        scan_url: fn(&str) -> Option<String>,
        requester: Option<String>,
    },
    Task {
        harness: HarnessId,
        started_at: Instant,
        state: Arc<Mutex<TaskLoginState>>,
        handle: tokio::task::JoinHandle<()>,
        home: Option<PathBuf>,
        port: Option<u16>,
    },
    AntigravityPaste {
        state: AntigravityPasteState,
        started_at: Instant,
    },
    Installing {
        harness: HarnessId,
        started_at: Instant,
        state: Arc<Mutex<TaskLoginState>>,
        handle: tokio::task::JoinHandle<()>,
        inner: Arc<Mutex<Option<String>>>,
    },
}

enum AntigravityPasteState {
    Ready {
        login: Arc<tokio::sync::Mutex<Option<zeron_harness::acp::AntigravityPasteLogin>>>,
        home: PathBuf,
        capture: Option<CaptureSink>,
        catalog: Option<CatalogPublisher>,
    },
    Committing {
        cancelled: Arc<std::sync::atomic::AtomicBool>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpawnedCompletion {
    CredentialFile,
    ExitSuccess,
}

#[derive(Default)]
struct TaskLoginState {
    url: Option<String>,
    message: Option<String>,
    code: Option<String>,
    outcome: Option<Result<(), String>>,
    requester: Option<String>,
}

#[derive(Clone)]
#[doc(hidden)]
pub struct SignInInstaller {
    pub installed: Arc<dyn Fn(HarnessId) -> bool + Send + Sync>,
    pub install: Arc<
        dyn Fn(HarnessId) -> futures::future::BoxFuture<'static, Result<(), String>> + Send + Sync,
    >,
}

const INSTALLED_SIGN_IN_POLL: Duration = Duration::from_millis(500);

fn sign_in_runs_cli(harness: HarnessId) -> bool {
    matches!(
        harness,
        HarnessId::Codex
            | HarnessId::Cursor
            | HarnessId::Grok
            | HarnessId::Devin
            | HarnessId::Hermes
            | HarnessId::Muse
            | HarnessId::Antigravity
    )
}

impl LoginFlow {
    fn started_at(&self) -> Instant {
        match self {
            LoginFlow::Claude { started_at, .. }
            | LoginFlow::Spawned { started_at, .. }
            | LoginFlow::Task { started_at, .. }
            | LoginFlow::AntigravityPaste { started_at, .. }
            | LoginFlow::Installing { started_at, .. } => *started_at,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageSnapshot {
    windows: Vec<AgentUsageWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    codex_reset_credits: Option<CodexResetCredits>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum ProbeError {
    #[serde(rename_all = "camelCase")]
    Unauthorized { status: u16 },
    #[serde(rename_all = "camelCase")]
    RateLimited { retry_after_secs: Option<u64> },
    #[serde(rename_all = "camelCase")]
    Http {
        status: u16,
        retry_after_secs: Option<u64>,
    },
    Network { timeout: bool },
    Schema,
    #[serde(rename_all = "camelCase")]
    NoCredentials { why: NoCredentials },
    UntrustedEndpoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum NoCredentials {
    ApiKey,
    Missing,
    KeyExpired,
    Unsupported,
}

impl ProbeError {
    fn class(&self) -> &'static str {
        match self {
            ProbeError::Unauthorized { .. } => "unauthorized",
            ProbeError::RateLimited { .. } => "rate-limited",
            ProbeError::Http { status, .. } if *status >= 500 => "server-error",
            ProbeError::Http { .. } => "http-error",
            ProbeError::Network { timeout: true } => "timeout",
            ProbeError::Network { .. } => "network",
            ProbeError::Schema => "schema",
            ProbeError::NoCredentials { .. } => "no-credentials",
            ProbeError::UntrustedEndpoint => "untrusted-endpoint",
        }
    }

    fn status(&self) -> Option<u16> {
        match self {
            ProbeError::Unauthorized { status } | ProbeError::Http { status, .. } => Some(*status),
            ProbeError::RateLimited { .. } => Some(429),
            _ => None,
        }
    }

    fn backoff(&self) -> Duration {
        const MIN: u64 = 30;
        match self {
            ProbeError::RateLimited { retry_after_secs } => {
                Duration::from_secs(retry_after_secs.unwrap_or(5 * 60).clamp(MIN, 60 * 60))
            }
            ProbeError::Http {
                status,
                retry_after_secs,
            } if *status >= 500 => {
                Duration::from_secs(retry_after_secs.unwrap_or(60).clamp(MIN, 30 * 60))
            }
            ProbeError::Http { .. } | ProbeError::Schema => Duration::from_secs(15 * 60),
            ProbeError::Network { .. } => Duration::from_secs(MIN),
            ProbeError::Unauthorized { .. }
            | ProbeError::NoCredentials { .. }
            | ProbeError::UntrustedEndpoint => Duration::from_secs(10 * 60),
        }
    }
}

fn retry_format_errors(mut entries: HashMap<String, UsageEntry>) -> HashMap<String, UsageEntry> {
    for entry in entries.values_mut() {
        if matches!(entry.error, Some(ProbeError::Schema)) {
            entry.retry_at = None;
        }
    }
    entries
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    usage: Option<UsageSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fetched_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<ProbeError>,
    #[serde(default)]
    checked_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retry_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    credentials: Option<String>,
}

impl UsageEntry {
    fn probe_due(&self, credentials: &str, now: i64) -> bool {
        if now - self.checked_at < FORCED_MIN_INTERVAL.as_millis() as i64 {
            return false;
        }
        match (self.retry_at, &self.error) {
            (Some(at), Some(error)) if now < at => {
                matches!(
                    error,
                    ProbeError::Unauthorized { .. }
                        | ProbeError::NoCredentials { .. }
                        | ProbeError::UntrustedEndpoint
                ) && self.credentials.as_deref() != Some(credentials)
            }
            _ => true,
        }
    }

    fn record(&mut self, result: Result<UsageSnapshot, ProbeError>, credentials: String, now: i64) {
        self.checked_at = now;
        match result {
            Ok(usage) => {
                self.usage = Some(usage);
                self.fetched_at = Some(now);
                self.error = None;
                self.retry_at = None;
                self.credentials = None;
            }
            Err(error) => {
                self.retry_at = Some(now + error.backoff().as_millis() as i64);
                self.error = Some(error);
                self.credentials = Some(credentials);
            }
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct UsageCacheFile {
    #[serde(default)]
    entries: HashMap<String, UsageEntry>,
}

#[derive(Debug, Clone)]
struct ProbeEndpoints {
    claude_usage: String,
    claude_token: String,
    claude_loopback_token: String,
    claude_profile: String,
    codex_usage: String,
    codex_reset_credits: String,
    codex_consume_reset: String,
    grok_usage: String,
    github_api: String,
    github_login: String,
    copilot_api: Option<String>,
    api_key_check: Option<String>,
    openai_auth: String,
    openai_port: u16,
    nous_portal: String,
    google_token: String,
    google_userinfo: String,
    antigravity_api: String,
    allow_slot_refresh: bool,
    allow_loopback_http: bool,
}

impl Default for ProbeEndpoints {
    fn default() -> Self {
        Self {
            claude_usage: CLAUDE_USAGE_URL.into(),
            claude_token: CLAUDE_TOKEN_URL.into(),
            claude_loopback_token: CLAUDE_LOOPBACK_TOKEN_URL.into(),
            claude_profile: CLAUDE_PROFILE_URL.into(),
            codex_usage: CODEX_USAGE_URL.into(),
            codex_reset_credits: CODEX_RESET_CREDITS_URL.into(),
            codex_consume_reset: CODEX_CONSUME_RESET_URL.into(),
            grok_usage: usage::GROK_USAGE_URL.into(),
            github_api: "https://api.github.com".into(),
            github_login: "https://github.com".into(),
            copilot_api: None,
            api_key_check: None,
            openai_auth: oauth::OPENAI_AUTH.into(),
            openai_port: oauth::OPENAI_LOOPBACK_PORT,
            nous_portal: usage::NOUS_PORTAL.into(),
            google_token: "https://oauth2.googleapis.com/token".into(),
            google_userinfo: "https://openidconnect.googleapis.com/v1/userinfo".into(),
            antigravity_api: usage::ANTIGRAVITY_API.into(),
            allow_slot_refresh: true,
            allow_loopback_http: false,
        }
    }
}

struct CachedClaudeCredentials {
    account_key: String,
    org_uuid: Option<String>,
    read: (Option<serde_json::Value>, Option<String>),
    at: Instant,
}

struct Inner {
    config: AgentAccountsConfig,
    http: reqwest::Client,
    endpoints: ProbeEndpoints,
    ops: Arc<tokio::sync::Mutex<()>>,
    flows: Mutex<HashMap<String, LoginFlow>>,
    usage: Mutex<HashMap<String, UsageEntry>>,
    inflight_probes: Mutex<std::collections::HashSet<String>>,
    inflight_refreshes: Mutex<std::collections::HashSet<String>>,
    claude_credentials: Mutex<Option<CachedClaudeCredentials>>,
    callback_routes: zeron_preview::login::CallbackRoutes,
    identities: Mutex<HashMap<String, IdentityLookup>>,
    cli_overrides: Mutex<HashMap<HarnessId, PathBuf>>,
    installer: Mutex<Option<SignInInstaller>>,
    snapshots: tokio::sync::watch::Sender<Option<AgentAccountsSnapshot>>,
    pins: Mutex<pins::PinState>,
    pin_hook: Mutex<Option<PinHook>>,
    /// Serializes seeding, retiring and removing the accounts' own Codex
    /// dirs (see [`codex_homes`]).
    homes: tokio::sync::Mutex<()>,
    /// Chats running on another account while theirs is limited; mirrored to
    /// disk (see [`limit_switch`]).
    limit_switches: Mutex<limit_switch::SwitchState>,
    #[cfg(test)]
    antigravity_forget_before_lock_hook: Mutex<Option<AntigravityForgetTestHook>>,
    #[cfg(test)]
    antigravity_forget_after_live_delete_hook: Mutex<Option<AntigravityForgetTestHook>>,
}

#[cfg(test)]
type AntigravityForgetTestHook = Box<dyn FnOnce() + Send>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct InflightGuard<'a> {
    set: &'a Mutex<std::collections::HashSet<String>>,
    keys: Vec<String>,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        let mut set = lock(self.set);
        for key in &self.keys {
            set.remove(key);
        }
    }
}

#[derive(Clone)]
pub struct AgentAccounts {
    inner: Arc<Inner>,
}

impl AgentAccounts {
    pub fn new(config: AgentAccountsConfig) -> Self {
        Self::with_endpoints(config, ProbeEndpoints::default(), Default::default())
    }

    pub fn with_callback_routes(
        config: AgentAccountsConfig,
        routes: zeron_preview::login::CallbackRoutes,
    ) -> Self {
        Self::with_endpoints(config, ProbeEndpoints::default(), routes)
    }

    fn with_endpoints(
        config: AgentAccountsConfig,
        endpoints: ProbeEndpoints,
        callback_routes: zeron_preview::login::CallbackRoutes,
    ) -> Self {
        let root = config.root_dir();
        if root.is_dir()
            && let Err(err) = private_dir(&root)
        {
            tracing::warn!(error = %err, "could not make the agent-accounts dir private");
        }
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with(".login-") {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
        let pins = pins::PinState::load(&config.root_dir().join(pins::PINS_FILE));
        let limit_switches =
            limit_switch::SwitchState::load(&config.root_dir().join(limit_switch::SWITCHES_FILE));
        let http = reqwest::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let usage = std::fs::read_to_string(config.usage_cache_file())
            .ok()
            .and_then(|raw| serde_json::from_str::<UsageCacheFile>(&raw).ok())
            .map(|file| retry_format_errors(file.entries))
            .unwrap_or_default();
        let accounts = Self {
            inner: Arc::new(Inner {
                config,
                http,
                endpoints,
                ops: Arc::new(tokio::sync::Mutex::new(())),
                flows: Mutex::new(HashMap::new()),
                usage: Mutex::new(usage),
                inflight_probes: Mutex::new(std::collections::HashSet::new()),
                inflight_refreshes: Mutex::new(std::collections::HashSet::new()),
                claude_credentials: Mutex::new(None),
                callback_routes,
                identities: Mutex::new(HashMap::new()),
                cli_overrides: Mutex::new(HashMap::new()),
                installer: Mutex::new(None),
                snapshots: tokio::sync::watch::channel(None).0,
                pins: Mutex::new(pins),
                pin_hook: Mutex::new(None),
                homes: tokio::sync::Mutex::new(()),
                limit_switches: Mutex::new(limit_switches),
                #[cfg(test)]
                antigravity_forget_before_lock_hook: Mutex::new(None),
                #[cfg(test)]
                antigravity_forget_after_live_delete_hook: Mutex::new(None),
            }),
        };
        accounts.restore_verified_claude_bindings();
        accounts
    }

    fn restore_verified_claude_bindings(&self) {
        let _ = seed_verified_claude_bindings_for(
            &self.inner.config.data_dir,
            &self.inner.config.claude_config_file,
        );
    }

    pub fn watch_snapshots(&self) -> tokio::sync::watch::Receiver<Option<AgentAccountsSnapshot>> {
        self.inner.snapshots.subscribe()
    }

    fn published(
        &self,
        result: Result<AgentAccountsSnapshot, EngineError>,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        fn unstamped(s: &AgentAccountsSnapshot) -> AgentAccountsSnapshot {
            let mut s = s.clone();
            for a in &mut s.accounts {
                a.saved_at = None;
            }
            s
        }
        if let Ok(snapshot) = &result {
            self.inner.snapshots.send_if_modified(|last| {
                let changed = last.as_ref().map(unstamped) != Some(unstamped(snapshot));
                if changed {
                    *last = Some(snapshot.clone());
                }
                changed
            });
        }
        result
    }

    #[doc(hidden)]
    pub fn override_cli(&self, harness: HarnessId, path: impl Into<PathBuf>) {
        lock(&self.inner.cli_overrides).insert(harness, path.into());
    }

    #[doc(hidden)]
    pub fn override_installer(&self, installer: SignInInstaller) {
        *lock(&self.inner.installer) = Some(installer);
    }

    fn agent_installed(&self, harness: HarnessId) -> bool {
        if let Some(installer) = lock(&self.inner.installer).as_ref() {
            return (installer.installed)(harness);
        }
        lock(&self.inner.cli_overrides).contains_key(&harness)
            || zeron_harness::install::installed(harness)
    }

    async fn install_agent(&self, harness: HarnessId) -> Result<(), String> {
        let seam = lock(&self.inner.installer).as_ref().map(|i| i.install.clone());
        match seam {
            Some(install) => install(harness).await,
            None => zeron_harness::install::install_harness(
                harness,
                zeron_harness::CancellationToken::new(),
            )
            .await
            .map_err(|error| error.to_string()),
        }
    }

    fn acp_harness(&self, harness: HarnessId) -> Option<zeron_harness::AcpHarness> {
        let acp = match harness {
            HarnessId::Grok => zeron_harness::AcpHarness::grok(),
            HarnessId::Devin => zeron_harness::AcpHarness::devin(),
            HarnessId::Hermes => zeron_harness::AcpHarness::hermes(),
            HarnessId::Antigravity => zeron_harness::AcpHarness::antigravity(),
            _ => return None,
        };
        Some(match lock(&self.inner.cli_overrides).get(&harness) {
            Some(path) => acp.with_executable(path.clone()),
            None => acp,
        })
    }

    pub async fn list(&self, force_usage: bool) -> Result<AgentAccountsSnapshot, EngineError> {
        let _ops = self.inner.ops.lock().await;
        let listed = self.list_locked(force_usage).await;
        self.published(listed)
    }

    fn claude_key(&self) -> Option<Slot> {
        let path = self.inner.config.private_root().ok()?.join("active-claude-key");
        let id = std::fs::read_to_string(path).ok()?;
        self.read_slot(HarnessId::ClaudeCode, &id)
    }

    fn set_claude_key(&self, id: Option<&str>) -> Result<(), EngineError> {
        let path = self.inner.config.private_root()?.join("active-claude-key");
        match id {
            Some(id) => write_file_atomic(&path, id.as_bytes(), true),
            None => remove_if_exists(&path),
        }
    }

    async fn list_locked(&self, force_usage: bool) -> Result<AgentAccountsSnapshot, EngineError> {
        let mut warnings: Vec<AgentAccountWarning> = Vec::new();
        let mut active_keys: HashMap<HarnessId, std::collections::HashSet<String>> = HashMap::new();
        let mut unreadable: Vec<(HarnessId, Detected)> = Vec::new();
        let mut live = |harness: HarnessId, detected: &Detected| {
            active_keys
                .entry(harness)
                .or_default()
                .insert(detected.account_key.clone());
        };

        let (claude, claude_warning) = self.detect_claude().await;
        if let Some(message) = claude_warning {
            warnings.push(AgentAccountWarning {
                harness: HarnessId::ClaudeCode,
                message,
            });
        }
        if let Some(detected) = claude {
            live(HarnessId::ClaudeCode, &detected);
            if detected.credentials.is_some() {
                self.snapshot_detected(HarnessId::ClaudeCode, &detected)?;
            } else {
                unreadable.push((HarnessId::ClaudeCode, detected));
            }
        }
        self.migrate_codex_slot_keys()?;
        // Logins Codex refreshed in chats' account dirs (codex_homes).
        self.sync_codex_homes();
        if let Some(detected) = self.detect_codex() {
            live(HarnessId::Codex, &detected);
            self.snapshot_detected(HarnessId::Codex, &detected)?;
        }
        if let Some(detected) = self.detect_cursor() {
            self.snapshot_detected(HarnessId::Cursor, &detected)?;
            let detected = self.detect_cursor().unwrap_or(detected);
            live(HarnessId::Cursor, &detected);
            if !self.cursor_live_usable() {
                warnings.push(AgentAccountWarning {
                    harness: HarnessId::Cursor,
                    message: "The connected Cursor login's API key has expired — connect again."
                        .into(),
                });
            }
        }
        let mut detected_more: Vec<(HarnessId, Detected)> = Vec::new();
        detected_more.extend(self.detect_grok().map(|d| (HarnessId::Grok, d)));
        detected_more.extend(self.detect_devin().map(|d| (HarnessId::Devin, d)));
        self.migrate_antigravity_slot_keys()?;
        let antigravity_file = self.detect_antigravity_file().await;
        let antigravity_in_file = antigravity_file.is_some();
        detected_more.extend(antigravity_file.map(|d| (HarnessId::Antigravity, d)));
        for harness in [HarnessId::Opencode, HarnessId::Pi] {
            let (resolved, unresolved) = self.detect_keyed(harness).await;
            detected_more.extend(resolved.into_iter().map(|d| (harness, d)));
            for detected in unresolved {
                live(harness, &detected);
                unreadable.push((harness, detected));
            }
        }
        for (harness, detected) in &detected_more {
            live(*harness, detected);
            self.snapshot_detected(*harness, detected)?;
        }
        if self.opencode_keeps_its_own_store() {
            warnings.push(AgentAccountWarning {
                harness: HarnessId::Opencode,
                message: "This OpenCode keeps its logins in its own database: switching or adding \
                          them here doesn't reach it yet — use `opencode auth switch` / \
                          `opencode auth login`."
                    .into(),
            });
        }
        if let Some(message) = stores::opencode_env_warning() {
            warnings.push(AgentAccountWarning {
                harness: HarnessId::Opencode,
                message,
            });
        }
        let antigravity = match antigravity_in_file {
            true => None,
            false => self.detect_antigravity().await,
        };

        let mut providers: Vec<(HarnessId, Vec<Slot>)> = [
            HarnessId::ClaudeCode,
            HarnessId::Codex,
            HarnessId::Cursor,
            HarnessId::Grok,
            HarnessId::Devin,
            HarnessId::Opencode,
            HarnessId::Pi,
            HarnessId::Antigravity,
            HarnessId::Muse,
        ]
        .into_iter()
        .map(|harness| (harness, self.read_slots(harness)))
        .collect();
        if let Some(slot) = self.claude_key() {
            active_keys.insert(HarnessId::ClaudeCode, [slot.account_key].into_iter().collect());
        }
        if let Some(slot) = self.muse_active() {
            active_keys
                .entry(HarnessId::Muse)
                .or_default()
                .insert(slot.account_key);
        }
        let (hermes, hermes_active) = self.hermes_slots();
        active_keys.insert(HarnessId::Hermes, hermes_active);
        providers.push((HarnessId::Hermes, hermes));
        if force_usage {
            let targets: Vec<(HarnessId, &Slot, bool)> = providers
                .iter()
                .flat_map(|(harness, slots)| {
                    let active = active_keys.get(harness);
                    slots.iter().map(move |slot| {
                        (
                            *harness,
                            slot,
                            active.is_some_and(|keys| keys.contains(&slot.account_key)),
                        )
                    })
                })
                .collect();
            self.refresh_usage(&targets).await;
            for (harness, slots) in providers.iter_mut() {
                if matches!(*harness, HarnessId::Devin | HarnessId::Cursor) {
                    *slots = self.read_slots(*harness);
                }
            }
            if let Some(detected) = self.detect_cursor() {
                active_keys.insert(
                    HarnessId::Cursor,
                    std::iter::once(detected.account_key).collect(),
                );
            }
        }
        let now = now_ms();
        let usage = lock(&self.inner.usage).clone();
        let mut accounts: Vec<AgentAccount> = Vec::new();
        for (harness, slots) in &providers {
            let harness = *harness;
            let active_set = active_keys.get(&harness);
            for slot in slots {
                let active = active_set.is_some_and(|keys| keys.contains(&slot.account_key));
                let entry = usage.get(&usage_key(harness, &slot.account_key));
                let snapshot = entry.and_then(|entry| entry.usage.as_ref());
                let invalid = invalid_reason(harness, slot, entry);
                accounts.push(AgentAccount {
                    id: slot.id.clone(),
                    harness,
                    email: Some(slot.profile.email.clone()),
                    plan_label: snapshot
                        .and_then(|usage| usage.plan_label.clone())
                        .or_else(|| slot.profile.plan.clone()),
                    active,
                    usage_windows: snapshot
                        .map(|usage| usage.windows.clone())
                        .unwrap_or_default(),
                    codex_reset_credits: snapshot
                        .and_then(|usage| usage.codex_reset_credits.clone()),
                    usage_fetched_at: entry.and_then(|entry| entry.fetched_at),
                    usage_error: entry.and_then(|entry| {
                        usage_error_message(
                            harness,
                            slot.store_key.as_deref(),
                            active,
                            entry.error.as_ref()?,
                            entry,
                            now,
                        )
                    }),
                    display_name: slot.profile.display_name.clone(),
                    organization: slot.profile.organization.clone(),
                    auth_kind: Some(slot.profile.auth_kind),
                    switchable: harness != HarnessId::Hermes,
                    saved_at: (harness != HarnessId::Hermes).then_some(slot.saved_at),
                    provider: provider_group(harness, slot.store_key.as_deref()),
                    invalid: invalid.is_some(),
                    invalid_reason: invalid,
                });
            }
            for (_, u) in unreadable.iter().filter(|(h, _)| *h == harness) {
                if slots.iter().any(|s| s.account_key == u.account_key) {
                    continue;
                }
                accounts.push(AgentAccount {
                    id: slot_id_for(harness, &u.account_key),
                    harness,
                    email: Some(u.profile.email.clone()),
                    plan_label: u.profile.plan.clone(),
                    active: true,
                    usage_windows: Vec::new(),
                    codex_reset_credits: None,
                    usage_fetched_at: None,
                    usage_error: None,
                    display_name: u.profile.display_name.clone(),
                    organization: u.profile.organization.clone(),
                    auth_kind: Some(u.profile.auth_kind),
                    switchable: false,
                    saved_at: None,
                    provider: provider_group(harness, u.store_key.as_deref()),
                    invalid: false,
                    invalid_reason: None,
                });
            }
        }
        if let Some(login) = antigravity {
            accounts.push(login.account());
        }
        Ok(AgentAccountsSnapshot { accounts, warnings })
    }

    pub async fn activate(
        &self,
        harness: HarnessId,
        account_id: &str,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        self.activate_with(harness, account_id, false).await
    }

    /// [`Self::activate`], `force` installing a login known to be rejected.
    pub async fn activate_with(
        &self,
        harness: HarnessId,
        account_id: &str,
        force: bool,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        if harness != HarnessId::ClaudeCode {
            let activated = self.activate_unpublished(harness, account_id, force).await;
            return self.published(activated);
        }
        let accounts = self.clone();
        let account_id = account_id.to_owned();
        tokio::spawn(async move {
            let activated = accounts.activate_unpublished(harness, &account_id, force).await;
            accounts.published(activated)
        })
        .await
        .map_err(|err| EngineError::Other(format!("account activation task failed: {err}")))?
    }

    async fn activate_unpublished(
        &self,
        harness: HarnessId,
        account_id: &str,
        force: bool,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        if harness == HarnessId::Hermes {
            return Err(EngineError::Other(
                "Hermes picks from its own credential pool — zeron doesn't reorder it. Use \
                 `hermes auth` to manage it."
                    .into(),
            ));
        }
        let _ops = self.inner.ops.lock().await;
        let _claude_lock = match harness {
            HarnessId::ClaudeCode => Some(self.claude_refresh_lock().await?),
            _ => None,
        };
        *lock(&self.inner.claude_credentials) = None;
        let listed = self.list_locked(false).await?;
        if !force
            && let Some(row) = listed
                .accounts
                .iter()
                .find(|a| a.harness == harness && a.id == account_id && a.invalid && !a.active)
        {
            let who = row.email.as_deref().unwrap_or("that account");
            let why = row.invalid_reason.as_deref().unwrap_or("Key rejected — sign in again");
            return Err(EngineError::Other(format!(
                "Can't switch to {who}: {why}, or remove it."
            )));
        }
        let slot = self
            .read_slots(harness)
            .into_iter()
            .find(|s| s.id == account_id)
            .ok_or_else(|| {
                EngineError::Other(
                    "That saved login no longer exists — refresh and try again.".into(),
                )
            })?;
        match harness {
            HarnessId::ClaudeCode => {
                if slot.profile.auth_kind == AgentAuthKind::ApiKey {
                    self.set_claude_key(Some(&slot.id))?;
                } else {
                    let slot = self.revive_claude_slot(slot).await?;
                    self.activate_claude(&slot).await?;
                    self.set_claude_key(None)?;
                }
            }
            HarnessId::Codex => {
                // (The list above copied its dir's newest login into the
                // slot.) The machine holds it from now on: the dir lets go.
                self.activate_codex(&slot)?;
                self.retire_codex_home_login(&slot.id).await;
            }
            HarnessId::Cursor => self.write_cursor_auth(&slot.credentials)?,
            HarnessId::Grok => {
                self.write_grok_entry(slot.store_key.as_deref(), &slot.credentials)?
            }
            HarnessId::Devin => self.write_devin_credentials(&slot.credentials)?,
            HarnessId::Antigravity => self.write_antigravity_token(&slot.credentials).await?,
            HarnessId::Muse => self.set_muse_active(Some(&slot.id))?,
            HarnessId::Opencode | HarnessId::Pi => {
                let key = slot.store_key.as_deref().ok_or_else(|| {
                    EngineError::Other("That saved login names no provider.".into())
                })?;
                self.swap_keyed(harness, key, &slot).await?;
            }
            other => {
                return Err(EngineError::Other(format!(
                    "agent accounts are not supported for {other:?}"
                )));
            }
        }
        *lock(&self.inner.claude_credentials) = None;
        self.list_locked(false).await
    }

    async fn swap_keyed(&self, harness: HarnessId, key: &str, slot: &Slot) -> Result<(), EngineError> {
        let live = match self.detect_keyed_entry(harness, key).await {
            None => None,
            Some(Some(detected)) => Some(detected),
            Some(None) => {
                return Err(EngineError::Other(
                    "Couldn't confirm the login in use — try again in a moment.".into(),
                ));
            }
        };
        if let Some(detected) = &live
            && detected.account_key != slot.account_key
        {
            self.snapshot_detected(harness, detected)?;
        }
        let saved = live.as_ref().and_then(|d| d.credentials.clone());
        self.swap_keyed_entry(harness, key, &slot.credentials, &mut |old| {
            if old.cloned() == saved {
                Ok(())
            } else {
                Err(EngineError::Other(
                    "The login in use just changed — try again in a moment.".into(),
                ))
            }
        })
    }

    async fn claude_refresh_lock(
        &self,
    ) -> Result<zeron_harness::claude::refresh_lock::RefreshLock, EngineError> {
        zeron_harness::claude::refresh_lock::RefreshLock::acquire(
            &self.inner.config.claude_config_dir,
            CLAUDE_REFRESH_LOCK_WAIT,
        )
        .await
        .map_err(|err| match err.kind() {
            std::io::ErrorKind::WouldBlock => EngineError::Other(
                "Claude Code is still saving a refreshed login — try again in a moment.".into(),
            ),
            _ => EngineError::Other(format!("Couldn't lock Claude Code's login: {err}")),
        })
    }

    async fn revive_claude_slot(&self, slot: Slot) -> Result<Slot, EngineError> {
        let fresh_for = slot
            .credentials
            .get("claudeAiOauth")
            .and_then(|oauth| oauth.get("expiresAt"))
            .and_then(|v| v.as_i64())
            .filter(|ms| *ms > 0)
            .map(|ms| ms - now_ms());
        if fresh_for.is_some_and(|ms| ms > 5 * 60_000)
            || self
                .live_account_key(HarnessId::ClaudeCode, None)
                .await
                .as_deref()
                == Some(slot.account_key.as_str())
        {
            return Ok(slot);
        }
        match self.refresh_claude_slot(&slot).await {
            Ok(Some(_)) => {
                let refreshed = self
                    .read_slot(HarnessId::ClaudeCode, &slot.id)
                    .unwrap_or(slot);
                if refreshed.credentials_verified {
                    zeron_harness::model_context::remember_verified_claude_binding(
                        &refreshed.credentials,
                        &refreshed.account_key,
                        refreshed
                            .claude_config
                            .as_ref()
                            .and_then(|cc| cc.get("oauthAccount"))
                            .and_then(|oa| str_field(oa, "organizationUuid"))
                            .as_deref(),
                    );
                }
                Ok(refreshed)
            }
            Err(ProbeError::Unauthorized { .. }) => Err(EngineError::Other(format!(
                "The saved Claude login for {} has expired. Sign in to it again with Add \
                 account, then switch.",
                slot.profile.email
            ))),
            Ok(None) | Err(_) => Ok(slot),
        }
    }

    async fn activate_claude(&self, slot: &Slot) -> Result<(), EngineError> {
        let mut expected_live = ExpectedLiveOauth::Any;
        for attempt in 0..2 {
            match self.activate_claude_once(slot, &expected_live).await {
                Ok(()) => return Ok(()),
                Err(ActivateClaudeError::StoreChanged(prev_oauth)) if attempt == 0 => {
                    expected_live = match prev_oauth {
                        Some(oauth) => ExpectedLiveOauth::Same(oauth),
                        None => ExpectedLiveOauth::None,
                    };
                    continue;
                }
                Err(ActivateClaudeError::CompetingLogin) => {
                    return Err(EngineError::Other(
                        "Another Claude Code login appeared while switching — refresh and try \
                         again."
                            .into(),
                    ));
                }
                Err(ActivateClaudeError::StoreChanged(_)) => {
                    return Err(EngineError::Other(
                        "Claude Code's credential store changed while switching — refresh and \
                         try again."
                            .into(),
                    ));
                }
                Err(ActivateClaudeError::Failed(err)) => return Err(err),
            }
        }
        Ok(())
    }

    async fn activate_claude_once(
        &self,
        slot: &Slot,
        expected_live: &ExpectedLiveOauth,
    ) -> Result<(), ActivateClaudeError> {
        let (live, warning, source) = self.read_claude_credentials_with_source().await;
        if let Some(warning) = warning {
            return Err(ActivateClaudeError::Failed(EngineError::Other(warning)));
        }
        let live_oauth = live
            .as_ref()
            .and_then(|v| v.get("claudeAiOauth"))
            .filter(|v| !v.is_null())
            .cloned();
        match (expected_live, live_oauth.as_ref()) {
            (ExpectedLiveOauth::Any, _) => {}
            (ExpectedLiveOauth::None, Some(_)) => {
                return Err(ActivateClaudeError::CompetingLogin);
            }
            (ExpectedLiveOauth::None, None) => {}
            (ExpectedLiveOauth::Same(prev), Some(curr)) if curr == prev => {}
            (ExpectedLiveOauth::Same(_), Some(_)) => {
                return Err(ActivateClaudeError::CompetingLogin);
            }
            (ExpectedLiveOauth::Same(_), None) => {}
        }
        let credentials = compose_claude_credentials(&slot.credentials, live.as_ref());
        self.write_claude_credentials_for_source(&credentials, &source)
            .await
            .map_err(|err| match err {
                StoreWriteError::StoreChanged => ActivateClaudeError::StoreChanged(live_oauth),
                StoreWriteError::Failed(err) => ActivateClaudeError::Failed(err),
            })?;
        let file = &self.inner.config.claude_config_file;
        let cfg = read_json(file);
        if cfg.is_none() && file.exists() {
            return Err(ActivateClaudeError::Failed(EngineError::Other(
                "~/.claude.json exists but could not be parsed — not switching to avoid wiping \
                 it. Fix or remove the file and try again."
                    .into(),
            )));
        }
        let mut merged = cfg.unwrap_or_else(|| serde_json::json!({}));
        let map = merged.as_object_mut().ok_or_else(|| {
            ActivateClaudeError::Failed(EngineError::Other(
                "~/.claude.json is not a JSON object — not switching.".into(),
            ))
        })?;
        let (oauth_account, user_id) = match &slot.claude_config {
            Some(cc) => (cc.get("oauthAccount").cloned(), cc.get("userID").cloned()),
            None => (None, None),
        };
        map.insert(
            "oauthAccount".into(),
            oauth_account.unwrap_or_else(|| {
                serde_json::json!({
                    "accountUuid": slot.account_key,
                    "emailAddress": slot.profile.email,
                    "organizationName": slot.profile.organization,
                    "displayName": slot.profile.display_name,
                })
            }),
        );
        match user_id.filter(|v| v.is_string()) {
            Some(user_id) => {
                map.insert("userID".into(), user_id);
            }
            None => {
                map.remove("userID");
            }
        }
        write_file_atomic(file, merged.to_string().as_bytes(), false)
            .map_err(ActivateClaudeError::Failed)?;
        if slot.credentials_verified {
            zeron_harness::model_context::remember_verified_claude_binding(
                &credentials,
                &slot.account_key,
                slot.claude_config
                    .as_ref()
                    .and_then(|cc| cc.get("oauthAccount"))
                    .and_then(|oa| str_field(oa, "organizationUuid"))
                    .as_deref(),
            );
        }
        Ok(())
    }

    fn activate_codex(&self, slot: &Slot) -> Result<(), EngineError> {
        std::fs::create_dir_all(&self.inner.config.codex_home)?;
        let json = serde_json::to_string_pretty(&slot.credentials)
            .map_err(|e| EngineError::Other(format!("serialize codex auth: {e}")))?;
        write_file_atomic(&self.inner.config.codex_auth_file(), json.as_bytes(), true)
    }

    async fn live_account_key(
        &self,
        harness: HarnessId,
        store_key: Option<&str>,
    ) -> Option<String> {
        match harness {
            HarnessId::ClaudeCode => {
                let cfg = read_json(&self.inner.config.claude_config_file)?;
                let oauth = cfg.get("oauthAccount")?;
                str_field(oauth, "accountUuid").or_else(|| str_field(oauth, "emailAddress"))
            }
            HarnessId::Codex => self.detect_codex().map(|d| d.account_key),
            HarnessId::Cursor => self.detect_cursor().map(|d| d.account_key),
            HarnessId::Grok => self.detect_grok().map(|d| d.account_key),
            HarnessId::Devin => self.detect_devin().map(|d| d.account_key),
            HarnessId::Antigravity => self.detect_antigravity_file().await.map(|d| d.account_key),
            HarnessId::Opencode | HarnessId::Pi => self
                .detect_keyed_entry(harness, store_key?)
                .await
                .flatten()
                .map(|d| d.account_key),
            _ => None,
        }
    }

    fn has_live_entry(&self, harness: HarnessId, store_key: Option<&str>) -> bool {
        match harness {
            HarnessId::Opencode | HarnessId::Pi => {
                store_key.is_none_or(|key| self.live_keyed_entry(harness, key).is_some())
            }
            _ => false,
        }
    }

    async fn adopt_if_live(&self, slot: &Slot) -> Result<(), EngineError> {
        let _claude_lock = match slot.harness {
            HarnessId::ClaudeCode => Some(self.claude_refresh_lock().await?),
            _ => None,
        };
        let store_key = slot.store_key.as_deref();
        if slot.harness == HarnessId::ClaudeCode {
            let mut expected_live = ExpectedLiveOauth::Any;
            for attempt in 0..2 {
                let live = self.live_account_key(slot.harness, store_key).await;
                if live.is_some() && live.as_deref() != Some(slot.account_key.as_str()) {
                    return Ok(());
                }
                match self.activate_claude_once(slot, &expected_live).await {
                    Ok(()) | Err(ActivateClaudeError::CompetingLogin) => {
                        *lock(&self.inner.claude_credentials) = None;
                        return Ok(());
                    }
                    Err(ActivateClaudeError::StoreChanged(prev_oauth)) if attempt == 0 => {
                        expected_live = match prev_oauth {
                            Some(oauth) => ExpectedLiveOauth::Same(oauth),
                            None => ExpectedLiveOauth::None,
                        };
                        continue;
                    }
                    Err(ActivateClaudeError::StoreChanged(_)) => {
                        return Err(EngineError::Other(
                            "Claude Code's credential store changed while switching — refresh and \
                             try again."
                                .into(),
                        ));
                    }
                    Err(ActivateClaudeError::Failed(err)) => return Err(err),
                }
            }
            return Ok(());
        }
        let live = self.live_account_key(slot.harness, store_key).await;
        let usable = match slot.harness {
            // (A live key Cursor already rejected is no login to keep.)
            HarnessId::Cursor => self.cursor_live_usable() && !self.cursor_live_rejected(),
            _ => live.is_some() || self.has_live_entry(slot.harness, store_key),
        };
        if usable && live.as_deref() != Some(slot.account_key.as_str()) {
            return Ok(());
        }
        match slot.harness {
            HarnessId::Codex => self.activate_codex(slot)?,
            HarnessId::Cursor => self.write_cursor_auth(&slot.credentials)?,
            HarnessId::Grok => self.write_grok_entry(store_key, &slot.credentials)?,
            HarnessId::Devin => self.write_devin_credentials(&slot.credentials)?,
            HarnessId::Antigravity => self.write_antigravity_token(&slot.credentials).await?,
            HarnessId::Opencode | HarnessId::Pi => {
                if let Some(key) = store_key {
                    self.write_keyed_entry(slot.harness, key, Some(&slot.credentials))?;
                }
            }
            _ => {}
        }
        *lock(&self.inner.claude_credentials) = None;
        Ok(())
    }

    async fn sign_out(
        &self,
        harness: HarnessId,
        store_key: Option<&str>,
        expected_account_key: &str,
    ) -> Result<(), EngineError> {
        if self.live_account_key(harness, store_key).await.as_deref() != Some(expected_account_key)
        {
            return Err(EngineError::Other(
                "The live login changed while it was being removed — refresh and try again.".into(),
            ));
        }
        match harness {
            HarnessId::ClaudeCode => {
                let _claude_lock = self.claude_refresh_lock().await?;
                let mut expected_live = ExpectedLiveOauth::Any;
                for attempt in 0..2 {
                    let (live, warning, source) = self.read_claude_credentials_with_source().await;
                    if self.live_account_key(harness, None).await.as_deref()
                        != Some(expected_account_key)
                    {
                        return Err(EngineError::Other(
                            "The live login changed while it was being removed — refresh and try \
                             again."
                                .into(),
                        ));
                    }
                    if let Some(warning) = warning {
                        return Err(EngineError::Other(format!(
                            "Couldn't sign Claude out: {warning}"
                        )));
                    }
                    let live_oauth = live
                        .as_ref()
                        .and_then(|v| v.get("claudeAiOauth"))
                        .filter(|v| !v.is_null())
                        .cloned();
                    match (&expected_live, live_oauth.as_ref()) {
                        (ExpectedLiveOauth::Any, _) => {}
                        (ExpectedLiveOauth::None, Some(_)) => {
                            return Err(EngineError::Other(
                                "The live login changed while it was being removed — refresh and \
                                 try again."
                                    .into(),
                            ));
                        }
                        (ExpectedLiveOauth::None, None) => {}
                        (ExpectedLiveOauth::Same(prev), Some(curr)) if curr == prev => {}
                        (ExpectedLiveOauth::Same(_), Some(_)) => {
                            return Err(EngineError::Other(
                                "The live login changed while it was being removed — refresh and \
                                 try again."
                                    .into(),
                            ));
                        }
                        (ExpectedLiveOauth::Same(_), None) => {}
                    }
                    if let Some(mut credentials) = live {
                        if let Some(map) = credentials.as_object_mut() {
                            map.remove("claudeAiOauth");
                        }
                        match self
                            .write_claude_credentials_for_source(&credentials, &source)
                            .await
                        {
                            Ok(()) => break,
                            Err(StoreWriteError::StoreChanged) if attempt == 0 => {
                                expected_live = match live_oauth {
                                    Some(oauth) => ExpectedLiveOauth::Same(oauth),
                                    None => ExpectedLiveOauth::None,
                                };
                                continue;
                            }
                            Err(StoreWriteError::StoreChanged) => {
                                return Err(EngineError::Other(
                                    "Claude Code's credential store changed while signing out — \
                                     refresh and try again."
                                        .into(),
                                ));
                            }
                            Err(StoreWriteError::Failed(err)) => return Err(err),
                        }
                    }
                    break;
                }
                let file = &self.inner.config.claude_config_file;
                if let Some(mut cfg) = read_json(file)
                    && let Some(map) = cfg.as_object_mut()
                    && map.remove("oauthAccount").is_some()
                {
                    write_file_atomic(file, cfg.to_string().as_bytes(), false)?;
                }
                *lock(&self.inner.claude_credentials) = None;
            }
            HarnessId::Codex => remove_if_exists(&self.inner.config.codex_auth_file())?,
            HarnessId::Cursor => remove_if_exists(&self.inner.config.cursor_sdk_auth_file)?,
            HarnessId::Grok => {
                let map_key = self
                    .detect_grok()
                    .and_then(|d| d.store_key)
                    .ok_or_else(|| {
                        EngineError::Other("Couldn't find grok's live login to sign out.".into())
                    })?;
                self.remove_grok_entry(&map_key)?;
            }
            HarnessId::Devin => remove_if_exists(&self.inner.config.devin_credentials_file)?,
            HarnessId::Antigravity => {
                self.sign_out_antigravity(expected_account_key).await?;
            }
            HarnessId::Opencode | HarnessId::Pi => {
                let key = store_key
                    .ok_or_else(|| EngineError::Other("That login names no provider.".into()))?;
                self.write_keyed_entry(harness, key, None)?;
            }
            _ => {
                return Err(EngineError::Other(
                    "That's the live login — it can't be removed here.".into(),
                ));
            }
        }
        Ok(())
    }

    pub async fn forget(
        &self,
        harness: HarnessId,
        account_id: &str,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        if harness != HarnessId::ClaudeCode {
            let forgotten = self.forget_unpublished(harness, account_id).await;
            return self.published(forgotten);
        }
        let accounts = self.clone();
        let account_id = account_id.to_owned();
        tokio::spawn(async move {
            let forgotten = accounts.forget_unpublished(harness, &account_id).await;
            accounts.published(forgotten)
        })
        .await
        .map_err(|err| EngineError::Other(format!("account removal task failed: {err}")))?
    }

    async fn forget_unpublished(
        &self,
        harness: HarnessId,
        account_id: &str,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        if account_id.len() != 16
            || !account_id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(EngineError::Other("Unknown account.".into()));
        }
        if harness == HarnessId::Hermes {
            return Err(EngineError::Other(
                "Hermes keeps this login in its own credential pool — remove it with \
                 `hermes auth remove`."
                    .into(),
            ));
        }
        let mut ops = Arc::clone(&self.inner.ops).lock_owned().await;
        if harness == HarnessId::Muse {
            self.forget_muse(account_id).await?;
            return self.list_locked(false).await;
        }
        let snapshot = self.list_locked(false).await?;
        let row = snapshot
            .accounts
            .iter()
            .find(|a| a.harness == harness && a.id == account_id);
        let store_key = row.and_then(|a| a.provider.clone());
        let file = self.slots_dir(harness)?.join(format!("{account_id}.json"));
        let mut slot_removed = false;
        if harness == HarnessId::ClaudeCode
            && row.is_some_and(|a| a.active && a.auth_kind == Some(AgentAuthKind::ApiKey))
        {
            self.set_claude_key(None)?;
        } else if row.is_some_and(|a| a.active) {
            let expected = self
                .live_account_key(harness, store_key.as_deref())
                .await
                .ok_or_else(|| {
                    EngineError::Other(
                        "The live login changed while it was being removed — refresh and try again."
                            .into(),
                    )
                })?;
            if slot_id_for(harness, &expected) != account_id {
                return Err(EngineError::Other(
                    "The live login changed while it was being removed — refresh and try again."
                        .into(),
                ));
            }
            if harness == HarnessId::Antigravity {
                ops = self
                    .sign_out_antigravity_locked(Some(ops), &expected, Some(file.clone()))
                    .await?
                    .expect("ops guard preserved across Antigravity forget commit");
                slot_removed = true;
            } else {
                self.sign_out(harness, store_key.as_deref(), &expected)
                    .await?;
            }
        }
        if !slot_removed && file.exists() {
            std::fs::remove_file(&file)?;
        }
        if harness == HarnessId::Codex {
            self.remove_codex_home(account_id).await;
        }
        let result = self.list_locked(false).await;
        drop(ops);
        result
    }

    pub async fn start_login(&self, harness: HarnessId) -> Result<AgentLoginStart, EngineError> {
        self.start_login_for(harness, None).await
    }

    pub async fn start_login_for(
        &self,
        harness: HarnessId,
        requester: Option<&str>,
    ) -> Result<AgentLoginStart, EngineError> {
        self.start_login_with(harness, None, requester).await
    }

    pub async fn start_login_with(
        &self,
        harness: HarnessId,
        provider: Option<&str>,
        requester: Option<&str>,
    ) -> Result<AgentLoginStart, EngineError> {
        self.sweep_flows();
        self.reap_installing_flows(harness);
        if sign_in_runs_cli(harness) && !self.agent_installed(harness) {
            if harness == HarnessId::Antigravity {
                if let Err(error) = self.install_agent(harness).await {
                    tracing::warn!(?harness, %error, "installing Antigravity for sign-in failed");
                    return Err(EngineError::Other(format!(
                        "Couldn't install Antigravity on this computer ({error}) — install it first, \
                         then sign in again."
                    )));
                }
            } else {
                return Ok(self.start_installing_login(harness, provider, requester));
            }
        }
        self.start_installed_login(harness, provider, requester)
            .await
    }

    async fn start_installed_login(
        &self,
        harness: HarnessId,
        provider: Option<&str>,
        requester: Option<&str>,
    ) -> Result<AgentLoginStart, EngineError> {
        let provider = provider.filter(|p| !p.is_empty());
        let mut start = match harness {
            HarnessId::ClaudeCode => {
                self.reap_spawned_flows(HarnessId::ClaudeCode);
                self.start_claude_login().await
            }
            HarnessId::Codex => self.start_codex_login(requester).await?,
            HarnessId::Cursor => self.start_cursor_login().await?,
            HarnessId::Antigravity => self.start_antigravity_login(requester).await?,
            HarnessId::Grok => self.start_grok_login(requester).await?,
            HarnessId::Devin => self.start_devin_login(requester)?,
            HarnessId::Registry(agent) => self.start_registry_login(agent, provider, requester)?,
            HarnessId::Muse => self.start_muse_login().await?,
            HarnessId::Opencode => match provider.unwrap_or("openai") {
                "openai" => {
                    self.start_openai_login(HarnessId::Opencode, "openai")
                        .await?
                }
                "github-copilot" => self.start_copilot_login(HarnessId::Opencode).await?,
                other => return Err(stores::unsupported_login(harness, other)),
            },
            HarnessId::Pi => match provider.unwrap_or("openai-codex") {
                "openai-codex" => {
                    self.start_openai_login(HarnessId::Pi, "openai-codex")
                        .await?
                }
                "github-copilot" => self.start_copilot_login(HarnessId::Pi).await?,
                "anthropic" => self.start_pi_claude_login().await?,
                other => return Err(stores::unsupported_login(harness, other)),
            },
            HarnessId::Hermes => {
                let provider = provider.unwrap_or("openai-codex");
                if !stores::HERMES_LOGINS.contains(&provider) {
                    return Err(stores::unsupported_login(harness, provider));
                }
                self.start_hermes_login(provider).await?
            }
            other => {
                return Err(EngineError::Other(format!(
                    "agent logins are not supported for {other:?}"
                )));
            }
        };
        if start.callback_port.is_none() {
            start.callback_port = loopback_port(&start.url);
        }
        if let (Some(requester), Some(port)) = (requester, start.callback_port) {
            self.inner
                .callback_routes
                .register(&start.login_id, port, requester, FLOW_TTL);
        }
        Ok(start)
    }

    async fn start_claude_login(&self) -> AgentLoginStart {
        self.start_claude_login_with(None).await
    }

    async fn start_claude_login_with(&self, capture: Option<CaptureSink>) -> AgentLoginStart {
        match tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await {
            Ok(listener) => match listener.local_addr() {
                Ok(address) => self.start_claude_loopback_login(listener, address.port(), capture),
                Err(error) => {
                    tracing::warn!(%error, "Claude login callback has no port; pasting the code instead");
                    self.start_claude_paste_login_with(capture)
                }
            },
            Err(error) => {
                tracing::warn!(%error, "no loopback port for the Claude login; pasting the code instead");
                self.start_claude_paste_login_with(capture)
            }
        }
    }

    fn start_claude_loopback_login(
        &self,
        listener: tokio::net::TcpListener,
        port: u16,
        capture: Option<CaptureSink>,
    ) -> AgentLoginStart {
        let login_id = new_id();
        let (verifier, challenge) = pkce_pair();
        let state = random_url_token();
        let redirect = format!("http://localhost:{port}/callback");
        let url = format!(
            "{CLAUDE_LOOPBACK_AUTHORIZE_URL}?code=true&client_id={CLAUDE_CLIENT_ID}\
             &response_type=code&redirect_uri={}&scope={}&code_challenge={challenge}\
             &code_challenge_method=S256&state={state}",
            urlencode(&redirect),
            urlencode(CLAUDE_LOOPBACK_SCOPES),
        );
        let task_state = Arc::new(Mutex::new(TaskLoginState {
            url: Some(url.clone()),
            ..Default::default()
        }));
        let this = self.clone();
        let outcome_state = task_state.clone();
        let handle = tokio::spawn(async move {
            let outcome = this
                .finish_claude_loopback_login(
                    listener,
                    &state,
                    &verifier,
                    &redirect,
                    capture.as_ref(),
                )
                .await;
            lock(&outcome_state).outcome = Some(outcome.map_err(|e| e.to_string()));
        });
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Task {
                harness: HarnessId::ClaudeCode,
                started_at: Instant::now(),
                state: task_state,
                handle,
                home: None,
                port: None,
            },
        );
        AgentLoginStart {
            login_id,
            url,
            mode: AgentLoginMode::Browser,
            callback_port: Some(port),
        }
    }

    async fn finish_claude_loopback_login(
        &self,
        listener: tokio::net::TcpListener,
        state: &str,
        verifier: &str,
        redirect: &str,
        capture: Option<&CaptureSink>,
    ) -> Result<(), EngineError> {
        use tokio::io::AsyncWriteExt as _;
        let (callback, mut browser) = await_claude_callback(&listener, state).await;
        drop(listener);
        let result = match callback {
            Ok(code) => {
                self.redeem_claude_code(
                    &self.inner.endpoints.claude_loopback_token,
                    &code,
                    state,
                    verifier,
                    redirect,
                    CLAUDE_LOOPBACK_SCOPES,
                    capture,
                )
                .await
            }
            Err(message) => Err(EngineError::Other(message)),
        };
        let response = match &result {
            Ok(()) => http_response(
                "302 Found",
                &[("Location", CLAUDE_LOOPBACK_SUCCESS_URL)],
                "",
            ),
            Err(error) => http_response(
                "400 Bad Request",
                &[("Content-Type", "text/html; charset=utf-8")],
                &format!(
                    "<!doctype html><title>Sign-in failed</title><p>{}</p>\
                     <p>Return to Zeron to try again.</p>",
                    html_escape(&zeron_harness::redact::redact_output(&error.to_string()))
                ),
            ),
        };
        let _ = browser.write_all(response.as_bytes()).await;
        let _ = browser.shutdown().await;
        result
    }

    #[cfg(test)]
    fn start_claude_paste_login(&self) -> AgentLoginStart {
        self.start_claude_paste_login_with(None)
    }

    fn start_claude_paste_login_with(&self, capture: Option<CaptureSink>) -> AgentLoginStart {
        let login_id = new_id();
        let (verifier, challenge) = pkce_pair();
        let state = random_url_token();
        let url = format!(
            "https://claude.ai/oauth/authorize?code=true&client_id={CLAUDE_CLIENT_ID}\
             &response_type=code&redirect_uri={}&scope={}&code_challenge={challenge}\
             &code_challenge_method=S256&state={state}",
            urlencode(CLAUDE_REDIRECT),
            urlencode(CLAUDE_SCOPES),
        );
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Claude {
                verifier,
                state,
                started_at: Instant::now(),
                capture,
            },
        );
        AgentLoginStart {
            login_id,
            url,
            mode: AgentLoginMode::PasteCode,
            callback_port: None,
        }
    }

    fn start_installing_login(
        &self,
        harness: HarnessId,
        provider: Option<&str>,
        requester: Option<&str>,
    ) -> AgentLoginStart {
        let login_id = new_id();
        let name = zeron_proto::providers::provider_name(harness);
        let state = Arc::new(Mutex::new(TaskLoginState {
            message: Some(format!("Installing {name} on this computer…")),
            requester: requester.map(str::to_string),
            ..Default::default()
        }));
        let inner: Arc<Mutex<Option<String>>> = Arc::default();
        let (provider, requester) = (provider.map(str::to_string), requester.map(str::to_string));
        let (this, task_state, task_inner) = (self.clone(), state.clone(), inner.clone());
        let handle = tokio::spawn(async move {
            let outcome = async {
                if let Err(error) = this.install_agent(harness).await {
                    tracing::warn!(?harness, %error, "installing an agent for its sign-in failed");
                    return Err(format!(
                        "Couldn't install {name} on this computer ({error}) — install it first, \
                         then sign in again."
                    ));
                }
                lock(&task_state).message = None;
                let start = this
                    .start_installed_login(harness, provider.as_deref(), requester.as_deref())
                    .await
                    .map_err(|error| error.to_string())?;
                *lock(&task_inner) = Some(start.login_id.clone());
                if !start.url.is_empty() {
                    lock(&task_state).url = Some(start.url);
                }
                loop {
                    let poll = this
                        .poll_login(&start.login_id)
                        .await
                        .map_err(|error| error.to_string())?;
                    let finished = {
                        let mut followed = lock(&task_state);
                        if poll.url.is_some() {
                            followed.url = poll.url;
                        }
                        followed.code = poll.code;
                        match poll.status {
                            AgentLoginStatus::Pending => {
                                followed.message = poll.message;
                                None
                            }
                            AgentLoginStatus::Done => Some(Ok(())),
                            AgentLoginStatus::Error => Some(Err(poll
                                .message
                                .unwrap_or_else(|| format!("The {name} sign-in failed.")))),
                        }
                    };
                    if let Some(finished) = finished {
                        return finished;
                    }
                    tokio::time::sleep(INSTALLED_SIGN_IN_POLL).await;
                }
            }
            .await;
            *lock(&task_inner) = None;
            lock(&task_state).outcome = Some(outcome);
        });
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Installing {
                harness,
                started_at: Instant::now(),
                state,
                handle,
                inner,
            },
        );
        AgentLoginStart {
            login_id,
            url: String::new(),
            mode: AgentLoginMode::Browser,
            callback_port: None,
        }
    }

    fn reap_installing_flows(&self, harness: HarnessId) {
        let stale: Vec<String> = lock(&self.inner.flows)
            .iter()
            .filter(|(_, f)| {
                matches!(f, LoginFlow::Installing { harness: h, .. } if *h == harness)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.cancel_login(&id);
        }
    }

    fn reap_spawned_flows(&self, harness: HarnessId) {
        let stale: Vec<String> = lock(&self.inner.flows)
            .iter()
            .filter(|(_, f)| {
                matches!(
                    f,
                    LoginFlow::Spawned { harness: h, .. } | LoginFlow::Task { harness: h, .. }
                        if *h == harness
                ) || (harness == HarnessId::Antigravity
                    && matches!(f, LoginFlow::AntigravityPaste { .. }))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.cancel_login(&id);
        }
    }

    fn reap_port_flows(&self, port: u16) {
        let stale: Vec<String> = lock(&self.inner.flows)
            .iter()
            .filter(|(_, f)| match f {
                LoginFlow::Task { port: Some(p), .. } => *p == port,
                LoginFlow::Spawned {
                    harness: HarnessId::Codex,
                    ..
                } => port == oauth::OPENAI_LOOPBACK_PORT,
                _ => false,
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.cancel_login(&id);
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_login_child(
        &self,
        login_id: String,
        harness: HarnessId,
        mut command: zeron_harness::process::Command,
        home: PathBuf,
        completion: SpawnedCompletion,
        scan_url: fn(&str) -> Option<String>,
        requester: Option<&str>,
    ) -> Result<AgentLoginStart, EngineError> {
        command
            .stdin(zeron_harness::process::Stdio::null())
            .stdout(zeron_harness::process::Stdio::piped())
            .stderr(zeron_harness::process::Stdio::piped());
        let child = match zeron_harness::process::spawn_agent(&mut command) {
            Ok(child) => child,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&home);
                let cli = stores::cli_name(harness);
                return Err(EngineError::Other(
                    if err.kind() == std::io::ErrorKind::NotFound {
                        format!("The `{cli}` CLI was not found on this device — install it first.")
                    } else {
                        format!("Could not start the {cli} sign-in: {err}")
                    },
                ));
            }
        };
        let (child, output, exit) = wire_login_child(child);
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Spawned {
                harness,
                child,
                home,
                completion,
                started_at: Instant::now(),
                output: output.clone(),
                exit: exit.clone(),
                scan_url,
                requester: requester.map(str::to_string),
            },
        );
        let url = await_login_url(&output, &exit, scan_url).await;
        Ok(AgentLoginStart {
            login_id,
            url,
            mode: AgentLoginMode::Browser,
            callback_port: None,
        })
    }

    async fn start_codex_login(
        &self,
        requester: Option<&str>,
    ) -> Result<AgentLoginStart, EngineError> {
        self.reap_spawned_flows(HarnessId::Codex);
        self.reap_port_flows(oauth::OPENAI_LOOPBACK_PORT);
        let login_id = new_id();
        let home = self.login_home(&login_id)?;
        let mut command = match zeron_harness::codex::login_command(&home) {
            Ok(command) => command,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&home);
                return Err(EngineError::Other(match err {
                    zeron_harness::HarnessError::NotInstalled(hint) => {
                        format!(
                            "The `codex` CLI was not found on this device — install it first. ({hint})"
                        )
                    }
                    other => format!("Could not resolve the codex CLI for login: {other}"),
                }));
            }
        };
        command
            .stdin(zeron_harness::process::Stdio::null())
            .stdout(zeron_harness::process::Stdio::piped())
            .stderr(zeron_harness::process::Stdio::piped());
        #[cfg(unix)]
        if let Some(noop_browser) = ensure_noop_browser(&self.inner.config.root_dir()) {
            command.env("BROWSER", noop_browser);
        }
        self.spawn_login_child(
            login_id,
            HarnessId::Codex,
            command,
            home,
            SpawnedCompletion::CredentialFile,
            scan_openai_url,
            requester,
        )
        .await
    }

    pub async fn start_capture_login(
        &self,
        harness: HarnessId,
        provider: Option<&str>,
        capture: CaptureSink,
    ) -> Result<AgentLoginStart, EngineError> {
        self.start_capture_login_with(harness, provider, capture, None)
            .await
    }

    pub async fn start_capture_login_with(
        &self,
        harness: HarnessId,
        provider: Option<&str>,
        capture: CaptureSink,
        catalog: Option<CatalogPublisher>,
    ) -> Result<AgentLoginStart, EngineError> {
        self.sweep_flows();
        let provider = provider.filter(|p| !p.is_empty());
        let mut start = match (harness, provider) {
            (HarnessId::ClaudeCode, _) | (HarnessId::Pi, Some("anthropic")) => {
                self.reap_spawned_flows(HarnessId::ClaudeCode);
                self.start_claude_login_with(Some(capture)).await
            }
            (HarnessId::Codex, _)
            | (HarnessId::Pi, None | Some("openai-codex"))
            | (HarnessId::Opencode, None | Some("openai"))
            | (HarnessId::Hermes, None | Some("openai-codex")) => {
                self.start_codex_capture(capture).await?
            }
            (HarnessId::Pi | HarnessId::Opencode, Some("github-copilot")) => {
                self.start_copilot_login_with(HarnessId::Pi, Some(capture))
                    .await?
            }
            (HarnessId::Hermes, Some(which @ ("nous" | "xai-oauth"))) => {
                self.start_hermes_capture(which, capture).await?
            }
            (HarnessId::Cursor, _) => self.start_cursor_capture(capture, catalog).await?,
            (HarnessId::Grok, _) => self.start_grok_capture(capture, catalog).await?,
            (HarnessId::Devin, _) => {
                self.start_devin_login_with(None, Some(capture), catalog)?
            }
            (HarnessId::Antigravity, _) => self.start_antigravity_capture(capture, catalog).await?,
            (HarnessId::Muse, _) => self.start_muse_capture(capture, catalog).await?,
            (other, _) => {
                return Err(EngineError::Other(format!(
                    "{other:?} sign-ins can't be connected to Cloud"
                )));
            }
        };
        if start.callback_port.is_none() {
            start.callback_port = loopback_port(&start.url);
        }
        Ok(start)
    }

    async fn start_codex_capture(
        &self,
        capture: CaptureSink,
    ) -> Result<AgentLoginStart, EngineError> {
        self.reap_spawned_flows(HarnessId::Codex);
        self.reap_port_flows(oauth::OPENAI_LOOPBACK_PORT);
        let login_id = new_id();
        let home = self.login_home(&login_id)?;
        let shred = ShredOnDrop(home.clone());
        let cli = lock(&self.inner.cli_overrides)
            .get(&HarnessId::Codex)
            .cloned();
        let mut command = match cli {
            Some(cli) => {
                let mut command = zeron_harness::process::Command::new(cli);
                command.arg("login").env("CODEX_HOME", &home);
                command
            }
            None => zeron_harness::codex::login_command(&home).map_err(|err| {
                EngineError::Other(match err {
                    zeron_harness::HarnessError::NotInstalled(hint) => format!(
                        "The `codex` CLI was not found on this device — install it first. ({hint})"
                    ),
                    other => format!("Could not resolve the codex CLI for login: {other}"),
                })
            })?,
        };
        command
            .stdin(zeron_harness::process::Stdio::null())
            .stdout(zeron_harness::process::Stdio::piped())
            .stderr(zeron_harness::process::Stdio::piped());
        #[cfg(unix)]
        if let Some(noop_browser) = ensure_noop_browser(&self.inner.config.root_dir()) {
            command.env("BROWSER", noop_browser);
        }
        let child = zeron_harness::process::spawn_agent(&mut command).map_err(|err| {
            EngineError::Other(if err.kind() == std::io::ErrorKind::NotFound {
                "The `codex` CLI was not found on this device — install it first.".into()
            } else {
                format!("Could not start the codex sign-in: {err}")
            })
        })?;
        let (child, output, exit) = wire_login_child(child);
        let kill = KillOnDrop(child);
        let url = await_login_url(&output, &exit, scan_openai_url).await;
        if url.is_empty()
            && let Some(code) = *lock(&exit)
        {
            return Err(EngineError::Other(login_child_failure(code, &output)));
        }
        let state = Arc::new(Mutex::new(TaskLoginState {
            url: (!url.is_empty()).then(|| url.clone()),
            ..Default::default()
        }));
        let task_state = state.clone();
        let auth_file = home.join("auth.json");
        let handle = tokio::spawn(async move {
            let waited = tokio::time::timeout(
                FLOW_TTL,
                await_codex_capture(&auth_file, &output, &exit, &task_state),
            )
            .await
            .unwrap_or_else(|_| Err("The sign-in timed out — start again.".into()));
            if waited.is_ok() {
                for _ in 0..30 {
                    if lock(&exit).is_some() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            drop(kill);
            drop(shred);
            let outcome = match waited {
                Ok(auth) => capture(auth).await,
                Err(message) => Err(message),
            };
            lock(&task_state).outcome = Some(outcome);
        });
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Task {
                harness: HarnessId::Codex,
                started_at: Instant::now(),
                state,
                handle,
                home: None,
                port: Some(oauth::OPENAI_LOOPBACK_PORT),
            },
        );
        Ok(AgentLoginStart {
            login_id,
            url,
            mode: AgentLoginMode::Browser,
            callback_port: None,
        })
    }

    async fn start_cursor_capture(
        &self,
        capture: CaptureSink,
        catalog: Option<CatalogPublisher>,
    ) -> Result<AgentLoginStart, EngineError> {
        self.reap_spawned_flows(HarnessId::Cursor);
        let login_id = new_id();
        let home = self.login_home(&login_id)?;
        let shred = ShredOnDrop(home.clone());
        let command = zeron_harness::cursor::login_command(&home.join("auth.json"))
            .await
            .map_err(|e| EngineError::Other(format!("Could not start the Cursor login: {e}")))?;
        self.start_file_capture(
            HarnessId::Cursor,
            login_id,
            command,
            shred,
            scan_cursor_url,
            cursor_capture,
            capture,
            catalog,
        )
        .await
    }

    async fn start_grok_capture(
        &self,
        capture: CaptureSink,
        catalog: Option<CatalogPublisher>,
    ) -> Result<AgentLoginStart, EngineError> {
        self.reap_spawned_flows(HarnessId::Grok);
        let login_id = new_id();
        let home = self.login_home(&login_id)?;
        let shred = ShredOnDrop(home.clone());
        let mut command = self
            .cli_command(
                HarnessId::Grok,
                &["--no-auto-update", "login", "--device-auth"],
            )
            .await?;
        command.env("GROK_HOME", &home);
        #[cfg(unix)]
        if let Some(noop) = ensure_noop_browser(&self.inner.config.root_dir()) {
            command.env("BROWSER", noop);
        }
        self.start_file_capture(
            HarnessId::Grok,
            login_id,
            command,
            shred,
            stores::scan_grok_url,
            grok_capture,
            capture,
            catalog,
        )
        .await
    }

    async fn start_hermes_capture(
        &self,
        provider: &str,
        capture: CaptureSink,
    ) -> Result<AgentLoginStart, EngineError> {
        self.reap_spawned_flows(HarnessId::Hermes);
        let login_id = new_id();
        let home = self.login_home(&login_id)?;
        let shred = ShredOnDrop(home.clone());
        let mut command = self
            .cli_command(
                HarnessId::Hermes,
                &["auth", "add", provider, "--type", "oauth", "--no-browser"],
            )
            .await?;
        command
            .env("HERMES_HOME", &home)
            .env("HERMES_SHARED_AUTH_DIR", home.join("shared"));
        let read: fn(&Path) -> Result<Option<serde_json::Value>, String> = match provider {
            "nous" => hermes_nous_capture,
            _ => hermes_xai_capture,
        };
        self.start_file_capture(
            HarnessId::Hermes,
            login_id,
            command,
            shred,
            stores::scan_hermes_url,
            read,
            capture,
            None,
        )
        .await
    }

    async fn start_antigravity_capture(
        &self,
        capture: CaptureSink,
        catalog: Option<CatalogPublisher>,
    ) -> Result<AgentLoginStart, EngineError> {
        self.reap_spawned_flows(HarnessId::Antigravity);
        if !self.agent_installed(HarnessId::Antigravity) {
            if let Err(error) = self.install_agent(HarnessId::Antigravity).await {
                return Err(EngineError::Other(format!(
                    "Couldn't install Antigravity's sign-in on this computer: {error}"
                )));
            }
        }
        let acp = self
            .acp_harness(HarnessId::Antigravity)
            .ok_or_else(|| EngineError::Other("Antigravity has no sign-in".into()))?;
        let login_id = new_id();
        let home = self.login_home(&login_id)?;
        if acp.uses_unified_antigravity_cli() {
            let paste = match acp.start_antigravity_paste_login(&home).await {
                Ok(paste) => paste,
                Err(error) => {
                    let _ = std::fs::remove_dir_all(&home);
                    return Err(EngineError::Other(error.to_string()));
                }
            };
            let url = paste.url().to_owned();
            lock(&self.inner.flows).insert(
                login_id.clone(),
                LoginFlow::AntigravityPaste {
                    state: AntigravityPasteState::Ready {
                        login: Arc::new(tokio::sync::Mutex::new(Some(paste))),
                        home,
                        capture: Some(capture),
                        catalog,
                    },
                    started_at: Instant::now(),
                },
            );
            return Ok(AgentLoginStart {
                login_id,
                url,
                mode: AgentLoginMode::PasteCode,
                callback_port: None,
            });
        }
        let shred = ShredOnDrop(home.clone());
        #[cfg(unix)]
        let browser = self
            .inner
            .config
            .private_root()
            .ok()
            .and_then(|root| ensure_noop_browser(&root));
        #[cfg(not(unix))]
        let browser = None;
        let options = zeron_harness::acp::SignInOptions {
            browser,
            method: Some("oauth-personal".into()),
            env: vec![
                ("GEMINI_HOME".into(), home.clone().into()),
                ("AGY_ACP_FORCE_FILE_STORAGE".into(), "1".into()),
            ],
            url_filter: None,
        };
        let state = Arc::new(Mutex::new(TaskLoginState::default()));
        let task_state = state.clone();
        let this = self.clone();
        let handle = tokio::spawn(async move {
            let progress_state = task_state.clone();
            let signed_in = acp
                .sign_in_with(options, move |progress| {
                    if let zeron_harness::acp::SignInProgress::OpenBrowser(url) = progress {
                        lock(&progress_state).url.get_or_insert(url);
                    }
                })
                .await
                .map_err(|e| e.to_string());
            let found = signed_in.and_then(|()| {
                antigravity_capture(&shred.0)?.ok_or_else(|| {
                    "Antigravity reported a successful sign-in, but saved no Google login."
                        .to_string()
                })
            });
            let kept = SignInHome::keep(HarnessId::Antigravity, shred, catalog);
            let outcome = match found {
                Ok(mut upload) => {
                    if let Some(email) = this.google_email(&upload["material"]["antigravityToken"]).await {
                        upload["profile"] = serde_json::json!({ "email": email });
                    }
                    capture(upload).await
                }
                Err(message) => Err(message),
            };
            kept.after_upload(&outcome);
            lock(&task_state).outcome = Some(outcome);
        });
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Task {
                harness: HarnessId::Antigravity,
                started_at: Instant::now(),
                state,
                handle,
                home: Some(home),
                port: None,
            },
        );
        Ok(AgentLoginStart {
            login_id,
            url: String::new(),
            mode: AgentLoginMode::Browser,
            callback_port: None,
        })
    }

    async fn google_userinfo_email(&self, access_token: &str) -> Option<String> {
        let info = self
            .inner
            .http
            .get(&self.inner.endpoints.google_userinfo)
            .bearer_auth(access_token)
            .timeout(HTTP_TIMEOUT)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status);
        let info: serde_json::Value = match info {
            Ok(res) => res.json().await.ok()?,
            Err(error) => {
                tracing::warn!(error = %crate::http_error::describe_http_error(error), "Google login: its account didn't say who it is");
                return None;
            }
        };
        str_field(&info, "email").filter(|email| email.contains('@'))
    }

    async fn google_email(&self, blob: &serde_json::Value) -> Option<String> {
        if let (Some(refresh), Some(client_id)) =
            (str_field(blob, "refresh_token"), str_field(blob, "client_id"))
        {
            let form = [
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh.as_str()),
                ("client_id", client_id.as_str()),
                ("client_secret", blob["client_secret"].as_str().unwrap_or_default()),
            ];
            let endpoints = &self.inner.endpoints;
            let refreshed = self
                .inner
                .http
                .post(&endpoints.google_token)
                .form(&form)
                .timeout(HTTP_TIMEOUT)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status);
            let token: serde_json::Value = match refreshed {
                Ok(res) => res.json().await.ok()?,
                Err(error) => {
                    tracing::warn!(error = %crate::http_error::describe_http_error(error), "Google login: no token to look its account up with");
                    return None;
                }
            };
            if let Some(email) = token["id_token"]
                .as_str()
                .and_then(jwt_claims)
                .and_then(|claims| str_field(&claims, "email"))
                .filter(|email| email.contains('@'))
            {
                return Some(email);
            }
            return self
                .google_userinfo_email(token["access_token"].as_str()?)
                .await;
        }
        if let Some(access_token) = antigravity_access_token(blob)
            && let Some(email) = self.google_userinfo_email(&access_token).await
        {
            return Some(email);
        }
        if is_unified_antigravity_token(blob)
            && let Some(acp) = self.acp_harness(HarnessId::Antigravity)
            && acp.uses_unified_antigravity_cli()
            && let Ok(refreshed) = acp.refresh_antigravity_oauth_token(blob).await
            && let Some(access_token) = antigravity_access_token(&refreshed)
        {
            return self.google_userinfo_email(&access_token).await;
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_file_capture(
        &self,
        harness: HarnessId,
        login_id: String,
        mut command: zeron_harness::process::Command,
        shred: ShredOnDrop,
        scan_url: fn(&str) -> Option<String>,
        read: fn(&Path) -> Result<Option<serde_json::Value>, String>,
        capture: CaptureSink,
        catalog: Option<CatalogPublisher>,
    ) -> Result<AgentLoginStart, EngineError> {
        command
            .stdin(zeron_harness::process::Stdio::null())
            .stdout(zeron_harness::process::Stdio::piped())
            .stderr(zeron_harness::process::Stdio::piped());
        let cli = stores::cli_name(harness);
        let child = zeron_harness::process::spawn_agent(&mut command).map_err(|err| {
            EngineError::Other(if err.kind() == std::io::ErrorKind::NotFound {
                format!("The `{cli}` CLI was not found on this device — install it first.")
            } else {
                format!("Could not start the {cli} sign-in: {err}")
            })
        })?;
        let (child, output, exit) = wire_login_child(child);
        let kill = KillOnDrop(child);
        let url = await_login_url(&output, &exit, scan_url).await;
        let state = Arc::new(Mutex::new(TaskLoginState {
            url: (!url.is_empty()).then(|| url.clone()),
            ..Default::default()
        }));
        let task_state = state.clone();
        let device_code = matches!(harness, HarnessId::Grok | HarnessId::Hermes);
        let handle = tokio::spawn(async move {
            let home = shred.0.clone();
            let wait = async {
                loop {
                    let exited = *lock(&exit);
                    if let Some(found) = read(&home)? {
                        return Ok(found);
                    }
                    if let Some(code) = exited {
                        return Err(login_child_failure(code, &output));
                    }
                    {
                        let output = lock(&output);
                        let mut state = lock(&task_state);
                        if state.url.is_none() {
                            state.url = scan_url(&output);
                        }
                        if device_code && state.message.is_none() {
                            state.message = scan_device_code(&output)
                                .map(|code| format!("Enter the code {code} when asked."));
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            };
            let waited = tokio::time::timeout(FLOW_TTL, wait)
                .await
                .unwrap_or_else(|_| Err("The sign-in timed out — start again.".into()));
            drop(kill);
            let kept = SignInHome::keep(harness, shred, catalog);
            let outcome = match waited {
                Ok(found) => capture(found).await,
                Err(message) => Err(message),
            };
            kept.after_upload(&outcome);
            lock(&task_state).outcome = Some(outcome);
        });
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Task {
                harness,
                started_at: Instant::now(),
                state,
                handle,
                home: None,
                port: None,
            },
        );
        Ok(AgentLoginStart {
            login_id,
            url,
            mode: AgentLoginMode::Browser,
            callback_port: None,
        })
    }

    async fn start_antigravity_login(
        &self,
        requester: Option<&str>,
    ) -> Result<AgentLoginStart, EngineError> {
        if let Some(home) = &self.inner.config.antigravity_home
            && zeron_harness::acp::antigravity_saved_auth_method(home)
                .is_some_and(|method| method != "oauth-personal")
        {
            return Ok(self.start_antigravity_method_login(requester));
        }
        self.reap_spawned_flows(HarnessId::Antigravity);
        let acp = self
            .acp_harness(HarnessId::Antigravity)
            .ok_or_else(|| EngineError::Other("Antigravity has no sign-in".into()))?;
        let login_id = new_id();
        let home = self.login_home(&login_id)?;
        if acp.uses_unified_antigravity_cli() {
            let paste = match acp.start_antigravity_paste_login(&home).await {
                Ok(paste) => paste,
                Err(error) => {
                    let _ = std::fs::remove_dir_all(&home);
                    return Err(EngineError::Other(error.to_string()));
                }
            };
            let url = paste.url().to_owned();
            lock(&self.inner.flows).insert(
                login_id.clone(),
                LoginFlow::AntigravityPaste {
                    state: AntigravityPasteState::Ready {
                        login: Arc::new(tokio::sync::Mutex::new(Some(paste))),
                        home,
                        capture: None,
                        catalog: None,
                    },
                    started_at: Instant::now(),
                },
            );
            return Ok(AgentLoginStart {
                login_id,
                url,
                mode: AgentLoginMode::PasteCode,
                callback_port: None,
            });
        }
        #[cfg(unix)]
        let browser = self
            .inner
            .config
            .private_root()
            .ok()
            .and_then(|root| ensure_noop_browser(&root));
        #[cfg(not(unix))]
        let browser = None;
        let options = zeron_harness::acp::SignInOptions {
            browser,
            method: Some("oauth-personal".into()),
            env: vec![
                ("GEMINI_HOME".into(), home.clone().into()),
                ("AGY_ACP_FORCE_FILE_STORAGE".into(), "1".into()),
            ],
            url_filter: None,
        };
        let state = Arc::new(Mutex::new(TaskLoginState {
            requester: requester.map(str::to_string),
            ..Default::default()
        }));
        let task_state = state.clone();
        let this = self.clone();
        let task_home = home.clone();
        let handle = tokio::spawn(async move {
            let progress_state = task_state.clone();
            let signed_in = acp
                .sign_in_with(options, move |progress| {
                    if let zeron_harness::acp::SignInProgress::OpenBrowser(url) = progress {
                        lock(&progress_state).url.get_or_insert(url);
                    }
                })
                .await
                .map_err(|e| e.to_string());
            let token = signed_in.and_then(|()| {
                antigravity_capture(&task_home)?
                    .map(|found| found["material"]["antigravityToken"].clone())
                    .ok_or_else(|| {
                        "Antigravity reported a successful sign-in, but saved no Google login."
                            .to_string()
                    })
            });
            let _ = std::fs::remove_dir_all(&task_home);
            let outcome = match token {
                Ok(token) => {
                    let email = this.antigravity_email(&token).await;
                    match antigravity_file_login(&token, email) {
                        Some(detected) => this
                            .save_new_login(HarnessId::Antigravity, &detected)
                            .await
                            .map_err(|e| e.to_string()),
                        None => Err("Antigravity saved a Google login zeron can't read.".into()),
                    }
                }
                Err(message) => Err(message),
            };
            lock(&task_state).outcome = Some(outcome);
        });
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Task {
                harness: HarnessId::Antigravity,
                started_at: Instant::now(),
                state,
                handle,
                home: Some(home),
                port: None,
            },
        );
        Ok(AgentLoginStart {
            login_id,
            url: String::new(),
            mode: AgentLoginMode::Browser,
            callback_port: None,
        })
    }

    fn start_antigravity_method_login(&self, requester: Option<&str>) -> AgentLoginStart {
        self.reap_spawned_flows(HarnessId::Antigravity);
        let login_id = new_id();
        let state = Arc::new(Mutex::new(TaskLoginState {
            requester: requester.map(str::to_string),
            ..Default::default()
        }));
        #[cfg(unix)]
        let browser = {
            self.inner
                .config
                .private_root()
                .ok()
                .and_then(|root| ensure_noop_browser(&root))
        };
        #[cfg(not(unix))]
        let browser = None;
        let home = self.inner.config.antigravity_home.clone();
        let keychain = self.inner.config.antigravity_keychain;
        let acp = self
            .acp_harness(HarnessId::Antigravity)
            .unwrap_or_else(zeron_harness::AcpHarness::antigravity);
        let task_state = state.clone();
        let handle = tokio::spawn(async move {
            let progress_state = task_state.clone();
            let mut outcome = acp
                .sign_in(browser, move |progress| {
                    if let zeron_harness::acp::SignInProgress::OpenBrowser(url) = progress {
                        lock(&progress_state).url = Some(url);
                    }
                })
                .await
                .map_err(|e| e.to_string());
            if outcome.is_ok()
                && let Some(home) = &home
                && detect_antigravity_login(home, keychain).await.is_none()
            {
                outcome = Err(format!(
                    "Antigravity reported a successful sign-in, but no login was saved in {}.",
                    home.join("antigravity-acp").display()
                ));
            }
            lock(&task_state).outcome = Some(outcome);
        });
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Task {
                harness: HarnessId::Antigravity,
                started_at: Instant::now(),
                state,
                handle,
                home: None,
                port: None,
            },
        );
        AgentLoginStart {
            login_id,
            url: String::new(),
            mode: AgentLoginMode::Browser,
            callback_port: None,
        }
    }

    async fn start_cursor_login(&self) -> Result<AgentLoginStart, EngineError> {
        self.reap_spawned_flows(HarnessId::Cursor);
        let login_id = new_id();
        let home = self.login_home(&login_id)?;
        let cmd = zeron_harness::cursor::login_command(&home.join("auth.json"))
            .await
            .map_err(|e| {
                let _ = std::fs::remove_dir_all(&home);
                EngineError::Other(format!("Could not start the Cursor login: {e}"))
            })?;
        self.spawn_login_child(
            login_id,
            HarnessId::Cursor,
            cmd,
            home,
            SpawnedCompletion::CredentialFile,
            scan_cursor_url,
            None,
        )
        .await
    }

    pub async fn complete_login(
        &self,
        login_id: &str,
        code: &str,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        let trimmed = code.trim();
        let kind = match lock(&self.inner.flows).get(login_id) {
            Some(LoginFlow::Claude {
                verifier,
                state,
                capture,
                ..
            }) => Ok((verifier.clone(), state.clone(), capture.clone())),
            Some(LoginFlow::AntigravityPaste { .. }) => Err(()),
            _ => {
                return Err(EngineError::Other(
                    "This sign-in attempt expired — start again.".into(),
                ));
            }
        };
        if kind.is_err() {
            if trimmed.is_empty() {
                return Err(EngineError::Other(
                    "That code looks empty — paste the authorization code or callback URL.".into(),
                ));
            }
            if trimmed.contains(['\r', '\n']) {
                return Err(EngineError::Other(
                    "Paste a single-line authorization code or callback URL.".into(),
                ));
            }
            if trimmed.starts_with("https://accounts.google.com/") {
                return Err(EngineError::Other(
                    "That's the sign-in link, not the callback URL or code from Google — finish signing in and paste the code shown.".into(),
                ));
            }
            struct CommittingPasteFlowGuard<'a> {
                flows: &'a Mutex<HashMap<String, LoginFlow>>,
                login_id: String,
                cancelled: Arc<std::sync::atomic::AtomicBool>,
                active: bool,
            }
            impl Drop for CommittingPasteFlowGuard<'_> {
                fn drop(&mut self) {
                    if !self.active {
                        return;
                    }
                    let mut flows = lock(self.flows);
                    let matches = matches!(
                        flows.get(&self.login_id),
                        Some(LoginFlow::AntigravityPaste {
                            state: AntigravityPasteState::Committing { cancelled },
                            ..
                        }) if Arc::ptr_eq(cancelled, &self.cancelled)
                    );
                    if matches {
                        flows.remove(&self.login_id);
                    }
                }
            }

            let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (login, home, started_at, capture, catalog) = {
                let mut flows = lock(&self.inner.flows);
                match flows.get_mut(login_id) {
                    Some(LoginFlow::AntigravityPaste {
                        state: AntigravityPasteState::Committing { .. },
                        ..
                    }) => {
                        return Err(EngineError::Other(
                            "This sign-in is already finishing — wait a moment.".into(),
                        ));
                    }
                    Some(LoginFlow::AntigravityPaste { state, started_at }) => {
                        let started_at = *started_at;
                        let prev = std::mem::replace(
                            state,
                            AntigravityPasteState::Committing {
                                cancelled: cancelled.clone(),
                            },
                        );
                        match prev {
                            AntigravityPasteState::Ready {
                                login,
                                home,
                                capture,
                                catalog,
                            } => (login, home, started_at, capture, catalog),
                            AntigravityPasteState::Committing { .. } => unreachable!(),
                        }
                    }
                    _ => {
                        return Err(EngineError::Other(
                            "This sign-in attempt expired — start again.".into(),
                        ));
                    }
                }
            };
            let mut flow_guard = CommittingPasteFlowGuard {
                flows: &self.inner.flows,
                login_id: login_id.to_owned(),
                cancelled: cancelled.clone(),
                active: true,
            };
            let mut home_guard = PasteHomeGuard(Some(home));
            {
                let mut guard = login.lock().await;
                if let Some(paste) = guard.take() {
                    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                        paste.cancel().await;
                        return Err(EngineError::Other("Sign-in cancelled.".into()));
                    }
                    paste
                        .complete(trimmed)
                        .await
                        .map_err(|err| EngineError::Other(format!("{err} — start again.")))?;
                } else if antigravity_capture(home_guard.path()).ok().flatten().is_none() {
                    return Err(EngineError::Other(
                        "This sign-in attempt already completed — start again.".into(),
                    ));
                }
            }
            if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return Err(EngineError::Other("Sign-in cancelled.".into()));
            }
            let mut upload = antigravity_capture(home_guard.path())
                .map_err(EngineError::Other)?
                .ok_or_else(|| {
                    EngineError::Other(
                        "Antigravity reported a successful sign-in, but saved no Google login."
                            .into(),
                    )
                })?;
            if let Some(capture) = capture {
                if let Some(email) = self
                    .google_email(&upload["material"]["antigravityToken"])
                    .await
                {
                    upload["profile"] = serde_json::json!({ "email": email });
                }
                // Atomically verify ownership under `flows` before dispatching `capture`
                // so a cancelled or replaced flow can never upload credentials.
                let still_owned = {
                    let flows = lock(&self.inner.flows);
                    !cancelled.load(std::sync::atomic::Ordering::Acquire)
                        && matches!(
                            flows.get(login_id),
                            Some(LoginFlow::AntigravityPaste {
                                state: AntigravityPasteState::Committing { cancelled: cur },
                                ..
                            }) if Arc::ptr_eq(cur, &cancelled)
                        )
                };
                if !still_owned {
                    return Err(EngineError::Other("Sign-in cancelled.".into()));
                }
                let outcome = capture(upload).await;
                if outcome.is_ok() {
                    drop(flow_guard);
                    if let Some(shred) = home_guard.into_shred() {
                        let kept = SignInHome::keep(HarnessId::Antigravity, shred, catalog);
                        kept.after_upload(&outcome);
                    }
                    return self.list(false).await;
                }
                // Upload failed transiently after the OAuth exchange succeeded: restore the
                // flow to a retryable state ONLY if it was not cancelled while uploading.
                let restored = {
                    let mut flows = lock(&self.inner.flows);
                    let still_current = !cancelled.load(std::sync::atomic::Ordering::Acquire)
                        && matches!(
                            flows.get(login_id),
                            Some(LoginFlow::AntigravityPaste {
                                state: AntigravityPasteState::Committing { cancelled: cur },
                                ..
                            }) if Arc::ptr_eq(cur, &cancelled)
                        );
                    if still_current {
                        if let Some(home) = home_guard.disarm() {
                            flows.insert(
                                login_id.to_owned(),
                                LoginFlow::AntigravityPaste {
                                    state: AntigravityPasteState::Ready {
                                        login,
                                        home,
                                        capture: Some(capture),
                                        catalog,
                                    },
                                    started_at,
                                },
                            );
                            flow_guard.active = false;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if !restored && cancelled.load(std::sync::atomic::Ordering::Acquire) {
                    return Err(EngineError::Other("Sign-in cancelled.".into()));
                }
                if let Err(err) = outcome {
                    if restored && !err.to_ascii_lowercase().contains("try again") {
                        return Err(EngineError::Other(format!("{err} — try again.")));
                    }
                    return Err(EngineError::Other(err));
                }
            } else {
                let token = upload["material"]["antigravityToken"].clone();
                drop(home_guard);
                if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                    return Err(EngineError::Other("Sign-in cancelled.".into()));
                }
                let email = self.antigravity_email(&token).await;
                let detected = antigravity_file_login(&token, email).ok_or_else(|| {
                    EngineError::Other("Antigravity saved a Google login zeron can't read.".into())
                })?;
                // Keep the committing flow registered while waiting for the ops lock so
                // cancel_login can still cancel this save before it commits.
                let ops = self.inner.ops.lock().await;
                let claimed = {
                    let mut flows = lock(&self.inner.flows);
                    let is_mine = !cancelled.load(std::sync::atomic::Ordering::Acquire)
                        && matches!(
                            flows.get(login_id),
                            Some(LoginFlow::AntigravityPaste {
                                state: AntigravityPasteState::Committing { cancelled: cur },
                                ..
                            }) if Arc::ptr_eq(cur, &cancelled)
                        );
                    if is_mine {
                        flows.remove(login_id);
                        flow_guard.active = false;
                        true
                    } else {
                        false
                    }
                };
                if !claimed {
                    return Err(EngineError::Other("Sign-in cancelled.".into()));
                }
                self.save_new_login_locked(&ops, HarnessId::Antigravity, &detected)
                    .await?;
                drop(ops);
            }
            return self.list(false).await;
        }
        let (verifier, expected_state, capture) = kind.unwrap();
        let (auth_code, state) = match trimmed.split_once('#') {
            Some((c, s)) => (c.to_string(), s.to_string()),
            None => (trimmed.to_string(), expected_state.clone()),
        };
        if state != expected_state {
            return Err(EngineError::Other(
                "That code belongs to a different sign-in — start again.".into(),
            ));
        }
        if auth_code.is_empty() {
            return Err(EngineError::Other(
                "That code looks empty — paste the whole code.".into(),
            ));
        }
        self.redeem_claude_code(
            CLAUDE_TOKEN_URL,
            &auth_code,
            &state,
            &verifier,
            CLAUDE_REDIRECT,
            CLAUDE_SCOPES,
            capture.as_ref(),
        )
        .await?;
        self.remove_flow(login_id);
        self.list(false).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn redeem_claude_code(
        &self,
        token_url: &str,
        auth_code: &str,
        state: &str,
        verifier: &str,
        redirect: &str,
        default_scopes: &str,
        capture: Option<&CaptureSink>,
    ) -> Result<(), EngineError> {
        let token = self
            .inner
            .http
            .post(token_url)
            .json(&serde_json::json!({
                "grant_type": "authorization_code",
                "code": auth_code,
                "state": state,
                "client_id": CLAUDE_CLIENT_ID,
                "redirect_uri": redirect,
                "code_verifier": verifier,
            }))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| EngineError::Other(format!("token exchange failed: {e}")))?;
        if !token.status().is_success() {
            let status = token.status();
            return Err(EngineError::Other(format!(
                "Anthropic rejected the code ({status}) — try again."
            )));
        }
        let token: serde_json::Value = token
            .json()
            .await
            .map_err(|e| EngineError::Other(format!("token exchange returned junk: {e}")))?;

        let access_token = str_field(&token, "access_token");
        let refresh_token = str_field(&token, "refresh_token");
        let expires_in = token
            .get("expires_in")
            .and_then(|v| v.as_i64())
            .unwrap_or(3600);
        let (Some(access_token), Some(refresh_token)) = (access_token, refresh_token) else {
            return Err(EngineError::Other(
                "Anthropic returned no usable tokens — try signing in again.".into(),
            ));
        };

        let profile: Option<serde_json::Value> = match self
            .inner
            .http
            .get(&self.inner.endpoints.claude_profile)
            .bearer_auth(&access_token)
            .header("anthropic-beta", "oauth-2025-04-20")
            .send()
            .await
        {
            Ok(res) if res.status().is_success() => res.json().await.ok(),
            _ => None,
        };
        let empty = serde_json::json!({});
        let p_account = profile
            .as_ref()
            .and_then(|p| p.get("account"))
            .unwrap_or(&empty);
        let p_org = profile
            .as_ref()
            .and_then(|p| p.get("organization"))
            .unwrap_or(&empty);
        let t_account = token.get("account").unwrap_or(&empty);
        let t_org = token.get("organization").unwrap_or(&empty);

        let email = str_field(p_account, "email_address")
            .or_else(|| str_field(t_account, "email_address"))
            .ok_or_else(|| {
                EngineError::Other("Could not identify the signed-in account.".into())
            })?;
        let account_uuid = str_field(p_account, "uuid")
            .or_else(|| str_field(t_account, "uuid"))
            .unwrap_or_else(|| email.clone());
        let org_name = str_field(p_org, "name").or_else(|| str_field(t_org, "name"));
        let org_type = str_field(p_org, "organization_type");
        let rate_tier = str_field(p_org, "rate_limit_tier");
        let display_name =
            str_field(p_account, "display_name").or_else(|| str_field(p_account, "full_name"));
        let subscription_type = match org_type.as_deref() {
            Some("claude_max") => Some("max"),
            Some("claude_pro") => Some("pro"),
            Some("claude_team") => Some("team"),
            Some("claude_enterprise") => Some("enterprise"),
            _ => None,
        };

        let scopes: Vec<String> = str_field(&token, "scope")
            .unwrap_or_else(|| default_scopes.to_string())
            .split(' ')
            .map(str::to_string)
            .collect();
        let org_uuid = str_field(p_org, "uuid").or_else(|| str_field(t_org, "uuid"));
        let mut oauth = serde_json::json!({
            "accessToken": access_token,
            "refreshToken": refresh_token,
            "expiresAt": now_ms() + expires_in * 1000,
            "scopes": scopes,
            "accountUuid": account_uuid,
        });
        if let (Some(org_uuid), Some(map)) = (&org_uuid, oauth.as_object_mut()) {
            map.insert("organizationUuid".into(), serde_json::json!(org_uuid));
        }
        if let (Some(sub), Some(map)) = (subscription_type, oauth.as_object_mut()) {
            map.insert("subscriptionType".into(), serde_json::json!(sub));
        }
        if let Some(capture) = capture {
            let profile = serde_json::json!({
                "email": email,
                "displayName": display_name,
                "organization": org_name,
                "plan": claude_plan(org_type.as_deref(), rate_tier.as_deref()),
            });
            return capture(serde_json::json!({ "credential": oauth, "profile": profile }))
                .await
                .map_err(EngineError::Other);
        }
        let mut oauth_account = serde_json::json!({
            "accountUuid": account_uuid,
            "emailAddress": email,
            "organizationUuid": org_uuid,
            "organizationName": org_name,
            "displayName": display_name,
        });
        if let Some(map) = oauth_account.as_object_mut() {
            if let Some(t) = &org_type {
                map.insert("organizationType".into(), serde_json::json!(t));
            }
            if let Some(t) = &rate_tier {
                map.insert("organizationRateLimitTier".into(), serde_json::json!(t));
            }
        }

        let slot = Slot {
            id: slot_id_for(HarnessId::ClaudeCode, &account_uuid),
            harness: HarnessId::ClaudeCode,
            account_key: account_uuid.clone(),
            profile: SlotProfile {
                email,
                display_name,
                organization: org_name,
                plan: claude_plan(org_type.as_deref(), rate_tier.as_deref()),
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: serde_json::json!({ "claudeAiOauth": oauth }),
            claude_config: Some(serde_json::json!({ "oauthAccount": oauth_account })),
            saved_at: now_ms(),
            created_at: None,
            store_key: None,
            user_id: None,
            credentials_verified: true,
            source_fingerprint: None,
        };
        zeron_harness::model_context::remember_verified_claude_binding(
            &slot.credentials,
            &slot.account_key,
            org_uuid.as_deref(),
        );
        let accounts = self.clone();
        tokio::spawn(async move {
            let _ops = accounts.inner.ops.lock().await;
            accounts.write_slot(&slot)?;
            accounts.adopt_if_live(&slot).await
        })
        .await
        .map_err(|err| EngineError::Other(format!("account login commit failed: {err}")))?
    }

    pub async fn poll_login(&self, login_id: &str) -> Result<AgentLoginPoll, EngineError> {
        self.sweep_flows();
        if let Some(poll) = self.poll_task_login(login_id) {
            return Ok(poll);
        }
        let (harness, home, completion, exit, output, scan_url, requester) =
            match lock(&self.inner.flows).get(login_id) {
                None => {
                    return Err(EngineError::Other(
                        "This sign-in attempt expired — start again.".into(),
                    ));
                }
                Some(LoginFlow::Claude { .. } | LoginFlow::AntigravityPaste { .. }) => {
                    return Ok(AgentLoginPoll {
                        code: None,
                        status: AgentLoginStatus::Pending,
                        message: None,
                        url: None,
                        callback_port: None,
                    });
                }
                Some(LoginFlow::Task { .. } | LoginFlow::Installing { .. }) => {
                    unreachable!("task logins poll above")
                }
                Some(LoginFlow::Spawned {
                    harness,
                    home,
                    completion,
                    exit,
                    output,
                    scan_url,
                    requester,
                    ..
                }) => (
                    *harness,
                    home.clone(),
                    *completion,
                    exit.clone(),
                    output.clone(),
                    *scan_url,
                    requester.clone(),
                ),
            };
        let exited = *lock(&exit);
        let detected = match completion {
            SpawnedCompletion::CredentialFile => {
                read_json(&home.join("auth.json")).and_then(|auth| match harness {
                    HarnessId::Codex => parse_codex_auth(auth),
                    HarnessId::Cursor => parse_cursor_auth(auth),
                    HarnessId::Grok => stores::parse_grok_auth(auth),
                    _ => None,
                })
            }
            SpawnedCompletion::ExitSuccess => None,
        };
        if let Some(detected) = detected {
            let accounts = self.clone();
            let login_id = login_id.to_owned();
            tokio::spawn(async move {
                let _ops = accounts.inner.ops.lock().await;
                accounts.snapshot_detected(harness, &detected)?;
                let id = slot_id_for(harness, &detected.account_key);
                if let Some(slot) = accounts.read_slots(harness).into_iter().find(|s| s.id == id) {
                    accounts.adopt_if_live(&slot).await?;
                }
                accounts.cancel_login(&login_id);
                Ok::<_, EngineError>(())
            })
            .await
            .map_err(|err| EngineError::Other(format!("account login commit failed: {err}")))??;
            return Ok(AgentLoginPoll {
                code: None,
                status: AgentLoginStatus::Done,
                message: None,
                url: None,
                callback_port: None,
            });
        }
        if completion == SpawnedCompletion::ExitSuccess && exited == Some(Some(0)) {
            self.cancel_login(login_id);
            return Ok(AgentLoginPoll {
                code: None,
                status: AgentLoginStatus::Done,
                message: None,
                url: None,
                callback_port: None,
            });
        }
        if let Some(code) = exited {
            self.cancel_login(login_id);
            let message = if code == Some(0) {
                "The sign-in finished without credentials.".to_string()
            } else {
                let output = lock(&output);
                scan_shim_fatal(&output).unwrap_or_else(|| {
                    strip_ansi(&output)
                        .trim()
                        .lines()
                        .last()
                        .unwrap_or("sign-in failed")
                        .to_string()
                })
            };
            return Ok(AgentLoginPoll {
                code: None,
                status: AgentLoginStatus::Error,
                message: Some(zeron_harness::redact::redact_output(&message)),
                url: None,
                callback_port: None,
            });
        }
        let (url, message) = {
            let output = lock(&output);
            let code = matches!(harness, HarnessId::Grok | HarnessId::Hermes)
                .then(|| scan_device_code(&output))
                .flatten();
            (scan_url(&output), code)
        };
        let callback_port = url.as_deref().and_then(loopback_port);
        if let (Some(requester), Some(port)) = (&requester, callback_port)
            && !self.inner.callback_routes.is_registered(login_id)
        {
            self.inner
                .callback_routes
                .register(login_id, port, requester, FLOW_TTL);
        }
        Ok(AgentLoginPoll {
                code: None,
            status: AgentLoginStatus::Pending,
            message: message.map(|code| format!("Enter the code {code} when asked.")),
            url,
            callback_port,
        })
    }

    fn poll_task_login(&self, login_id: &str) -> Option<AgentLoginPoll> {
        let state = match lock(&self.inner.flows).get(login_id) {
            Some(LoginFlow::Task { state, .. } | LoginFlow::Installing { state, .. }) => {
                state.clone()
            }
            _ => return None,
        };
        let poll = {
            let state = lock(&state);
            match &state.outcome {
                None => {
                    let callback_port = state.url.as_deref().and_then(loopback_port);
                    if let (Some(requester), Some(port)) = (&state.requester, callback_port)
                        && !self.inner.callback_routes.is_registered(login_id)
                    {
                        self.inner
                            .callback_routes
                            .register(login_id, port, requester, FLOW_TTL);
                    }
                    return Some(AgentLoginPoll {
                        code: state.code.clone(),
                        status: AgentLoginStatus::Pending,
                        message: state.message.clone(),
                        url: state.url.clone(),
                        callback_port,
                    });
                }
                Some(Ok(())) => AgentLoginPoll {
                code: None,
                    status: AgentLoginStatus::Done,
                    message: None,
                    url: None,
                    callback_port: None,
                },
                Some(Err(message)) => AgentLoginPoll {
                code: None,
                    status: AgentLoginStatus::Error,
                    message: Some(zeron_harness::redact::redact_output(message)),
                    url: None,
                    callback_port: None,
                },
            }
        };
        self.remove_flow(login_id);
        Some(poll)
    }

    pub async fn relay_callback(
        &self,
        login_id: &str,
        requester: &str,
        path: &str,
    ) -> Result<RelayedCallback, EngineError> {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let port = self
            .inner
            .callback_routes
            .port_for(login_id, requester)
            .map_err(|e| EngineError::Other(e.to_string()))?;
        if !path.starts_with('/')
            || path.len() > 8 * 1024
            || path.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(EngineError::Other("not a sign-in callback path".into()));
        }
        let connect = async {
            match tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await {
                Ok(socket) => Ok(socket),
                Err(v4) => tokio::net::TcpStream::connect((std::net::Ipv6Addr::LOCALHOST, port))
                    .await
                    .map_err(|_| v4),
            }
        };
        let exchange = async {
            let mut socket = connect.await?;
            let request = format!(
                "GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n"
            );
            socket.write_all(request.as_bytes()).await?;
            let mut response = Vec::new();
            let mut buf = [0u8; 4096];
            while response.len() < 64 * 1024 {
                let read = socket.read(&mut buf).await?;
                if read == 0 {
                    break;
                }
                response.extend_from_slice(&buf[..read]);
                if response.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Ok::<_, std::io::Error>(response)
        };
        let response = tokio::time::timeout(Duration::from_secs(20), exchange)
            .await
            .map_err(|_| EngineError::Other("the sign-in didn't answer its callback".into()))?
            .map_err(|e| EngineError::Other(format!("couldn't reach the sign-in: {e}")))?;
        let head = String::from_utf8_lossy(&response);
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or(0);
        let location = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("location")
                .then(|| value.trim().to_owned())
        });
        Ok(RelayedCallback { status, location })
    }

    fn remove_flow(&self, login_id: &str) -> Option<LoginFlow> {
        self.inner.callback_routes.remove(login_id);
        lock(&self.inner.flows).remove(login_id)
    }

    pub fn cancel_login(&self, login_id: &str) {
        self.inner.callback_routes.remove(login_id);
        // Remove the flow and mark any committing paste flow cancelled atomically under
        // the `flows` mutex so `complete_login` can never observe a removed flow with
        // `cancelled == false`.
        let flow = {
            let mut flows = lock(&self.inner.flows);
            let flow = flows.remove(login_id);
            if let Some(LoginFlow::AntigravityPaste {
                state: AntigravityPasteState::Committing { ref cancelled },
                ..
            }) = flow
            {
                cancelled.store(true, std::sync::atomic::Ordering::Release);
            }
            flow
        };
        match flow {
            Some(LoginFlow::Spawned { child, home, .. }) => {
                if let Some(c) = lock(&child).as_mut() {
                    let _ = c.start_kill();
                }
                let _ = std::fs::remove_dir_all(&home);
            }
            Some(LoginFlow::Task {
                handle, home, harness, ..
            }) => {
                tracing::info!(%login_id, ?harness, "agent sign-in cancelled");
                handle.abort();
                if let Some(home) = home {
                    let _ = std::fs::remove_dir_all(&home);
                }
            }
            Some(LoginFlow::Installing {
                handle,
                inner,
                harness,
                ..
            }) => {
                tracing::info!(%login_id, ?harness, "agent install for its sign-in cancelled");
                handle.abort();
                let started = lock(&inner).take();
                if let Some(started) = started {
                    self.cancel_login(&started);
                }
            }
            Some(LoginFlow::AntigravityPaste {
                state: AntigravityPasteState::Ready { login, home, .. },
                ..
            }) => {
                tracing::info!(%login_id, "Antigravity paste sign-in cancelled");
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        if let Some(paste) = login.lock().await.take() {
                            paste.cancel().await;
                        }
                        let _ = std::fs::remove_dir_all(&home);
                    });
                } else {
                    drop(login);
                    let _ = std::fs::remove_dir_all(&home);
                }
            }
            Some(LoginFlow::AntigravityPaste {
                state: AntigravityPasteState::Committing { .. },
                ..
            }) => {
                tracing::info!(%login_id, "Antigravity paste sign-in cancelled while committing");
            }
            _ => {}
        }
    }

    pub fn shutdown(&self) {
        let ids: Vec<String> = lock(&self.inner.flows).keys().cloned().collect();
        for id in ids {
            self.cancel_login(&id);
        }
    }

    fn sweep_flows(&self) {
        let stale: Vec<String> = lock(&self.inner.flows)
            .iter()
            .filter(|(_, f)| f.started_at().elapsed() > FLOW_TTL)
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.cancel_login(&id);
        }
    }

    async fn detect_claude(&self) -> (Option<Detected>, Option<String>) {
        for attempt in 0..4 {
            let cfg = read_json(&self.inner.config.claude_config_file);
            let Some(cfg) = cfg else {
                if self.inner.config.claude_config_file.exists() && attempt < 3 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
                return (None, None);
            };
            let Some((account_key, email, oauth)) = claude_identity(&cfg) else {
                return (None, None);
            };
            let org_uuid = str_field(&oauth, "organizationUuid");
            let reread_scope = || {
                read_json(&self.inner.config.claude_config_file).and_then(|c| {
                    claude_identity(&c).map(|(key, _, oa)| (key, str_field(&oa, "organizationUuid")))
                })
            };
            let (cached_hit, credentials, warning, sample_target) = self
                .read_claude_credentials_sample(&account_key, org_uuid.as_deref())
                .await;
            if !cached_hit
                && credentials.is_none()
                && warning.is_none()
                && self.inner.config.claude_creds_file().exists()
                && attempt < 3
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            if reread_scope() != Some((account_key.clone(), org_uuid.clone())) {
                *lock(&self.inner.claude_credentials) = None;
                if attempt < 3 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
                return (None, None);
            }
            let mut credentials = credentials.filter(|_| warning.is_none());
            if !cached_hit
                && let Some(ref creds) = credentials
            {
                let (ownership, used_async_lookup) = self
                    .verify_claude_credential_ownership(&account_key, &email, &oauth, creds)
                    .await;
                match ownership {
                    ClaudeCredentialOwnership::Verified => {
                        let sample_changed = if used_async_lookup {
                            let (current_creds, current_warning, current_target) =
                                self.read_claude_credentials_once().await;
                            current_warning.is_some()
                                || current_target != sample_target
                                || current_creds.as_ref().and_then(claude_oauth_fingerprint)
                                    != claude_oauth_fingerprint(creds)
                        } else {
                            false
                        };
                        let verified_after_scope = reread_scope();
                        let scope_matches =
                            verified_after_scope == Some((account_key.clone(), org_uuid.clone()));
                        if !scope_matches || sample_changed {
                            *lock(&self.inner.claude_credentials) = None;
                            if attempt < 3 {
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                continue;
                            }
                            if !scope_matches {
                                return (None, None);
                            }
                            credentials = None;
                        }
                    }
                    ClaudeCredentialOwnership::Mismatch => {
                        *lock(&self.inner.claude_credentials) = None;
                        if attempt < 3 {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            continue;
                        }
                        credentials = None;
                    }
                    ClaudeCredentialOwnership::Unverified => {
                        *lock(&self.inner.claude_credentials) = None;
                        credentials = None;
                    }
                }
            }
            if !cached_hit {
                if let Some(ref creds) = credentials
                    && warning.is_none()
                {
                    zeron_harness::model_context::remember_verified_claude_binding(
                        creds,
                        &account_key,
                        org_uuid.as_deref(),
                    );
                    *lock(&self.inner.claude_credentials) = Some(CachedClaudeCredentials {
                        account_key: account_key.clone(),
                        org_uuid: org_uuid.clone(),
                        read: (credentials.clone(), None),
                        at: Instant::now(),
                    });
                } else {
                    *lock(&self.inner.claude_credentials) = None;
                }
            }
            let user_id = cfg.get("userID").cloned();
            let mut claude_config = serde_json::json!({ "oauthAccount": oauth });
            if let (Some(uid), Some(map)) = (user_id, claude_config.as_object_mut())
                && uid.is_string()
            {
                map.insert("userID".into(), uid);
            }
                    let credentials_verified = credentials.is_some();
                    return (
                Some(Detected {
                    account_key,
                    profile: SlotProfile {
                        email,
                        display_name: str_field(&oauth, "displayName"),
                        organization: str_field(&oauth, "organizationName"),
                        plan: claude_plan(
                            str_field(&oauth, "organizationType").as_deref(),
                            str_field(&oauth, "organizationRateLimitTier").as_deref(),
                        ),
                        auth_kind: AgentAuthKind::Oauth,
                    },
                    credentials,
                    claude_config: Some(claude_config),
                    store_key: None,
                    identity_known: true,
                    credentials_verified,
                }),
                warning,
            );
        }
        (None, None)
    }

    async fn detect_antigravity_file(&self) -> Option<Detected> {
        let home = self.inner.config.antigravity_home.as_ref()?;
        if zeron_harness::acp::antigravity_saved_auth_method(home)
            .is_some_and(|method| method != "oauth-personal")
        {
            return None;
        }
        let token = match read_antigravity_token_file(home) {
            Some(token) => token,
            None if self.inner.config.antigravity_keychain => {
                read_antigravity_keychain_token().await?
            }
            None => return None,
        };
        self.antigravity_login_for(&token).await
    }

    async fn antigravity_token_is(&self, token: &serde_json::Value, account_key: &str) -> bool {
        antigravity_account_key(token).as_deref() == Some(account_key)
            || self
                .antigravity_login_for(token)
                .await
                .is_some_and(|detected| detected.account_key == account_key)
    }

    async fn antigravity_login_for(&self, token: &serde_json::Value) -> Option<Detected> {
        let email = self.antigravity_email(token).await;
        let mut detected = antigravity_file_login(token, email)?;
        if !detected.identity_known {
            let live_fp = antigravity_credential_fingerprint(token);
            let live_refresh = antigravity_refresh_token(token);
            let saved = self.read_slots(HarnessId::Antigravity);
            let matched = saved
                .iter()
                .filter(|slot| slot.source_fingerprint.as_deref() == Some(live_fp.as_str()))
                .max_by_key(|slot| antigravity_slot_quality(slot))
                .or_else(|| {
                    let live_refresh = live_refresh.as_deref()?;
                    saved
                        .iter()
                        .filter(|slot| {
                            antigravity_refresh_token(&slot.credentials).as_deref()
                                == Some(live_refresh)
                        })
                        .max_by_key(|slot| antigravity_slot_quality(slot))
                });
            if let Some(slot) = matched {
                detected.account_key = slot.account_key.clone();
                detected.profile = slot.profile.clone();
                detected.identity_known = slot.profile.email.trim().contains('@');
            }
        }
        Some(detected)
    }

    async fn antigravity_email(&self, token: &serde_json::Value) -> Option<String> {
        let refresh = antigravity_refresh_token(token)?;
        let fingerprint = format!("antigravity:{}", crate::repos::hex(&Sha256::digest(refresh.as_bytes())));
        let cached = lock(&self.inner.identities).get(&fingerprint).cloned();
        match cached {
            Some(IdentityLookup::Known(_, profile, _)) => return Some(profile.email),
            Some(IdentityLookup::Failed(at)) if at.elapsed() < IDENTITY_RETRY => return None,
            _ => {}
        }
        let email = self.google_email(token).await;
        let lookup = match &email {
            Some(email) => IdentityLookup::Known(
                fingerprint.clone(),
                SlotProfile {
                    email: email.clone(),
                    display_name: None,
                    organization: None,
                    plan: None,
                    auth_kind: AgentAuthKind::Oauth,
                },
                None,
            ),
            None => IdentityLookup::Failed(Instant::now()),
        };
        lock(&self.inner.identities).insert(fingerprint, lookup);
        email
    }

    fn antigravity_home(&self) -> Result<&Path, EngineError> {
        self.inner.config.antigravity_home.as_deref().ok_or_else(|| {
            EngineError::Other("Antigravity's home couldn't be found on this computer.".into())
        })
    }

    async fn write_antigravity_token(&self, token: &serde_json::Value) -> Result<(), EngineError> {
        let home = self.antigravity_home()?.to_path_buf();
        let token = token.clone();
        tokio::task::spawn_blocking(move || {
            let oauth_file = zeron_harness::acp::antigravity_oauth_token_file(&home);
            let legacy_file = zeron_harness::acp::antigravity_token_file(&home);
            zeron_harness::acp::with_antigravity_token_lock(&home, || -> Result<(), EngineError> {
                let oauth_doc = antigravity_oauth_token_from_slot(&token);
                if let Some(ref oauth_doc) = oauth_doc {
                    write_file_atomic(&oauth_file, oauth_doc.to_string().as_bytes(), true)?;
                }
                if str_field(&token, "refresh_token").is_some()
                    && str_field(&token, "client_id").is_some()
                {
                    write_file_atomic(&legacy_file, token.to_string().as_bytes(), true)?;
                } else {
                    remove_if_exists(&legacy_file)?;
                }
                let settings_file = home.join("antigravity-acp").join("settings.json");
                let mut settings = read_json(&settings_file)
                    .filter(serde_json::Value::is_object)
                    .unwrap_or_else(|| serde_json::json!({}));
                if settings["auth"]["type"].as_str() != Some("oauth-personal") {
                    if !settings["auth"].is_object() {
                        settings["auth"] = serde_json::json!({});
                    }
                    settings["auth"]["type"] = serde_json::json!("oauth-personal");
                    write_file_atomic(&settings_file, settings.to_string().as_bytes(), true)?;
                }
                Ok(())
            })?
        })
        .await
        .map_err(|err| EngineError::Other(format!("antigravity token write task failed: {err}")))?
    }

    async fn sign_out_antigravity(&self, expected_account_key: &str) -> Result<(), EngineError> {
        self.sign_out_antigravity_locked(None, expected_account_key, None)
            .await?;
        Ok(())
    }

    async fn sign_out_antigravity_locked(
        &self,
        ops: Option<tokio::sync::OwnedMutexGuard<()>>,
        expected_account_key: &str,
        slot_file: Option<PathBuf>,
    ) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, EngineError> {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct CancelOnDrop {
            cancelled: Arc<AtomicBool>,
            disarmed: bool,
        }

        impl Drop for CancelOnDrop {
            fn drop(&mut self) {
                if !self.disarmed {
                    self.cancelled.store(true, Ordering::SeqCst);
                }
            }
        }

        let home = self.antigravity_home()?.to_path_buf();
        if self.inner.config.antigravity_keychain {
            for (account, token) in antigravity_keychain_tokens_for_sign_out().await? {
                if self
                    .antigravity_token_is(&token, expected_account_key)
                    .await
                {
                    let msg = if account == ANTIGRAVITY_KEYCHAIN_LEGACY_ACCOUNT {
                        "This Antigravity login is stored in macOS Keychain (`gemini` / `antigravity-acp`) — sign out inside Antigravity with `/logout` or remove it in Keychain Access first, then forget it here."
                    } else {
                        "This Antigravity login is stored in macOS Keychain — sign out inside Antigravity with `/logout` first, then forget it here."
                    };
                    return Err(EngineError::Other(msg.into()));
                }
            }
        }
        let mut accepted = std::collections::HashSet::new();
        for doc in [
            read_json(&zeron_harness::acp::antigravity_oauth_token_file(&home))
                .filter(is_unified_antigravity_token),
            read_json(&zeron_harness::acp::antigravity_token_file(&home)),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(key) = antigravity_account_key(&doc)
                && self.antigravity_token_is(&doc, expected_account_key).await
            {
                accepted.insert(key);
            }
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut cancel_guard = CancelOnDrop {
            cancelled: Arc::clone(&cancelled),
            disarmed: false,
        };
        let cancelled_for_worker = Arc::clone(&cancelled);
        #[cfg(test)]
        let before_lock_hook = lock(&self.inner.antigravity_forget_before_lock_hook).take();
        #[cfg(test)]
        let after_live_delete_hook =
            lock(&self.inner.antigravity_forget_after_live_delete_hook).take();
        let (ops, result) = tokio::task::spawn_blocking(move || {
            let result = (|| -> Result<(), EngineError> {
                if cancelled_for_worker.load(Ordering::SeqCst) {
                    return Err(EngineError::Other(
                        "Antigravity sign-out was cancelled before deleting credentials.".into(),
                    ));
                }
                #[cfg(test)]
                if let Some(hook) = before_lock_hook {
                    hook();
                }
                zeron_harness::acp::with_antigravity_token_lock(
                    &home,
                    || -> Result<(), EngineError> {
                        if cancelled_for_worker.load(Ordering::SeqCst) {
                            return Err(EngineError::Other(
                                "Antigravity sign-out was cancelled before deleting credentials."
                                    .into(),
                            ));
                        }
                        let oauth_file = zeron_harness::acp::antigravity_oauth_token_file(&home);
                        let legacy_file = zeron_harness::acp::antigravity_token_file(&home);
                        let oauth_matches = read_json(&oauth_file)
                            .filter(is_unified_antigravity_token)
                            .and_then(|doc| antigravity_account_key(&doc))
                            .is_some_and(|key| accepted.contains(&key));
                        let legacy_matches = read_json(&legacy_file)
                            .and_then(|doc| antigravity_account_key(&doc))
                            .is_some_and(|key| accepted.contains(&key));
                        if !oauth_matches && !legacy_matches {
                            return Err(EngineError::Other(
                                "The live login changed while it was being removed — refresh and try again."
                                    .into(),
                            ));
                        }
                        if oauth_matches {
                            remove_if_exists(&oauth_file)?;
                        }
                        if legacy_matches {
                            remove_if_exists(&legacy_file)?;
                        }
                        #[cfg(test)]
                        if let Some(hook) = after_live_delete_hook {
                            hook();
                        }
                        if let Some(slot_file) = slot_file.as_deref() {
                            remove_if_exists(slot_file)?;
                        }
                        Ok(())
                    },
                )?
            })();
            (ops, result)
        })
        .await
        .map_err(|err| EngineError::Other(format!("antigravity sign-out task failed: {err}")))?;
        cancel_guard.disarmed = true;
        result?;
        Ok(ops)
    }

    async fn detect_antigravity(&self) -> Option<AntigravityLogin> {
        let home = self.inner.config.antigravity_home.as_deref()?;
        detect_antigravity_login(home, self.inner.config.antigravity_keychain).await
    }

    fn detect_codex(&self) -> Option<Detected> {
        read_json(&self.inner.config.codex_auth_file()).and_then(parse_codex_auth)
    }

    fn migrate_codex_slot_keys(&self) -> Result<(), EngineError> {
        for slot in self.read_slots(HarnessId::Codex) {
            let Some(detected) = parse_codex_auth(slot.credentials.clone()) else {
                continue;
            };
            if detected.account_key == slot.account_key {
                continue;
            }
            let dir = self.slots_dir(HarnessId::Codex)?;
            let id = slot_id_for(HarnessId::Codex, &detected.account_key);
            if !dir.join(format!("{id}.json")).exists() {
                let mut moved = slot.clone();
                moved.id = id;
                moved.account_key = detected.account_key;
                moved.created_at = Some(slot.created_at.unwrap_or(slot.saved_at));
                self.write_slot(&moved)?;
            }
            remove_if_exists(&dir.join(format!("{}.json", slot.id)))?;
        }
        Ok(())
    }

    fn migrate_antigravity_slot_keys(&self) -> Result<(), EngineError> {
        let mut by_email: HashMap<String, Vec<Slot>> = HashMap::new();
        for slot in self.read_slots(HarnessId::Antigravity) {
            let email = slot.profile.email.trim();
            if !email.contains('@') {
                continue;
            }
            let email_key = format!("google:{}", email.to_ascii_lowercase());
            by_email.entry(email_key).or_default().push(slot);
        }
        if by_email.is_empty() {
            return Ok(());
        }
        let dir = self.slots_dir(HarnessId::Antigravity)?;
        for (email_key, mut group) in by_email {
            if group.iter().all(|s| s.account_key == email_key) {
                continue;
            }
            group.sort_by(|a, b| {
                antigravity_credential_usable(&b.credentials)
                    .cmp(&antigravity_credential_usable(&a.credentials))
                    .then_with(|| (b.account_key == email_key).cmp(&(a.account_key == email_key)))
                    .then_with(|| antigravity_slot_quality(b).cmp(&antigravity_slot_quality(a)))
                    .then_with(|| a.id.cmp(&b.id))
            });
            let id = slot_id_for(HarnessId::Antigravity, &email_key);
            let best = group[0].clone();
            let best_refresh = antigravity_refresh_token(&best.credentials);
            let earliest_created = group
                .iter()
                .filter_map(|s| s.created_at.or(Some(s.saved_at)))
                .min();
            if best.id != id || best.account_key != email_key || best.created_at != earliest_created
            {
                let mut moved = best.clone();
                moved.id = id.clone();
                moved.account_key = email_key;
                moved.created_at = earliest_created.or(Some(best.saved_at));
                self.write_slot(&moved)?;
            }
            for slot in &group {
                if slot.id == id {
                    continue;
                }
                let same_refresh = best_refresh.is_some()
                    && antigravity_refresh_token(&slot.credentials) == best_refresh;
                let unusable = !antigravity_credential_usable(&slot.credentials);
                let is_moved_winner = slot.id == best.id;
                if is_moved_winner || same_refresh || unusable {
                    remove_if_exists(&dir.join(format!("{}.json", slot.id)))?;
                }
            }
        }
        Ok(())
    }

    fn detect_cursor(&self) -> Option<Detected> {
        read_json(&self.inner.config.cursor_sdk_auth_file).and_then(parse_cursor_auth)
    }

    fn cursor_live_usable(&self) -> bool {
        read_json(&self.inner.config.cursor_sdk_auth_file)
            .is_some_and(|auth| cursor_key_usable(&auth))
    }

    /// Whether the live Cursor key is one its usage probe saw rejected.
    fn cursor_live_rejected(&self) -> bool {
        let Some(detected) = self.detect_cursor() else {
            return false;
        };
        let Some(slot) =
            self.read_slot(HarnessId::Cursor, &slot_id_for(HarnessId::Cursor, &detected.account_key))
        else {
            return false;
        };
        let usage = lock(&self.inner.usage);
        let entry = usage.get(&usage_key(HarnessId::Cursor, &slot.account_key));
        invalid_reason(HarnessId::Cursor, &slot, entry).is_some()
    }

    fn write_cursor_auth(&self, credentials: &serde_json::Value) -> Result<(), EngineError> {
        let file = &self.inner.config.cursor_sdk_auth_file;
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(credentials)
            .map_err(|e| EngineError::Other(format!("serialize cursor auth: {e}")))?;
        write_file_atomic(file, json.as_bytes(), true)
    }

    fn snapshot_detected(&self, harness: HarnessId, d: &Detected) -> Result<(), EngineError> {
        let Some(credentials) = &d.credentials else {
            return Ok(());
        };
        let id = slot_id_for(harness, &d.account_key);
        let claude_org = |cfg: Option<&serde_json::Value>| {
            cfg.and_then(|cc| cc.get("oauthAccount"))
                .and_then(|oa| str_field(oa, "organizationUuid"))
        };
        let existing_slot = self.read_slot(harness, &id);
        if harness == HarnessId::ClaudeCode
            && let Some(ref existing) = existing_slot
            && claude_org(existing.claude_config.as_ref()) == claude_org(d.claude_config.as_ref())
            && claude_login_is_older(credentials, &existing.credentials)
        {
            tracing::warn!(slot = %id, "live Claude login is older than its slot; slot kept");
            return Ok(());
        }
        let profile = match d.identity_known {
            true => d.profile.clone(),
            false => existing_slot
                .as_ref()
                .map(|existing| existing.profile.clone())
                .unwrap_or_else(|| d.profile.clone()),
        };
        let (slot_credentials, source_fingerprint) = if harness == HarnessId::Antigravity {
            let live_fp = antigravity_credential_fingerprint(credentials);
            let keep_saved = existing_slot.as_ref().is_some_and(|existing| {
                let same_source_file =
                    existing.source_fingerprint.as_deref() == Some(live_fp.as_str());
                let same_refresh_older = antigravity_refresh_token(credentials).is_some()
                    && antigravity_refresh_token(credentials)
                        == antigravity_refresh_token(&existing.credentials)
                    && match (
                        antigravity_token_expiry(credentials),
                        antigravity_token_expiry(&existing.credentials),
                    ) {
                        (Some(live_exp), Some(saved_exp)) => live_exp < saved_exp,
                        (None, Some(_)) => true,
                        _ => false,
                    };
                same_source_file || same_refresh_older
            });
            if keep_saved && let Some(ref existing) = existing_slot {
                let same_source_file =
                    existing.source_fingerprint.as_deref() == Some(live_fp.as_str());
                let merged = if same_source_file {
                    existing.credentials.clone()
                } else {
                    merge_antigravity_legacy_config(&existing.credentials, credentials)
                };
                let next_fp = if same_source_file {
                    existing.source_fingerprint.clone().or(Some(live_fp))
                } else {
                    Some(live_fp)
                };
                (merged, next_fp)
            } else {
                (credentials.clone(), Some(live_fp))
            }
        } else {
            (credentials.clone(), None)
        };
        let mut created_at = existing_slot.as_ref().and_then(|e| e.created_at);
        let mut stale_ids = Vec::new();
        let mut matched_alternate_refresh = false;
        if harness == HarnessId::Antigravity && d.identity_known {
            let new_refresh = antigravity_refresh_token(&slot_credentials);
            let email_lower = d.profile.email.trim().to_ascii_lowercase();
            for existing in self.read_slots(HarnessId::Antigravity) {
                if existing.id == id {
                    continue;
                }
                let same_refresh = new_refresh.is_some()
                    && antigravity_refresh_token(&existing.credentials) == new_refresh;
                let same_email = existing.profile.email.trim().eq_ignore_ascii_case(&email_lower);
                let unusable = !antigravity_credential_usable(&existing.credentials);
                if same_refresh || (same_email && unusable) {
                    matched_alternate_refresh |= same_refresh;
                    created_at = created_at
                        .or(existing.created_at)
                        .or(Some(existing.saved_at));
                    stale_ids.push(existing.id);
                }
            }
            // If live discovery matched a retained alternate slot while the canonical
            // email slot already holds a distinct usable refresh token, keep the displaced
            // canonical token under a fallback hash slot instead of overwriting it.
            if matched_alternate_refresh
                && let Some(ref displaced) = existing_slot
                && antigravity_credential_usable(&displaced.credentials)
                && antigravity_refresh_token(&displaced.credentials) != new_refresh
                && let Some(fallback_key) = antigravity_fallback_key(&displaced.credentials)
            {
                let fallback_id = slot_id_for(HarnessId::Antigravity, &fallback_key);
                if fallback_id != id {
                    let mut backup = displaced.clone();
                    backup.id = fallback_id.clone();
                    backup.account_key = fallback_key;
                    self.write_slot(&backup)?;
                    stale_ids.retain(|old_id| old_id != &fallback_id);
                }
            }
        }
        // Who a Cursor key belongs to is learned from the key itself (its
        // usage probe): kept while the key is, dropped with a new one.
        let user_id = existing_slot
            .as_ref()
            .filter(|existing| existing.credentials == *credentials)
            .and_then(|existing| existing.user_id.clone());
        let slot = Slot {
            id,
            harness,
            account_key: d.account_key.clone(),
            profile,
            credentials: slot_credentials,
            claude_config: d.claude_config.clone(),
            saved_at: now_ms(),
            created_at,
            store_key: d.store_key.clone(),
            credentials_verified: d.credentials_verified,
            source_fingerprint,
            user_id,
        };
        self.write_slot(&slot)?;
        if !stale_ids.is_empty() {
            let dir = self.slots_dir(harness)?;
            for old_id in stale_ids {
                remove_if_exists(&dir.join(format!("{old_id}.json")))?;
            }
        }
        if harness == HarnessId::Cursor {
            self.supersede_cursor_slots(&slot)?;
        }
        Ok(())
    }

    /// One Cursor account, one slot. A browser login mints a NEW key each
    /// time (and Cursor revokes the one it replaces), and a store that names
    /// no email keys its slot by the key's digest — so a re-login used to
    /// leave the old slot behind, holding a dead key that broke Cursor again
    /// when switched to. Every slot of `slot`'s account (same email, or the
    /// same Cursor user once a probe has said) is folded into the one with
    /// the newest key: the others are deleted, the survivor keeps the
    /// oldest's place in the list, and if a superseded key was the live one
    /// the newest goes live in its place.
    fn supersede_cursor_slots(&self, slot: &Slot) -> Result<(), EngineError> {
        let slots = self.read_slots(HarnessId::Cursor);
        let same: Vec<&Slot> = slots
            .iter()
            .filter(|other| other.id == slot.id || same_cursor_account(other, slot))
            .collect();
        if same.len() < 2 {
            return Ok(());
        }
        let Some(keep) = same.iter().copied().max_by_key(|s| cursor_key_age(s)) else {
            return Ok(());
        };
        let live_key = read_json(&self.inner.config.cursor_sdk_auth_file)
            .and_then(|auth| str_field(&auth, "apiKey"));
        let mut place = keep.created_at.unwrap_or(keep.saved_at);
        let mut was_live = false;
        let dir = self.slots_dir(HarnessId::Cursor)?;
        for old in same.iter().filter(|s| s.id != keep.id) {
            place = place.min(old.created_at.unwrap_or(old.saved_at));
            was_live |= live_key.is_some() && str_field(&old.credentials, "apiKey") == live_key;
            tracing::info!(slot = %old.id, kept = %keep.id, "cursor: a re-login replaced an older key's slot");
            remove_if_exists(&dir.join(format!("{}.json", old.id)))?;
        }
        if keep.created_at != Some(place) {
            let mut moved = keep.clone();
            moved.created_at = Some(place);
            let json = serde_json::to_string_pretty(&moved)
                .map_err(|e| EngineError::Other(format!("serialize slot: {e}")))?;
            write_file_atomic(&dir.join(format!("{}.json", moved.id)), json.as_bytes(), true)?;
        }
        if was_live {
            self.write_cursor_auth(&keep.credentials)?;
        }
        Ok(())
    }

    /// What a probe learned about who a Cursor key belongs to, saved into
    /// its slot (which may then replace an older slot of the same account).
    fn learn_cursor_user(&self, slot: &Slot, user_id: String) {
        // (The slot as it is now: a list may have re-snapshotted it, or a
        // re-login superseded it, since the probe started.)
        let Some(mut current) = self.read_slot(HarnessId::Cursor, &slot.id) else {
            return;
        };
        if current.credentials != slot.credentials || current.user_id.as_deref() == Some(&user_id) {
            return;
        }
        current.user_id = Some(user_id);
        let saved = self
            .write_slot(&current)
            .and_then(|()| self.supersede_cursor_slots(&current));
        if let Err(err) = saved {
            tracing::warn!(slot = %slot.id, error = %err, "cursor identity write-back failed");
        }
    }

    fn read_slot(&self, harness: HarnessId, id: &str) -> Option<Slot> {
        let file = self.slots_dir(harness).ok()?.join(format!("{id}.json"));
        serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()
    }

    async fn verify_claude_credential_ownership(
        &self,
        account_key: &str,
        email: &str,
        oauth_account: &serde_json::Value,
        credentials: &serde_json::Value,
    ) -> (ClaudeCredentialOwnership, bool) {
        let Some(oauth) = credentials.get("claudeAiOauth") else {
            return (ClaudeCredentialOwnership::Unverified, false);
        };
        let access = str_field(oauth, "accessToken");
        let refresh = str_field(oauth, "refreshToken");
        if access.is_none() && refresh.is_none() {
            return (ClaudeCredentialOwnership::Unverified, false);
        }
        let cfg_org = str_field(oauth_account, "organizationUuid");
        if let (Some(cred_org), Some(cfg_org)) = (
            str_field(oauth, "organizationUuid").or_else(|| str_field(oauth, "organization_uuid")),
            cfg_org.as_deref(),
        ) && cred_org != cfg_org
        {
            return (ClaudeCredentialOwnership::Mismatch, false);
        }
        let slot_org = |slot: &Slot| {
            slot.claude_config
                .as_ref()
                .and_then(|cc| cc.get("oauthAccount"))
                .and_then(|oa| str_field(oa, "organizationUuid"))
        };
        let slots = self.read_slots(HarnessId::ClaudeCode);
        let token_matches_slot = |slot: &Slot| {
            let Some(saved) = slot.credentials.get("claudeAiOauth") else {
                return false;
            };
            access
                .as_deref()
                .is_some_and(|t| str_field(saved, "accessToken").as_deref() == Some(t))
                || refresh
                    .as_deref()
                    .is_some_and(|t| str_field(saved, "refreshToken").as_deref() == Some(t))
        };
        if slots
            .iter()
            .any(|slot| {
                slot.credentials_verified
                    && (slot.account_key != account_key || slot_org(slot) != cfg_org)
                    && token_matches_slot(slot)
            })
        {
            return (ClaudeCredentialOwnership::Mismatch, false);
        }
        let has_config_uuid = str_field(oauth_account, "accountUuid").is_some();
        let cred_uuid =
            str_field(oauth, "accountUuid").or_else(|| str_field(oauth, "account_uuid"));
        let cred_email =
            str_field(oauth, "emailAddress").or_else(|| str_field(oauth, "email"));
        if cred_uuid.is_some() || cred_email.is_some() {
            if let Some(ref u) = cred_uuid
                && (has_config_uuid || cred_email.is_none())
                && u != account_key
            {
                return (ClaudeCredentialOwnership::Mismatch, false);
            }
            if let Some(ref e) = cred_email
                && !e.eq_ignore_ascii_case(email)
            {
                return (ClaudeCredentialOwnership::Mismatch, false);
            }
            return (ClaudeCredentialOwnership::Verified, false);
        }
        if slots
            .iter()
            .any(|slot| {
                slot.credentials_verified
                    && slot.account_key == account_key
                    && slot_org(slot) == cfg_org
                    && token_matches_slot(slot)
            })
        {
            return (ClaudeCredentialOwnership::Verified, false);
        }
        let Some(access) = access else {
            return (ClaudeCredentialOwnership::Unverified, false);
        };
        let fingerprint = format!(
            "claude-code:{}",
            crate::repos::hex(&Sha256::digest(access.as_bytes()))
        );
        let cached = lock(&self.inner.identities).get(&fingerprint).cloned();
        let mut used_async_lookup = false;
        let (profile_key, profile, profile_org) = match cached {
            Some(IdentityLookup::Known(key, profile, org)) => (key, profile, org),
            Some(IdentityLookup::Failed(at)) if at.elapsed() < IDENTITY_RETRY => {
                return (ClaudeCredentialOwnership::Unverified, false);
            }
            _ => {
                used_async_lookup = true;
                let known = self.anthropic_identity_with_org("claude-code", &access).await;
                let lookup = match &known {
                    Some((key, profile, org)) => {
                        IdentityLookup::Known(key.clone(), profile.clone(), org.clone())
                    }
                    None => IdentityLookup::Failed(Instant::now()),
                };
                let mut identities = lock(&self.inner.identities);
                if identities.len() >= MAX_IDENTITY_CACHE_ENTRIES {
                    identities.retain(|_, entry| {
                        !matches!(entry, IdentityLookup::Failed(at) if at.elapsed() >= IDENTITY_RETRY)
                    });
                    if identities.len() >= MAX_IDENTITY_CACHE_ENTRIES {
                        identities.clear();
                    }
                }
                identities.insert(fingerprint, lookup);
                match known {
                    Some(triple) => triple,
                    None => return (ClaudeCredentialOwnership::Unverified, true),
                }
            }
        };
        if let (Some(ref p_org), Some(ref c_org)) = (profile_org, cfg_org)
            && p_org != c_org
        {
            return (ClaudeCredentialOwnership::Mismatch, used_async_lookup);
        }
        let profile_uuid = profile_key.strip_prefix("claude-code:");
        let uuid_matches = profile_uuid == Some(account_key);
        let email_matches = profile.email.eq_ignore_ascii_case(email);
        let profile_lacks_uuid =
            profile_uuid.is_some_and(|u| u.eq_ignore_ascii_case(&profile.email));
        let result = if uuid_matches || ((!has_config_uuid || profile_lacks_uuid) && email_matches)
        {
            ClaudeCredentialOwnership::Verified
        } else {
            ClaudeCredentialOwnership::Mismatch
        };
        (result, used_async_lookup)
    }

    async fn read_claude_credentials_sample(
        &self,
        account_key: &str,
        org_uuid: Option<&str>,
    ) -> (
        bool,
        Option<serde_json::Value>,
        Option<String>,
        Option<KeychainItemTarget>,
    ) {
        if let Some(cached) = lock(&self.inner.claude_credentials).as_ref()
            && cached.account_key == account_key
            && cached.org_uuid.as_deref() == org_uuid
            && cached.at.elapsed() < CLAUDE_CREDENTIALS_TTL
        {
            return (true, cached.read.0.clone(), cached.read.1.clone(), None);
        }
        let (creds, warning, target) = self.read_claude_credentials_once().await;
        (false, creds, warning, target)
    }

    async fn read_claude_credentials_once(
        &self,
    ) -> (
        Option<serde_json::Value>,
        Option<String>,
        Option<KeychainItemTarget>,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(service) = &self.inner.config.claude_keychain_service {
            let (creds, warning, target) = keychain::read_credentials(service).await;
            if creds.is_some() {
                return (creds, None, target);
            }
            return (
                read_json(&self.inner.config.claude_creds_file()),
                warning,
                None,
            );
        }
        (read_json(&self.inner.config.claude_creds_file()), None, None)
    }

    async fn read_claude_credentials_with_source(
        &self,
    ) -> (Option<serde_json::Value>, Option<String>, CredentialSource) {
        let file = self.inner.config.claude_creds_file();
        #[cfg(target_os = "macos")]
        if let Some(service) = &self.inner.config.claude_keychain_service {
            let (creds, warning, target) = keychain::read_credentials(service).await;
            if let (Some(creds), Some(target)) = (creds, target) {
                return (Some(creds), None, CredentialSource::Keychain(target));
            }
            if let Some(file_creds) = read_json_settled(&file).await {
                return (Some(file_creds), warning, CredentialSource::File);
            }
            if file.exists() {
                let err = warning.unwrap_or_else(|| {
                    "~/.claude/.credentials.json exists but could not be parsed — not switching \
                     to avoid wiping it. Fix or remove the file and try again."
                        .into()
                });
                return (None, Some(err), CredentialSource::UnreadableFile);
            }
            return (None, warning, CredentialSource::Missing);
        }
        if let Some(file_creds) = read_json_settled(&file).await {
            return (Some(file_creds), None, CredentialSource::File);
        }
        if file.exists() {
            return (
                None,
                Some(
                    "~/.claude/.credentials.json exists but could not be parsed — not switching \
                     to avoid wiping it. Fix or remove the file and try again."
                        .into(),
                ),
                CredentialSource::UnreadableFile,
            );
        }
        (None, None, CredentialSource::Missing)
    }

    #[cfg(all(test, target_os = "macos"))]
    async fn read_claude_credentials(&self) -> (Option<serde_json::Value>, Option<String>) {
        let (creds, warning, _) = self.read_claude_credentials_with_source().await;
        (creds, warning)
    }

    #[cfg(all(test, target_os = "macos"))]
    async fn write_claude_credentials(
        &self,
        credentials: &serde_json::Value,
    ) -> Result<(), EngineError> {
        match self
            .write_claude_credentials_for_source(credentials, &CredentialSource::Missing)
            .await
        {
            Ok(()) => Ok(()),
            Err(StoreWriteError::StoreChanged) => Err(EngineError::Other(
                "Claude Code's credential store changed while updating the login — refresh and \
                 try again."
                    .into(),
            )),
            Err(StoreWriteError::Failed(err)) => Err(err),
        }
    }

    async fn write_claude_credentials_for_source(
        &self,
        credentials: &serde_json::Value,
        source: &CredentialSource,
    ) -> Result<(), StoreWriteError> {
        if matches!(source, CredentialSource::UnreadableFile) {
            return Err(StoreWriteError::Failed(EngineError::Other(
                "~/.claude/.credentials.json exists but could not be parsed — not switching to \
                 avoid wiping it. Fix or remove the file and try again."
                    .into(),
            )));
        }
        if matches!(source, CredentialSource::Missing)
            && self.inner.config.claude_creds_file().exists()
        {
            return Err(StoreWriteError::StoreChanged);
        }
        let json = credentials.to_string();
        #[cfg(target_os = "macos")]
        if let Some(service) = &self.inner.config.claude_keychain_service {
            match source {
                CredentialSource::Keychain(target) => {
                    match keychain::write_credentials(service, target, &json).await {
                        keychain::WriteExistingResult::Updated => return Ok(()),
                        keychain::WriteExistingResult::Missing => {
                            return Err(StoreWriteError::StoreChanged);
                        }
                        keychain::WriteExistingResult::Ambiguous => {
                            return Err(StoreWriteError::Failed(EngineError::Other(
                                "macOS Keychain holds a Claude Code login under an unrecognized \
                                 account or keychain, so it can't be switched safely here. Run \
                                 `claude` in a terminal and sign in with /login, then refresh."
                                    .into(),
                            )));
                        }
                        keychain::WriteExistingResult::Unknown => {
                            return Err(StoreWriteError::Failed(EngineError::Other(
                                "macOS Keychain didn't answer for the Claude Code login — refresh \
                                 and try again."
                                    .into(),
                            )));
                        }
                        keychain::WriteExistingResult::Failed(err) => {
                            return Err(StoreWriteError::Failed(EngineError::Other(format!(
                                "macOS Keychain wouldn't update the Claude Code login, so it can't \
                                 be switched here. Run `claude` in a terminal and sign in with \
                                 /login, then refresh. ({err})"
                            ))));
                        }
                    }
                }
                CredentialSource::File => match keychain::lookup_target(service).await {
                    keychain::TargetLookup::Absent => {}
                    keychain::TargetLookup::Present(_) => {
                        return Err(StoreWriteError::StoreChanged);
                    }
                    keychain::TargetLookup::Ambiguous => {
                        return Err(StoreWriteError::Failed(EngineError::Other(
                            "macOS Keychain holds a Claude Code login under an unrecognized \
                             account or keychain, so it can't be switched safely here. Run \
                             `claude` in a terminal and sign in with /login, then refresh."
                                .into(),
                        )));
                    }
                    keychain::TargetLookup::Unknown => {
                        return Err(StoreWriteError::Failed(EngineError::Other(
                            "macOS Keychain didn't answer for the Claude Code login — refresh and \
                             try again."
                                .into(),
                        )));
                    }
                },
                CredentialSource::Missing => match keychain::lookup_target(service).await {
                    keychain::TargetLookup::Present(_) => {
                        return Err(StoreWriteError::StoreChanged);
                    }
                    keychain::TargetLookup::Ambiguous => {
                        return Err(StoreWriteError::Failed(EngineError::Other(
                            "macOS Keychain holds a Claude Code login under an unrecognized \
                             account or keychain, so it can't be switched safely here. Run \
                             `claude` in a terminal and sign in with /login, then refresh."
                                .into(),
                        )));
                    }
                    keychain::TargetLookup::Unknown => {
                        return Err(StoreWriteError::Failed(EngineError::Other(
                            "macOS Keychain didn't answer for the Claude Code login — refresh and \
                             try again."
                                .into(),
                        )));
                    }
                    keychain::TargetLookup::Absent => {
                        if self.inner.config.claude_creds_file().exists() {
                            return Err(StoreWriteError::StoreChanged);
                        }
                        match keychain::write_new_credentials(service, &json).await {
                            keychain::WriteNewResult::Created => return Ok(()),
                            keychain::WriteNewResult::AlreadyExists => {
                                return Err(StoreWriteError::StoreChanged);
                            }
                            keychain::WriteNewResult::TimedOut => {
                                match keychain::read_credentials(service).await {
                                    (Some(live), None, _)
                                        if claude_oauth_fingerprint(&live).is_some()
                                            && claude_oauth_fingerprint(&live)
                                                == claude_oauth_fingerprint(credentials) =>
                                    {
                                        return Ok(());
                                    }
                                    (Some(_), _, _) => return Err(StoreWriteError::StoreChanged),
                                    (None, _, _) => {
                                        return Err(StoreWriteError::Failed(EngineError::Other(
                                            "macOS Keychain timed out while saving the Claude Code \
                                             login — unlock your keychain and try again."
                                                .into(),
                                        )));
                                    }
                                }
                            }
                            keychain::WriteNewResult::Failed(err) => {
                                match keychain::lookup_target(service).await {
                                    keychain::TargetLookup::Absent => {
                                        tracing::warn!(error = %err, "Keychain write failed; using Claude Code's credentials file");
                                    }
                                    keychain::TargetLookup::Present(_) => {
                                        return Err(StoreWriteError::StoreChanged);
                                    }
                                    keychain::TargetLookup::Ambiguous => {
                                        return Err(StoreWriteError::Failed(EngineError::Other(
                                            "macOS Keychain holds a Claude Code login under an \
                                             unrecognized account or keychain, so it can't be \
                                             switched safely here. Run `claude` in a terminal and \
                                             sign in with /login, then refresh."
                                                .into(),
                                        )));
                                    }
                                    keychain::TargetLookup::Unknown => {
                                        return Err(StoreWriteError::Failed(EngineError::Other(
                                            "macOS Keychain didn't answer for the Claude Code \
                                             login — refresh and try again."
                                                .into(),
                                        )));
                                    }
                                }
                            }
                        }
                    }
                },
                CredentialSource::UnreadableFile => unreachable!(),
            }
        }
        std::fs::create_dir_all(&self.inner.config.claude_config_dir)
            .map_err(|e| StoreWriteError::Failed(e.into()))?;
        let file = self.inner.config.claude_creds_file();
        if matches!(source, CredentialSource::Missing) {
            return write_file_create_new(&file, json.as_bytes(), true);
        }
        #[cfg(test)]
        if let Some(hook) = lock(&BEFORE_EXISTING_WRITE_COMMIT).take()
            && hook()
        {
            return Err(StoreWriteError::StoreChanged);
        }
        write_file_atomic(&file, json.as_bytes(), true).map_err(StoreWriteError::Failed)
    }

    fn slots_dir(&self, harness: HarnessId) -> Result<PathBuf, EngineError> {
        let dir = self
            .inner
            .config
            .private_root()?
            .join(harness_slug(harness));
        private_dir(&dir)?;
        Ok(dir)
    }

    fn read_slots(&self, harness: HarnessId) -> Vec<Slot> {
        let Ok(dir) = self.slots_dir(harness) else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut slots: Vec<Slot> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Some(slot) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<Slot>(&raw).ok())
            {
                slots.push(slot);
            }
        }
        slots.sort_by(|a, b| {
            (a.created_at.unwrap_or(a.saved_at), &a.id)
                .cmp(&(b.created_at.unwrap_or(b.saved_at), &b.id))
        });
        slots
    }

    fn write_slot(&self, slot: &Slot) -> Result<(), EngineError> {
        let file = self
            .slots_dir(slot.harness)?
            .join(format!("{}.json", slot.id));
        let existing: Option<Slot> = std::fs::read_to_string(&file)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok());
        let mut full = slot.clone();
        full.created_at = existing
            .and_then(|e| e.created_at.or(Some(e.saved_at)))
            .or(slot.created_at)
            .or_else(|| {
                let floor = self
                    .read_slots(slot.harness)
                    .iter()
                    .map(|s| s.created_at.unwrap_or(s.saved_at))
                    .max()
                    .map(|newest| newest + 1)
                    .unwrap_or(slot.saved_at);
                Some(floor.max(slot.saved_at))
            });
        let json = serde_json::to_string_pretty(&full)
            .map_err(|e| EngineError::Other(format!("serialize slot: {e}")))?;
        write_file_atomic(&file, json.as_bytes(), true)
    }

    async fn refresh_usage(&self, targets: &[(HarnessId, &Slot, bool)]) {
        let now = now_ms();
        let mut probes = Vec::new();
        let mut claimed = Vec::new();
        {
            let usage = lock(&self.inner.usage);
            let mut inflight = lock(&self.inner.inflight_probes);
            for &(harness, slot, active) in targets {
                if harness == HarnessId::Muse {
                    continue;
                }
                let key = usage_key(harness, &slot.account_key);
                let credentials = credentials_fingerprint(&slot.credentials);
                if let Some(entry) = usage.get(&key)
                    && !entry.probe_due(&credentials, now)
                {
                    tracing::debug!(
                        provider = harness_slug(harness),
                        slot = %slot.id,
                        retry_at = ?entry.retry_at,
                        "usage probe skipped (backoff or fresh)"
                    );
                    continue;
                }
                if !inflight.insert(key.clone()) {
                    continue;
                }
                claimed.push(key.clone());
                probes.push(async move {
                    let result = self.probe_usage(harness, slot, active).await;
                    (key, credentials, result)
                });
            }
        }
        let _release = InflightGuard {
            set: &self.inner.inflight_probes,
            keys: claimed,
        };
        if probes.is_empty() {
            return;
        }
        let results = futures::future::join_all(probes).await;
        let now = now_ms();
        let mut usage = lock(&self.inner.usage);
        for (key, credentials, result) in results {
            usage
                .entry(key)
                .or_default()
                .record(result, credentials, now);
        }
        let live: std::collections::HashSet<String> = targets
            .iter()
            .map(|(harness, slot, _)| usage_key(*harness, &slot.account_key))
            .collect();
        usage.retain(|key, _| live.contains(key));
        self.persist_usage(&usage);
    }

    fn persist_usage(&self, usage: &HashMap<String, UsageEntry>) {
        let file = UsageCacheFile {
            entries: usage.clone(),
        };
        let persisted = serde_json::to_vec_pretty(&file)
            .map_err(|e| EngineError::Other(e.to_string()))
            .and_then(|json| {
                self.inner.config.private_root()?;
                write_file_atomic(&self.inner.config.usage_cache_file(), &json, true)
            });
        if let Err(err) = persisted {
            tracing::warn!(error = %err, "agent usage cache write failed");
        }
    }

    async fn probe_usage(
        &self,
        harness: HarnessId,
        slot: &Slot,
        is_active: bool,
    ) -> Result<UsageSnapshot, ProbeError> {
        let result = match harness {
            HarnessId::ClaudeCode if slot.profile.auth_kind == AgentAuthKind::ApiKey => self.claude_key_usage(slot).await,
            HarnessId::ClaudeCode => self.claude_usage(slot, is_active).await,
            HarnessId::Codex => self.codex_usage(slot).await,
            HarnessId::Cursor => self.cursor_usage(slot).await,
            HarnessId::Grok => self.grok_usage(slot, is_active).await,
            HarnessId::Devin => self.devin_usage(slot).await,
            HarnessId::Antigravity => self.antigravity_usage(slot).await,
            HarnessId::Opencode | HarnessId::Pi | HarnessId::Hermes => {
                self.keyed_usage(harness, slot).await
            }
            _ => Err(ProbeError::NoCredentials {
                why: NoCredentials::Missing,
            }),
        };
        if let Err(error) = &result {
            if !matches!(error, ProbeError::NoCredentials { .. }) {
                tracing::warn!(
                    provider = harness_slug(harness),
                    slot = %slot.id,
                    active = is_active,
                    class = error.class(),
                    status = ?error.status(),
                    backoff_s = error.backoff().as_secs(),
                    "agent usage unavailable"
                );
            }
        }
        result
    }

    async fn claude_key_usage(&self, slot: &Slot) -> Result<UsageSnapshot, ProbeError> {
        let base = crate::cloud_client::claude_base_url(true, slot.credentials["baseUrl"].as_str())
            .map_err(|_| ProbeError::UntrustedEndpoint)?
            .ok_or(ProbeError::NoCredentials { why: NoCredentials::ApiKey })?;
        let key = slot.credentials["key"].as_str()
            .ok_or(ProbeError::NoCredentials { why: NoCredentials::Missing })?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(HTTP_TIMEOUT)
            .build().map_err(|_| ProbeError::Network { timeout: false })?;
        let mut reply = client.get(format!("{base}/usage")).header("x-api-key", key)
            .send().await.map_err(|e| ProbeError::Network { timeout: e.is_timeout() })?;
        if !reply.status().is_success() {
            if reply.status().as_u16() == 404 {
                return Err(ProbeError::NoCredentials { why: NoCredentials::Unsupported });
            }
            return Err(classify_status(reply.status().as_u16(), retry_after_secs(reply.headers(), Utc::now())));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = reply.chunk().await.map_err(|e| ProbeError::Network { timeout: e.is_timeout() })? {
            if bytes.len() + chunk.len() > 64 * 1024 {
                return Err(ProbeError::Schema);
            }
            bytes.extend_from_slice(&chunk);
        }
        let body = serde_json::from_slice(&bytes).map_err(|_| ProbeError::Schema)?;
        claude_usage_windows(&body).ok_or(ProbeError::Schema)
    }

    async fn claude_usage(
        &self,
        slot: &Slot,
        is_active: bool,
    ) -> Result<UsageSnapshot, ProbeError> {
        let missing = ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        };
        let oauth = slot
            .credentials
            .get("claudeAiOauth")
            .ok_or(missing.clone())?;
        let access_token = str_field(oauth, "accessToken").ok_or(missing)?;
        match self.claude_usage_request(&access_token).await {
            Err(ProbeError::Unauthorized { status })
                if !is_active
                    && self.inner.endpoints.allow_slot_refresh
                    && self.claude_slot_is_not_live(slot).await =>
            {
                match self.refresh_claude_slot(slot).await? {
                    Some(fresh) => self.claude_usage_request(&fresh).await,
                    None => Err(ProbeError::Unauthorized { status }),
                }
            }
            result => result,
        }
    }

    async fn claude_usage_request(&self, access_token: &str) -> Result<UsageSnapshot, ProbeError> {
        let body = probe_json(
            "claude-code",
            "usage",
            self.inner
                .http
                .get(&self.inner.endpoints.claude_usage)
                .bearer_auth(access_token)
                .header("anthropic-beta", "oauth-2025-04-20")
                .header("Content-Type", "application/json"),
        )
        .await?;
        claude_usage_windows(&body).ok_or_else(|| schema_error("claude-code", &body))
    }

    async fn codex_usage(&self, slot: &Slot) -> Result<UsageSnapshot, ProbeError> {
        let Some(tokens) = slot.credentials.get("tokens") else {
            return Err(ProbeError::NoCredentials {
                why: if str_field(&slot.credentials, "OPENAI_API_KEY").is_some() {
                    NoCredentials::ApiKey
                } else {
                    NoCredentials::Missing
                },
            });
        };
        let access_token = str_field(tokens, "access_token").ok_or(ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        })?;
        let body = probe_json(
            "codex",
            "usage",
            self.inner
                .http
                .get(&self.inner.endpoints.codex_usage)
                .bearer_auth(&access_token)
                .header(
                    "chatgpt-account-id",
                    str_field(tokens, "account_id").unwrap_or_default(),
                ),
        )
        .await?;
        if let Some(account_id) = str_field(&body, "account_id")
            && account_id != codex_workspace(&slot.account_key)
        {
            return Err(ProbeError::NoCredentials {
                why: NoCredentials::Missing,
            });
        }
        let reset_count = body
            .pointer("/rate_limit_reset_credits/available_count")
            .and_then(|count| count.as_u64());
        let codex_reset_credits = match reset_count {
            Some(0) => Some(CodexResetCredits {
                available_count: 0,
                credits: Vec::new(),
            }),
            _ => self.codex_reset_credits(slot).await.ok(),
        };
        let mut snapshot = codex_usage_snapshot(&body)
            .or_else(|| {
                codex_reset_credits.is_some().then(|| UsageSnapshot {
                    plan_label: codex_plan(str_field(&body, "plan_type").as_deref()),
                    ..Default::default()
                })
            })
            .ok_or_else(|| schema_error("codex", &body))?;
        snapshot.codex_reset_credits = codex_reset_credits;
        Ok(snapshot)
    }

    async fn codex_reset_credits(&self, slot: &Slot) -> Result<CodexResetCredits, ProbeError> {
        let (access_token, account_id) =
            codex_slot_auth(slot).map_err(|_| ProbeError::NoCredentials {
                why: NoCredentials::Missing,
            })?;
        let body = probe_json(
            "codex",
            "reset-credits",
            self.inner
                .http
                .get(&self.inner.endpoints.codex_reset_credits)
                .bearer_auth(access_token)
                .header("chatgpt-account-id", account_id),
        )
        .await?;
        parse_codex_reset_credits(&body).ok_or_else(|| schema_error("codex", &body))
    }

    pub async fn consume_codex_reset_credit(
        &self,
        account_id: &str,
        credit_id: &str,
        idempotency_key: &str,
    ) -> Result<CodexResetOutcome, EngineError> {
        if credit_id.is_empty() || idempotency_key.is_empty() {
            return Err(EngineError::Other("Select a reset and try again.".into()));
        }
        if let Some(detected) = self.detect_codex() {
            self.snapshot_detected(HarnessId::Codex, &detected)?;
        }
        let slot = self
            .read_slots(HarnessId::Codex)
            .into_iter()
            .find(|slot| slot.id == account_id)
            .ok_or_else(|| EngineError::Other("This Codex account is no longer saved.".into()))?;
        let (access_token, provider_account_id) = codex_slot_auth(&slot)?;
        let usage: serde_json::Value = self
            .inner
            .http
            .get(&self.inner.endpoints.codex_usage)
            .bearer_auth(access_token)
            .header("chatgpt-account-id", provider_account_id)
            .send()
            .await
            .map_err(|e| EngineError::Other(format!("Could not verify Codex account: {e}")))?
            .error_for_status()
            .map_err(|e| EngineError::Other(format!("Could not verify Codex account: {e}")))?
            .json()
            .await
            .map_err(|e| EngineError::Other(format!("Could not read Codex account: {e}")))?;
        if str_field(&usage, "account_id").as_deref() != Some(provider_account_id) {
            return Err(EngineError::Other(
                "Codex returned a different account. Refresh Accounts and try again.".into(),
            ));
        }
        let body: serde_json::Value = self
            .inner
            .http
            .post(&self.inner.endpoints.codex_consume_reset)
            .bearer_auth(access_token)
            .header("chatgpt-account-id", provider_account_id)
            .json(&serde_json::json!({
                "redeem_request_id": idempotency_key,
                "credit_id": credit_id,
            }))
            .send()
            .await
            .map_err(|e| EngineError::Other(format!("Could not use Codex reset: {e}")))?
            .error_for_status()
            .map_err(|e| EngineError::Other(format!("Could not use Codex reset: {e}")))?
            .json()
            .await
            .map_err(|e| EngineError::Other(format!("Could not read Codex reset result: {e}")))?;
        let outcome = str_field(&body, "code")
            .ok_or_else(|| EngineError::Other("Codex returned an unknown reset result.".into()))?;
        if outcome == "reset" || outcome == "already_redeemed" {
            let key = usage_key(HarnessId::Codex, &slot.account_key);
            if let Some(entry) = lock(&self.inner.usage).get_mut(&key) {
                entry.checked_at = 0;
                entry.retry_at = None;
            }
        }
        Ok(CodexResetOutcome { outcome })
    }

    async fn cursor_usage(&self, slot: &Slot) -> Result<UsageSnapshot, ProbeError> {
        let api_key = str_field(&slot.credentials, "apiKey").ok_or(ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        })?;
        if !cursor_key_usable(&slot.credentials) {
            return Err(ProbeError::NoCredentials {
                why: NoCredentials::KeyExpired,
            });
        }
        let backend = str_field(&slot.credentials, "backendUrl")
            .unwrap_or_else(|| CURSOR_DEFAULT_BACKEND.to_string())
            .trim_end_matches('/')
            .to_string();
        let session = probe_json(
            "cursor",
            "exchange",
            self.inner
                .http
                .post(format!("{backend}/auth/exchange_user_api_key"))
                .bearer_auth(api_key)
                .json(&serde_json::json!({})),
        )
        .await?;
        let access_token =
            str_field(&session, "accessToken").ok_or_else(|| schema_error("cursor", &session))?;
        // The session names the Cursor user the key belongs to: what folds a
        // re-login's slot into the account's earlier one.
        if let Some(user_id) = jwt_claims(&access_token).and_then(|claims| str_field(&claims, "sub")) {
            self.learn_cursor_user(slot, user_id);
        }
        let body = probe_json(
            "cursor",
            "usage",
            self.inner
                .http
                .post(format!("{backend}/{CURSOR_CURRENT_PERIOD_USAGE}"))
                .bearer_auth(&access_token)
                .header("Connect-Protocol-Version", "1")
                .json(&serde_json::json!({})),
        )
        .await?;
        let mut windows = cursor_bucket_windows(&body);
        if windows.is_empty() {
            windows.extend(cursor_usage_window(&body));
        }
        if windows.is_empty() {
            return Err(schema_error("cursor", &body));
        }
        let sand = probe_json(
            "cursor",
            "grok",
            self.inner
                .http
                .post(format!("{backend}/{CURSOR_SAND_USAGE}"))
                .bearer_auth(&access_token)
                .header("Connect-Protocol-Version", "1")
                .json(&serde_json::json!({})),
        )
        .await
        .ok();
        if let Some(grok) = sand.as_ref().and_then(cursor_grok_window) {
            windows.insert(1.min(windows.len()), grok);
        }
        Ok(UsageSnapshot {
            windows,
            plan_label: None,
            codex_reset_credits: None,
        })
    }

    async fn claude_slot_is_not_live(&self, slot: &Slot) -> bool {
        let file = &self.inner.config.claude_config_file;
        let cfg = read_json(file);
        if cfg.is_none() && file.exists() {
            return false;
        }
        let live_scope = cfg.as_ref().and_then(|cfg| {
            let oauth = cfg.get("oauthAccount")?;
            let key = str_field(oauth, "accountUuid").or_else(|| str_field(oauth, "emailAddress"))?;
            Some((key, str_field(oauth, "organizationUuid")))
        });
        if live_scope.as_ref().map(|(k, _)| k.as_str()) == Some(slot.account_key.as_str()) {
            return false;
        }
        let (live, warning) = match live_scope.as_ref() {
            Some((key, org)) => {
                let (_, creds, warning, _) =
                    self.read_claude_credentials_sample(key, org.as_deref()).await;
                (creds, warning)
            }
            None => {
                let (creds, warning, _) = self.read_claude_credentials_once().await;
                (creds, warning)
            }
        };
        if live.is_none() && warning.is_some() {
            return false;
        }
        let refresh = |creds: &serde_json::Value| {
            creds
                .get("claudeAiOauth")
                .and_then(|oauth| str_field(oauth, "refreshToken"))
        };
        live.as_ref()
            .and_then(refresh)
            .is_none_or(|live| Some(live) != refresh(&slot.credentials))
    }

    async fn refresh_claude_slot(&self, slot: &Slot) -> Result<Option<String>, ProbeError> {
        if !lock(&self.inner.inflight_refreshes).insert(slot.id.clone()) {
            return Ok(None);
        }
        let _release = InflightGuard {
            set: &self.inner.inflight_refreshes,
            keys: vec![slot.id.clone()],
        };
        self.refresh_claude_slot_once(slot).await.map(Some)
    }

    async fn refresh_claude_slot_once(&self, slot: &Slot) -> Result<String, ProbeError> {
        let missing = ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        };
        let oauth = slot
            .credentials
            .get("claudeAiOauth")
            .ok_or(missing.clone())?
            .clone();
        let refresh_token = str_field(&oauth, "refreshToken").ok_or(missing)?;
        let body = probe_json(
            "claude-code",
            "refresh",
            self.inner
                .http
                .post(&self.inner.endpoints.claude_token)
                .json(&serde_json::json!({
                    "grant_type": "refresh_token",
                    "refresh_token": refresh_token,
                    "client_id": CLAUDE_CLIENT_ID,
                })),
        )
        .await
        .map_err(|error| match error {
            ProbeError::Http { status, .. } if status == 400 => ProbeError::Unauthorized { status },
            other => other,
        })?;
        let access_token =
            str_field(&body, "access_token").ok_or_else(|| schema_error("claude-code", &body))?;
        let expires_in = body
            .get("expires_in")
            .and_then(|v| v.as_i64())
            .unwrap_or(3600);
        let mut updated = oauth;
        if let Some(map) = updated.as_object_mut() {
            map.insert("accessToken".into(), serde_json::json!(access_token));
            map.insert(
                "refreshToken".into(),
                serde_json::json!(str_field(&body, "refresh_token").unwrap_or(refresh_token)),
            );
            map.insert(
                "expiresAt".into(),
                serde_json::json!(now_ms() + expires_in * 1000),
            );
            match body
                .get("refresh_token_expires_in")
                .and_then(|v| v.as_i64())
            {
                Some(secs) if secs > 0 => {
                    map.insert(
                        "refreshTokenExpiresAt".into(),
                        serde_json::json!(now_ms() + secs * 1000),
                    );
                }
                _ => {
                    if str_field(&body, "refresh_token").is_some() {
                        map.remove("refreshTokenExpiresAt");
                    }
                }
            }
        }
        let mut refreshed = slot.clone();
        refreshed.credentials = with_claude_ai_oauth(&slot.credentials, updated);
        refreshed.saved_at = now_ms();
        if let Err(err) = self.write_slot(&refreshed) {
            tracing::warn!(slot = %slot.id, error = %err, "refreshed slot write failed");
        }
        Ok(access_token)
    }
}

#[cfg(target_os = "macos")]
pub fn run_keychain_update_helper() -> i32 {
    keychain::run_update_helper()
}

#[cfg(any(target_os = "macos", all(unix, test)))]
async fn run_stdin_helper(
    bin: &Path,
    args: &[&str],
    stdin_bytes: &[u8],
    timeout: Duration,
) -> (Option<i32>, String, bool) {
    let mut child = match tokio::process::Command::new(bin)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(err) => return (None, err.to_string(), false),
    };
    let stdin = child.stdin.take();
    let stderr = child.stderr.take();
    let payload = stdin_bytes.to_vec();
    let write_in = async move {
        if let Some(mut pipe) = stdin {
            let _ = tokio::io::AsyncWriteExt::write_all(&mut pipe, &payload).await;
            let _ = tokio::io::AsyncWriteExt::shutdown(&mut pipe).await;
        }
    };
    let read_err = async move {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr {
            let _ = tokio::io::AsyncReadExt::read_to_end(&mut pipe, &mut buf).await;
        }
        buf
    };
    let outcome = {
        let run = async { tokio::join!(write_in, child.wait(), read_err) };
        tokio::time::timeout(timeout, run).await.ok()
    };
    match outcome {
        Some(((), Ok(status), err)) => (
            status.code(),
            String::from_utf8_lossy(&err).to_string(),
            false,
        ),
        Some(((), Err(err), _)) => {
            let _ = child.kill().await;
            (None, err.to_string(), false)
        }
        None => {
            let _ = child.kill().await;
            (None, "Keychain update helper timed out".into(), true)
        }
    }
}

#[cfg(target_os = "macos")]
mod keychain {
    use super::*;

    const EXEC_TIMEOUT: Duration = Duration::from_secs(15);

    #[cfg(test)]
    pub(super) static SECURITY_OVERRIDE: std::sync::Mutex<Option<std::path::PathBuf>> =
        std::sync::Mutex::new(None);

    #[cfg(test)]
    pub(super) type UpdateExistingHook = std::sync::Arc<
        dyn Fn(&str, &KeychainItemTarget, &str) -> WriteExistingResult + Send + Sync,
    >;

    #[cfg(test)]
    pub(super) static UPDATE_EXISTING_OVERRIDE: std::sync::Mutex<Option<UpdateExistingHook>> =
        std::sync::Mutex::new(None);

    #[cfg(test)]
    pub(super) static SECURITY_TEST_LOCK: tokio::sync::Mutex<()> =
        tokio::sync::Mutex::const_new(());

    fn security_bin() -> std::path::PathBuf {
        #[cfg(test)]
        if let Some(path) = SECURITY_OVERRIDE.lock().unwrap().clone() {
            return path;
        }
        std::path::PathBuf::from("/usr/bin/security")
    }

    async fn exec(args: &[&str]) -> (bool, String, String) {
        let (code, stdout, stderr) = exec_code(args).await;
        (code == Some(0), stdout, stderr)
    }

    struct ExecOutput {
        code: Option<i32>,
        stdout: String,
        stderr: String,
        timed_out: bool,
    }

    async fn exec_code(args: &[&str]) -> (Option<i32>, String, String) {
        exec_code_with_timeout(args, EXEC_TIMEOUT).await
    }

    pub(super) struct SupervisedExec {
        cancel: tokio_util::sync::CancellationToken,
        result: tokio::sync::oneshot::Receiver<ExecOutput>,
    }

    impl Drop for SupervisedExec {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    impl SupervisedExec {
        async fn wait_output(mut self) -> ExecOutput {
            (&mut self.result).await.unwrap_or_else(|_| ExecOutput {
                code: None,
                stdout: String::new(),
                stderr: "security helper supervisor stopped".into(),
                timed_out: false,
            })
        }

        pub(super) async fn wait(self) -> (Option<i32>, String, String) {
            let out = self.wait_output().await;
            (out.code, out.stdout, out.stderr)
        }
    }

    pub(super) fn spawn_exec_code_with_timeout(
        args: &[&str],
        timeout: Duration,
    ) -> SupervisedExec {
        let owned_args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        let cancel = tokio_util::sync::CancellationToken::new();
        let cancel_sup = cancel.clone();
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            if crate::runner::is_cloud_platform() {
                let _ = result_tx.send(ExecOutput {
                    code: None,
                    stdout: String::new(),
                    stderr: "a Cloud device has no keychain".into(),
                    timed_out: false,
                });
                return;
            }
            use tokio::io::AsyncReadExt;
            let Ok(mut child) = tokio::process::Command::new(security_bin())
                .args(&owned_args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true)
                .spawn()
            else {
                let _ = result_tx.send(ExecOutput {
                    code: None,
                    stdout: String::new(),
                    stderr: "failed to launch security".into(),
                    timed_out: false,
                });
                return;
            };
            let mut stdout_pipe = child.stdout.take();
            let mut stderr_pipe = child.stderr.take();
            let sleep = tokio::time::sleep(timeout);
            tokio::pin!(sleep);
            let outcome = {
                let run = async {
                    let read_stdout = async {
                        let mut buf = Vec::new();
                        if let Some(mut pipe) = stdout_pipe.take() {
                            let _ = pipe.read_to_end(&mut buf).await;
                        }
                        buf
                    };
                    let read_stderr = async {
                        let mut buf = Vec::new();
                        if let Some(mut pipe) = stderr_pipe.take() {
                            let _ = pipe.read_to_end(&mut buf).await;
                        }
                        buf
                    };
                    tokio::join!(child.wait(), read_stdout, read_stderr)
                };
                tokio::select! {
                    (status, stdout, stderr) = run => match status {
                        Ok(status) => Some(ExecOutput {
                            code: status.code(),
                            stdout: String::from_utf8_lossy(&stdout).to_string(),
                            stderr: String::from_utf8_lossy(&stderr).to_string(),
                            timed_out: false,
                        }),
                        Err(err) => Some(ExecOutput {
                            code: None,
                            stdout: String::new(),
                            stderr: format!("security failed: {err}"),
                            timed_out: false,
                        }),
                    },
                    _ = &mut sleep => None,
                    _ = cancel_sup.cancelled() => None,
                }
            };
            let final_outcome = match outcome {
                Some(res) => res,
                None => {
                    let _ = child.kill().await;
                    if cancel_sup.is_cancelled() {
                        ExecOutput {
                            code: None,
                            stdout: String::new(),
                            stderr: "security cancelled".into(),
                            timed_out: false,
                        }
                    } else {
                        ExecOutput {
                            code: None,
                            stdout: String::new(),
                            stderr: "security timed out".into(),
                            timed_out: true,
                        }
                    }
                }
            };
            let _ = result_tx.send(final_outcome);
        });
        SupervisedExec {
            cancel,
            result: result_rx,
        }
    }

    async fn exec_output_with_timeout(args: &[&str], timeout: Duration) -> ExecOutput {
        spawn_exec_code_with_timeout(args, timeout)
            .wait_output()
            .await
    }

    pub(super) async fn exec_code_with_timeout(
        args: &[&str],
        timeout: Duration,
    ) -> (Option<i32>, String, String) {
        spawn_exec_code_with_timeout(args, timeout).wait().await
    }

    const ITEM_NOT_FOUND: i32 = 44;
    const DUPLICATE_ITEM: i32 = 45;

    pub(super) enum WriteNewResult {
        Created,
        AlreadyExists,
        TimedOut,
        Failed(String),
    }

    pub(super) enum WriteExistingResult {
        Updated,
        Missing,
        Ambiguous,
        Unknown,
        Failed(String),
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) enum TargetLookup {
        Present(KeychainItemTarget),
        Absent,
        Ambiguous,
        Unknown,
    }

    pub(super) async fn lookup_target(service: &str) -> TargetLookup {
        let who = account();
        let (code, stdout, _) =
            exec_code(&["find-generic-password", "-a", &who, "-s", service]).await;
        if code == Some(0) {
            return match parse_keychain_path(&stdout) {
                Some(keychain) => TargetLookup::Present(KeychainItemTarget {
                    account: who,
                    keychain,
                }),
                None => TargetLookup::Ambiguous,
            };
        }
        if code != Some(ITEM_NOT_FOUND) {
            return TargetLookup::Unknown;
        }
        let (code, stdout, _) = exec_code(&["find-generic-password", "-s", service]).await;
        match code {
            Some(0) => match parse_keychain_item_target(&stdout) {
                Some(target) => TargetLookup::Present(target),
                None => TargetLookup::Ambiguous,
            },
            Some(ITEM_NOT_FOUND) => TargetLookup::Absent,
            _ => TargetLookup::Unknown,
        }
    }

    fn account() -> String {
        zeron_harness::model_context::current_claude_keychain_account()
    }

    pub(super) async fn has_account_item(service: &str, account: &str) -> bool {
        exec(&["find-generic-password", "-s", service, "-a", account])
            .await
            .0
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) enum AccountSecretLookup {
        Found(String),
        Absent,
        Failed(String),
    }

    pub(super) async fn lookup_account_secret(
        service: &str,
        account: &str,
    ) -> AccountSecretLookup {
        let (code, _, stderr) =
            exec_code(&["find-generic-password", "-s", service, "-a", account]).await;
        match code {
            Some(0) => {}
            Some(ITEM_NOT_FOUND) => return AccountSecretLookup::Absent,
            _ => {
                let detail = stderr.trim();
                return AccountSecretLookup::Failed(if detail.is_empty() {
                    "keychain lookup failed".into()
                } else {
                    detail.to_owned()
                });
            }
        }
        let (code, stdout, stderr) =
            exec_code(&["find-generic-password", "-s", service, "-a", account, "-w"]).await;
        match code {
            Some(0) => AccountSecretLookup::Found(stdout),
            Some(ITEM_NOT_FOUND) => AccountSecretLookup::Absent,
            _ => {
                let detail = stderr.trim();
                AccountSecretLookup::Failed(if detail.is_empty() {
                    "keychain secret read denied or locked".into()
                } else {
                    detail.to_owned()
                })
            }
        }
    }

    pub(super) async fn read_account_secret(service: &str, account: &str) -> Option<String> {
        match lookup_account_secret(service, account).await {
            AccountSecretLookup::Found(secret) => Some(secret),
            AccountSecretLookup::Absent | AccountSecretLookup::Failed(_) => None,
        }
    }

    pub(super) async fn read_credentials(
        service: &str,
    ) -> (
        Option<serde_json::Value>,
        Option<String>,
        Option<KeychainItemTarget>,
    ) {
        for attempt in 0..2 {
            let target = match lookup_target(service).await {
                TargetLookup::Present(target) => target,
                TargetLookup::Absent => return (None, None, None),
                TargetLookup::Ambiguous => {
                    return (
                        None,
                        Some(
                            "A Claude Code login exists in macOS Keychain under an unrecognized \
                             account name, so it can't be switched safely here. Run `claude` in a \
                             terminal and sign in with /login, then refresh."
                                .into(),
                        ),
                        None,
                    );
                }
                TargetLookup::Unknown => {
                    return (
                        None,
                        Some(
                            "macOS Keychain didn't answer for the Claude Code login — refresh to \
                             try again."
                                .into(),
                        ),
                        None,
                    );
                }
            };
            let (code, stdout, _) = exec_code(&[
                "find-generic-password",
                "-a",
                target.account.as_str(),
                "-s",
                service,
                "-w",
                target.keychain.as_str(),
            ])
            .await;
            if code == Some(ITEM_NOT_FOUND) {
                if attempt == 0 {
                    continue;
                }
                return (
                    None,
                    Some(
                        "macOS Keychain changed while reading the Claude Code login — refresh to \
                         try again."
                            .into(),
                    ),
                    None,
                );
            }
            if code != Some(0) {
                return (
                    None,
                    Some(
                        "A Claude Code login exists, but macOS Keychain denied access to it — \
                         approve the prompt (choose “Always Allow”) and refresh to enable switching."
                            .into(),
                    ),
                    None,
                );
            }
            return match serde_json::from_str(stdout.trim()) {
                Ok(creds) => (Some(creds), None, Some(target)),
                Err(_) => (
                    None,
                    Some("The Claude Code Keychain entry could not be parsed.".into()),
                    None,
                ),
            };
        }
        (None, None, None)
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecClass: core_foundation::string::CFStringRef;
        static kSecClassGenericPassword: core_foundation::string::CFStringRef;
        static kSecAttrService: core_foundation::string::CFStringRef;
        static kSecAttrAccount: core_foundation::string::CFStringRef;
        static kSecMatchSearchList: core_foundation::string::CFStringRef;
        static kSecUseAuthenticationUI: core_foundation::string::CFStringRef;
        static kSecUseAuthenticationUIFail: core_foundation::string::CFStringRef;
        static kSecValueData: core_foundation::string::CFStringRef;
        fn SecKeychainSetUserInteractionAllowed(state: u8) -> i32;
        fn SecKeychainOpen(
            path_name: *const std::ffi::c_char,
            keychain: *mut core_foundation::base::CFTypeRef,
        ) -> i32;
        fn SecItemUpdate(
            query: core_foundation::dictionary::CFDictionaryRef,
            attributes_to_update: core_foundation::dictionary::CFDictionaryRef,
        ) -> i32;
    }

    const ERR_SEC_SUCCESS: i32 = 0;
    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
    const ERR_SEC_NO_SUCH_KEYCHAIN: i32 = -25294;
    const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;

    #[derive(Serialize, Deserialize)]
    struct UpdateHelperRequest {
        service: String,
        account: String,
        keychain: String,
        secret: String,
    }

    pub(super) fn run_update_helper() -> i32 {
        use std::io::Read as _;

        let mut raw = Vec::new();
        if std::io::stdin()
            .take(256 * 1024 + 1)
            .read_to_end(&mut raw)
            .is_err()
            || raw.len() > 256 * 1024
        {
            eprintln!("invalid keychain update request");
            return 2;
        }
        let Ok(req) = serde_json::from_slice::<UpdateHelperRequest>(&raw) else {
            eprintln!("malformed keychain update request");
            return 2;
        };
        let target = KeychainItemTarget {
            account: req.account,
            keychain: req.keychain,
        };
        match update_existing_item_sync(&req.service, &target, &req.secret) {
            WriteExistingResult::Updated => 0,
            WriteExistingResult::Missing => ITEM_NOT_FOUND,
            WriteExistingResult::Ambiguous => {
                eprintln!("ambiguous keychain item");
                3
            }
            WriteExistingResult::Unknown => {
                eprintln!("keychain did not answer");
                4
            }
            WriteExistingResult::Failed(err) => {
                eprintln!("{err}");
                1
            }
        }
    }

    fn update_existing_item_sync(
        service: &str,
        target: &KeychainItemTarget,
        json: &str,
    ) -> WriteExistingResult {
        use core_foundation::array::CFArray;
        use core_foundation::base::{CFType, CFTypeRef, TCFType};
        use core_foundation::data::CFData;
        use core_foundation::dictionary::CFDictionary;
        use core_foundation::string::CFString;

        let Ok(c_path) = std::ffi::CString::new(target.keychain.as_str()) else {
            return WriteExistingResult::Missing;
        };
        unsafe {
            let set_status = SecKeychainSetUserInteractionAllowed(0);
            if set_status != ERR_SEC_SUCCESS {
                return WriteExistingResult::Failed(format!(
                    "Keychain noninteractive mode failed (OSStatus {set_status})"
                ));
            }
            let mut kc_ref: CFTypeRef = std::ptr::null();
            let open_status = SecKeychainOpen(c_path.as_ptr(), &mut kc_ref);
            if open_status != ERR_SEC_SUCCESS || kc_ref.is_null() {
                return match open_status {
                    ERR_SEC_NO_SUCH_KEYCHAIN | ERR_SEC_ITEM_NOT_FOUND => {
                        WriteExistingResult::Missing
                    }
                    _ => WriteExistingResult::Failed(format!(
                        "Keychain open failed (OSStatus {open_status})"
                    )),
                };
            }
            let keychain = CFType::wrap_under_create_rule(kc_ref);
            let search_list = CFArray::from_CFTypes(&[keychain]);
            let query = CFDictionary::from_CFType_pairs(&[
                (
                    CFString::wrap_under_get_rule(kSecClass).as_CFType(),
                    CFString::wrap_under_get_rule(kSecClassGenericPassword).as_CFType(),
                ),
                (
                    CFString::wrap_under_get_rule(kSecAttrService).as_CFType(),
                    CFString::new(service).as_CFType(),
                ),
                (
                    CFString::wrap_under_get_rule(kSecAttrAccount).as_CFType(),
                    CFString::new(target.account.as_str()).as_CFType(),
                ),
                (
                    CFString::wrap_under_get_rule(kSecMatchSearchList).as_CFType(),
                    search_list.as_CFType(),
                ),
                (
                    CFString::wrap_under_get_rule(kSecUseAuthenticationUI).as_CFType(),
                    CFString::wrap_under_get_rule(kSecUseAuthenticationUIFail).as_CFType(),
                ),
            ]);
            let update = CFDictionary::from_CFType_pairs(&[(
                CFString::wrap_under_get_rule(kSecValueData).as_CFType(),
                CFData::from_buffer(json.as_bytes()).as_CFType(),
            )]);
            match SecItemUpdate(query.as_concrete_TypeRef(), update.as_concrete_TypeRef()) {
                ERR_SEC_SUCCESS => WriteExistingResult::Updated,
                ERR_SEC_ITEM_NOT_FOUND | ERR_SEC_NO_SUCH_KEYCHAIN => WriteExistingResult::Missing,
                ERR_SEC_INTERACTION_NOT_ALLOWED => WriteExistingResult::Failed(
                    "macOS Keychain requires unlocking or authorization before updating".into(),
                ),
                status => WriteExistingResult::Failed(format!(
                    "Keychain update failed (OSStatus {status})"
                )),
            }
        }
    }

    pub(super) async fn write_credentials(
        service: &str,
        target: &KeychainItemTarget,
        json: &str,
    ) -> WriteExistingResult {
        if crate::runner::is_cloud_platform() {
            return WriteExistingResult::Failed("a Cloud device has no keychain".into());
        }
        match lookup_target(service).await {
            TargetLookup::Present(current) if current == *target => {}
            TargetLookup::Present(_) | TargetLookup::Absent => {
                return WriteExistingResult::Missing;
            }
            TargetLookup::Ambiguous => return WriteExistingResult::Ambiguous,
            TargetLookup::Unknown => return WriteExistingResult::Unknown,
        }
        #[cfg(test)]
        if let Some(hook) = UPDATE_EXISTING_OVERRIDE.lock().unwrap().clone() {
            return hook(service, target, json);
        }
        let Ok(exe) = std::env::current_exe() else {
            return WriteExistingResult::Failed("could not locate keychain update helper".into());
        };
        let Ok(payload) = serde_json::to_vec(&UpdateHelperRequest {
            service: service.to_owned(),
            account: target.account.clone(),
            keychain: target.keychain.clone(),
            secret: json.to_owned(),
        }) else {
            return WriteExistingResult::Failed("could not serialize keychain update request".into());
        };
        let (code, stderr, timed_out) =
            run_stdin_helper(&exe, &["--keychain-update-helper"], &payload, EXEC_TIMEOUT).await;
        if timed_out {
            let expected = serde_json::from_str::<serde_json::Value>(json)
                .ok()
                .and_then(|v| claude_oauth_fingerprint(&v));
            return match read_credentials(service).await {
                (Some(live), None, Some(live_target))
                    if live_target == *target
                        && expected.is_some()
                        && claude_oauth_fingerprint(&live) == expected =>
                {
                    WriteExistingResult::Updated
                }
                (None, None, None) => WriteExistingResult::Missing,
                _ => WriteExistingResult::Failed(
                    "macOS Keychain timed out while updating the Claude Code login".into(),
                ),
            };
        }
        match code {
            Some(0) => WriteExistingResult::Updated,
            Some(ITEM_NOT_FOUND) => WriteExistingResult::Missing,
            _ => WriteExistingResult::Failed(if stderr.trim().is_empty() {
                "Keychain update helper failed".into()
            } else {
                stderr.trim().to_owned()
            }),
        }
    }

    pub(super) async fn write_new_credentials(service: &str, json: &str) -> WriteNewResult {
        let who = account();
        let out = exec_output_with_timeout(
            &[
                "add-generic-password",
                "-a",
                &who,
                "-s",
                service,
                "-w",
                json,
            ],
            EXEC_TIMEOUT,
        )
        .await;
        if out.timed_out {
            return WriteNewResult::TimedOut;
        }
        match out.code {
            Some(0) => WriteNewResult::Created,
            Some(DUPLICATE_ITEM) => WriteNewResult::AlreadyExists,
            _ => WriteNewResult::Failed(format!(
                "Keychain write failed: {}",
                if out.stderr.trim().is_empty() {
                    "unknown error"
                } else {
                    out.stderr.trim()
                }
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AntigravityLogin {
    method: String,
}

impl AntigravityLogin {
    fn account(&self) -> AgentAccount {
        let (label, plan, kind) = match self.method.as_str() {
            "oauth-personal" => ("Google account", None, AgentAuthKind::Oauth),
            "oauth-business" => (
                "Google account",
                Some("Gemini Enterprise"),
                AgentAuthKind::Oauth,
            ),
            "gemini-api-key" => ("Gemini API key", None, AgentAuthKind::ApiKey),
            "agent-platform" => (
                "Google Cloud",
                Some("Agent Platform"),
                AgentAuthKind::ApiKey,
            ),
            other => (other, None, AgentAuthKind::Oauth),
        };
        AgentAccount {
            id: slot_id_for(HarnessId::Antigravity, &self.method),
            harness: HarnessId::Antigravity,
            email: None,
            plan_label: plan.map(str::to_string),
            active: true,
            usage_windows: Vec::new(),
            codex_reset_credits: None,
            usage_fetched_at: None,
            usage_error: None,
            display_name: Some(label.to_string()),
            organization: None,
            auth_kind: Some(kind),
            switchable: false,
            saved_at: None,
            provider: None,
            invalid: false,
            invalid_reason: None,
        }
    }
}

fn antigravity_refresh_token(blob: &serde_json::Value) -> Option<String> {
    blob.get("token")
        .and_then(|t| str_field(t, "refresh_token"))
        .or_else(|| str_field(blob, "refresh_token"))
}

fn antigravity_fallback_key(blob: &serde_json::Value) -> Option<String> {
    let refresh = antigravity_refresh_token(blob)?;
    let digest = Sha256::digest(refresh.as_bytes());
    Some(format!("google:{}", &crate::repos::hex(&digest)[..16]))
}

fn antigravity_access_token(blob: &serde_json::Value) -> Option<String> {
    blob.get("token")
        .and_then(|t| str_field(t, "access_token"))
        .or_else(|| str_field(blob, "token"))
        .or_else(|| str_field(blob, "access_token"))
}

fn antigravity_credential_fingerprint(blob: &serde_json::Value) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    let feed = |h: &mut Sha256, opt: Option<&str>| match opt {
        Some(s) => {
            h.update([1u8]);
            h.update((s.len() as u64).to_le_bytes());
            h.update(s.as_bytes());
        }
        None => h.update([0u8]),
    };
    let rt = antigravity_refresh_token(blob);
    let at = antigravity_access_token(blob);
    let exp = antigravity_token_expiry(blob).map(|dt| dt.to_rfc3339());
    let project_id = str_field(blob, "project_id");
    let client_id = str_field(blob, "client_id");
    let client_secret = str_field(blob, "client_secret");
    feed(&mut h, rt.as_deref());
    feed(&mut h, at.as_deref());
    feed(&mut h, exp.as_deref());
    feed(&mut h, project_id.as_deref());
    feed(&mut h, client_id.as_deref());
    feed(&mut h, client_secret.as_deref());
    let digest = h.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

fn merge_antigravity_legacy_config(
    saved: &serde_json::Value,
    live: &serde_json::Value,
) -> serde_json::Value {
    let mut merged = saved.clone();
    if is_unified_antigravity_token(saved) || is_unified_antigravity_token(live) {
        return merged;
    }
    let Some(dst) = merged.as_object_mut() else {
        return merged;
    };
    for key in ["project_id", "client_id", "client_secret"] {
        if let Some(val) = str_field(live, key) {
            dst.insert(key.into(), serde_json::Value::String(val));
        } else if key == "project_id" {
            dst.remove(key);
        }
    }
    merged
}

fn antigravity_token_expiry(blob: &serde_json::Value) -> Option<DateTime<Utc>> {
    let raw = blob
        .get("token")
        .and_then(|t| str_field(t, "expiry"))
        .or_else(|| str_field(blob, "expiry"))?;
    zeron_harness::acp::parse_antigravity_expiry(&raw)
}

fn is_unified_antigravity_token(blob: &serde_json::Value) -> bool {
    blob.get("token")
        .and_then(|t| str_field(t, "refresh_token"))
        .is_some()
}

#[cfg(target_os = "macos")]
const ANTIGRAVITY_KEYCHAIN_SERVICE: &str = "gemini";
const ANTIGRAVITY_KEYCHAIN_UNIFIED_ACCOUNT: &str = "antigravity";
const ANTIGRAVITY_KEYCHAIN_LEGACY_ACCOUNT: &str = "antigravity-acp";
const ANTIGRAVITY_KEYCHAIN_BUSINESS_ACCOUNT: &str = "antigravity-acp-business";
#[cfg(any(target_os = "macos", test))]
const GO_KEYRING_BASE64_PREFIX: &str = "go-keyring-base64:";

#[cfg(any(target_os = "macos", test))]
fn decode_hex_utf8(hex: &str) -> Option<String> {
    if hex.is_empty() || !hex.len().is_multiple_of(2) || !hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().as_chunks::<2>().0 {
        let text = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(text, 16).ok()?);
    }
    String::from_utf8(bytes).ok()
}

#[cfg(any(target_os = "macos", test))]
fn decode_go_keyring_secret(raw: &str) -> Option<String> {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        return None;
    }
    if let Some(encoded) = trimmed.strip_prefix(GO_KEYRING_BASE64_PREFIX) {
        let bytes = BASE64.decode(encoded.trim()).ok()?;
        return String::from_utf8(bytes).ok();
    }
    if trimmed.starts_with('{') {
        return Some(trimmed.to_owned());
    }
    if let Some(decoded) = decode_hex_utf8(trimmed) {
        if let Some(encoded) = decoded.trim_end_matches(['\r', '\n']).strip_prefix(GO_KEYRING_BASE64_PREFIX) {
            let bytes = BASE64.decode(encoded.trim()).ok()?;
            return String::from_utf8(bytes).ok();
        }
        return Some(decoded);
    }
    None
}

#[cfg(test)]
fn encode_go_keyring_secret(json: &str) -> String {
    format!("{GO_KEYRING_BASE64_PREFIX}{}", BASE64.encode(json.as_bytes()))
}

#[cfg(any(target_os = "macos", test))]
fn parse_antigravity_keychain_token(raw: &str) -> Option<serde_json::Value> {
    let decoded = decode_go_keyring_secret(raw)?;
    let doc: serde_json::Value = serde_json::from_str(&decoded).ok()?;
    if !doc.is_object() {
        return None;
    }
    if is_unified_antigravity_token(&doc)
        || (str_field(&doc, "refresh_token").is_some() && str_field(&doc, "client_id").is_some())
    {
        return Some(doc);
    }
    None
}

fn antigravity_credential_usable(blob: &serde_json::Value) -> bool {
    if is_unified_antigravity_token(blob) {
        antigravity_refresh_token(blob).is_some()
    } else {
        str_field(blob, "refresh_token").is_some() && str_field(blob, "client_id").is_some()
    }
}

fn antigravity_slot_quality(slot: &Slot) -> (bool, Option<DateTime<Utc>>, i64, bool, bool) {
    (
        antigravity_credential_usable(&slot.credentials),
        antigravity_token_expiry(&slot.credentials),
        slot.saved_at,
        antigravity_access_token(&slot.credentials).is_some(),
        slot.source_fingerprint.is_some(),
    )
}

fn read_antigravity_token_file(home: &Path) -> Option<serde_json::Value> {
    let oauth_file = zeron_harness::acp::antigravity_oauth_token_file(home);
    if let Some(blob) = read_json(&oauth_file)
        && is_unified_antigravity_token(&blob)
    {
        return Some(blob);
    }
    read_json(&zeron_harness::acp::antigravity_token_file(home)).filter(|doc| {
        str_field(doc, "refresh_token").is_some() && str_field(doc, "client_id").is_some()
    })
}

fn antigravity_oauth_token_from_slot(token: &serde_json::Value) -> Option<serde_json::Value> {
    if is_unified_antigravity_token(token) {
        return Some(token.clone());
    }
    let refresh = str_field(token, "refresh_token")?;
    let access = str_field(token, "token")
        .or_else(|| str_field(token, "access_token"))
        .unwrap_or_default();
    let expiry = antigravity_token_expiry(token)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_else(|| "2020-01-01T00:00:00Z".to_string());
    Some(serde_json::json!({
        "token": {
            "access_token": access,
            "token_type": "Bearer",
            "refresh_token": refresh,
            "expiry": expiry,
        },
        "auth_method": "consumer",
    }))
}

fn antigravity_account_key(token: &serde_json::Value) -> Option<String> {
    let refresh = if is_unified_antigravity_token(token) {
        antigravity_refresh_token(token)?
    } else {
        let r = str_field(token, "refresh_token")?;
        str_field(token, "client_id")?;
        r
    };
    let digest = Sha256::digest(refresh.as_bytes());
    Some(format!("google:{}", &crate::repos::hex(&digest)[..16]))
}

fn antigravity_file_login(token: &serde_json::Value, email: Option<String>) -> Option<Detected> {
    let refresh_key = antigravity_account_key(token)?;
    let normalized_email = email
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_owned);
    let account_key = match normalized_email.as_deref() {
        Some(addr) => format!("google:{}", addr.to_ascii_lowercase()),
        None => refresh_key,
    };
    Some(Detected {
        account_key,
        identity_known: normalized_email.is_some(),
        profile: SlotProfile {
            email: normalized_email.unwrap_or_else(|| "Google account".into()),
            display_name: None,
            organization: None,
            plan: None,
            auth_kind: AgentAuthKind::Oauth,
        },
        credentials: Some(token.clone()),
        claude_config: None,
        store_key: None,
        credentials_verified: false,
    })
}

async fn detect_antigravity_login(home: &Path, keychain: bool) -> Option<AntigravityLogin> {
    let method = zeron_harness::acp::antigravity_saved_auth_method(home)
        .unwrap_or_else(|| "oauth-personal".into());
    let has_token = match method.as_str() {
        "oauth-personal" => {
            zeron_harness::acp::antigravity_oauth_token_file(home).is_file()
                || zeron_harness::acp::antigravity_token_file(home).is_file()
                || (keychain
                    && (antigravity_keychain_item(ANTIGRAVITY_KEYCHAIN_UNIFIED_ACCOUNT).await
                        || antigravity_keychain_item(ANTIGRAVITY_KEYCHAIN_LEGACY_ACCOUNT).await))
        }
        "oauth-business" => {
            home.join("antigravity-acp")
                .join("acp_business_token.json")
                .is_file()
                || (keychain && antigravity_keychain_item(ANTIGRAVITY_KEYCHAIN_BUSINESS_ACCOUNT).await)
        }
        _ => true,
    };
    if !has_token {
        return None;
    }
    Some(AntigravityLogin { method })
}

#[cfg(target_os = "macos")]
async fn antigravity_keychain_item(account: &str) -> bool {
    keychain::has_account_item(ANTIGRAVITY_KEYCHAIN_SERVICE, account).await
}

#[cfg(not(target_os = "macos"))]
async fn antigravity_keychain_item(_account: &str) -> bool {
    false
}

#[cfg(target_os = "macos")]
pub(super) async fn read_antigravity_keychain_token() -> Option<serde_json::Value> {
    for account in [
        ANTIGRAVITY_KEYCHAIN_UNIFIED_ACCOUNT,
        ANTIGRAVITY_KEYCHAIN_LEGACY_ACCOUNT,
    ] {
        if let Some(raw) = keychain::read_account_secret(ANTIGRAVITY_KEYCHAIN_SERVICE, account).await
            && let Some(token) = parse_antigravity_keychain_token(&raw)
        {
            return Some(token);
        }
    }
    None
}

#[cfg(not(target_os = "macos"))]
pub(super) async fn read_antigravity_keychain_token() -> Option<serde_json::Value> {
    None
}

#[cfg(target_os = "macos")]
async fn antigravity_keychain_tokens_for_sign_out()
-> Result<Vec<(&'static str, serde_json::Value)>, EngineError> {
    let mut found = Vec::new();
    for account in [
        ANTIGRAVITY_KEYCHAIN_UNIFIED_ACCOUNT,
        ANTIGRAVITY_KEYCHAIN_LEGACY_ACCOUNT,
    ] {
        match keychain::lookup_account_secret(ANTIGRAVITY_KEYCHAIN_SERVICE, account).await {
            keychain::AccountSecretLookup::Absent => {}
            keychain::AccountSecretLookup::Failed(err) => {
                return Err(EngineError::Other(format!(
                    "Could not verify Antigravity macOS Keychain login ({err}) — unlock Keychain or allow access and try again."
                )));
            }
            keychain::AccountSecretLookup::Found(raw) => {
                let Some(token) = parse_antigravity_keychain_token(&raw)
                    .filter(|token| antigravity_account_key(token).is_some())
                else {
                    return Err(EngineError::Other(format!(
                        "Could not verify Antigravity macOS Keychain login (`{ANTIGRAVITY_KEYCHAIN_SERVICE}` / `{account}` has an unrecognized format) — sign out inside Antigravity with `/logout` or inspect it in Keychain Access first, then forget it here."
                    )));
                };
                found.push((account, token));
            }
        }
    }
    Ok(found)
}

#[cfg(not(target_os = "macos"))]
async fn antigravity_keychain_tokens_for_sign_out()
-> Result<Vec<(&'static str, serde_json::Value)>, EngineError> {
    Ok(Vec::new())
}

fn provider_group(harness: HarnessId, store_key: Option<&str>) -> Option<String> {
    matches!(
        harness,
        HarnessId::Opencode | HarnessId::Pi | HarnessId::Hermes
    )
    .then(|| store_key.map(str::to_string))
    .flatten()
}

fn harness_slug(harness: HarnessId) -> &'static str {
    match harness {
        HarnessId::ClaudeCode => "claude-code",
        HarnessId::Codex => "codex",
        HarnessId::Cursor => "cursor",
        HarnessId::Devin => "devin",
        HarnessId::Grok => "grok",
        HarnessId::Hermes => "hermes",
        HarnessId::Fx => "fx",
        HarnessId::Pi => "pi",
        HarnessId::Omp => "omp",
        HarnessId::Opencode => "opencode",
        HarnessId::Antigravity => "antigravity",
        HarnessId::Muse => "muse",
        HarnessId::Mock => "mock",
        HarnessId::Registry(agent) => agent.slug(),
        HarnessId::Unrecognized(unknown) => unknown.slug(),
    }
}

fn read_json(file: &Path) -> Option<serde_json::Value> {
    let raw = std::fs::read_to_string(file).ok()?;
    serde_json::from_str(&raw)
        .ok()
        .filter(serde_json::Value::is_object)
}

async fn read_json_settled(file: &Path) -> Option<serde_json::Value> {
    for attempt in 0..4 {
        if let Some(value) = read_json(file) {
            return Some(value);
        }
        if !file.exists() || attempt == 3 {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    None
}

use zeron_harness::model_context::KeychainItemTarget;
#[cfg_attr(not(any(target_os = "macos", test)), allow(unused_imports))]
use zeron_harness::model_context::{
    parse_keychain_item_target, parse_keychain_path,
    resolve_claude_keychain_account as resolve_keychain_account,
};

#[derive(Debug, Clone, PartialEq, Eq)]
enum CredentialSource {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Keychain(KeychainItemTarget),
    File,
    Missing,
    UnreadableFile,
}

enum StoreWriteError {
    StoreChanged,
    Failed(EngineError),
}

enum ExpectedLiveOauth {
    Any,
    None,
    Same(serde_json::Value),
}

enum ActivateClaudeError {
    StoreChanged(Option<serde_json::Value>),
    CompetingLogin,
    Failed(EngineError),
}

fn claude_oauth_fingerprint(
    credentials: &serde_json::Value,
) -> Option<(Option<String>, Option<String>, Option<i64>)> {
    let oauth = credentials.get("claudeAiOauth")?;
    Some((
        str_field(oauth, "accessToken"),
        str_field(oauth, "refreshToken"),
        oauth.get("expiresAt").and_then(|v| v.as_i64()),
    ))
}

enum ActiveClaudeScope {
    Missing,
    Known(Option<(String, Option<String>)>),
    Unreadable,
}

fn read_active_claude_scope(claude_config_file: &Path) -> ActiveClaudeScope {
    let raw = match std::fs::read_to_string(claude_config_file) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return ActiveClaudeScope::Missing;
        }
        Err(_) => return ActiveClaudeScope::Unreadable,
    };
    let Ok(cfg) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return ActiveClaudeScope::Unreadable;
    };
    if !cfg.is_object() {
        return ActiveClaudeScope::Unreadable;
    }
    let scope = cfg.get("oauthAccount").and_then(|oauth| {
        let account_key =
            str_field(oauth, "accountUuid").or_else(|| str_field(oauth, "emailAddress"))?;
        let org = str_field(oauth, "organizationUuid")
            .or_else(|| str_field(oauth, "organization_uuid"))
            .or_else(|| str_field(oauth, "org_uuid"))
            .or_else(|| str_field(oauth, "orgUuid"))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        Some((account_key, org))
    });
    ActiveClaudeScope::Known(scope)
}

fn slot_claude_org(slot: &Slot) -> Option<String> {
    slot.claude_config
        .as_ref()
        .and_then(|cc| cc.get("oauthAccount"))
        .and_then(|oa| {
            str_field(oa, "organizationUuid")
                .or_else(|| str_field(oa, "organization_uuid"))
                .or_else(|| str_field(oa, "org_uuid"))
                .or_else(|| str_field(oa, "orgUuid"))
        })
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub(crate) fn seed_verified_claude_bindings_from_data_dir(data_dir: &Path) -> bool {
    let cfg = AgentAccountsConfig::detect(data_dir);
    seed_verified_claude_bindings_for(data_dir, &cfg.claude_config_file)
}

pub(crate) fn seed_verified_claude_bindings_for(
    data_dir: &Path,
    claude_config_file: &Path,
) -> bool {
    let active_scope = match read_active_claude_scope(claude_config_file) {
        ActiveClaudeScope::Missing => None,
        ActiveClaudeScope::Known(Some(scope)) => Some(scope),
        ActiveClaudeScope::Known(None) | ActiveClaudeScope::Unreadable => return false,
    };
    let dir = data_dir
        .join("agent-accounts")
        .join(harness_slug(HarnessId::ClaudeCode));
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return false;
    };
    let mut slots: Vec<Slot> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Some(slot) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Slot>(&raw).ok())
            && slot.harness == HarnessId::ClaudeCode
            && slot.credentials_verified
        {
            slots.push(slot);
        }
    }
    if slots.is_empty() {
        return false;
    }
    slots.sort_by_key(|slot| slot.saved_at);
    let mut owners: HashMap<String, Option<(String, Option<String>)>> = HashMap::new();
    for slot in &slots {
        let Some(oauth) = slot
            .credentials
            .get("claudeAiOauth")
            .and_then(|v| v.as_object())
        else {
            continue;
        };
        let scope = (slot.account_key.clone(), slot_claude_org(slot));
        for field in ["accessToken", "refreshToken"] {
            if let Some(token) = oauth
                .get(field)
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                owners
                    .entry(token.to_owned())
                    .and_modify(|owner| {
                        if owner.as_ref() != Some(&scope) {
                            *owner = None;
                        }
                    })
                    .or_insert_with(|| Some(scope.clone()));
            }
        }
    }
    let mut changed = false;
    for slot in &slots {
        let scope = (slot.account_key.clone(), slot_claude_org(slot));
        if let Some(ref active) = active_scope
            && active != &scope
        {
            continue;
        }
        let Some(oauth) = slot
            .credentials
            .get("claudeAiOauth")
            .and_then(|v| v.as_object())
        else {
            continue;
        };
        let mut filtered = serde_json::Map::new();
        for field in ["accessToken", "refreshToken"] {
            if let Some(token) = oauth
                .get(field)
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                && owners.get(token).and_then(|o| o.as_ref()) == Some(&scope)
            {
                filtered.insert(field.into(), serde_json::json!(token));
            }
        }
        if filtered.is_empty() {
            continue;
        }
        changed |= zeron_harness::model_context::remember_verified_claude_binding(
            &serde_json::json!({ "claudeAiOauth": filtered }),
            &slot.account_key,
            scope.1.as_deref(),
        );
    }
    changed
}

fn claude_identity(cfg: &serde_json::Value) -> Option<(String, String, serde_json::Value)> {
    let oauth = cfg.get("oauthAccount")?.clone();
    let email = str_field(&oauth, "emailAddress")?;
    let account_key = str_field(&oauth, "accountUuid").unwrap_or_else(|| email.clone());
    Some((account_key, email, oauth))
}

fn str_field(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn jwt_claims(jwt: &str) -> Option<serde_json::Value> {
    let payload = jwt.split('.').nth(1)?;
    let bytes = BASE64_URL
        .decode(payload)
        .or_else(|_| BASE64.decode(payload))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn slot_id_for(harness: HarnessId, account_key: &str) -> String {
    let digest = Sha256::digest(format!("{}:{account_key}", harness_slug(harness)).as_bytes());
    crate::repos::hex(&digest)[..16].to_string()
}

fn claude_plan(org_type: Option<&str>, tier: Option<&str>) -> Option<String> {
    let base = match org_type {
        Some("claude_max") => "Max",
        Some("claude_pro") => "Pro",
        Some("claude_team") => "Team",
        Some("claude_enterprise") => "Enterprise",
        _ => return None,
    };
    let mult = tier.and_then(|t| {
        let stem = t.strip_suffix('x')?;
        let digits: String = stem
            .chars()
            .rev()
            .take_while(char::is_ascii_digit)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let preceded = stem.len() > digits.len()
            && stem.as_bytes().get(stem.len() - digits.len() - 1) == Some(&b'_');
        (!digits.is_empty() && preceded).then_some(digits)
    });
    Some(match mult {
        Some(mult) => format!("{base} {mult}×"),
        None => base.to_string(),
    })
}

fn codex_plan(plan: Option<&str>) -> Option<String> {
    zeron_proto::plan_usage::codex_plan(plan)
}

fn codex_window_label(span_seconds: i64) -> &'static str {
    zeron_proto::plan_usage::codex_window_label(span_seconds)
}

fn compose_claude_credentials(
    target: &serde_json::Value,
    live: Option<&serde_json::Value>,
) -> serde_json::Value {
    let Some(live_obj) = live.and_then(|v| v.as_object()) else {
        return target.clone();
    };
    let Some(target_obj) = target.as_object() else {
        return target.clone();
    };
    if !target_obj.contains_key("claudeAiOauth") {
        return target.clone();
    }
    let unrecognized: Vec<&str> = live_obj
        .keys()
        .map(String::as_str)
        .filter(|key| {
            *key != "claudeAiOauth"
                && *key != "trustedDeviceToken"
                && !CLAUDE_SHARED_CREDENTIAL_KEYS.contains(key)
        })
        .collect();
    if !unrecognized.is_empty() {
        tracing::debug!(
            keys = ?unrecognized,
            "live Claude credentials have sibling keys we don't recognize; treating them as slot-owned"
        );
    }
    let mut composed = serde_json::Map::new();
    for (key, value) in target_obj {
        if !CLAUDE_SHARED_CREDENTIAL_KEYS.contains(&key.as_str()) {
            composed.insert(key.clone(), value.clone());
        }
    }
    for key in CLAUDE_SHARED_CREDENTIAL_KEYS {
        if let Some(value) = live_obj.get(*key) {
            composed.insert((*key).to_string(), value.clone());
        }
    }
    serde_json::Value::Object(composed)
}

fn claude_login_is_older(candidate: &serde_json::Value, saved: &serde_json::Value) -> bool {
    let pair = |creds: &serde_json::Value| {
        let oauth = creds.get("claudeAiOauth")?;
        let refresh = str_field(oauth, "refreshToken").filter(|t| !t.is_empty())?;
        let expires = oauth
            .get("expiresAt")
            .and_then(|v| v.as_i64())
            .filter(|ms| *ms > 0)?;
        Some((refresh, expires))
    };
    match (pair(candidate), pair(saved)) {
        (Some((cand_refresh, cand_expires)), Some((saved_refresh, saved_expires))) => {
            cand_refresh != saved_refresh && cand_expires < saved_expires
        }
        _ => false,
    }
}

fn with_claude_ai_oauth(
    credentials: &serde_json::Value,
    oauth: serde_json::Value,
) -> serde_json::Value {
    let mut creds = credentials.clone();
    match creds.as_object_mut() {
        Some(map) => {
            map.insert("claudeAiOauth".into(), oauth);
            creds
        }
        None => serde_json::json!({ "claudeAiOauth": oauth }),
    }
}

fn parse_codex_auth(auth: serde_json::Value) -> Option<Detected> {
    if let Some(id_token) = auth
        .get("tokens")
        .and_then(|t| t.get("id_token"))
        .and_then(|v| v.as_str())
    {
        let claims = jwt_claims(id_token).unwrap_or_else(|| serde_json::json!({}));
        let oa = claims
            .get("https://api.openai.com/auth")
            .cloned()
            .unwrap_or_default();
        let email = str_field(&claims, "email")?;
        let workspace = str_field(&oa, "chatgpt_account_id");
        let user = str_field(&oa, "chatgpt_user_id").or_else(|| str_field(&oa, "user_id"));
        let account_key = match (user, workspace) {
            (Some(user), Some(workspace)) => format!("{user}::{workspace}"),
            (None, Some(workspace)) => workspace,
            _ => email.clone(),
        };
        return Some(Detected {
            account_key,
            profile: SlotProfile {
                email,
                display_name: str_field(&claims, "name"),
                organization: None,
                plan: codex_plan(str_field(&oa, "chatgpt_plan_type").as_deref()),
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: Some(auth),
            claude_config: None,
            store_key: None,
            identity_known: true,
            credentials_verified: false,
        });
    }
    let api_key = str_field(&auth, "OPENAI_API_KEY")?;
    let digest = Sha256::digest(api_key.as_bytes());
    let tail: String = api_key
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Some(Detected {
        account_key: format!("api-key:{}", &crate::repos::hex(&digest)[..12]),
        profile: SlotProfile {
            email: format!("API key ·…{tail}"),
            display_name: None,
            organization: None,
            plan: Some("API key".into()),
            auth_kind: AgentAuthKind::ApiKey,
        },
        credentials: Some(auth),
        claude_config: None,
        store_key: None,
        identity_known: true,
        credentials_verified: false,
    })
}

fn codex_workspace(account_key: &str) -> &str {
    account_key
        .rsplit_once("::")
        .map_or(account_key, |(_, workspace)| workspace)
}

fn codex_slot_auth(slot: &Slot) -> Result<(&str, &str), EngineError> {
    let detected = parse_codex_auth(slot.credentials.clone())
        .ok_or_else(|| EngineError::Other("This Codex login needs to be refreshed.".into()))?;
    let tokens = slot.credentials.get("tokens");
    let account_id = tokens
        .and_then(|tokens| tokens.get("account_id"))
        .and_then(|v| v.as_str());
    let access_token = tokens
        .and_then(|tokens| tokens.get("access_token"))
        .and_then(|v| v.as_str());
    match (account_id, access_token) {
        (Some(account_id), Some(access_token))
            if !access_token.is_empty()
                && account_id == codex_workspace(&slot.account_key)
                && detected.account_key == slot.account_key =>
        {
            Ok((access_token, account_id))
        }
        _ => Err(EngineError::Other(
            "This Codex login could not be verified for reset redemption.".into(),
        )),
    }
}

fn parse_codex_reset_credits(body: &serde_json::Value) -> Option<CodexResetCredits> {
    let credits = body
        .get("credits")?
        .as_array()?
        .iter()
        .filter(|credit| {
            credit.get("status").and_then(|v| v.as_str()) == Some("available")
                && credit.get("reset_type").and_then(|v| v.as_str()) == Some("codex_rate_limits")
        })
        .filter_map(|credit| {
            Some(CodexResetCredit {
                id: str_field(credit, "id")?,
                title: str_field(credit, "title").unwrap_or_else(|| "Full reset".into()),
                description: str_field(credit, "description"),
                expires_at: parse_when(credit.get("expires_at")),
            })
        })
        .collect::<Vec<_>>();
    Some(CodexResetCredits {
        available_count: credits.len() as u64,
        credits,
    })
}

fn parse_cursor_auth(auth: serde_json::Value) -> Option<Detected> {
    let api_key = str_field(&auth, "apiKey")?;
    let email = str_field(&auth, "email");
    let account_key = email.clone().unwrap_or_else(|| {
        let digest = Sha256::digest(api_key.as_bytes());
        format!("api-key:{}", &crate::repos::hex(&digest)[..12])
    });
    let expires_at = auth.get("apiKeyExpiresAtMs").and_then(|v| v.as_i64());
    let plan = expires_at.and_then(|ms| {
        let when = DateTime::<Utc>::from_timestamp_millis(ms)?;
        Some(if ms < now_ms() {
            "Key expired".to_string()
        } else {
            format!("Key expires {}", when.format("%b %-d"))
        })
    });
    Some(Detected {
        account_key,
        profile: SlotProfile {
            email: email.unwrap_or_else(|| {
                let tail: String = api_key
                    .chars()
                    .skip(api_key.len().saturating_sub(4))
                    .collect();
                format!("API key ·…{tail}")
            }),
            display_name: None,
            organization: None,
            plan,
            auth_kind: AgentAuthKind::Oauth,
        },
        credentials: Some(auth),
        claude_config: None,
        store_key: None,
        identity_known: true,
        credentials_verified: false,
    })
}

fn same_cursor_account(a: &Slot, b: &Slot) -> bool {
    let email = |slot: &Slot| {
        str_field(&slot.credentials, "email")
            .map(|email| email.trim().to_ascii_lowercase())
            .filter(|email| !email.is_empty())
    };
    let same = |x: Option<String>, y: Option<String>| x.is_some() && x == y;
    same(email(a), email(b)) || same(a.user_id.clone(), b.user_id.clone())
}

fn cursor_key_age(slot: &Slot) -> (i64, i64, i64) {
    let field = |name: &str| slot.credentials.get(name).and_then(|v| v.as_i64()).unwrap_or(0);
    (
        field("createdAtMs"),
        field("apiKeyExpiresAtMs"),
        slot.created_at.unwrap_or(slot.saved_at),
    )
}

fn invalid_reason(harness: HarnessId, slot: &Slot, entry: Option<&UsageEntry>) -> Option<String> {
    if harness != HarnessId::Cursor {
        return None;
    }
    if str_field(&slot.credentials, "apiKey").is_some() && !cursor_key_usable(&slot.credentials) {
        return Some("Key expired — sign in again".into());
    }
    let entry = entry?;
    let rejected = matches!(entry.error, Some(ProbeError::Unauthorized { .. }))
        && entry.credentials.as_deref() == Some(credentials_fingerprint(&slot.credentials).as_str());
    rejected.then(|| "Key rejected — sign in again".into())
}

fn cursor_key_usable(auth: &serde_json::Value) -> bool {
    str_field(auth, "apiKey").is_some()
        && auth
            .get("apiKeyExpiresAtMs")
            .and_then(|v| v.as_i64())
            .is_none_or(|ms| ms > now_ms())
}

fn parse_when(value: Option<&serde_json::Value>) -> Option<DateTime<Utc>> {
    zeron_proto::plan_usage::parse_when(value)
}

fn usage_key(harness: HarnessId, account_key: &str) -> String {
    format!("{}:{account_key}", harness_slug(harness))
}

fn credentials_fingerprint(credentials: &serde_json::Value) -> String {
    crate::repos::hex(&Sha256::digest(credentials.to_string().as_bytes()))[..16].to_string()
}

async fn probe_json(
    provider: &'static str,
    step: &'static str,
    request: reqwest::RequestBuilder,
) -> Result<serde_json::Value, ProbeError> {
    let response = match request.send().await {
        Ok(response) => response,
        Err(err) => {
            let error = ProbeError::Network {
                timeout: err.is_timeout(),
            };
            tracing::warn!(
                provider,
                step,
                class = error.class(),
                connect = err.is_connect(),
                "agent usage probe failed"
            );
            return Err(error);
        }
    };
    let status = response.status();
    if !status.is_success() {
        let retry_after_secs = retry_after_secs(response.headers(), Utc::now());
        let error = classify_status(status.as_u16(), retry_after_secs);
        tracing::warn!(
            provider,
            step,
            status = status.as_u16(),
            class = error.class(),
            retry_after_s = ?retry_after_secs,
            "agent usage probe failed"
        );
        return Err(error);
    }
    response.json().await.map_err(|_| {
        tracing::warn!(
            provider,
            step,
            class = "schema",
            "agent usage probe: body is not JSON"
        );
        ProbeError::Schema
    })
}

fn classify_status(status: u16, retry_after_secs: Option<u64>) -> ProbeError {
    match status {
        401 | 403 => ProbeError::Unauthorized { status },
        429 => ProbeError::RateLimited { retry_after_secs },
        _ => ProbeError::Http {
            status,
            retry_after_secs,
        },
    }
}

fn retry_after_secs(headers: &reqwest::header::HeaderMap, now: DateTime<Utc>) -> Option<u64> {
    let value = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    if let Ok(secs) = value.parse::<u64>() {
        return Some(secs);
    }
    let at = DateTime::parse_from_rfc2822(value).ok()?;
    Some(
        at.with_timezone(&Utc)
            .signed_duration_since(now)
            .num_seconds()
            .max(0) as u64,
    )
}

fn schema_error(provider: &'static str, body: &serde_json::Value) -> ProbeError {
    let keys: Vec<&str> = body
        .as_object()
        .map(|map| map.keys().map(String::as_str).collect())
        .unwrap_or_default();
    tracing::warn!(
        provider,
        class = "schema",
        ?keys,
        "agent usage probe: unexpected response shape"
    );
    ProbeError::Schema
}

fn usage_error_message(
    harness: HarnessId,
    store_key: Option<&str>,
    active: bool,
    error: &ProbeError,
    entry: &UsageEntry,
    now: i64,
) -> Option<String> {
    let provider = match (harness, store_key) {
        (HarnessId::ClaudeCode, _) => "Anthropic",
        (HarnessId::Codex, _) => "OpenAI",
        (HarnessId::Cursor, _) => "Cursor",
        (HarnessId::Grok, _) => "xAI",
        (HarnessId::Devin, _) => "Devin",
        (_, Some(key)) => stores::upstream_vendor(key),
        _ => "the provider",
    };
    let retry = entry
        .retry_at
        .filter(|at| *at > now)
        .map(|at| format!(" — retrying in {}", short_duration(at - now)))
        .unwrap_or_default();
    Some(match error {
        ProbeError::RateLimited { .. } => format!("Rate limited by {provider}{retry}"),
        ProbeError::Unauthorized { .. } if harness == HarnessId::Devin => {
            "Signed out — sign in again".to_string()
        }
        // A Cursor key is never refreshed: rejected is revoked, live or not.
        ProbeError::Unauthorized { .. } if harness == HarnessId::Cursor => {
            "Key rejected — sign in again".to_string()
        }
        ProbeError::Unauthorized { .. } if active => {
            format!(
                "Session expired — it refreshes the next time {} runs",
                stores::cli_name(harness)
            )
        }
        ProbeError::Unauthorized { .. }
            if matches!(
                harness,
                HarnessId::Codex | HarnessId::Opencode | HarnessId::Pi
            ) =>
        {
            "Session expired — switch to it to refresh".to_string()
        }
        ProbeError::Unauthorized { .. } if harness == HarnessId::Hermes => {
            "Session expired — it refreshes the next time hermes uses it".to_string()
        }
        ProbeError::Unauthorized { .. } => "Signed out — sign in again".to_string(),
        ProbeError::Http { status, .. } if *status >= 500 => {
            format!("{provider} is having trouble ({status}){retry}")
        }
        ProbeError::Http { status, .. } => format!("Usage check failed ({status})"),
        ProbeError::Network { timeout: true } => format!("{provider} didn't respond{retry}"),
        ProbeError::Network { .. } => format!("Couldn't reach {provider}{retry}"),
        ProbeError::Schema => "Usage format changed — update zeron".to_string(),
        ProbeError::NoCredentials {
            why: NoCredentials::ApiKey,
        } => "API keys have no plan usage".to_string(),
        ProbeError::NoCredentials {
            why: NoCredentials::KeyExpired,
        } => "API key expired — connect again".to_string(),
        ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        } => return None,
        ProbeError::NoCredentials {
            why: NoCredentials::Unsupported,
        } => "No usage view for this login".to_string(),
        ProbeError::UntrustedEndpoint => {
            "Usage skipped — this login names a server zeron doesn't recognize".to_string()
        }
    })
}

fn short_duration(ms: i64) -> String {
    let secs = (ms + 999) / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", (secs + 59) / 60)
    } else {
        format!("{}h", (secs + 3599) / 3600)
    }
}

pub(crate) fn usage_windows_from_reply(
    harness: HarnessId,
    body: &serde_json::Value,
) -> Option<(Vec<AgentUsageWindow>, Option<String>)> {
    let snapshot = match harness {
        HarnessId::ClaudeCode => claude_usage_windows(body),
        HarnessId::Codex => codex_usage_snapshot(body),
        HarnessId::Antigravity => antigravity_usage_snapshot(body),
        _ => None,
    }?;
    Some((snapshot.windows, snapshot.plan_label))
}

fn antigravity_usage_snapshot(body: &serde_json::Value) -> Option<UsageSnapshot> {
    zeron_proto::plan_usage::antigravity(body).map(|(windows, plan_label)| UsageSnapshot {
        windows,
        plan_label,
        codex_reset_credits: None,
    })
}

fn codex_usage_snapshot(body: &serde_json::Value) -> Option<UsageSnapshot> {
    zeron_proto::plan_usage::codex(body).map(|(windows, plan_label)| UsageSnapshot {
        windows,
        plan_label,
        codex_reset_credits: None,
    })
}

fn claude_usage_windows(body: &serde_json::Value) -> Option<UsageSnapshot> {
    zeron_proto::plan_usage::from_reply(HarnessId::ClaudeCode, body).map(|(windows, plan_label)| UsageSnapshot {
        windows,
        plan_label,
        codex_reset_credits: None,
    })
}

fn cursor_bucket_windows(body: &serde_json::Value) -> Vec<AgentUsageWindow> {
    let Some(plan) = body.get("planUsage") else {
        return Vec::new();
    };
    let resets_at = json_ms(body.get("billingCycleEnd"));
    [
        (zeron_proto::CURSOR_USAGE_CURSOR, "autoPercentUsed"),
        (zeron_proto::CURSOR_USAGE_OTHER, "apiPercentUsed"),
    ]
    .into_iter()
    .filter_map(|(label, field)| {
        let percent = plan.get(field).and_then(|v| v.as_f64())?;
        Some(AgentUsageWindow {
            label: label.to_string(),
            used_fraction: (percent / 100.0).clamp(0.0, 1.0) as f32,
            resets_at,
        })
    })
    .collect()
}

fn cursor_grok_window(body: &serde_json::Value) -> Option<AgentUsageWindow> {
    let percent = body.get("usagePercent").and_then(|v| v.as_f64())?;
    Some(AgentUsageWindow {
        label: zeron_proto::CURSOR_USAGE_GROK.to_string(),
        used_fraction: (percent / 100.0).clamp(0.0, 1.0) as f32,
        resets_at: body
            .get("nextResetTimestampUtc")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.with_timezone(&Utc)),
    })
}

fn cursor_usage_window(body: &serde_json::Value) -> Option<AgentUsageWindow> {
    let plan = body.get("planUsage")?;
    let limit = plan.get("limit").and_then(|v| v.as_f64())?;
    if limit <= 0.0 {
        return None;
    }
    let used = plan
        .get("totalSpend")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    Some(AgentUsageWindow {
        label: "Month".to_string(),
        used_fraction: (used / limit) as f32,
        resets_at: json_ms(body.get("billingCycleEnd")),
    })
}

fn json_ms(value: Option<&serde_json::Value>) -> Option<DateTime<Utc>> {
    let ms = match value? {
        serde_json::Value::Number(n) => n.as_i64()?,
        serde_json::Value::String(s) => s.parse::<i64>().ok()?,
        _ => return None,
    };
    DateTime::<Utc>::from_timestamp_millis(ms)
}

fn scan_openai_url(output: &str) -> Option<String> {
    scan_https_url(output, &["auth.openai.com"])
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {
                chars.next();
            }
        }
    }
    out
}

fn scan_https_url(output: &str, hosts: &[&str]) -> Option<String> {
    let text = strip_ansi(output);
    let mut rest = text.as_str();
    while let Some(start) = rest.find("https://") {
        let candidate = &rest[start..];
        let end = candidate
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .unwrap_or(candidate.len());
        let url = candidate[..end].trim_end_matches(['.', ',', ';', ')', ']']);
        if stores::trusted_page(url, hosts) {
            return Some(url.to_string());
        }
        rest = &candidate[end.max(1)..];
    }
    None
}

fn scan_device_code(output: &str) -> Option<String> {
    let text = strip_ansi(output);
    let is_code = |token: &str| {
        let token = token.trim();
        (4..=16).contains(&token.len())
            && token.chars().any(|c| c.is_ascii_digit() || c == '-')
            && token
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-')
            && !token.starts_with('-')
    };
    let lines: Vec<&str> = text.lines().collect();
    for (ix, line) in lines.iter().enumerate() {
        let lower = line.to_ascii_lowercase();
        let Some(at) = lower.rfind("code") else {
            continue;
        };
        let after = line[at + 4..].trim_start_matches([':', ' ', '\t']);
        if let Some(token) = after.split_whitespace().next()
            && is_code(token)
        {
            return Some(token.to_string());
        }
        if lower.contains("enter") || lower.trim_end().ends_with("code:") {
            if let Some(next) = lines[ix + 1..].iter().find(|l| !l.trim().is_empty())
                && is_code(next)
            {
                return Some(next.trim().to_string());
            }
        }
    }
    None
}

#[cfg(unix)]
fn ensure_noop_browser(root: &Path) -> Option<PathBuf> {
    const SCRIPT: &str = "#!/bin/sh\nexit 0\n";
    let path = root.join(".noop-browser");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(SCRIPT) {
        std::fs::write(&path, SCRIPT).ok()?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).ok()?;
    }
    Some(path)
}

#[cfg(unix)]
fn ensure_recording_browser(root: &Path) -> Option<PathBuf> {
    const SCRIPT: &str = "#!/bin/sh\numask 077\n[ -n \"$ZERON_LOGIN_URL_FILE\" ] && \
                          printf '%s\\n' \"$1\" >> \"$ZERON_LOGIN_URL_FILE\"\nexit 0\n";
    let path = root.join(".record-browser");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(SCRIPT) {
        std::fs::write(&path, SCRIPT).ok()?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).ok()?;
    }
    Some(path)
}

fn scan_shim_event(output: &str, ev: &str) -> Option<serde_json::Value> {
    output.lines().find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        (v.get("ev").and_then(|e| e.as_str()) == Some(ev)).then_some(v)
    })
}

fn scan_cursor_url(output: &str) -> Option<String> {
    str_field(&scan_shim_event(output, "auth-url")?, "url")
        .filter(|url| stores::trusted_page(url, CURSOR_DOMAINS))
}

const CURSOR_DOMAINS: &[&str] = &["cursor.com", "cursor.sh"];

fn scan_shim_fatal(output: &str) -> Option<String> {
    str_field(&scan_shim_event(output, "fatal")?, "message")
}

type LoginChildHandles = (
    Arc<Mutex<Option<zeron_harness::process::Child>>>,
    Arc<Mutex<String>>,
    Arc<Mutex<Option<Option<i32>>>>,
);

fn wire_login_child(mut child: zeron_harness::process::Child) -> LoginChildHandles {
    let output = Arc::new(Mutex::new(String::new()));
    for pipe in [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
    ]
    .into_iter()
    .flatten()
    {
        let sink = output.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut pipe = pipe;
            let mut buf = [0u8; 4096];
            while let Ok(n) = pipe.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                lock(&sink).push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        });
    }
    let child = Arc::new(Mutex::new(Some(child)));
    let exit: Arc<Mutex<Option<Option<i32>>>> = Arc::new(Mutex::new(None));
    {
        let child = child.clone();
        let exit = exit.clone();
        tokio::spawn(async move {
            loop {
                {
                    let mut slot = lock(&child);
                    match slot.as_mut().map(|c| c.try_wait()) {
                        None => break,
                        Some(Ok(Some(status))) => {
                            *lock(&exit) = Some(status.code());
                            *slot = None;
                            break;
                        }
                        Some(Ok(None)) => {}
                        Some(Err(_)) => {
                            *lock(&exit) = Some(None);
                            *slot = None;
                            break;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });
    }
    (child, output, exit)
}

fn login_child_failure(code: Option<i32>, output: &Mutex<String>) -> String {
    if code == Some(0) {
        return "The sign-in finished without credentials.".into();
    }
    let output = lock(output);
    let last = strip_ansi(&output)
        .trim()
        .lines()
        .last()
        .unwrap_or("sign-in failed")
        .to_string();
    zeron_harness::redact::redact_output(&last)
}

async fn await_codex_capture(
    auth_file: &Path,
    output: &Mutex<String>,
    exit: &Mutex<Option<Option<i32>>>,
    state: &Mutex<TaskLoginState>,
) -> Result<serde_json::Value, String> {
    let complete = |auth: &serde_json::Value| {
        let tokens = auth.get("tokens")?;
        ["id_token", "access_token", "refresh_token"]
            .iter()
            .all(|k| {
                tokens
                    .get(k)
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| !v.is_empty())
            })
            .then_some(())
    };
    loop {
        let exited = *lock(exit);
        if let Some(auth) = read_json(auth_file) {
            if complete(&auth).is_some() {
                return Ok(auth);
            }
            if auth.get("OPENAI_API_KEY").is_some() && auth.get("tokens").is_none() {
                return Err(
                    "Codex signed in with an API key, which Cloud can't refresh — sign \
                            in with ChatGPT, or save the key as an OpenAI API key instead."
                        .into(),
                );
            }
        }
        if let Some(code) = exited {
            return Err(login_child_failure(code, output));
        }
        {
            let mut state = lock(state);
            if state.url.is_none() {
                state.url = scan_openai_url(&lock(output));
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn cursor_capture(home: &Path) -> Result<Option<serde_json::Value>, String> {
    let Some(auth) = read_json(&home.join("auth.json")) else {
        return Ok(None);
    };
    let Some(key) = str_field(&auth, "apiKey") else {
        return Ok(None);
    };
    let mut material = serde_json::json!({ "key": key });
    if let Some(expires_at) = auth.get("apiKeyExpiresAtMs").and_then(|v| v.as_i64()) {
        material["expiresAt"] = serde_json::json!(expires_at);
    }
    let mut upload = serde_json::json!({ "provider": "cursor-key", "material": material });
    if let Some(email) = str_field(&auth, "email") {
        upload["profile"] = serde_json::json!({ "email": email });
    }
    Ok(Some(upload))
}

fn grok_capture(home: &Path) -> Result<Option<serde_json::Value>, String> {
    let Some(auth) = read_json(&home.join("auth.json")) else {
        return Ok(None);
    };
    let Some(detected) = stores::parse_grok_auth(auth) else {
        return Ok(None);
    };
    let (Some(entry), Some(scope)) = (detected.credentials, detected.store_key) else {
        return Ok(None);
    };
    if str_field(&entry, "refresh_token").is_none() {
        return Ok(None);
    }
    let mut profile = serde_json::Map::new();
    let email = &detected.profile.email;
    if email.contains('@') {
        profile.insert("email".into(), serde_json::json!(email));
    }
    if let Some(name) = &detected.profile.display_name {
        profile.insert("displayName".into(), serde_json::json!(name));
    }
    if let Some(plan) = &detected.profile.plan {
        profile.insert("plan".into(), serde_json::json!(plan));
    }
    Ok(Some(serde_json::json!({
        "provider": "grok",
        "material": { "grokAuth": entry, "scope": scope },
        "profile": profile,
    })))
}

fn jwt_email(token: Option<&str>) -> Option<String> {
    let claims = jwt_claims(token?)?;
    str_field(&claims, "email").filter(|email| email.contains('@'))
}

fn email_profile(email: Option<String>) -> serde_json::Value {
    match email {
        Some(email) => serde_json::json!({ "email": email }),
        None => serde_json::json!({}),
    }
}

fn hermes_nous_capture(home: &Path) -> Result<Option<serde_json::Value>, String> {
    let Some(auth) = read_json(&home.join("auth.json")) else {
        return Ok(None);
    };
    let record = &auth["providers"]["nous"];
    if str_field(record, "access_token").is_none() || str_field(record, "refresh_token").is_none()
    {
        return Ok(None);
    }
    let email = jwt_email(record["access_token"].as_str());
    Ok(Some(serde_json::json!({
        "provider": "nous",
        "material": { "nousAuth": record },
        "profile": email_profile(email),
    })))
}

fn hermes_xai_capture(home: &Path) -> Result<Option<serde_json::Value>, String> {
    let Some(auth) = read_json(&home.join("auth.json")) else {
        return Ok(None);
    };
    let record = &auth["providers"]["xai-oauth"];
    let tokens = &record["tokens"];
    if str_field(tokens, "access_token").is_none() || str_field(tokens, "refresh_token").is_none()
    {
        return Ok(None);
    }
    let email = jwt_email(tokens["id_token"].as_str())
        .or_else(|| jwt_email(tokens["access_token"].as_str()));
    Ok(Some(serde_json::json!({
        "provider": "xai-oauth",
        "material": { "xaiOauth": record },
        "profile": email_profile(email),
    })))
}

fn antigravity_capture(home: &Path) -> Result<Option<serde_json::Value>, String> {
    if let Some(blob) = read_json(&zeron_harness::acp::antigravity_oauth_token_file(home))
        && is_unified_antigravity_token(&blob)
    {
        return Ok(Some(serde_json::json!({
            "provider": "antigravity",
            "material": { "antigravityToken": blob },
        })));
    }
    let Some(blob) = read_json(&zeron_harness::acp::antigravity_token_file(home)) else {
        return Ok(None);
    };
    if str_field(&blob, "refresh_token").is_none() || str_field(&blob, "client_id").is_none() {
        return Ok(None);
    }
    Ok(Some(serde_json::json!({
        "provider": "antigravity",
        "material": { "antigravityToken": blob },
    })))
}

pub(crate) fn muse_capture(file: &Path) -> Option<serde_json::Value> {
    let auth = read_json(file)?;
    let login = muse_login_record(&auth)?;
    let mut profile = serde_json::Map::new();
    if let Some(email) = str_field(login, "user_email").filter(|e| e.contains('@')) {
        profile.insert("email".into(), serde_json::json!(email));
    }
    if let Some(name) = str_field(login, "user_full_name") {
        profile.insert("displayName".into(), serde_json::json!(name));
    }
    Some(serde_json::json!({
        "provider": "muse",
        "material": { "museAuth": auth },
        "profile": profile,
    }))
}

fn muse_login_record(auth: &serde_json::Value) -> Option<&serde_json::Value> {
    let meta = &auth["providers"]["meta"];
    if str_field(meta, "access_token").is_some() {
        return Some(meta);
    }
    fn find(value: &serde_json::Value, depth: usize) -> Option<&serde_json::Value> {
        let map = value.as_object()?;
        if map
            .get("access_token")
            .and_then(|v| v.as_str())
            .is_some_and(|t| !t.is_empty())
        {
            return Some(value);
        }
        if depth == 0 {
            return None;
        }
        map.values().find_map(|v| find(v, depth - 1))
    }
    find(auth, 3)
}

struct KillOnDrop(Arc<Mutex<Option<zeron_harness::process::Child>>>);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(child) = lock(&self.0).as_mut() {
            let _ = child.start_kill();
        }
    }
}

enum SignInHome {
    Shredded,
    Kept(HarnessId, ShredOnDrop, CatalogPublisher),
}

impl SignInHome {
    fn keep(harness: HarnessId, shred: ShredOnDrop, catalog: Option<CatalogPublisher>) -> Self {
        match catalog.filter(|_| crate::sign_in_catalog::discovers_at_sign_in(harness)) {
            Some(catalog) => Self::Kept(harness, shred, catalog),
            None => Self::Shredded,
        }
    }

    fn after_upload(self, outcome: &Result<(), String>) {
        if let (Self::Kept(harness, shred, catalog), Ok(())) = (self, outcome) {
            let env = crate::sign_in_catalog::home_env(harness, &shred.0);
            crate::sign_in_catalog::discover_then_publish(harness, env, shred, Some(catalog));
        }
    }
}

struct ShredOnDrop(PathBuf);

impl Drop for ShredOnDrop {
    fn drop(&mut self) {
        shred_dir(&self.0);
    }
}

struct PasteHomeGuard(Option<PathBuf>);

impl PasteHomeGuard {
    fn path(&self) -> &Path {
        self.0.as_deref().expect("PasteHomeGuard active")
    }

    fn disarm(&mut self) -> Option<PathBuf> {
        self.0.take()
    }

    fn into_shred(mut self) -> Option<ShredOnDrop> {
        self.0.take().map(ShredOnDrop)
    }
}

impl Drop for PasteHomeGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            shred_dir(&path);
        }
    }
}

fn shred_dir(dir: &Path) {
    fn overwrite(dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                overwrite(&entry.path());
            } else if kind.is_file()
                && let Ok(mut file) = std::fs::OpenOptions::new().write(true).open(entry.path())
                && let Ok(meta) = file.metadata()
            {
                use std::io::Write;
                let zeros = [0u8; 4096];
                let mut left = meta.len();
                while left > 0 {
                    let n = left.min(zeros.len() as u64) as usize;
                    if file.write_all(&zeros[..n]).is_err() {
                        break;
                    }
                    left -= n as u64;
                }
                let _ = file.sync_all();
            }
        }
    }
    overwrite(dir);
    if let Err(error) = std::fs::remove_dir_all(dir)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(dir = %dir.display(), %error, "could not remove a sign-in home");
    }
}

async fn await_login_url(
    output: &Arc<Mutex<String>>,
    exit: &Arc<Mutex<Option<Option<i32>>>>,
    scan: fn(&str) -> Option<String>,
) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(url) = scan(&lock(output)) {
            break url;
        }
        if lock(exit).is_some() || Instant::now() > deadline {
            break String::new();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn random_url_token() -> String {
    let raw: Vec<u8> = uuid::Uuid::new_v4()
        .as_bytes()
        .iter()
        .chain(uuid::Uuid::new_v4().as_bytes())
        .copied()
        .collect();
    BASE64_URL.encode(&raw)
}

fn pkce_pair() -> (String, String) {
    let verifier = random_url_token();
    let challenge = BASE64_URL.encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

pub(crate) fn tunnel_port_allowed(port: u16, url: Option<&str>) -> bool {
    port >= 1024
        && url
            .and_then(loopback_port)
            .is_some_and(|redirect| redirect == port)
}

pub(crate) fn loopback_port(url: &str) -> Option<u16> {
    let url = reqwest::Url::parse(url).ok()?;
    let redirect = url
        .query_pairs()
        .find(|(key, _)| key == "redirect_uri")
        .map(|(_, value)| value.into_owned())?;
    let redirect = reqwest::Url::parse(&redirect).ok()?;
    let loopback = matches!(
        redirect.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]")
    );
    (redirect.scheme() == "http" && loopback)
        .then(|| redirect.port())
        .flatten()
}

async fn await_claude_callback(
    listener: &tokio::net::TcpListener,
    state: &str,
) -> (Result<String, String>, tokio::net::TcpStream) {
    await_loopback_callback(listener, "/callback", state, "Claude").await
}

async fn await_loopback_callback(
    listener: &tokio::net::TcpListener,
    path: &str,
    state: &str,
    who: &str,
) -> (Result<String, String>, tokio::net::TcpStream) {
    use tokio::io::AsyncWriteExt as _;
    loop {
        let Ok((mut socket, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let Some(target) = read_request_target(&mut socket).await else {
            continue;
        };
        let url = reqwest::Url::parse(&format!("http://localhost{target}")).ok();
        let Some(url) = url.filter(|url| url.path() == path) else {
            let _ = socket
                .write_all(http_response("404 Not Found", &[], "").as_bytes())
                .await;
            continue;
        };
        let param = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        if param("state").as_deref() != Some(state) {
            let _ = socket
                .write_all(http_response("400 Bad Request", &[], "Unknown sign-in.").as_bytes())
                .await;
            continue;
        }
        if let Some(code) = param("code").filter(|code| !code.is_empty()) {
            return (Ok(code), socket);
        }
        let reason = param("error_description")
            .or_else(|| param("error"))
            .unwrap_or_else(|| "no authorization code came back".into());
        return (Err(format!("{who} sign-in failed: {reason}")), socket);
    }
}

async fn read_request_target(socket: &mut tokio::net::TcpStream) -> Option<String> {
    use tokio::io::AsyncReadExt as _;
    let mut head = Vec::new();
    let mut chunk = [0u8; 2048];
    let read = async {
        while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16 * 1024 {
            let n = socket.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            head.extend_from_slice(&chunk[..n]);
        }
        Some(())
    };
    tokio::time::timeout(Duration::from_secs(10), read)
        .await
        .ok()??;
    let line = String::from_utf8_lossy(&head);
    let mut parts = line.lines().next()?.split_whitespace();
    (parts.next()? == "GET").then_some(())?;
    parts
        .next()
        .filter(|target| target.starts_with('/'))
        .map(str::to_string)
}

fn http_response(status: &str, headers: &[(&str, &str)], body: &str) -> String {
    let mut response = format!("HTTP/1.1 {status}\r\n");
    for (name, value) in headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    ));
    response
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn urlencode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn remove_if_exists(file: &Path) -> Result<(), EngineError> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

fn write_file_atomic(file: &Path, bytes: &[u8], secret: bool) -> Result<(), EngineError> {
    stage_file_atomic(file, bytes, secret)?
        .persist(file)
        .map_err(|e| EngineError::from(e.error))?;
    Ok(())
}

fn write_file_create_new(
    file: &Path,
    bytes: &[u8],
    secret: bool,
) -> Result<(), StoreWriteError> {
    let staged = stage_file_atomic(file, bytes, secret).map_err(StoreWriteError::Failed)?;
    #[cfg(test)]
    if let Some(hook) = lock(&BEFORE_CREATE_NEW_COMMIT).take() {
        hook();
    }
    match staged.persist_noclobber(file) {
        Ok(_) => Ok(()),
        Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(StoreWriteError::StoreChanged)
        }
        Err(err) => Err(StoreWriteError::Failed(EngineError::from(err.error))),
    }
}

fn stage_file_atomic(
    file: &Path,
    bytes: &[u8],
    secret: bool,
) -> Result<tempfile::NamedTempFile, EngineError> {
    use std::io::Write;
    let dir = file
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut tmp = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .suffix(".tmp")
        .tempfile_in(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if secret {
            0o600
        } else {
            std::fs::metadata(file)
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(0o644)
        };
        tmp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = secret;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_start_retries_format_errors_only() {
        let failed = |error: ProbeError| UsageEntry {
            error: Some(error),
            retry_at: Some(now_ms() + 60_000),
            ..Default::default()
        };
        let entries = HashMap::from([
            ("schema".to_string(), failed(ProbeError::Schema)),
            ("limited".to_string(), failed(ProbeError::RateLimited { retry_after_secs: Some(600) })),
        ]);
        let entries = retry_format_errors(entries);
        assert_eq!(entries["schema"].retry_at, None);
        assert!(entries["limited"].retry_at.is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_sign_in_home_stays_only_for_its_new_accounts_models() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = |name: &str| {
            let home = dir.path().join(name);
            std::fs::create_dir_all(&home).unwrap();
            std::fs::write(home.join("auth.json"), "{}").unwrap();
            home
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(HarnessId, Vec<String>)>();
        let publisher: CatalogPublisher = Arc::new(move |harness, models: Vec<zeron_proto::Model>| {
            let tx = tx.clone();
            Box::pin(async move {
                let _ = tx.send((harness, models.into_iter().map(|m| m.id).collect()));
            })
        });

        let plain = home("plain");
        let kept = SignInHome::keep(HarnessId::Grok, ShredOnDrop(plain.clone()), None);
        assert!(!plain.exists(), "no publisher: gone before the upload");
        kept.after_upload(&Ok(()));

        let hermes = home("hermes");
        let _kept = SignInHome::keep(HarnessId::Hermes, ShredOnDrop(hermes.clone()), Some(publisher.clone()));
        assert!(!hermes.exists(), "Hermes reaches several providers: nothing to discover");

        let failed = home("failed");
        let kept = SignInHome::keep(HarnessId::Grok, ShredOnDrop(failed.clone()), Some(publisher.clone()));
        assert!(failed.exists(), "kept through the upload");
        kept.after_upload(&Err("refused".into()));
        assert!(!failed.exists(), "a failed upload: gone, nothing discovered");

        let grok = home("grok");
        let script = dir.path().join("engine");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n[ \"$GROK_HOME\" = \"{}\" ] && [ -f \"$GROK_HOME/auth.json\" ] && echo '[{{\"id\":\"grok-4.7\",\"label\":\"Grok 4.7\"}}]'\n",
                grok.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        crate::sign_in_catalog::test_exe::set(Some(script));
        let kept = SignInHome::keep(HarnessId::Grok, ShredOnDrop(grok.clone()), Some(publisher));
        kept.after_upload(&Ok(()));
        let published = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap();
        crate::sign_in_catalog::test_exe::set(None);
        assert_eq!(published, (HarnessId::Grok, vec!["grok-4.7".to_string()]));
        assert!(!grok.exists(), "gone once discovery ended");
        assert!(rx.try_recv().is_err(), "nothing else was published");
    }
    use super::*;

    #[tokio::test]
    async fn antigravity_paste_login_single_commit_and_retry_on_upload_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        let endpoints = ProbeEndpoints {
            google_userinfo: "http://127.0.0.1:1/userinfo".into(),
            google_token: "http://127.0.0.1:1/token".into(),
            allow_slot_refresh: false,
            ..ProbeEndpoints::default()
        };
        let accounts = AgentAccounts::with_endpoints(config, endpoints, Default::default());

        let paste_home = dir.path().join("paste-home");
        let oauth_file = zeron_harness::acp::antigravity_oauth_token_file(&paste_home);
        std::fs::create_dir_all(oauth_file.parent().unwrap()).unwrap();
        std::fs::write(
            &oauth_file,
            serde_json::json!({
                "token": {
                    "access_token": "ya29.paste",
                    "token_type": "Bearer",
                    "refresh_token": "1//paste-rt",
                    "expiry": "2099-01-01T00:00:00Z"
                },
                "auth_method": "consumer"
            })
            .to_string(),
        )
        .unwrap();

        let attempts = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let attempts_cb = attempts.clone();
        let entered_cb = entered.clone();
        let release_cb = release.clone();
        let capture: CaptureSink = Arc::new(move |_upload| {
            let attempts = attempts_cb.clone();
            let entered = entered_cb.clone();
            let release = release_cb.clone();
            Box::pin(async move {
                let n = attempts.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    entered.notify_one();
                    release.notified().await;
                    return Err("vault temporarily unavailable".into());
                }
                Ok(())
            })
        });

        let login_id = "paste-single-commit";
        lock(&accounts.inner.flows).insert(
            login_id.into(),
            LoginFlow::AntigravityPaste {
                state: AntigravityPasteState::Ready {
                    login: Arc::new(tokio::sync::Mutex::new(None)),
                    home: paste_home.clone(),
                    capture: Some(capture),
                    catalog: None,
                },
                started_at: Instant::now(),
            },
        );

        let accounts_1 = accounts.clone();
        let first = tokio::spawn(async move { accounts_1.complete_login(login_id, "code-1").await });
        entered.notified().await;

        // While the first commit is in flight, a second complete_login gets a non-terminal
        // busy error instead of a terminal "expired" error.
        let second_err = accounts
            .complete_login(login_id, "code-1")
            .await
            .expect_err("overlapping commit must be rejected");
        assert!(
            second_err.to_string().contains("already finishing")
                && !second_err.to_string().contains("expired"),
            "overlapping commit must return non-terminal busy error: {second_err}"
        );

        // Release first commit to fail upload -> flow returns to retryable state.
        release.notify_one();
        let first_err = first.await.unwrap().expect_err("first upload failed");
        assert!(first_err.to_string().contains("temporarily unavailable"), "{first_err}");
        assert!(paste_home.exists(), "captured home kept for upload retry");

        // Retry succeeds once, shreds home, and removes flow.
        accounts
            .complete_login(login_id, "code-1")
            .await
            .expect("retry upload succeeds");
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert!(!paste_home.exists(), "home shredded after successful commit");
        assert!(lock(&accounts.inner.flows).get(login_id).is_none());
    }

    #[tokio::test]
    async fn antigravity_paste_cancel_during_blocked_upload_does_not_restore_flow() {
        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        let accounts = AgentAccounts::new(config);

        let paste_home = dir.path().join("paste-home-cancel");
        let oauth_file = zeron_harness::acp::antigravity_oauth_token_file(&paste_home);
        std::fs::create_dir_all(oauth_file.parent().unwrap()).unwrap();
        std::fs::write(
            &oauth_file,
            serde_json::json!({
                "token": {
                    "access_token": "ya29.cancel-test",
                    "token_type": "Bearer",
                    "refresh_token": "1//cancel-rt",
                    "expiry": "2099-01-01T00:00:00Z"
                },
                "auth_method": "consumer"
            })
            .to_string(),
        )
        .unwrap();

        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let entered_c = entered.clone();
        let release_c = release.clone();
        let capture: CaptureSink = Arc::new(move |_upload| {
            let entered = entered_c.clone();
            let release = release_c.clone();
            Box::pin(async move {
                entered.notify_one();
                release.notified().await;
                Err("vault temporarily unavailable".into())
            })
        });

        let login_id = "paste-cancel-inflight";
        lock(&accounts.inner.flows).insert(
            login_id.into(),
            LoginFlow::AntigravityPaste {
                state: AntigravityPasteState::Ready {
                    login: Arc::new(tokio::sync::Mutex::new(None)),
                    home: paste_home.clone(),
                    capture: Some(capture),
                    catalog: None,
                },
                started_at: Instant::now(),
            },
        );

        let accounts_1 = accounts.clone();
        let in_flight =
            tokio::spawn(async move { accounts_1.complete_login(login_id, "code-1").await });
        entered.notified().await;

        // Cancel while capture upload is blocked.
        accounts.cancel_login(login_id);
        assert!(lock(&accounts.inner.flows).get(login_id).is_none());

        // Release capture with a transient failure: flow MUST NOT be restored and home MUST be shredded.
        release.notify_one();
        let err = in_flight.await.unwrap().expect_err("cancelled commit errors");
        assert!(err.to_string().contains("cancelled"), "{err}");
        assert!(
            lock(&accounts.inner.flows).get(login_id).is_none(),
            "cancelled paste login must not be re-inserted on upload failure"
        );
        assert!(
            !paste_home.exists(),
            "captured OAuth home must be shredded when cancelled during upload"
        );
    }

    #[tokio::test]
    async fn antigravity_legacy_refresh_is_preserved_across_rediscovery_until_new_login() {
        let dir = tempfile::tempdir().unwrap();
        let agy_home = dir.path().join("agy-home");
        let legacy_file = agy_home.join("antigravity-acp").join("acp_token.json");
        std::fs::create_dir_all(legacy_file.parent().unwrap()).unwrap();
        let original_live = serde_json::json!({
            "token": "ya29.expired",
            "refresh_token": "1//orig-rt",
            "client_id": "cid",
            "client_secret": "csec",
            "expiry": "2020-01-01T00:00:00"
        });
        std::fs::write(&legacy_file, original_live.to_string()).unwrap();

        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.antigravity_home = Some(agy_home.clone());
        let accounts = AgentAccounts::new(config);

        // 1. Initial discovery snapshots original_live into the slot.
        let initial_detected =
            antigravity_file_login(&original_live, Some("alice@example.com".into())).unwrap();
        accounts
            .snapshot_detected(HarnessId::Antigravity, &initial_detected)
            .unwrap();
        let slot_id = slot_id_for(HarnessId::Antigravity, &initial_detected.account_key);
        let mut slot = accounts
            .read_slot(HarnessId::Antigravity, &slot_id)
            .expect("slot saved");

        // 2. Simulate slot-only quota refresh that updates access token, expiry, and rotates refresh_token.
        slot.source_fingerprint = slot
            .source_fingerprint
            .clone()
            .or_else(|| Some(antigravity_credential_fingerprint(&slot.credentials)));
        slot.credentials = serde_json::json!({
            "token": "ya29.refreshed",
            "refresh_token": "1//rotated-rt",
            "client_id": "cid",
            "client_secret": "csec",
            "expiry": "2099-01-01T00:00:00"
        });
        accounts.write_slot(&slot).unwrap();

        // 3. Ordinary rediscovery of the unchanged live file must preserve refreshed credentials.
        let redetected =
            antigravity_file_login(&original_live, Some("alice@example.com".into())).unwrap();
        accounts
            .snapshot_detected(HarnessId::Antigravity, &redetected)
            .unwrap();
        let after_list = accounts
            .read_slot(HarnessId::Antigravity, &slot_id)
            .expect("slot still present");
        assert_eq!(
            antigravity_access_token(&after_list.credentials).as_deref(),
            Some("ya29.refreshed"),
            "unchanged live file must not overwrite refreshed access token"
        );
        assert_eq!(
            antigravity_refresh_token(&after_list.credentials).as_deref(),
            Some("1//rotated-rt"),
            "unchanged live file must not discard rotated refresh token"
        );

        // 4. A genuinely new live sign-in replaces the slot.
        let new_live = serde_json::json!({
            "token": "ya29.brand-new",
            "refresh_token": "1//brand-new-rt",
            "client_id": "cid",
            "client_secret": "csec",
            "expiry": "2099-06-01T00:00:00"
        });
        let new_detected =
            antigravity_file_login(&new_live, Some("alice@example.com".into())).unwrap();
        accounts
            .snapshot_detected(HarnessId::Antigravity, &new_detected)
            .unwrap();
        let replaced = accounts
            .read_slot(HarnessId::Antigravity, &slot_id)
            .expect("slot replaced");
        assert_eq!(
            antigravity_access_token(&replaced.credentials).as_deref(),
            Some("ya29.brand-new")
        );
        assert_eq!(
            antigravity_refresh_token(&replaced.credentials).as_deref(),
            Some("1//brand-new-rt")
        );
    }

    #[test]
    fn antigravity_slot_migration_reconciles_legacy_hash_keys() {
        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        let accounts = AgentAccounts::new(config);
        let token = serde_json::json!({
            "token": {
                "access_token": "ya29.old",
                "token_type": "Bearer",
                "refresh_token": "1//same-rt",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let legacy_key = format!(
            "google:{}",
            &crate::repos::hex(&Sha256::digest(b"1//same-rt"))[..16]
        );
        let legacy_id = slot_id_for(HarnessId::Antigravity, &legacy_key);
        accounts
            .write_slot(&Slot {
                id: legacy_id.clone(),
                harness: HarnessId::Antigravity,
                account_key: legacy_key,
                profile: SlotProfile {
                    email: "Alice@Example.com".into(),
                    display_name: None,
                    organization: None,
                    plan: None,
                    auth_kind: AgentAuthKind::Oauth,
                },
                credentials: token.clone(),
                claude_config: None,
                saved_at: 1000,
                created_at: Some(500),
                store_key: None,
                credentials_verified: false,
                source_fingerprint: None,
                user_id: None,
            })
            .unwrap();

        accounts.migrate_antigravity_slot_keys().unwrap();
        let slots = accounts.read_slots(HarnessId::Antigravity);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].account_key, "google:alice@example.com");
        assert_eq!(slots[0].created_at, Some(500));

        // Also reconcile when an older slot lacked an email and is later re-detected with email.
        let unlabelled_key = format!(
            "google:{}",
            &crate::repos::hex(&Sha256::digest(b"1//other-rt"))[..16]
        );
        let unlabelled_id = slot_id_for(HarnessId::Antigravity, &unlabelled_key);
        let token2 = serde_json::json!({
            "token": {
                "access_token": "ya29.two",
                "token_type": "Bearer",
                "refresh_token": "1//other-rt",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        accounts
            .write_slot(&Slot {
                id: unlabelled_id,
                harness: HarnessId::Antigravity,
                account_key: unlabelled_key,
                profile: SlotProfile {
                    email: "Google account".into(),
                    display_name: None,
                    organization: None,
                    plan: None,
                    auth_kind: AgentAuthKind::Oauth,
                },
                credentials: token2.clone(),
                claude_config: None,
                saved_at: 2000,
                created_at: Some(1500),
                store_key: None,
                credentials_verified: false,
                source_fingerprint: None,
                user_id: None,
            })
            .unwrap();
        let detected = antigravity_file_login(&token2, Some("bob@example.com".into())).unwrap();
        accounts
            .snapshot_detected(HarnessId::Antigravity, &detected)
            .unwrap();
        let slots = accounts.read_slots(HarnessId::Antigravity);
        assert_eq!(slots.len(), 2);
        let bob = slots
            .iter()
            .find(|s| s.account_key == "google:bob@example.com")
            .expect("bob migrated");
        assert_eq!(bob.created_at, Some(1500));
    }

    #[tokio::test]
    async fn antigravity_forget_signs_out_an_email_keyed_file_login() {
        let dir = tempfile::tempdir().unwrap();
        let agy_home = dir.path().join("agy-home");
        let oauth_file = zeron_harness::acp::antigravity_oauth_token_file(&agy_home);
        std::fs::create_dir_all(oauth_file.parent().unwrap()).unwrap();
        std::fs::write(
            &oauth_file,
            serde_json::json!({
                "token": {
                    "access_token": "ya29.email-keyed",
                    "token_type": "Bearer",
                    "refresh_token": "1//email-keyed-rt",
                    "expiry": "2099-01-01T00:00:00Z"
                },
                "auth_method": "consumer"
            })
            .to_string(),
        )
        .unwrap();
        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.antigravity_home = Some(agy_home);
        let accounts = AgentAccounts::new(config);
        let fp = format!(
            "antigravity:{}",
            crate::repos::hex(&Sha256::digest(b"1//email-keyed-rt"))
        );
        lock(&accounts.inner.identities).insert(
            fp.clone(),
            IdentityLookup::Known(
                fp,
                SlotProfile {
                    email: "Alice@Example.com".into(),
                    display_name: None,
                    organization: None,
                    plan: None,
                    auth_kind: AgentAuthKind::Oauth,
                },
                None,
            ),
        );

        let id = slot_id_for(HarnessId::Antigravity, "google:alice@example.com");
        let snapshot = accounts.list_locked(false).await.unwrap();
        assert!(
            snapshot
                .accounts
                .iter()
                .any(|row| row.harness == HarnessId::Antigravity && row.id == id && row.active),
            "{:?}",
            snapshot.accounts
        );

        let after = accounts
            .forget(HarnessId::Antigravity, &id)
            .await
            .expect("forgetting an email-keyed file login succeeds");
        assert!(!oauth_file.exists());
        assert!(
            !after
                .accounts
                .iter()
                .any(|row| row.harness == HarnessId::Antigravity && row.id == id)
        );
    }

    #[tokio::test]
    async fn antigravity_local_paste_cancel_while_waiting_for_ops_lock_prevents_save() {
        let dir = tempfile::tempdir().unwrap();
        let agy_home = dir.path().join("agy-home");
        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.antigravity_home = Some(agy_home);
        let accounts = AgentAccounts::new(config);

        let paste_home = dir.path().join("paste-local-ops-wait");
        let oauth_file = zeron_harness::acp::antigravity_oauth_token_file(&paste_home);
        std::fs::create_dir_all(oauth_file.parent().unwrap()).unwrap();
        std::fs::write(
            &oauth_file,
            serde_json::json!({
                "token": {
                    "access_token": "ya29.local-cancel",
                    "token_type": "Bearer",
                    "refresh_token": "1//local-cancel-rt",
                    "expiry": "2099-01-01T00:00:00Z"
                },
                "auth_method": "consumer"
            })
            .to_string(),
        )
        .unwrap();

        // Pre-seed identity cache so antigravity_email resolves offline immediately.
        let fp = format!(
            "antigravity:{}",
            crate::repos::hex(&Sha256::digest(b"1//local-cancel-rt"))
        );
        lock(&accounts.inner.identities).insert(
            fp.clone(),
            IdentityLookup::Known(
                fp,
                SlotProfile {
                    email: "cancel-me@example.com".into(),
                    display_name: None,
                    organization: None,
                    plan: None,
                    auth_kind: AgentAuthKind::Oauth,
                },
                None,
            ),
        );

        let login_id = "paste-local-ops-cancel";
        lock(&accounts.inner.flows).insert(
            login_id.into(),
            LoginFlow::AntigravityPaste {
                state: AntigravityPasteState::Ready {
                    login: Arc::new(tokio::sync::Mutex::new(None)),
                    home: paste_home.clone(),
                    capture: None,
                    catalog: None,
                },
                started_at: Instant::now(),
            },
        );

        // Hold ops lock so complete_login blocks right before committing the local save.
        let ops_guard = accounts.inner.ops.lock().await;
        let accounts_1 = accounts.clone();
        let task = tokio::spawn(async move { accounts_1.complete_login(login_id, "code-1").await });

        // Wait until complete_login has captured the token and dropped paste_home,
        // meaning it has reached `self.inner.ops.lock().await`.
        for _ in 0..200 {
            if !paste_home.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            !paste_home.exists(),
            "complete_login should have progressed past capture to ops lock wait"
        );
        // Yield once so the task polls ops.lock().await.
        tokio::task::yield_now().await;

        // Flow must STILL be registered as Committing so cancel_login can cancel it.
        assert!(
            matches!(
                lock(&accounts.inner.flows).get(login_id),
                Some(LoginFlow::AntigravityPaste {
                    state: AntigravityPasteState::Committing { .. },
                    ..
                })
            ),
            "committing local paste flow must remain registered while waiting for ops lock"
        );

        // Cancel while blocked on ops lock, then release ops lock.
        accounts.cancel_login(login_id);
        drop(ops_guard);

        let err = task
            .await
            .unwrap()
            .expect_err("cancelled local paste login must fail");
        assert!(err.to_string().contains("cancelled"), "{err}");
        assert!(
            accounts.read_slots(HarnessId::Antigravity).is_empty(),
            "cancelled local paste login must not save credentials"
        );
    }

    #[test]
    fn antigravity_slot_migration_preserves_working_slot_on_email_collision() {
        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        let accounts = AgentAccounts::new(config);

        let profile = |email: &str| SlotProfile {
            email: email.into(),
            display_name: None,
            organization: None,
            plan: None,
            auth_kind: AgentAuthKind::Oauth,
        };

        // 1. Unusable / older slot with alphabetically earlier ID encountered before working slot.
        let unusable = serde_json::json!({
            "token": "ya29.dead",
            "refresh_token": "",
            "client_id": "cid",
            "expiry": "2020-01-01T00:00:00"
        });
        let working = serde_json::json!({
            "token": {
                "access_token": "ya29.working",
                "token_type": "Bearer",
                "refresh_token": "1//working-rt",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        accounts
            .write_slot(&Slot {
                id: "0000-unusable".into(),
                harness: HarnessId::Antigravity,
                account_key: "google:deadbeef00000001".into(),
                profile: profile("alice@example.com"),
                credentials: unusable,
                claude_config: None,
                saved_at: 1000,
                created_at: Some(400),
                store_key: None,
                credentials_verified: false,
                source_fingerprint: None,
                user_id: None,
            })
            .unwrap();
        accounts
            .write_slot(&Slot {
                id: "zzzz-working".into(),
                harness: HarnessId::Antigravity,
                account_key: "google:deadbeef00000002".into(),
                profile: profile("Alice@Example.com"),
                credentials: working,
                claude_config: None,
                saved_at: 2000,
                created_at: Some(900),
                store_key: None,
                credentials_verified: false,
                source_fingerprint: Some("fp-working".into()),
                user_id: None,
            })
            .unwrap();

        accounts.migrate_antigravity_slot_keys().unwrap();
        let alice_slots: Vec<Slot> = accounts
            .read_slots(HarnessId::Antigravity)
            .into_iter()
            .filter(|s| s.profile.email.eq_ignore_ascii_case("alice@example.com"))
            .collect();
        assert_eq!(alice_slots.len(), 1);
        assert_eq!(alice_slots[0].account_key, "google:alice@example.com");
        assert_eq!(
            antigravity_refresh_token(&alice_slots[0].credentials).as_deref(),
            Some("1//working-rt"),
            "working credential must win over older/unusable colliding legacy slot"
        );
        assert_eq!(alice_slots[0].created_at, Some(400));

        // 2. When two colliding legacy slots have different refresh tokens and identical
        // usability/freshness metadata, retain the tied alternate rather than deleting it.
        let tie_a = serde_json::json!({
            "token": {
                "access_token": "ya29.tie-a",
                "token_type": "Bearer",
                "refresh_token": "1//tie-rt-a",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let tie_b = serde_json::json!({
            "token": {
                "access_token": "ya29.tie-b",
                "token_type": "Bearer",
                "refresh_token": "1//tie-rt-b",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        accounts
            .write_slot(&Slot {
                id: "tie-legacy-1".into(),
                harness: HarnessId::Antigravity,
                account_key: "google:1111111111111111".into(),
                profile: profile("bob@example.com"),
                credentials: tie_a,
                claude_config: None,
                saved_at: 3000,
                created_at: Some(3000),
                store_key: None,
                credentials_verified: false,
                source_fingerprint: None,
                user_id: None,
            })
            .unwrap();
        accounts
            .write_slot(&Slot {
                id: "tie-legacy-2".into(),
                harness: HarnessId::Antigravity,
                account_key: "google:2222222222222222".into(),
                profile: profile("bob@example.com"),
                credentials: tie_b,
                claude_config: None,
                saved_at: 3000,
                created_at: Some(3000),
                store_key: None,
                credentials_verified: false,
                source_fingerprint: None,
                user_id: None,
            })
            .unwrap();

        accounts.migrate_antigravity_slot_keys().unwrap();
        accounts.migrate_antigravity_slot_keys().unwrap();
        let bob_slots: Vec<Slot> = accounts
            .read_slots(HarnessId::Antigravity)
            .into_iter()
            .filter(|s| s.profile.email.eq_ignore_ascii_case("bob@example.com"))
            .collect();
        assert_eq!(
            bob_slots.len(),
            2,
            "tied colliding legacy slots with distinct refresh tokens must retain the alternate"
        );
        let mut rts: Vec<String> = bob_slots
            .iter()
            .filter_map(|s| antigravity_refresh_token(&s.credentials))
            .collect();
        rts.sort();
        assert_eq!(rts, vec!["1//tie-rt-a", "1//tie-rt-b"]);
    }

    #[tokio::test]
    async fn antigravity_rediscovery_matches_saved_slot_by_fingerprint_when_email_lookup_fails() {
        let dir = tempfile::tempdir().unwrap();
        let agy_home = dir.path().join("agy-home");
        let legacy_file = agy_home.join("antigravity-acp").join("acp_token.json");
        std::fs::create_dir_all(legacy_file.parent().unwrap()).unwrap();
        let original_live = serde_json::json!({
            "token": "ya29.expired",
            "refresh_token": "1//stale-rt",
            "client_id": "cid",
            "client_secret": "csec",
            "expiry": "2020-01-01T00:00:00"
        });
        std::fs::write(&legacy_file, original_live.to_string()).unwrap();

        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.antigravity_home = Some(agy_home);
        let accounts = AgentAccounts::new(config);

        // Pre-seed identity lookup as Failed so google_userinfo is unavailable offline.
        let id_fp = format!(
            "antigravity:{}",
            crate::repos::hex(&Sha256::digest(b"1//stale-rt"))
        );
        lock(&accounts.inner.identities).insert(id_fp, IdentityLookup::Failed(Instant::now()));

        // Existing saved slot has a rotated refresh token and records the live file's source_fingerprint.
        let email_key = "google:alice@example.com".to_string();
        let slot_id = slot_id_for(HarnessId::Antigravity, &email_key);
        accounts
            .write_slot(&Slot {
                id: slot_id.clone(),
                harness: HarnessId::Antigravity,
                account_key: email_key.clone(),
                profile: SlotProfile {
                    email: "alice@example.com".into(),
                    display_name: None,
                    organization: None,
                    plan: None,
                    auth_kind: AgentAuthKind::Oauth,
                },
                credentials: serde_json::json!({
                    "token": "ya29.rotated",
                    "refresh_token": "1//rotated-rt",
                    "client_id": "cid",
                    "client_secret": "csec",
                    "expiry": "2099-01-01T00:00:00"
                }),
                claude_config: None,
                saved_at: 2000,
                created_at: Some(1000),
                store_key: None,
                credentials_verified: false,
                source_fingerprint: Some(antigravity_credential_fingerprint(&original_live)),
                user_id: None,
            })
            .unwrap();

        let snapshot = accounts.list(false).await.unwrap();
        let saved = accounts.read_slots(HarnessId::Antigravity);
        assert_eq!(
            saved.len(),
            1,
            "rediscovery must not create a duplicate slot when email lookup fails"
        );
        assert_eq!(saved[0].account_key, email_key);
        assert_eq!(
            antigravity_refresh_token(&saved[0].credentials).as_deref(),
            Some("1//rotated-rt"),
            "saved rotated refresh token must be preserved"
        );

        let agy_accounts: Vec<_> = snapshot
            .accounts
            .iter()
            .filter(|a| a.harness == HarnessId::Antigravity)
            .collect();
        assert_eq!(agy_accounts.len(), 1);
        assert_eq!(agy_accounts[0].email.as_deref(), Some("alice@example.com"));
        assert!(
            agy_accounts[0].active,
            "saved rotated slot must remain active when matched by source_fingerprint"
        );
    }

    #[tokio::test]
    async fn antigravity_list_preserves_distinct_fallback_refresh_token_across_migration_and_rediscovery() {
        let dir = tempfile::tempdir().unwrap();
        let agy_home = dir.path().join("agy-home");
        let oauth_file = zeron_harness::acp::antigravity_oauth_token_file(&agy_home);
        std::fs::create_dir_all(oauth_file.parent().unwrap()).unwrap();

        let token_a = serde_json::json!({
            "token": {
                "access_token": "ya29.tie-a",
                "token_type": "Bearer",
                "refresh_token": "1//tie-rt-a",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let token_b = serde_json::json!({
            "token": {
                "access_token": "ya29.tie-b",
                "token_type": "Bearer",
                "refresh_token": "1//tie-rt-b",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let unusable = serde_json::json!({
            "token": "ya29.dead",
            "refresh_token": "",
            "client_id": "cid",
            "expiry": "2020-01-01T00:00:00"
        });
        std::fs::write(&oauth_file, token_a.to_string()).unwrap();

        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.antigravity_home = Some(agy_home);
        let accounts = AgentAccounts::new(config);

        // Pre-seed identity cache so live-file rediscovery resolves `bob@example.com` offline.
        for rt in ["1//tie-rt-a", "1//tie-rt-b"] {
            let id_fp = format!("antigravity:{}", crate::repos::hex(&Sha256::digest(rt.as_bytes())));
            lock(&accounts.inner.identities).insert(
                id_fp.clone(),
                IdentityLookup::Known(
                    id_fp,
                    SlotProfile {
                        email: "bob@example.com".into(),
                        display_name: None,
                        organization: None,
                        plan: None,
                        auth_kind: AgentAuthKind::Oauth,
                    },
                    None,
                ),
            );
        }

        let profile = SlotProfile {
            email: "bob@example.com".into(),
            display_name: None,
            organization: None,
            plan: None,
            auth_kind: AgentAuthKind::Oauth,
        };
        accounts
            .write_slot(&Slot {
                id: "tie-legacy-a".into(),
                harness: HarnessId::Antigravity,
                account_key: "google:aaaa111111111111".into(),
                profile: profile.clone(),
                credentials: token_a.clone(),
                claude_config: None,
                saved_at: 3000,
                created_at: Some(3000),
                store_key: None,
                credentials_verified: false,
                source_fingerprint: None,
                user_id: None,
            })
            .unwrap();
        accounts
            .write_slot(&Slot {
                id: "tie-legacy-b".into(),
                harness: HarnessId::Antigravity,
                account_key: "google:bbbb222222222222".into(),
                profile: profile.clone(),
                credentials: token_b.clone(),
                claude_config: None,
                saved_at: 2500,
                created_at: Some(2500),
                store_key: None,
                credentials_verified: false,
                source_fingerprint: None,
                user_id: None,
            })
            .unwrap();
        accounts
            .write_slot(&Slot {
                id: "dead-legacy-c".into(),
                harness: HarnessId::Antigravity,
                account_key: "google:cccc333333333333".into(),
                profile,
                credentials: unusable,
                claude_config: None,
                saved_at: 1000,
                created_at: Some(1000),
                store_key: None,
                credentials_verified: false,
                source_fingerprint: None,
                user_id: None,
            })
            .unwrap();

        // Full account-list path runs migration AND live-file snapshotting together.
        let _ = accounts.list(false).await.unwrap();
        let saved = accounts.read_slots(HarnessId::Antigravity);
        let mut rts: Vec<String> = saved
            .iter()
            .filter_map(|s| antigravity_refresh_token(&s.credentials))
            .collect();
        rts.sort();
        assert_eq!(
            rts,
            vec!["1//tie-rt-a", "1//tie-rt-b"],
            "distinct usable fallback refresh token must survive full list() rediscovery, while unusable slot is removed"
        );

        // Even when the live file holds the retained alternate token, rediscovery must
        // preserve the displaced canonical token as a fallback instead of overwriting it.
        std::fs::write(&oauth_file, token_b.to_string()).unwrap();
        let _ = accounts.list(false).await.unwrap();
        let saved_after_swap = accounts.read_slots(HarnessId::Antigravity);
        let mut rts_after_swap: Vec<String> = saved_after_swap
            .iter()
            .filter_map(|s| antigravity_refresh_token(&s.credentials))
            .collect();
        rts_after_swap.sort();
        assert_eq!(
            rts_after_swap,
            vec!["1//tie-rt-a", "1//tie-rt-b"],
            "rediscovering the alternate refresh token must preserve the displaced canonical token"
        );
    }

    #[tokio::test]
    async fn antigravity_rediscovery_picks_up_legacy_project_id_and_client_config_changes() {
        let dir = tempfile::tempdir().unwrap();
        let agy_home = dir.path().join("agy-home");
        let legacy_file = agy_home.join("antigravity-acp").join("acp_token.json");
        std::fs::create_dir_all(legacy_file.parent().unwrap()).unwrap();

        let initial_live = serde_json::json!({
            "token": "ya29.live",
            "refresh_token": "1//cfg-rt",
            "client_id": "cid-old",
            "client_secret": "csec-old",
            "project_id": "proj-old",
            "expiry": "2020-01-01T00:00:00"
        });
        std::fs::write(&legacy_file, initial_live.to_string()).unwrap();

        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.antigravity_home = Some(agy_home);
        let accounts = AgentAccounts::new(config);

        let id_fp = format!(
            "antigravity:{}",
            crate::repos::hex(&Sha256::digest(b"1//cfg-rt"))
        );
        lock(&accounts.inner.identities).insert(
            id_fp.clone(),
            IdentityLookup::Known(
                id_fp,
                SlotProfile {
                    email: "cfg@example.com".into(),
                    display_name: None,
                    organization: None,
                    plan: None,
                    auth_kind: AgentAuthKind::Oauth,
                },
                None,
            ),
        );

        let _ = accounts.list(false).await.unwrap();
        let slot_id = slot_id_for(HarnessId::Antigravity, "google:cfg@example.com");
        let saved = accounts.read_slot(HarnessId::Antigravity, &slot_id).unwrap();
        assert_eq!(str_field(&saved.credentials, "project_id").as_deref(), Some("proj-old"));

        // 1. Live file changes ONLY `project_id` -> rediscovery updates saved project_id.
        let updated_project = serde_json::json!({
            "token": "ya29.live",
            "refresh_token": "1//cfg-rt",
            "client_id": "cid-old",
            "client_secret": "csec-old",
            "project_id": "proj-new",
            "expiry": "2020-01-01T00:00:00"
        });
        std::fs::write(&legacy_file, updated_project.to_string()).unwrap();
        let _ = accounts.list(false).await.unwrap();
        let after_proj = accounts.read_slot(HarnessId::Antigravity, &slot_id).unwrap();
        assert_eq!(
            str_field(&after_proj.credentials, "project_id").as_deref(),
            Some("proj-new"),
            "project_id-only edit must not be hidden by source_fingerprint"
        );

        // 2. Saved slot is refreshed with a newer access token & expiry, then live file updates
        // `project_id` and `client_secret` while keeping the older live expiry -> rediscovery
        // preserves the refreshed token AND merges the new legacy OAuth configuration.
        let mut refreshed_slot = after_proj;
        refreshed_slot.credentials = serde_json::json!({
            "token": "ya29.refreshed-newer",
            "refresh_token": "1//cfg-rt",
            "client_id": "cid-old",
            "client_secret": "csec-old",
            "project_id": "proj-new",
            "expiry": "2099-01-01T00:00:00"
        });
        accounts.write_slot(&refreshed_slot).unwrap();

        let updated_cfg = serde_json::json!({
            "token": "ya29.live",
            "refresh_token": "1//cfg-rt",
            "client_id": "cid-new",
            "client_secret": "csec-new",
            "project_id": "proj-v3",
            "expiry": "2020-01-01T00:00:00"
        });
        std::fs::write(&legacy_file, updated_cfg.to_string()).unwrap();
        let _ = accounts.list(false).await.unwrap();
        let merged = accounts.read_slot(HarnessId::Antigravity, &slot_id).unwrap();
        assert_eq!(
            antigravity_access_token(&merged.credentials).as_deref(),
            Some("ya29.refreshed-newer"),
            "fresher saved access token must be preserved"
        );
        assert_eq!(str_field(&merged.credentials, "project_id").as_deref(), Some("proj-v3"));
        assert_eq!(str_field(&merged.credentials, "client_id").as_deref(), Some("cid-new"));
        assert_eq!(str_field(&merged.credentials, "client_secret").as_deref(), Some("csec-new"));
    }

    #[tokio::test]
    async fn antigravity_cloud_paste_cancel_before_upload_prevents_capture_dispatch() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let entered_userinfo = Arc::new(tokio::sync::Notify::new());
        let release_userinfo = Arc::new(tokio::sync::Notify::new());
        let entered_c = entered_userinfo.clone();
        let release_c = release_userinfo.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                entered_c.notify_one();
                release_c.notified().await;
                let body = r#"{"email":"cloud@example.com"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        let endpoints = ProbeEndpoints {
            google_userinfo: format!("http://{addr}/userinfo"),
            ..Default::default()
        };
        let accounts = AgentAccounts::with_endpoints(config, endpoints, Default::default());

        let paste_home = dir.path().join("paste-cloud-cancel-before-upload");
        let oauth_file = zeron_harness::acp::antigravity_oauth_token_file(&paste_home);
        std::fs::create_dir_all(oauth_file.parent().unwrap()).unwrap();
        std::fs::write(
            &oauth_file,
            serde_json::json!({
                "token": {
                    "access_token": "ya29.cloud-cancel",
                    "token_type": "Bearer",
                    "refresh_token": "1//cloud-cancel-rt",
                    "expiry": "2099-01-01T00:00:00Z"
                },
                "auth_method": "consumer"
            })
            .to_string(),
        )
        .unwrap();

        let uploads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let uploads_c = uploads.clone();
        let capture: CaptureSink = Arc::new(move |_upload| {
            uploads_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async move { Ok(()) })
        });

        let login_id = "paste-cloud-cancel-before-capture";
        lock(&accounts.inner.flows).insert(
            login_id.into(),
            LoginFlow::AntigravityPaste {
                state: AntigravityPasteState::Ready {
                    login: Arc::new(tokio::sync::Mutex::new(None)),
                    home: paste_home.clone(),
                    capture: Some(capture),
                    catalog: None,
                },
                started_at: Instant::now(),
            },
        );

        let accounts_1 = accounts.clone();
        let task = tokio::spawn(async move { accounts_1.complete_login(login_id, "code-1").await });
        entered_userinfo.notified().await;

        // Simulate the exact race where the flow is removed from `flows` (even before any
        // out-of-lock flag update could occur) AND cancel_login runs during google_email.
        accounts.cancel_login(login_id);
        release_userinfo.notify_one();

        let err = task
            .await
            .unwrap()
            .expect_err("cancelled cloud paste login must fail before upload");
        assert!(err.to_string().contains("cancelled"), "{err}");
        assert_eq!(
            uploads.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "cancelled cloud paste login must never dispatch capture(upload)"
        );
        assert!(
            !paste_home.exists(),
            "captured home must be shredded when cancelled before upload"
        );
        server.abort();
    }

    #[cfg(target_os = "macos")]
    static SECURITY_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn claude_login_falls_back_to_the_file_when_the_keychain_refuses() {
        let _lock = SECURITY_TEST_LOCK.lock().await;
        use std::os::unix::fs::PermissionsExt;
        let _guard = keychain::SECURITY_TEST_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let security = dir.path().join("security");
        let item = dir.path().join("item-exists");
        std::fs::write(
            &security,
            format!(
                "#!/bin/sh\n\
                 case \"$1\" in\n\
                 find-generic-password) [ -f '{}' ] && exit 0; exit 44 ;;\n\
                 add-generic-password) echo 'security: SecKeychainSearchCreateFromAttributes: One or more parameters passed to a function were not valid.' >&2;\n\
                   echo 'security: SecKeychainItemCreateFromContent (<default>): Unable to obtain authorization for this operation.' >&2; exit 1 ;;\n\
                 esac\nexit 1\n",
                item.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o755)).unwrap();
        *keychain::SECURITY_OVERRIDE.lock().unwrap() = Some(security);

        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.claude_keychain_service = Some("Claude Code-credentials-test".into());
        let accounts = AgentAccounts::new(config.clone());
        let creds =
            serde_json::json!({ "claudeAiOauth": { "accessToken": "a", "refreshToken": "r" } });

        accounts
            .write_claude_credentials(&creds)
            .await
            .expect("falls back to the file");
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(config.claude_creds_file()).unwrap()).unwrap();
        assert_eq!(written, creds);
        assert_eq!(
            std::fs::metadata(config.claude_creds_file())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            accounts.read_claude_credentials().await.0,
            Some(creds.clone())
        );

        std::fs::remove_file(config.claude_creds_file()).unwrap();
        std::fs::write(&item, "").unwrap();
        let err = accounts.write_claude_credentials(&creds).await.unwrap_err();
        assert!(err.to_string().contains("/login"), "{err}");
        assert!(
            !config.claude_creds_file().exists(),
            "no file the Keychain item would shadow"
        );

        *keychain::SECURITY_OVERRIDE.lock().unwrap() = None;
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn claude_keychain_fallback_writes_back_to_selected_item_and_refuses_ambiguous() {
        use std::os::unix::fs::PermissionsExt;
        let _guard = keychain::SECURITY_TEST_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let security = dir.path().join("security");
        let log = dir.path().join("calls.log");
        let mode = dir.path().join("mode");
        let custom_kc = dir.path().join("custom.keychain-db");
        std::fs::write(&mode, "distinct").unwrap();
        std::fs::write(
            &security,
            format!(
                "#!/bin/sh\n\
                 printf '%s\\n' \"$*\" >> '{}'\n\
                 MODE=$(cat '{}')\n\
                 CMD=\"$1\"; shift\n\
                 HAS_A=0; ACCT=''; HAS_W=0\n\
                 while [ $# -gt 0 ]; do\n\
                   case \"$1\" in\n\
                     -a) HAS_A=1; ACCT=\"$2\"; shift 2 ;;\n\
                     -w) HAS_W=1; if [ \"$CMD\" = add-generic-password ]; then shift 2; else shift; fi ;;\n\
                     -s) shift 2 ;;\n\
                     -U) shift ;;\n\
                     *) shift ;;\n\
                   esac\n\
                 done\n\
                 if [ \"$CMD\" = find-generic-password ]; then\n\
                   if [ \"$HAS_A\" -eq 1 ] && [ \"$ACCT\" != \"legacy-user\" ]; then exit 44; fi\n\
                   if [ \"$HAS_W\" -eq 1 ]; then\n\
                     printf '%s\\n' '{{\"claudeAiOauth\":{{\"accessToken\":\"at-1\",\"refreshToken\":\"rt-1\",\"expiresAt\":999999}}}}'\n\
                     exit 0\n\
                   fi\n\
                   if [ \"$MODE\" = \"ambiguous\" ]; then\n\
                     printf 'keychain: \"%s\"\\n    \"acct\"<blob>=<NULL>\\n' '{}'\n\
                     exit 0\n\
                   fi\n\
                   printf 'keychain: \"%s\"\\n    \"acct\"<blob>=\"legacy-user\"\\n' '{}'\n\
                   exit 0\n\
                 fi\n\
                 if [ \"$CMD\" = add-generic-password ]; then\n\
                   [ \"$ACCT\" = \"legacy-user\" ] && exit 0\n\
                   exit 1\n\
                 fi\n\
                 exit 1\n",
                log.display(),
                mode.display(),
                custom_kc.display(),
                custom_kc.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o755)).unwrap();
        *keychain::SECURITY_OVERRIDE.lock().unwrap() = Some(security);

        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.claude_keychain_service = Some("Claude Code-credentials-test".into());
        let accounts = AgentAccounts::new(config.clone());
        let (read, warning, source) = accounts.read_claude_credentials_with_source().await;
        assert!(read.is_some());
        assert!(warning.is_none());
        let CredentialSource::Keychain(target) = source else {
            panic!("expected concrete Keychain target");
        };
        assert_eq!(target.account, "legacy-user");
        assert_eq!(target.keychain, custom_kc.to_str().unwrap());

        let next = serde_json::json!({ "claudeAiOauth": { "accessToken": "at-2", "refreshToken": "rt-2" } });
        let updated = Arc::new(Mutex::new(Vec::<(String, KeychainItemTarget, String)>::new()));
        let recorded = updated.clone();
        *keychain::UPDATE_EXISTING_OVERRIDE.lock().unwrap() = Some(Arc::new(move |svc, tgt, json| {
            lock(&recorded).push((svc.to_owned(), tgt.clone(), json.to_owned()));
            keychain::WriteExistingResult::Updated
        }));
        accounts
            .write_claude_credentials_for_source(&next, &CredentialSource::Keychain(target.clone()))
            .await
            .ok()
            .expect("writes back to exact fallback account and keychain");
        *keychain::UPDATE_EXISTING_OVERRIDE.lock().unwrap() = None;
        let recorded = lock(&updated).clone();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].0, "Claude Code-credentials-test");
        assert_eq!(recorded[0].1, target);
        assert_eq!(recorded[0].2, next.to_string());
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(!calls.contains("add-generic-password"), "existing-item update must not invoke add-generic-password: {calls}");

        assert!(matches!(
            accounts
                .write_claude_credentials_for_source(&next, &CredentialSource::File)
                .await,
            Err(StoreWriteError::StoreChanged)
        ));

        std::fs::write(&mode, "ambiguous").unwrap();
        let err = accounts.write_claude_credentials(&next).await.unwrap_err();
        assert!(err.to_string().contains("unrecognized account"), "{err}");

        *keychain::SECURITY_OVERRIDE.lock().unwrap() = None;
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn claude_keychain_read_rediscovers_moved_item_on_item_not_found() {
        use std::os::unix::fs::PermissionsExt;
        let _guard = keychain::SECURITY_TEST_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let security = dir.path().join("security");
        let state = dir.path().join("state");
        let kc_old = dir.path().join("old.keychain-db");
        let kc_new = dir.path().join("new.keychain-db");
        std::fs::write(&state, "moving").unwrap();
        std::fs::write(
            &security,
            format!(
                "#!/bin/sh\n\
                 STATE=$(cat '{}')\n\
                 CMD=\"$1\"; shift\n\
                 HAS_A=0; ACCT=''; HAS_W=0; KC=''\n\
                 while [ $# -gt 0 ]; do\n\
                   case \"$1\" in\n\
                     -a) HAS_A=1; ACCT=\"$2\"; shift 2 ;;\n\
                     -w) HAS_W=1; shift ;;\n\
                     -s) shift 2 ;;\n\
                     *) KC=\"$1\"; shift ;;\n\
                   esac\n\
                 done\n\
                 if [ \"$CMD\" != find-generic-password ]; then exit 1; fi\n\
                 if [ \"$STATE\" = \"moving\" ]; then\n\
                   if [ \"$HAS_W\" -eq 1 ]; then\n\
                     printf 'moved' > '{}'\n\
                     exit 44\n\
                   fi\n\
                   if [ \"$HAS_A\" -eq 1 ] && [ \"$ACCT\" != \"old-user\" ]; then exit 44; fi\n\
                   printf 'keychain: \"%s\"\\n    \"acct\"<blob>=\"old-user\"\\n' '{}'\n\
                   exit 0\n\
                 fi\n\
                 if [ \"$STATE\" = \"moved\" ]; then\n\
                   if [ \"$HAS_A\" -eq 1 ] && [ \"$ACCT\" != \"new-user\" ]; then exit 44; fi\n\
                   if [ \"$HAS_W\" -eq 1 ]; then\n\
                     [ \"$KC\" = '{}' ] || exit 44\n\
                     printf '%s\\n' '{{\"claudeAiOauth\":{{\"accessToken\":\"at-moved\",\"refreshToken\":\"rt-moved\",\"expiresAt\":999999}}}}'\n\
                     exit 0\n\
                   fi\n\
                   printf 'keychain: \"%s\"\\n    \"acct\"<blob>=\"new-user\"\\n' '{}'\n\
                   exit 0\n\
                 fi\n\
                 if [ \"$STATE\" = \"denied\" ]; then\n\
                   if [ \"$HAS_W\" -eq 1 ]; then exit 128; fi\n\
                   if [ \"$HAS_A\" -eq 1 ] && [ \"$ACCT\" != \"new-user\" ]; then exit 44; fi\n\
                   printf 'keychain: \"%s\"\\n    \"acct\"<blob>=\"new-user\"\\n' '{}'\n\
                   exit 0\n\
                 fi\n\
                 if [ \"$STATE\" = \"vanishing\" ]; then\n\
                   if [ \"$HAS_W\" -eq 1 ]; then exit 44; fi\n\
                   if [ \"$HAS_A\" -eq 1 ] && [ \"$ACCT\" != \"new-user\" ]; then exit 44; fi\n\
                   printf 'keychain: \"%s\"\\n    \"acct\"<blob>=\"new-user\"\\n' '{}'\n\
                   exit 0\n\
                 fi\n\
                 exit 44\n",
                state.display(),
                state.display(),
                kc_old.display(),
                kc_new.display(),
                kc_new.display(),
                kc_new.display(),
                kc_new.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o755)).unwrap();
        *keychain::SECURITY_OVERRIDE.lock().unwrap() = Some(security);

        let (creds, warning, target) =
            keychain::read_credentials("Claude Code-credentials-test").await;
        assert!(warning.is_none(), "{warning:?}");
        assert_eq!(
            creds.unwrap()["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-moved")
        );
        assert_eq!(
            target,
            Some(KeychainItemTarget {
                account: "new-user".into(),
                keychain: kc_new.to_str().unwrap().into(),
            })
        );

        std::fs::write(&state, "denied").unwrap();
        let (denied_creds, denied_warning, denied_target) =
            keychain::read_credentials("Claude Code-credentials-test").await;
        assert!(denied_creds.is_none());
        assert!(denied_target.is_none());
        assert!(
            denied_warning
                .as_deref()
                .is_some_and(|m| m.contains("denied access")),
            "{denied_warning:?}"
        );

        std::fs::write(&state, "vanishing").unwrap();
        let (van_creds, van_warning, van_target) =
            keychain::read_credentials("Claude Code-credentials-test").await;
        assert!(van_creds.is_none());
        assert!(van_target.is_none());
        assert!(
            van_warning
                .as_deref()
                .is_some_and(|m| m.contains("changed while reading")),
            "{van_warning:?}"
        );

        let log = dir.path().join("create-calls.log");
        let create_mode = dir.path().join("create-mode");
        let create_security = dir.path().join("create-security");
        std::fs::write(&create_mode, "duplicate").unwrap();
        std::fs::write(
            &create_security,
            format!(
                "#!/bin/sh\n\
                 printf '%s\\n' \"$*\" >> '{}'\n\
                 MODE=$(cat '{}')\n\
                 CMD=\"$1\"; shift\n\
                 if [ \"$CMD\" = add-generic-password ]; then\n\
                   for arg in \"$@\"; do [ \"$arg\" = \"-U\" ] && exit 99; done\n\
                   if [ \"$MODE\" = \"duplicate\" ]; then exit 45; fi\n\
                   if [ \"$MODE\" = \"raced-fail\" ]; then printf 'present' > '{}'; exit 1; fi\n\
                   exit 1\n\
                 fi\n\
                 if [ \"$CMD\" = find-generic-password ]; then\n\
                   if [ \"$MODE\" = \"present\" ]; then\n\
                     printf 'keychain: \"%s\"\\n    \"acct\"<blob>=\"other-user\"\\n' '{}'\n\
                     exit 0\n\
                   fi\n\
                   exit 44\n\
                 fi\n\
                 exit 1\n",
                log.display(),
                create_mode.display(),
                create_mode.display(),
                kc_new.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&create_security, std::fs::Permissions::from_mode(0o755)).unwrap();
        *keychain::SECURITY_OVERRIDE.lock().unwrap() = Some(create_security);

        let mut cfg = AgentAccountsConfig::isolated(&dir.path().join("kc-create-root"));
        cfg.claude_keychain_service = Some("Claude Code-credentials-test".into());
        let accounts = AgentAccounts::new(cfg.clone());
        let creds = serde_json::json!({ "claudeAiOauth": { "accessToken": "at-new", "refreshToken": "rt-new" } });
        assert!(matches!(
            accounts
                .write_claude_credentials_for_source(&creds, &CredentialSource::Missing)
                .await,
            Err(StoreWriteError::StoreChanged)
        ));
        assert!(!cfg.claude_creds_file().exists());

        std::fs::write(&create_mode, "raced-fail").unwrap();
        assert!(matches!(
            accounts
                .write_claude_credentials_for_source(&creds, &CredentialSource::Missing)
                .await,
            Err(StoreWriteError::StoreChanged)
        ));
        assert!(!cfg.claude_creds_file().exists());

        let stale_target = KeychainItemTarget {
            account: "old-user".into(),
            keychain: kc_old.to_str().unwrap().into(),
        };
        assert!(matches!(
            accounts
                .write_claude_credentials_for_source(
                    &creds,
                    &CredentialSource::Keychain(stale_target),
                )
                .await,
            Err(StoreWriteError::StoreChanged)
        ));

        let deleted_mid_update_target = KeychainItemTarget {
            account: "other-user".into(),
            keychain: kc_new.to_str().unwrap().into(),
        };
        *keychain::UPDATE_EXISTING_OVERRIDE.lock().unwrap() =
            Some(Arc::new(|_, _, _| keychain::WriteExistingResult::Missing));
        assert!(matches!(
            accounts
                .write_claude_credentials_for_source(
                    &creds,
                    &CredentialSource::Keychain(deleted_mid_update_target),
                )
                .await,
            Err(StoreWriteError::StoreChanged)
        ));
        *keychain::UPDATE_EXISTING_OVERRIDE.lock().unwrap() = None;

        let logged = std::fs::read_to_string(&log).unwrap();
        assert!(!logged.contains(" -U "), "create-only and update-only writes must not call -U: {logged}");

        *keychain::SECURITY_OVERRIDE.lock().unwrap() = None;
    }

    #[test]
    fn go_keyring_secret_decodes_base64_plain_and_hex_formats() {
        let doc = serde_json::json!({
            "token": {
                "access_token": "ya29.abc",
                "token_type": "Bearer",
                "refresh_token": "1//refresh-xyz",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let raw_json = doc.to_string();
        let encoded = encode_go_keyring_secret(&raw_json);
        assert!(encoded.starts_with(GO_KEYRING_BASE64_PREFIX));
        assert_eq!(parse_antigravity_keychain_token(&encoded), Some(doc.clone()));
        assert_eq!(
            parse_antigravity_keychain_token(&format!("{encoded}\n")),
            Some(doc.clone())
        );
        assert_eq!(
            parse_antigravity_keychain_token(&raw_json),
            Some(doc.clone())
        );
        let hex_json: String = raw_json.bytes().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            parse_antigravity_keychain_token(&hex_json),
            Some(doc.clone())
        );
        let hex_b64: String = encoded.bytes().map(|b| format!("{b:02x}")).collect();
        assert_eq!(parse_antigravity_keychain_token(&hex_b64), Some(doc));
        assert_eq!(parse_antigravity_keychain_token("{}"), None);
        assert_eq!(parse_antigravity_keychain_token("not-json"), None);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn antigravity_unified_keychain_login_detection_switch_and_verified_forget() {
        let _lock = SECURITY_TEST_LOCK.lock().await;
        use std::os::unix::fs::PermissionsExt;

        struct SecurityOverrideGuard;
        impl Drop for SecurityOverrideGuard {
            fn drop(&mut self) {
                *keychain::SECURITY_OVERRIDE.lock().unwrap() = None;
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let store_dir = dir.path().join("kc");
        let deny_read = dir.path().join("deny_read");
        std::fs::create_dir_all(&store_dir).unwrap();
        let security = dir.path().join("security");
        std::fs::write(
            &security,
            format!(
                r#"#!/usr/bin/env python3
import os, sys

store = {store:?}
deny_read = {deny_read:?}

def path_for(s, a):
    return os.path.join(store, f"{{s}}__{{a}}")

def run(args):
    if not args:
        return 1
    cmd = args[0]
    s = a = None
    want_w = False
    i = 1
    while i < len(args):
        arg = args[i]
        if arg == "-s" and i + 1 < len(args):
            s = args[i + 1]; i += 2
        elif arg == "-a" and i + 1 < len(args):
            a = args[i + 1]; i += 2
        elif arg == "-w":
            want_w = True; i += 1
        else:
            i += 1
    if not s or not a:
        return 1
    p = path_for(s, a)
    if cmd == "find-generic-password":
        if not os.path.exists(p):
            return 44
        if want_w:
            if os.path.exists(deny_read):
                sys.stderr.write("User canceled the operation.\n")
                return 128
            sys.stdout.write(open(p).read() + "\n")
        return 0
    return 1

sys.exit(run(sys.argv[1:]))
"#,
                store = store_dir.to_string_lossy(),
                deny_read = deny_read.to_string_lossy(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o755)).unwrap();
        *keychain::SECURITY_OVERRIDE.lock().unwrap() = Some(security);
        let _override_guard = SecurityOverrideGuard;

        let account_a = serde_json::json!({
            "token": {
                "access_token": "ya29.kc-a",
                "token_type": "Bearer",
                "refresh_token": "1//kc-refresh-a",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let account_b = serde_json::json!({
            "token": {
                "access_token": "ya29.file-b",
                "token_type": "Bearer",
                "refresh_token": "1//file-refresh-b",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let key_a = antigravity_account_key(&account_a).unwrap();
        let key_b = antigravity_account_key(&account_b).unwrap();
        let id_a = slot_id_for(HarnessId::Antigravity, &key_a);
        let id_b = slot_id_for(HarnessId::Antigravity, &key_b);
        std::fs::write(
            store_dir.join("gemini__antigravity"),
            encode_go_keyring_secret(&account_a.to_string()),
        )
        .unwrap();

        let gemini_home = dir.path().join("gemini");
        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.antigravity_home = Some(gemini_home.clone());
        config.antigravity_keychain = true;
        let endpoints = ProbeEndpoints {
            google_userinfo: "http://127.0.0.1:1/userinfo".into(),
            google_token: "http://127.0.0.1:1/token".into(),
            allow_slot_refresh: false,
            ..ProbeEndpoints::default()
        };
        let accounts = AgentAccounts::with_endpoints(config, endpoints, Default::default());

        // 1. Login presence and credential detection read unified Keychain item for Account A.
        let login = detect_antigravity_login(&gemini_home, true).await;
        assert_eq!(
            login,
            Some(AntigravityLogin {
                method: "oauth-personal".into()
            })
        );
        let snap = accounts.list_locked(false).await.unwrap();
        assert!(
            snap.accounts
                .iter()
                .any(|row| row.harness == HarnessId::Antigravity && row.id == id_a && row.active)
        );

        // 2. Switching to Account B (both file capture and public `activate`) writes
        //    file-backed oauth_token.json without clobbering Account A in macOS Keychain.
        accounts.write_antigravity_token(&account_b).await.unwrap();
        assert_eq!(read_antigravity_keychain_token().await, Some(account_a.clone()));
        let snap = accounts.list_locked(false).await.unwrap();
        assert!(
            snap.accounts
                .iter()
                .any(|row| row.harness == HarnessId::Antigravity && row.id == id_b && row.active)
        );
        // Switch back to A then re-activate B through the public activate() API.
        accounts.activate(HarnessId::Antigravity, &id_a).await.unwrap();
        assert_eq!(read_antigravity_keychain_token().await, Some(account_a.clone()));
        let snap = accounts.activate(HarnessId::Antigravity, &id_b).await.unwrap();
        assert_eq!(read_antigravity_keychain_token().await, Some(account_a.clone()));
        assert!(
            snap.accounts
                .iter()
                .any(|row| row.harness == HarnessId::Antigravity && row.id == id_b && row.active)
        );

        // 3. Forgetting file-backed Account B removes only Account B's file and slot,
        //    leaving Account A untouched in macOS Keychain.
        let after_forget_b = accounts
            .forget(HarnessId::Antigravity, &id_b)
            .await
            .expect("forgetting file-backed account B succeeds");
        assert!(!zeron_harness::acp::antigravity_oauth_token_file(&gemini_home).exists());
        assert_eq!(read_antigravity_keychain_token().await, Some(account_a.clone()));
        assert!(
            !after_forget_b
                .accounts
                .iter()
                .any(|row| row.harness == HarnessId::Antigravity && row.id == id_b)
        );
        assert!(
            after_forget_b
                .accounts
                .iter()
                .any(|row| row.harness == HarnessId::Antigravity && row.id == id_a && row.active)
        );

        // 4. When Account A is present in both oauth_token.json and Keychain, a denied/locked
        //    Keychain read MUST fail forget before removing either the file or the saved slot.
        accounts.write_antigravity_token(&account_a).await.unwrap();
        std::fs::write(&deny_read, "deny").unwrap();
        let err = accounts
            .forget(HarnessId::Antigravity, &id_a)
            .await
            .expect_err("denied Keychain verification must fail forget");
        assert!(
            err.to_string().contains("Could not verify Antigravity macOS Keychain login"),
            "{err}"
        );
        assert!(zeron_harness::acp::antigravity_oauth_token_file(&gemini_home).exists());
        assert!(
            accounts
                .slots_dir(HarnessId::Antigravity)
                .unwrap()
                .join(format!("{id_a}.json"))
                .exists()
        );
        std::fs::remove_file(&deny_read).unwrap();
        assert_eq!(read_antigravity_keychain_token().await, Some(account_a.clone()));

        // 5. When Keychain holds Account A (with or without a matching file copy), forget
        //    refuses to issue an unconditional Keychain delete and directs the user to
        //    `/logout`, leaving Keychain, file, and saved slot intact.
        let err = accounts
            .forget(HarnessId::Antigravity, &id_a)
            .await
            .expect_err("Keychain-backed Account A must require native /logout");
        assert!(err.to_string().contains("/logout"), "{err}");
        assert!(zeron_harness::acp::antigravity_oauth_token_file(&gemini_home).exists());
        assert_eq!(read_antigravity_keychain_token().await, Some(account_a.clone()));
        assert!(
            accounts
                .slots_dir(HarnessId::Antigravity)
                .unwrap()
                .join(format!("{id_a}.json"))
                .exists()
        );

        // 6. Once the user signs out natively via `/logout` (removing the Keychain item),
        //    forgetting Account A removes its remaining file copy and saved slot cleanly.
        std::fs::remove_file(store_dir.join("gemini__antigravity")).unwrap();
        let after_forget_a = accounts
            .forget(HarnessId::Antigravity, &id_a)
            .await
            .expect("forgetting Account A after native Keychain logout succeeds");
        assert!(!zeron_harness::acp::antigravity_oauth_token_file(&gemini_home).exists());
        assert!(!antigravity_keychain_item(ANTIGRAVITY_KEYCHAIN_UNIFIED_ACCOUNT).await);
        assert!(
            !after_forget_a
                .accounts
                .iter()
                .any(|row| row.harness == HarnessId::Antigravity)
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn antigravity_sign_out_revalidates_file_after_keychain_and_serializes_with_migration() {
        let _lock = SECURITY_TEST_LOCK.lock().await;
        use std::os::unix::fs::PermissionsExt;

        struct SecurityOverrideGuard;
        impl Drop for SecurityOverrideGuard {
            fn drop(&mut self) {
                *keychain::SECURITY_OVERRIDE.lock().unwrap() = None;
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let gemini_home = dir.path().join("gemini");
        let oauth_file = zeron_harness::acp::antigravity_oauth_token_file(&gemini_home);
        let legacy_file = zeron_harness::acp::antigravity_token_file(&gemini_home);
        let swap_payload = dir.path().join("swap_payload.json");
        let security = dir.path().join("security");

        let account_a = serde_json::json!({
            "token": {
                "access_token": "ya29.toctou-a",
                "token_type": "Bearer",
                "refresh_token": "1//toctou-refresh-a",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let account_b = serde_json::json!({
            "token": {
                "access_token": "ya29.toctou-b",
                "token_type": "Bearer",
                "refresh_token": "1//toctou-refresh-b",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let key_a = antigravity_account_key(&account_a).unwrap();
        let key_b = antigravity_account_key(&account_b).unwrap();

        // Fake `security`: always returns 44 (no Keychain item), and if `swap_payload`
        // exists, swaps `oauth_file` to Account B mid-sign-out to test TOCTOU revalidation.
        std::fs::write(
            &security,
            format!(
                r#"#!/usr/bin/env python3
import os, sys

swap = {swap:?}
target = {target:?}
if os.path.exists(swap):
    data = open(swap, "rb").read()
    os.remove(swap)
    tmp = target + ".tmp"
    with open(tmp, "wb") as f:
        f.write(data)
    os.replace(tmp, target)
sys.exit(44)
"#,
                swap = swap_payload.to_string_lossy(),
                target = oauth_file.to_string_lossy(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o755)).unwrap();
        *keychain::SECURITY_OVERRIDE.lock().unwrap() = Some(security);
        let _override_guard = SecurityOverrideGuard;

        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.antigravity_home = Some(gemini_home.clone());
        config.antigravity_keychain = true;
        let endpoints = ProbeEndpoints {
            google_userinfo: "http://127.0.0.1:1/userinfo".into(),
            google_token: "http://127.0.0.1:1/token".into(),
            allow_slot_refresh: false,
            ..ProbeEndpoints::default()
        };
        let accounts = AgentAccounts::with_endpoints(config, endpoints, Default::default());

        // Part A: File switches from A -> B during Keychain verification.
        // sign_out_antigravity MUST revalidate under the token lock and refuse to delete B.
        accounts.write_antigravity_token(&account_a).await.unwrap();
        std::fs::write(&swap_payload, account_b.to_string()).unwrap();
        let err = accounts
            .sign_out_antigravity(&key_a)
            .await
            .expect_err("mid-sign-out file switch to Account B must abort removal");
        assert!(err.to_string().contains("live login changed"), "{err}");
        let remaining = read_json(&oauth_file).expect("Account B file must remain intact");
        assert_eq!(antigravity_account_key(&remaining).as_deref(), Some(key_b.as_str()));

        // Part B: Concurrent legacy -> unified migration serialized via token lock.
        // Start with only legacy acp_token.json for Account A; hold the token lock while
        // sign_out_antigravity starts, write the migrated unified oauth file inside the
        // lock, then release. sign_out_antigravity must wait, observe both files, and
        // remove both so Account A does not reappear.
        std::fs::remove_file(&oauth_file).unwrap();
        let legacy_a = serde_json::json!({
            "token": "ya29.legacy-a",
            "refresh_token": "1//toctou-refresh-a",
            "client_id": "test-client",
            "expiry": "2099-01-01T00:00:00"
        });
        assert_eq!(antigravity_account_key(&legacy_a).as_deref(), Some(key_a.as_str()));
        std::fs::write(&legacy_file, legacy_a.to_string()).unwrap();

        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let home_for_thread = gemini_home.clone();
        let oauth_for_thread = oauth_file.clone();
        let migrated_payload = account_a.to_string();
        let migrator = std::thread::spawn(move || {
            zeron_harness::acp::with_antigravity_token_lock(&home_for_thread, || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                std::fs::write(&oauth_for_thread, migrated_payload).unwrap();
            })
            .unwrap();
        });
        entered_rx.recv().unwrap();

        let accounts_for_signout = accounts.clone();
        let key_a_clone = key_a.clone();
        let signout_task =
            tokio::spawn(async move { accounts_for_signout.sign_out_antigravity(&key_a_clone).await });

        // Give sign_out_antigravity time to finish Keychain checks and block on the token lock.
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(
            !signout_task.is_finished(),
            "sign_out_antigravity must wait for the token lock held by migration"
        );
        release_tx.send(()).unwrap();
        migrator.join().unwrap();

        signout_task
            .await
            .unwrap()
            .expect("sign_out_antigravity succeeds once migration releases the lock");
        assert!(
            !legacy_file.exists(),
            "legacy acp_token.json must be removed"
        );
        assert!(
            !oauth_file.exists(),
            "concurrently migrated antigravity-oauth-token must also be removed"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn antigravity_forget_fails_when_keychain_item_cannot_be_identified() {
        let _lock = SECURITY_TEST_LOCK.lock().await;
        use std::os::unix::fs::PermissionsExt;

        struct SecurityOverrideGuard;
        impl Drop for SecurityOverrideGuard {
            fn drop(&mut self) {
                *keychain::SECURITY_OVERRIDE.lock().unwrap() = None;
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let store_dir = dir.path().join("keychain_store");
        std::fs::create_dir_all(&store_dir).unwrap();
        let security = dir.path().join("security");
        std::fs::write(
            &security,
            format!(
                r#"#!/usr/bin/env python3
import os, sys

store = {store:?}
args = sys.argv[1:]
if not args or args[0] != "find-generic-password":
    sys.exit(1)

service = account = None
want_secret = False
i = 1
while i < len(args):
    if args[i] == "-s" and i + 1 < len(args):
        service = args[i + 1]; i += 2
    elif args[i] == "-a" and i + 1 < len(args):
        account = args[i + 1]; i += 2
    elif args[i] == "-w":
        want_secret = True; i += 1
    else:
        i += 1

path = os.path.join(store, f"{{service}}__{{account}}")
if not os.path.exists(path):
    sys.exit(44)
if want_secret:
    sys.stdout.write(open(path, "r").read())
sys.exit(0)
"#,
                store = store_dir.to_string_lossy(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o755)).unwrap();
        *keychain::SECURITY_OVERRIDE.lock().unwrap() = Some(security);
        let _override_guard = SecurityOverrideGuard;

        let account_a = serde_json::json!({
            "token": {
                "access_token": "ya29.unidentified-a",
                "token_type": "Bearer",
                "refresh_token": "1//unidentified-refresh-a",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let key_a = antigravity_account_key(&account_a).unwrap();
        let id_a = slot_id_for(HarnessId::Antigravity, &key_a);

        let gemini_home = dir.path().join("gemini");
        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.antigravity_home = Some(gemini_home.clone());
        config.antigravity_keychain = true;
        let endpoints = ProbeEndpoints {
            google_userinfo: "http://127.0.0.1:1/userinfo".into(),
            google_token: "http://127.0.0.1:1/token".into(),
            allow_slot_refresh: false,
            ..ProbeEndpoints::default()
        };
        let accounts = AgentAccounts::with_endpoints(config, endpoints, Default::default());
        accounts.write_antigravity_token(&account_a).await.unwrap();
        let snap = accounts.list_locked(false).await.unwrap();
        assert!(
            snap.accounts
                .iter()
                .any(|row| row.harness == HarnessId::Antigravity && row.id == id_a && row.active)
        );
        let oauth_file = zeron_harness::acp::antigravity_oauth_token_file(&gemini_home);
        let slot_file = accounts
            .slots_dir(HarnessId::Antigravity)
            .unwrap()
            .join(format!("{id_a}.json"));
        assert!(oauth_file.exists());
        assert!(slot_file.exists());

        // 1. Present Keychain item with an unrecognized/unparseable format must fail forget
        //    and preserve both the live token file and saved slot.
        std::fs::write(store_dir.join("gemini__antigravity"), "unrecognized-format-blob").unwrap();
        let err = accounts
            .forget(HarnessId::Antigravity, &id_a)
            .await
            .expect_err("unparseable present Keychain item must fail forget");
        assert!(
            err.to_string().contains("Could not verify Antigravity macOS Keychain login"),
            "{err}"
        );
        assert!(oauth_file.exists(), "live token file must be preserved");
        assert!(slot_file.exists(), "saved slot must be preserved");

        // 2. Present Keychain item with valid JSON that cannot be keyed (no refresh_token)
        //    must also fail forget and preserve both the live token file and saved slot.
        std::fs::write(
            store_dir.join("gemini__antigravity"),
            encode_go_keyring_secret(r#"{"token":{"access_token":"ya29.no-refresh"}}"#),
        )
        .unwrap();
        let err = accounts
            .forget(HarnessId::Antigravity, &id_a)
            .await
            .expect_err("unkeyable present Keychain item must fail forget");
        assert!(
            err.to_string().contains("Could not verify Antigravity macOS Keychain login"),
            "{err}"
        );
        assert!(oauth_file.exists(), "live token file must be preserved");
        assert!(slot_file.exists(), "saved slot must be preserved");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn antigravity_write_token_does_not_block_tokio_worker() {
        let dir = tempfile::tempdir().unwrap();
        let gemini_home = dir.path().join("gemini");
        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.antigravity_home = Some(gemini_home.clone());
        let accounts =
            AgentAccounts::with_endpoints(config, ProbeEndpoints::default(), Default::default());

        let token = serde_json::json!({
            "token": {
                "access_token": "ya29.nonblocking",
                "token_type": "Bearer",
                "refresh_token": "1//nonblocking-refresh",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });

        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let home_holder = gemini_home.clone();
        let holder = std::thread::spawn(move || {
            zeron_harness::acp::with_antigravity_token_lock(&home_holder, || {
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
            .unwrap();
        });
        locked_rx.recv().unwrap();

        let accounts_for_write = accounts.clone();
        let token_for_write = token.clone();
        let write_task =
            tokio::spawn(async move { accounts_for_write.write_antigravity_token(&token_for_write).await });

        // On a single-threaded Tokio runtime, if write_antigravity_token blocked the worker on
        // `.token.lock`, this concurrent task could not make progress until the lock released.
        tokio::time::timeout(
            Duration::from_secs(2),
            tokio::spawn(async { tokio::time::sleep(Duration::from_millis(40)).await }),
        )
        .await
        .expect("Tokio worker must stay responsive while write_antigravity_token waits for lock")
        .unwrap();
        assert!(
            !write_task.is_finished(),
            "write_antigravity_token must still wait for the held token lock"
        );

        release_tx.send(()).unwrap();
        holder.join().unwrap();

        write_task
            .await
            .unwrap()
            .expect("write_antigravity_token completes once lock is released");
        assert!(zeron_harness::acp::antigravity_oauth_token_file(&gemini_home).exists());
    }

    #[tokio::test]
    async fn antigravity_forget_cancellation_is_atomic_before_and_after_commit() {
        let dir = tempfile::tempdir().unwrap();
        let gemini_home = dir.path().join("gemini");
        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.antigravity_home = Some(gemini_home.clone());
        config.antigravity_keychain = false;
        let endpoints = ProbeEndpoints {
            google_userinfo: "http://127.0.0.1:1/userinfo".into(),
            google_token: "http://127.0.0.1:1/token".into(),
            allow_slot_refresh: false,
            ..ProbeEndpoints::default()
        };
        let accounts = AgentAccounts::with_endpoints(config, endpoints, Default::default());

        let account_a = serde_json::json!({
            "token": "ya29.cancel-a",
            "refresh_token": "1//cancel-refresh-a",
            "client_id": "test-client",
            "expiry": "2099-01-01T00:00:00"
        });
        let key_a = antigravity_account_key(&account_a).unwrap();
        let id_a = slot_id_for(HarnessId::Antigravity, &key_a);
        accounts.write_antigravity_token(&account_a).await.unwrap();
        let snap = accounts.list_locked(false).await.unwrap();
        assert!(
            snap.accounts
                .iter()
                .any(|row| row.harness == HarnessId::Antigravity && row.id == id_a && row.active)
        );
        let oauth_file = zeron_harness::acp::antigravity_oauth_token_file(&gemini_home);
        let legacy_file = zeron_harness::acp::antigravity_token_file(&gemini_home);
        let slot_file = accounts
            .slots_dir(HarnessId::Antigravity)
            .unwrap()
            .join(format!("{id_a}.json"));
        assert!(oauth_file.exists());
        assert!(legacy_file.exists());
        assert!(slot_file.exists());

        // Part A: Drop/cancel `forget` while another holder owns `.token.lock` (after the
        // blocking worker has started and is about to block on `.token.lock`). Once the lock
        // is released, the worker must observe cancellation before deleting anything: neither
        // live files nor saved slot are removed, and the ops guard is released cleanly.
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let home_holder = gemini_home.clone();
        let holder = std::thread::spawn(move || {
            zeron_harness::acp::with_antigravity_token_lock(&home_holder, || {
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
            .unwrap();
        });
        locked_rx.recv().unwrap();

        let (before_lock_tx, before_lock_rx) = tokio::sync::oneshot::channel();
        *lock(&accounts.inner.antigravity_forget_before_lock_hook) = Some(Box::new(move || {
            let _ = before_lock_tx.send(());
        }));
        {
            let forget_fut = accounts.forget(HarnessId::Antigravity, &id_a);
            tokio::pin!(forget_fut);
            tokio::select! {
                res = &mut forget_fut => panic!("forget finished while token lock was held: {res:?}"),
                _ = before_lock_rx => {
                    // Yield briefly so the blocking worker enters with_antigravity_token_lock.
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        } // `forget_fut` dropped here while blocking worker waits on `.token.lock`.
        assert!(
            accounts.inner.ops.try_lock().is_err(),
            "ops guard must remain held while the blocking worker is still waiting on .token.lock"
        );

        release_tx.send(()).unwrap();
        holder.join().unwrap();

        // Wait for the cancelled worker to observe cancellation, exit, and release `ops`.
        let ops_after_cancel = tokio::time::timeout(
            Duration::from_secs(2),
            accounts.inner.ops.lock(),
        )
        .await
        .expect("ops guard must be released once cancelled worker exits");
        drop(ops_after_cancel);

        assert!(oauth_file.exists(), "cancelled forget must preserve unified token file");
        assert!(legacy_file.exists(), "cancelled forget must preserve legacy token file");
        assert!(slot_file.exists(), "cancelled forget must preserve saved credential slot");

        // Part B: Drop/cancel `forget` AFTER commit has begun (live files removed, saved slot
        // not yet removed). The ops guard must stay held and the supervised blocking commit must
        // finish deleting the saved slot too so forget cannot leave a split state.
        let (after_live_tx, after_live_rx) = tokio::sync::oneshot::channel();
        let (proceed_tx, proceed_rx) = std::sync::mpsc::channel();
        *lock(&accounts.inner.antigravity_forget_after_live_delete_hook) =
            Some(Box::new(move || {
                let _ = after_live_tx.send(());
                proceed_rx.recv().unwrap();
            }));
        {
            let forget_fut = accounts.forget(HarnessId::Antigravity, &id_a);
            tokio::pin!(forget_fut);
            tokio::select! {
                res = &mut forget_fut => panic!("forget finished before hook released: {res:?}"),
                _ = after_live_rx => {}
            }
        } // `forget_fut` dropped mid-commit!

        assert!(!oauth_file.exists(), "live unified file was already removed in commit");
        assert!(!legacy_file.exists(), "live legacy file was already removed in commit");
        assert!(slot_file.exists(), "saved slot not removed until hook releases");
        assert!(
            accounts.inner.ops.try_lock().is_err(),
            "ops guard must stay held across live-file and saved-slot commit even after caller drop"
        );

        proceed_tx.send(()).unwrap();

        let ops_after_commit = tokio::time::timeout(
            Duration::from_secs(2),
            accounts.inner.ops.lock(),
        )
        .await
        .expect("ops guard must be released once supervised commit completes");
        drop(ops_after_commit);

        assert!(
            !slot_file.exists(),
            "supervised commit must finish removing saved slot even when caller dropped forget"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn antigravity_usage_skips_keychain_when_slot_token_is_fresh() {
        let _lock = SECURITY_TEST_LOCK.lock().await;
        use std::os::unix::fs::PermissionsExt;

        struct SecurityOverrideGuard;
        impl Drop for SecurityOverrideGuard {
            fn drop(&mut self) {
                *keychain::SECURITY_OVERRIDE.lock().unwrap() = None;
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("security-called");
        let security = dir.path().join("security");
        std::fs::write(
            &security,
            format!("#!/bin/sh\ntouch '{}'\nexit 44\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o755)).unwrap();
        *keychain::SECURITY_OVERRIDE.lock().unwrap() = Some(security);
        let _override_guard = SecurityOverrideGuard;

        let mut config = AgentAccountsConfig::isolated(&dir.path().join("root"));
        config.antigravity_home = Some(dir.path().join("gemini"));
        config.antigravity_keychain = true;
        let endpoints = ProbeEndpoints {
            antigravity_api: "http://127.0.0.1:1".into(),
            google_userinfo: "http://127.0.0.1:1/userinfo".into(),
            google_token: "http://127.0.0.1:1/token".into(),
            allow_slot_refresh: false,
            ..ProbeEndpoints::default()
        };
        let accounts = AgentAccounts::with_endpoints(config, endpoints, Default::default());
        let fresh = serde_json::json!({
            "token": {
                "access_token": "ya29.fresh",
                "token_type": "Bearer",
                "refresh_token": "1//fresh",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let key = antigravity_account_key(&fresh).unwrap();
        let slot = Slot {
            id: slot_id_for(HarnessId::Antigravity, &key),
            harness: HarnessId::Antigravity,
            account_key: key,
            profile: SlotProfile {
                email: "ada@gmail.com".into(),
                display_name: None,
                organization: None,
                plan: None,
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: fresh,
            claude_config: None,
            saved_at: 1,
            created_at: None,
            store_key: None,
            user_id: None,
            credentials_verified: false,
            source_fingerprint: None,
        };
        let outcome = accounts.antigravity_usage(&slot).await;
        assert!(
            !matches!(outcome, Err(ProbeError::Unauthorized { .. })),
            "{outcome:?}"
        );
        assert!(
            !marker.exists(),
            "a fresh slot token must not read the macOS Keychain"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn keychain_helper_terminates_and_reaps_child_on_cancellation() {
        let _lock = SECURITY_TEST_LOCK.lock().await;
        use std::os::unix::fs::PermissionsExt;

        struct SecurityOverrideGuard;
        impl Drop for SecurityOverrideGuard {
            fn drop(&mut self) {
                *keychain::SECURITY_OVERRIDE.lock().unwrap() = None;
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("helper.pid");
        let pid_tmp = dir.path().join("helper.pid.tmp");
        let security = dir.path().join("security");
        std::fs::write(
            &security,
            format!(
                "#!/bin/sh\necho $$ > '{}' && mv '{}' '{}'\nexec sleep 30\n",
                pid_tmp.display(),
                pid_tmp.display(),
                pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o755)).unwrap();
        *keychain::SECURITY_OVERRIDE.lock().unwrap() = Some(security);
        let _override_guard = SecurityOverrideGuard;

        // Part A: dropping SupervisedExec directly (before calling wait) cancels the
        // supervisor and kills + reaps the child.
        let supervised = keychain::spawn_exec_code_with_timeout(
            &[
                "find-generic-password",
                "-s",
                "zeron-test-nonexistent-service",
                "-a",
                "zeron-test-nonexistent-account",
            ],
            Duration::from_secs(30),
        );
        let mut pid_opt = None;
        for _ in 0..200 {
            if let Ok(raw) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = raw.trim().parse::<i32>()
            {
                pid_opt = Some(pid);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let pid = pid_opt.expect("helper wrote pid");
        drop(supervised);
        let mut reaped_a = false;
        for _ in 0..200 {
            let alive = std::process::Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !alive {
                reaped_a = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            reaped_a,
            "dropped SupervisedExec helper pid {pid} must be terminated and reaped"
        );

        // Part B: dropping an awaited exec_code_with_timeout future cancels the supervisor
        // and reaps the child in the background without leaving an orphan or zombie.
        let _ = std::fs::remove_file(&pid_file);
        let handle = tokio::spawn(async {
            keychain::exec_code_with_timeout(
                &[
                    "find-generic-password",
                    "-s",
                    "zeron-test-nonexistent-service",
                    "-a",
                    "zeron-test-nonexistent-account",
                ],
                Duration::from_secs(30),
            )
            .await
        });
        let mut pid2_opt = None;
        for _ in 0..200 {
            if let Ok(raw) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = raw.trim().parse::<i32>()
            {
                pid2_opt = Some(pid);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let pid2 = pid2_opt.expect("second helper wrote pid");
        handle.abort();
        let _ = handle.await;

        let mut reaped = false;
        for _ in 0..200 {
            let alive = std::process::Command::new("kill")
                .args(["-0", &pid2.to_string()])
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !alive {
                reaped = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            reaped,
            "aborted security helper pid {pid2} must be terminated and reaped on future drop"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn keychain_helper_terminates_and_reaps_child_on_timeout() {
        let _lock = SECURITY_TEST_LOCK.lock().await;
        use std::os::unix::fs::PermissionsExt;

        struct SecurityOverrideGuard;
        impl Drop for SecurityOverrideGuard {
            fn drop(&mut self) {
                *keychain::SECURITY_OVERRIDE.lock().unwrap() = None;
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("helper.pid");
        let pid_tmp = dir.path().join("helper.pid.tmp");
        let security = dir.path().join("security");
        std::fs::write(
            &security,
            format!(
                "#!/bin/sh\necho $$ > '{}' && mv '{}' '{}'\nexec sleep 30\n",
                pid_tmp.display(),
                pid_tmp.display(),
                pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o755)).unwrap();
        *keychain::SECURITY_OVERRIDE.lock().unwrap() = Some(security);
        let _override_guard = SecurityOverrideGuard;

        // 2s gives `/bin/sh` plenty of headroom to start and write the pid file even under
        // background QoS (`taskpolicy -b`) or loaded CI runners, while still well below `sleep 30`.
        let (code, _, stderr) = keychain::exec_code_with_timeout(
            &[
                "find-generic-password",
                "-s",
                "zeron-test-nonexistent-service",
                "-a",
                "zeron-test-nonexistent-account",
            ],
            Duration::from_secs(2),
        )
        .await;
        assert_eq!(code, None);
        assert!(stderr.contains("timed out"), "{stderr}");

        let pid: i32 = std::fs::read_to_string(&pid_file)
            .expect("helper wrote pid before timeout")
            .trim()
            .parse()
            .expect("numeric pid");
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(
            !alive,
            "timed-out security helper pid {pid} must be terminated and reaped before returning"
        );
    }

    #[test]
    fn codex_reset_credits_include_only_available_codex_resets() {
        let body = serde_json::json!({
            "available_count": 2,
            "credits": [
                {
                    "id": "credit-1",
                    "reset_type": "codex_rate_limits",
                    "status": "available",
                    "title": "Full reset (Weekly + 5 hr)",
                    "expires_at": "2026-10-04T02:01:00Z"
                },
                { "id": "credit-2", "reset_type": "future_type", "status": "available" },
                { "id": "credit-3", "reset_type": "codex_rate_limits", "status": "redeemed" }
            ]
        });
        let parsed = parse_codex_reset_credits(&body).unwrap();
        assert_eq!(parsed.available_count, 1);
        assert_eq!(parsed.credits.len(), 1);
        assert_eq!(parsed.credits[0].id, "credit-1");
        assert_eq!(parsed.credits[0].title, "Full reset (Weekly + 5 hr)");
        assert_eq!(
            parsed.credits[0].expires_at,
            Some("2026-10-04T02:01:00Z".parse().unwrap())
        );
    }

    #[test]
    fn codex_reset_auth_rejects_an_account_mismatch() {
        let claims = serde_json::json!({
            "email": "alice@example.com",
            "https://api.openai.com/auth": { "chatgpt_account_id": "account-alice" }
        });
        let id_token = format!("x.{}.x", BASE64_URL.encode(claims.to_string()));
        let credentials = serde_json::json!({
            "tokens": {
                "id_token": id_token,
                "access_token": "access-token",
                "account_id": "account-bob"
            }
        });
        let detected = parse_codex_auth(credentials.clone()).unwrap();
        let mut slot = Slot {
            id: slot_id_for(HarnessId::Codex, &detected.account_key),
            harness: HarnessId::Codex,
            account_key: detected.account_key,
            profile: detected.profile,
            credentials,
            claude_config: None,
            saved_at: 0,
            created_at: None,
            store_key: None,
            credentials_verified: false,
            source_fingerprint: None,
            user_id: None,
        };
        assert!(codex_slot_auth(&slot).is_err());
        slot.credentials["tokens"]["account_id"] = serde_json::json!("account-alice");
        assert_eq!(codex_slot_auth(&slot).unwrap().1, "account-alice");
    }

    #[test]
    fn plan_labels() {
        assert_eq!(
            claude_plan(Some("claude_max"), Some("default_claude_max_20x")).as_deref(),
            Some("Max 20×")
        );
        assert_eq!(
            claude_plan(Some("claude_pro"), None).as_deref(),
            Some("Pro")
        );
        assert_eq!(
            claude_plan(Some("claude_team"), Some("weird")).as_deref(),
            Some("Team")
        );
        assert_eq!(claude_plan(Some("free"), None), None);
        assert_eq!(codex_plan(Some("plus")).as_deref(), Some("ChatGPT Plus"));
        assert_eq!(codex_plan(Some("free")).as_deref(), Some("ChatGPT Free"));
        assert_eq!(codex_plan(None), None);
    }

    #[test]
    fn codex_window_labels_track_the_window_span() {
        assert_eq!(codex_window_label(2_592_000), "Month");
        assert_eq!(codex_window_label(18_000), "Session");
        assert_eq!(codex_window_label(604_800), "Week");
        assert_eq!(codex_window_label(0), "Session");
    }

    #[test]
    fn claude_usage_windows_map_buckets_and_percent() {
        let body = serde_json::json!({
            "five_hour": { "utilization": 6.0, "resets_at": "2026-04-08T18:59:59Z" },
            "seven_day": { "utilization": 35.0, "resets_at": "2026-04-14T16:59:59Z" },
            "extra_usage": { "is_enabled": true },
        });
        let snapshot = claude_usage_windows(&body).expect("windows");
        assert_eq!(snapshot.plan_label, None);
        let labels: Vec<_> = snapshot.windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["Session", "Week"]);
        assert!((snapshot.windows[0].used_fraction - 0.06).abs() < 1e-6);
        assert!((snapshot.windows[1].used_fraction - 0.35).abs() < 1e-6);
        assert_eq!(
            snapshot.windows[1].resets_at,
            Some(
                "2026-04-14T16:59:59Z"
                    .parse::<chrono::DateTime<Utc>>()
                    .unwrap()
            )
        );
    }

    #[test]
    fn claude_usage_windows_none_without_any_bucket() {
        assert!(claude_usage_windows(&serde_json::json!({ "extra_usage": {} })).is_none());
        assert!(claude_usage_windows(&serde_json::json!({ "five_hour": {} })).is_none());
    }

    #[test]
    fn cursor_buckets_read_cursors_own_percentages_not_spend_over_limit() {
        let body = serde_json::json!({
            "billingCycleEnd": "1794158314000",
            "planUsage": {
                "totalSpend": 63989, "includedSpend": 7000, "bonusSpend": 56989,
                "limit": 7000,
                "autoPercentUsed": 48.918, "apiPercentUsed": 48.064,
                "totalPercentUsed": 48.847,
            },
        });
        let windows = cursor_bucket_windows(&body);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "Cursor");
        assert!((windows[0].used_fraction - 0.48918).abs() < 1e-4);
        assert_eq!(windows[1].label, "Other");
        assert!((windows[1].used_fraction - 0.48064).abs() < 1e-4);
        assert!(windows[0].resets_at.is_some());
        assert!(cursor_bucket_windows(&serde_json::json!({ "planUsage": {} })).is_empty());
    }

    #[test]
    fn cursor_grok_window_is_weekly_percent() {
        let window = cursor_grok_window(&serde_json::json!({
            "usagePercent": 0.177784,
            "nextResetTimestampUtc": "2026-11-04T18:46:22.484Z",
        }))
        .expect("window");
        assert_eq!(window.label, "Grok");
        assert!((window.used_fraction - 0.00177784).abs() < 1e-7);
        assert_eq!(window.resets_at.unwrap().timestamp(), 1_793_817_982);
        assert!(cursor_grok_window(&serde_json::json!({})).is_none());
    }

    #[test]
    fn cursor_usage_window_derives_percent_from_spend_not_total_percent() {
        let body = serde_json::json!({
            "billingCycleStart": "1768399334000",
            "billingCycleEnd": "1771077734000",
            "planUsage": {
                "totalSpend": 28846,
                "includedSpend": 23222,
                "bonusSpend": 5624,
                "remaining": 11154,
                "limit": 40000,
                "totalPercentUsed": 11.5384,
            },
            "displayMessage": "You've used 72% of your included usage",
        });
        let window = cursor_usage_window(&body).expect("window");
        assert_eq!(window.label, "Month");
        assert!((window.used_fraction - 0.72115).abs() < 1e-5);
        assert_eq!(
            window.resets_at,
            Some(chrono::DateTime::<Utc>::from_timestamp_millis(1_771_077_734_000).unwrap())
        );
    }

    #[test]
    fn cursor_usage_window_absent_limit_is_unusable_not_zero() {
        assert!(cursor_usage_window(&serde_json::json!({ "planUsage": {} })).is_none());
        assert!(cursor_usage_window(&serde_json::json!({ "planUsage": { "limit": 0 } })).is_none());
    }

    #[test]
    fn cursor_usage_window_no_spend_is_zero_percent() {
        let window = cursor_usage_window(&serde_json::json!({
            "billingCycleEnd": 1771077734000i64,
            "planUsage": { "limit": 40000 },
        }))
        .expect("window");
        assert_eq!(window.used_fraction, 0.0);
    }

    #[test]
    fn cursor_auth_parses_and_gates_on_expiry() {
        let live = serde_json::json!({
            "version": 1,
            "backendUrl": "https://api2.cursor.sh",
            "apiKey": "key_abc123",
            "apiKeyExpiresAtMs": now_ms() + 86_400_000,
            "email": "dev@example.com",
            "createdAtMs": now_ms() - 1000,
        });
        let detected = parse_cursor_auth(live.clone()).expect("parses");
        assert_eq!(detected.account_key, "dev@example.com");
        assert_eq!(detected.profile.email, "dev@example.com");
        assert_eq!(detected.profile.auth_kind, AgentAuthKind::Oauth);
        assert!(
            detected
                .profile
                .plan
                .as_deref()
                .unwrap()
                .starts_with("Key expires")
        );
        assert!(cursor_key_usable(&live));

        let expired = serde_json::json!({
            "version": 1,
            "apiKey": "key_abc123",
            "apiKeyExpiresAtMs": now_ms() - 1000,
        });
        let detected = parse_cursor_auth(expired.clone()).expect("expired still detects");
        assert_eq!(detected.profile.plan.as_deref(), Some("Key expired"));
        assert!(detected.account_key.starts_with("api-key:"));
        assert!(!cursor_key_usable(&expired));

        assert!(cursor_key_usable(&serde_json::json!({"apiKey": "k"})));
        assert!(parse_cursor_auth(serde_json::json!({"version": 1})).is_none());
    }

    #[test]
    fn cursor_shim_output_scan() {
        let output = concat!(
            "npm warn something unrelated\n",
            "{\"ev\":\"auth-url\",\"url\":\"https://cursor.com/loginDeepControl?challenge=x\"}\n",
        );
        assert_eq!(
            scan_cursor_url(output).as_deref(),
            Some("https://cursor.com/loginDeepControl?challenge=x")
        );
        assert_eq!(scan_cursor_url("no frames here"), None);
        for url in [
            "https://evil.example/loginDeepControl?challenge=x",
            "https://cursor.com.evil.example/loginDeepControl",
            "http://cursor.com/loginDeepControl",
            "https://user@cursor.com/loginDeepControl",
            "https://cursor.com:8443/loginDeepControl",
            "javascript:alert(1)",
        ] {
            let frame = format!("{}\n", serde_json::json!({ "ev": "auth-url", "url": url }));
            assert_eq!(scan_cursor_url(&frame), None, "{url}");
        }
        assert!(
            scan_cursor_url(
                "{\"ev\":\"auth-url\",\"url\":\"https://www.cursor.com/loginDeepControl?c=1\"}\n"
            )
            .is_some()
        );
        assert_eq!(
            scan_shim_fatal("{\"ev\":\"fatal\",\"message\":\"cursor login failed: boom\"}\n")
                .as_deref(),
            Some("cursor login failed: boom")
        );
    }

    #[test]
    fn openai_url_scan() {
        assert_eq!(
            scan_openai_url("open https://auth.openai.com/authorize?x=1 in your browser\n")
                .as_deref(),
            Some("https://auth.openai.com/authorize?x=1")
        );
        assert_eq!(scan_openai_url("nothing here"), None);
        for output in [
            "open https://auth.openai.com.evil.example/authorize?x=1",
            "open https://auth.openai.com@evil.example/authorize?x=1",
            "open https://auth.openai.com:8443/authorize?x=1",
            "open http://auth.openai.com/authorize?x=1",
        ] {
            assert_eq!(scan_openai_url(output), None, "{output}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn noop_browser_script_is_stable_and_executable() {
        let root = tempfile::tempdir().expect("tempdir");
        let path = ensure_noop_browser(root.path()).expect("script");
        assert!(path.ends_with(".noop-browser"));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "#!/bin/sh\nexit 0\n"
        );
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(path.metadata().unwrap().permissions().mode() & 0o111 != 0);
        }
        assert_eq!(ensure_noop_browser(root.path()), Some(path));
    }

    #[test]
    fn urlencode_matches_encode_uri_component() {
        assert_eq!(
            urlencode("org:create_api_key user:profile"),
            "org%3Acreate_api_key%20user%3Aprofile"
        );
        assert_eq!(urlencode("https://a/b"), "https%3A%2F%2Fa%2Fb");
    }

    #[test]
    fn compose_claude_credentials_live_mcp_wins_over_stale_slot() {
        let target = serde_json::json!({
            "claudeAiOauth": { "accessToken": "alice" },
            "trustedDeviceToken": "alice-device",
            "mcpOAuth": { "github": { "accessToken": "stale" } },
            "pluginSecrets": { "old": true },
        });
        let live = serde_json::json!({
            "claudeAiOauth": { "accessToken": "bob" },
            "trustedDeviceToken": "bob-device",
            "mcpOAuth": { "github": { "accessToken": "live" } },
            "pluginSecrets": { "live": true },
        });
        let composed = compose_claude_credentials(&target, Some(&live));
        assert_eq!(composed["claudeAiOauth"]["accessToken"], "alice");
        assert_eq!(composed["trustedDeviceToken"], "alice-device");
        assert_eq!(composed["mcpOAuth"]["github"]["accessToken"], "live");
        assert_eq!(composed["pluginSecrets"]["live"], true);
        assert!(composed["pluginSecrets"].get("old").is_none());
    }

    #[test]
    fn compose_claude_credentials_does_not_resurrect_absent_live_mcp() {
        let target = serde_json::json!({
            "claudeAiOauth": { "accessToken": "alice" },
            "mcpOAuth": { "github": { "accessToken": "stale" } },
        });
        let live = serde_json::json!({
            "claudeAiOauth": { "accessToken": "bob" },
        });
        let composed = compose_claude_credentials(&target, Some(&live));
        assert_eq!(composed["claudeAiOauth"]["accessToken"], "alice");
        assert!(composed.get("mcpOAuth").is_none());
    }

    #[test]
    fn compose_claude_credentials_passthrough_without_live_or_oauth() {
        let target = serde_json::json!({
            "claudeAiOauth": { "accessToken": "alice" },
            "mcpOAuth": { "github": { "accessToken": "slot" } },
        });
        assert_eq!(compose_claude_credentials(&target, None), target);

        let api_key = serde_json::json!({ "apiKey": "sk-x" });
        let live = serde_json::json!({
            "claudeAiOauth": { "accessToken": "bob" },
            "mcpOAuth": { "github": { "accessToken": "live" } },
        });
        assert_eq!(
            compose_claude_credentials(&api_key, Some(&live)),
            api_key,
            "opaque/API-key shapes activate verbatim"
        );
    }

    #[test]
    fn with_claude_ai_oauth_keeps_sibling_keys() {
        let creds = serde_json::json!({
            "claudeAiOauth": { "accessToken": "old" },
            "mcpOAuth": { "github": { "accessToken": "keep" } },
        });
        let updated = with_claude_ai_oauth(&creds, serde_json::json!({ "accessToken": "new" }));
        assert_eq!(updated["claudeAiOauth"]["accessToken"], "new");
        assert_eq!(updated["mcpOAuth"]["github"]["accessToken"], "keep");
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    fn snapshot() -> UsageSnapshot {
        UsageSnapshot {
            windows: vec![AgentUsageWindow {
                label: "5h".into(),
                used_fraction: 0.4,
                resets_at: None,
            }],
            plan_label: None,
            codex_reset_credits: None,
        }
    }

    #[test]
    fn remote_login_tunnels_only_forward_the_redirect_port() {
        let url = "https://auth.openai.com/oauth/authorize?client_id=x\
                   &redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback";
        assert!(tunnel_port_allowed(1455, Some(url)));
        assert!(!tunnel_port_allowed(22, Some(url)));
        assert!(!tunnel_port_allowed(8080, Some(url)));
        assert!(!tunnel_port_allowed(1455, None));
        let privileged = "https://x/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A80%2Fcb";
        assert!(!tunnel_port_allowed(80, Some(privileged)));
    }

    #[tokio::test]
    async fn a_pasted_code_with_another_logins_state_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(AgentAccountsConfig {
            data_dir: dir.path().to_path_buf(),
            claude_config_dir: dir.path().join("claude"),
            claude_config_file: dir.path().join("claude.json"),
            codex_home: dir.path().join("codex"),
            cursor_sdk_auth_file: dir.path().join("cursor.json"),
            claude_keychain_service: None,
            antigravity_home: None,
            antigravity_keychain: false,
            ..AgentAccountsConfig::isolated(dir.path())
        });
        let start = accounts.start_claude_paste_login();
        assert!(start.url.contains("state="));
        let verifier = match lock(&accounts.inner.flows).get(&start.login_id) {
            Some(LoginFlow::Claude {
                verifier, state, ..
            }) => {
                assert_ne!(verifier, state);
                verifier.clone()
            }
            _ => panic!("paste flow registered"),
        };
        assert!(!start.url.contains(&verifier));
        let error = accounts
            .complete_login(&start.login_id, "code#not-the-state")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("different sign-in"), "{error}");
    }

    #[test]
    fn only_401_and_403_count_as_a_rejected_token() {
        assert!(matches!(
            classify_status(401, None),
            ProbeError::Unauthorized { .. }
        ));
        assert!(matches!(
            classify_status(403, None),
            ProbeError::Unauthorized { .. }
        ));
        assert!(matches!(
            classify_status(429, Some(90)),
            ProbeError::RateLimited {
                retry_after_secs: Some(90)
            }
        ));
        assert!(matches!(
            classify_status(503, None),
            ProbeError::Http { status: 503, .. }
        ));
    }

    #[test]
    fn rate_limit_backoff_honours_retry_after_within_bounds() {
        let limited = |secs| ProbeError::RateLimited {
            retry_after_secs: secs,
        };
        assert_eq!(limited(Some(120)).backoff(), Duration::from_secs(120));
        assert_eq!(limited(Some(0)).backoff(), Duration::from_secs(30));
        assert_eq!(limited(Some(86_400)).backoff(), Duration::from_secs(3600));
        assert_eq!(limited(None).backoff(), Duration::from_secs(300));
    }

    #[test]
    fn retry_after_parses_seconds_and_http_dates() {
        let now = Utc::now();
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, "45".parse().unwrap());
        assert_eq!(retry_after_secs(&headers, now), Some(45));
        let at = (now + chrono::TimeDelta::seconds(120)).to_rfc2822();
        headers.insert(reqwest::header::RETRY_AFTER, at.parse().unwrap());
        let parsed = retry_after_secs(&headers, now).unwrap();
        assert!((119..=120).contains(&parsed));
    }

    #[test]
    fn a_failure_keeps_the_last_good_usage_and_backs_off() {
        let mut entry = UsageEntry::default();
        entry.record(Ok(snapshot()), "creds".into(), 1_000);
        assert!(entry.error.is_none());
        let later = 1_000 + FORCED_MIN_INTERVAL.as_millis() as i64 + 1;
        entry.record(
            Err(ProbeError::RateLimited {
                retry_after_secs: Some(120),
            }),
            "creds".into(),
            later,
        );
        assert_eq!(entry.usage, Some(snapshot()));
        assert_eq!(entry.fetched_at, Some(1_000));
        let inside = later + 60_000;
        assert!(!entry.probe_due("creds", inside));
        assert!(!entry.probe_due("new-creds", inside));
        assert!(entry.probe_due("creds", later + 121_000));
    }

    #[test]
    fn a_rejected_token_reprobes_once_the_credentials_change() {
        let mut entry = UsageEntry::default();
        entry.record(
            Err(ProbeError::Unauthorized { status: 401 }),
            "old".into(),
            1_000,
        );
        let soon = 1_000 + FORCED_MIN_INTERVAL.as_millis() as i64 + 1;
        assert!(!entry.probe_due("old", soon));
        assert!(entry.probe_due("refreshed", soon));
    }

    #[test]
    fn usage_errors_read_as_reasons() {
        let mut entry = UsageEntry::default();
        entry.record(
            Err(ProbeError::RateLimited {
                retry_after_secs: Some(120),
            }),
            "c".into(),
            0,
        );
        let message = |harness, active, error: &ProbeError| {
            usage_error_message(harness, None, active, error, &entry, 0)
        };
        assert_eq!(
            message(
                HarnessId::ClaudeCode,
                true,
                &ProbeError::RateLimited {
                    retry_after_secs: Some(120)
                }
            )
            .as_deref(),
            Some("Rate limited by Anthropic — retrying in 2m")
        );
        assert_eq!(
            message(
                HarnessId::ClaudeCode,
                false,
                &ProbeError::Unauthorized { status: 401 }
            )
            .as_deref(),
            Some("Signed out — sign in again")
        );
        assert_eq!(
            message(
                HarnessId::Codex,
                false,
                &ProbeError::NoCredentials {
                    why: NoCredentials::Missing
                }
            ),
            None
        );
    }

    #[test]
    fn the_usage_cache_file_round_trips() {
        let mut entry = UsageEntry::default();
        entry.record(Ok(snapshot()), "c".into(), 5);
        let file = UsageCacheFile {
            entries: HashMap::from([("claude-code:acct".to_string(), entry)]),
        };
        let json = serde_json::to_string(&file).unwrap();
        let back: UsageCacheFile = serde_json::from_str(&json).unwrap();
        let entry = &back.entries["claude-code:acct"];
        assert_eq!(entry.usage, Some(snapshot()));
        assert_eq!(entry.fetched_at, Some(5));
        assert!(!json.contains("accessToken"));
    }
}

#[cfg(test)]
mod login_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn config(root: &Path) -> AgentAccountsConfig {
        AgentAccountsConfig {
            data_dir: root.join("data"),
            claude_config_dir: root.join("claude"),
            claude_config_file: root.join("claude.json"),
            codex_home: root.join("codex"),
            cursor_sdk_auth_file: root.join("cursor-sdk").join("auth.json"),
            claude_keychain_service: None,
            antigravity_home: Some(root.join("gemini")),
            antigravity_keychain: false,
            ..AgentAccountsConfig::isolated(root)
        }
    }

    fn write(path: &Path, contents: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn loopback_port_reads_only_local_http_redirects() {
        assert_eq!(
            loopback_port(
                "https://auth.openai.com/oauth/authorize?client_id=x\
                 &redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback"
            ),
            Some(1455)
        );
        assert_eq!(
            loopback_port(
                "https://accounts.google.com/o/oauth2/auth?redirect_uri=http://127.0.0.1:51234/"
            ),
            Some(51234)
        );
        assert_eq!(
            loopback_port(
                "https://claude.ai/oauth/authorize?redirect_uri=https%3A%2F%2Fconsole.anthropic.com%2Foauth%2Fcode%2Fcallback"
            ),
            None
        );
        assert_eq!(
            loopback_port("https://x.test/?redirect_uri=http://example.com:80/cb"),
            None
        );
        assert_eq!(loopback_port("https://cursor.com/loginDeepControl"), None);
        assert_eq!(loopback_port(""), None);
    }

    #[test]
    fn the_paste_code_fallback_keeps_anthropics_manual_redirect() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(tmp.path()));
        let start = accounts.start_claude_paste_login();
        assert_eq!(start.mode, AgentLoginMode::PasteCode);
        assert_eq!(start.callback_port, None);
        assert!(
            start
                .url
                .contains("redirect_uri=https%3A%2F%2Fconsole.anthropic.com")
        );
    }

    #[tokio::test]
    async fn antigravity_login_is_detected_from_settings_and_token_presence() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("gemini");
        let acp = home.join("antigravity-acp");
        assert_eq!(detect_antigravity_login(&home, false).await, None);
        write(&acp.join("acp_token.json"), "{}");
        let login = detect_antigravity_login(&home, false).await.unwrap();
        assert_eq!(login.method, "oauth-personal");
        let row = login.account();
        assert_eq!(row.harness, HarnessId::Antigravity);
        assert_eq!(row.display_name.as_deref(), Some("Google account"));
        assert_eq!(row.email, None);
        assert!(row.active && !row.switchable);
        assert!(row.usage_windows.is_empty() && row.usage_error.is_none());
        write(
            &acp.join("settings.json"),
            r#"{"auth": {"type": "oauth-business"}}"#,
        );
        assert_eq!(detect_antigravity_login(&home, false).await, None);
        write(&acp.join("acp_business_token.json"), "{}");
        let business = detect_antigravity_login(&home, false).await.unwrap();
        assert_eq!(
            business.account().plan_label.as_deref(),
            Some("Gemini Enterprise")
        );
        write(
            &acp.join("settings.json"),
            r#"{"auth": {"type": "gemini-api-key"}}"#,
        );
        let key = detect_antigravity_login(&home, false).await.unwrap();
        assert_eq!(
            key.account().display_name.as_deref(),
            Some("Gemini API key")
        );
        assert_eq!(key.account().auth_kind, Some(AgentAuthKind::ApiKey));
        write(
            &acp.join("settings.json"),
            r#"{"auth": {"type": "oauth-personal"}}"#,
        );
        std::fs::remove_file(acp.join("acp_token.json")).unwrap();
        assert_eq!(detect_antigravity_login(&home, false).await, None);
    }

    #[tokio::test]
    async fn the_list_shows_the_live_antigravity_login_as_one_active_row() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path());
        let accounts = AgentAccounts::new(config.clone());
        let listed = |snapshot: &AgentAccountsSnapshot| {
            snapshot
                .accounts
                .iter()
                .filter(|a| a.harness == HarnessId::Antigravity)
                .cloned()
                .collect::<Vec<_>>()
        };
        assert!(listed(&accounts.list(false).await.unwrap()).is_empty());
        write(
            &config
                .antigravity_home
                .as_ref()
                .unwrap()
                .join("antigravity-acp/acp_token.json"),
            "{}",
        );
        let rows = listed(&accounts.list(true).await.unwrap());
        assert_eq!(rows.len(), 1);
        assert!(rows[0].active && !rows[0].switchable);
        assert!(
            accounts
                .forget(HarnessId::Antigravity, &rows[0].id)
                .await
                .is_err()
        );
    }

    async fn token_server() -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let url = format!("http://{}/token", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = vec![0u8; 16 * 1024];
                let n = socket.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..n]).to_string();
                let leaky = request.contains("\"code\":\"leaky-code\"");
                let body = if request.contains("\"code\":\"good-code\"")
                    && request.contains("\"redirect_uri\":\"http://localhost:")
                {
                    serde_json::json!({
                        "access_token": "access",
                        "refresh_token": "refresh",
                        "expires_in": 3600,
                        "account": { "email_address": "new@example.com", "uuid": "acct-new" },
                    })
                    .to_string()
                } else if leaky {
                    r#"{"error":"invalid_grant","access_token":"LEAKED-SECRET-123"}"#.into()
                } else {
                    String::new()
                };
                let status = if body.is_empty() || leaky {
                    "400 Bad Request"
                } else {
                    "200 OK"
                };
                let _ = socket
                    .write_all(
                        http_response(status, &[("Content-Type", "application/json")], &body)
                            .as_bytes(),
                    )
                    .await;
            }
        });
        (url, task)
    }

    async fn browser_get(port: u16, target: &str) -> String {
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        socket
            .write_all(
                format!("GET {target} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n").as_bytes(),
            )
            .await
            .unwrap();
        let mut response = String::new();
        let _ = socket.read_to_string(&mut response).await;
        response
    }

    async fn poll_until_settled(accounts: &AgentAccounts, login_id: &str) -> AgentLoginPoll {
        for _ in 0..100 {
            let poll = accounts.poll_login(login_id).await.unwrap();
            if poll.status != AgentLoginStatus::Pending {
                return poll;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("login never settled");
    }

    #[tokio::test]
    async fn claude_loopback_login_finishes_when_the_browser_lands() {
        let tmp = tempfile::tempdir().unwrap();
        let (token_url, _server) = token_server().await;
        let endpoints = ProbeEndpoints {
            claude_loopback_token: token_url,
            claude_profile: "http://127.0.0.1:9/profile".into(),
            ..Default::default()
        };
        let accounts =
            AgentAccounts::with_endpoints(config(tmp.path()), endpoints, Default::default());
        let start = accounts.start_login(HarnessId::ClaudeCode).await.unwrap();
        assert_eq!(start.mode, AgentLoginMode::Browser);
        let port = start.callback_port.unwrap();
        let state = reqwest::Url::parse(&start.url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();

        assert!(
            browser_get(port, "/favicon.ico")
                .await
                .starts_with("HTTP/1.1 404")
        );
        assert!(
            browser_get(port, "/callback?code=good-code&state=someone-else")
                .await
                .starts_with("HTTP/1.1 400")
        );
        let poll = accounts.poll_login(&start.login_id).await.unwrap();
        assert_eq!(poll.status, AgentLoginStatus::Pending);

        let response = browser_get(port, &format!("/callback?code=good-code&state={state}")).await;
        assert!(response.starts_with("HTTP/1.1 302"), "{response}");
        assert!(response.contains(CLAUDE_LOOPBACK_SUCCESS_URL));
        let poll = poll_until_settled(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Done, "{:?}", poll.message);
        let snapshot = accounts.list(false).await.unwrap();
        assert!(
            snapshot
                .accounts
                .iter()
                .any(|a| a.harness == HarnessId::ClaudeCode
                    && a.email.as_deref() == Some("new@example.com")
                    && a.active)
        );
    }

    fn write_live_claude(root: &Path, uuid: &str, email: &str, token: &str) {
        let config = config(root);
        write(
            &config.claude_config_file,
            &serde_json::json!({
                "oauthAccount": { "accountUuid": uuid, "emailAddress": email },
                "projects": { "/keep/me": {} },
            })
            .to_string(),
        );
        write(
            &config.claude_creds_file(),
            &serde_json::json!({
                "claudeAiOauth": {
                    "accountUuid": uuid,
                    "accessToken": token,
                    "refreshToken": "rt",
                    "expiresAt": 1
                },
                "mcpOAuth": { "server": "keep" },
            })
            .to_string(),
        );
    }

    async fn sign_in_new_account(accounts: &AgentAccounts) {
        let start = accounts.start_login(HarnessId::ClaudeCode).await.unwrap();
        let port = start.callback_port.unwrap();
        let state = reqwest::Url::parse(&start.url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        browser_get(port, &format!("/callback?code=good-code&state={state}")).await;
        let poll = poll_until_settled(accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Done, "{:?}", poll.message);
    }

    fn loopback_accounts(root: &Path, token_url: String) -> AgentAccounts {
        let endpoints = ProbeEndpoints {
            claude_loopback_token: token_url,
            claude_profile: "http://127.0.0.1:9/profile".into(),
            ..Default::default()
        };
        AgentAccounts::with_endpoints(config(root), endpoints, Default::default())
    }

    async fn fixed_server(
        status: &'static str,
        body: &'static str,
    ) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = vec![0u8; 16 * 1024];
                let _ = socket.read(&mut request).await;
                if !request.starts_with(b"HEAD ") {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                let _ = socket
                    .write_all(
                        http_response(status, &[("Content-Type", "application/json")], body)
                            .as_bytes(),
                    )
                    .await;
            }
        });
        (url, hits)
    }

    fn claude_slot(uuid: &str, email: &str, refresh: &str, expires_at: i64) -> Slot {
        Slot {
            id: slot_id_for(HarnessId::ClaudeCode, uuid),
            harness: HarnessId::ClaudeCode,
            account_key: uuid.into(),
            profile: SlotProfile {
                email: email.into(),
                display_name: None,
                organization: None,
                plan: None,
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: serde_json::json!({ "claudeAiOauth": {
                "accessToken": format!("at-{refresh}"),
                "refreshToken": refresh,
                "expiresAt": expires_at,
            }}),
            claude_config: Some(serde_json::json!({
                "oauthAccount": { "accountUuid": uuid, "emailAddress": email },
            })),
            saved_at: now_ms(),
            created_at: None,
            store_key: None,
            credentials_verified: true,
            source_fingerprint: None,
            user_id: None,
        }
    }

    #[test]
    fn an_older_claude_rotation_is_recognised() {
        let pair = |refresh: &str, expires: serde_json::Value| serde_json::json!({ "claudeAiOauth": { "refreshToken": refresh, "expiresAt": expires } });
        assert!(claude_login_is_older(
            &pair("old", 10.into()),
            &pair("new", 20.into())
        ));
        assert!(!claude_login_is_older(
            &pair("new", 10.into()),
            &pair("new", 20.into())
        ));
        assert!(!claude_login_is_older(
            &pair("newer", 30.into()),
            &pair("new", 20.into())
        ));
        assert!(!claude_login_is_older(
            &pair("old", 0.into()),
            &pair("new", 20.into())
        ));
        assert!(!claude_login_is_older(
            &pair("old", serde_json::Value::Null),
            &pair("new", 20.into())
        ));
        assert!(!claude_login_is_older(
            &serde_json::json!({}),
            &pair("new", 20.into())
        ));
    }

    #[tokio::test]
    async fn a_stale_live_read_never_replaces_a_newer_claude_slot() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(tmp.path()));
        write_live_claude(tmp.path(), "acct-a", "a@example.com", "stale");
        let newer = claude_slot("acct-a", "a@example.com", "rotated", now_ms() + 3_600_000);
        accounts.write_slot(&newer).unwrap();

        accounts.list(false).await.unwrap();
        let slot = accounts
            .read_slot(HarnessId::ClaudeCode, &newer.id)
            .unwrap();
        assert_eq!(slot.credentials["claudeAiOauth"]["refreshToken"], "rotated");
    }

    #[tokio::test]
    async fn switching_to_a_spent_claude_login_is_refused_and_the_live_one_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let (token_url, hits) =
            fixed_server("400 Bad Request", r#"{"error":"invalid_grant"}"#).await;
        let endpoints = ProbeEndpoints {
            claude_token: token_url,
            ..Default::default()
        };
        let accounts =
            AgentAccounts::with_endpoints(config(tmp.path()), endpoints, Default::default());
        write_live_claude(tmp.path(), "acct-a", "a@example.com", "live");
        let dead = claude_slot("acct-b", "b@example.com", "spent", now_ms() - 60_000);
        accounts.write_slot(&dead).unwrap();

        let err = accounts
            .activate(HarnessId::ClaudeCode, &dead.id)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("expired"), "{err}");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        let live = read_json(&config(tmp.path()).claude_creds_file()).unwrap();
        assert_eq!(live["claudeAiOauth"]["accessToken"], "live");
        let cfg = read_json(&config(tmp.path()).claude_config_file).unwrap();
        assert_eq!(cfg["oauthAccount"]["accountUuid"], "acct-a");
        for lock in
            zeron_harness::claude::refresh_lock::lock_paths(&config(tmp.path()).claude_config_dir)
        {
            assert!(!lock.exists(), "{}", lock.display());
        }
    }

    #[tokio::test]
    async fn a_claude_switch_waits_for_a_refresh_in_flight() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(tmp.path()));
        write_live_claude(tmp.path(), "acct-a", "a@example.com", "live");
        let other = claude_slot("acct-b", "b@example.com", "rt-b", now_ms() + 3_600_000);
        accounts.write_slot(&other).unwrap();
        let claude_dir = config(tmp.path()).claude_config_dir;
        let [held, _] = zeron_harness::claude::refresh_lock::lock_paths(&claude_dir);
        std::fs::create_dir_all(&held).unwrap();

        let switch = tokio::spawn({
            let accounts = accounts.clone();
            let id = other.id.clone();
            async move { accounts.activate(HarnessId::ClaudeCode, &id).await }
        });
        tokio::time::sleep(Duration::from_millis(400)).await;
        let live = read_json(&config(tmp.path()).claude_creds_file()).unwrap();
        assert_eq!(
            live["claudeAiOauth"]["accessToken"], "live",
            "swapped mid-refresh"
        );

        std::fs::remove_dir(&held).unwrap();
        switch.await.unwrap().unwrap();
        let live = read_json(&config(tmp.path()).claude_creds_file()).unwrap();
        assert_eq!(live["claudeAiOauth"]["refreshToken"], "rt-b");
        assert_eq!(live["mcpOAuth"]["server"], "keep");
    }

    #[tokio::test]
    async fn the_live_claude_grant_is_never_refreshed_when_its_identity_is_unreadable() {
        let tmp = tempfile::tempdir().unwrap();
        let (usage_url, _) = fixed_server("401 Unauthorized", "{}").await;
        let (token_url, refreshes) = fixed_server(
            "200 OK",
            r#"{"access_token":"x","refresh_token":"y","expires_in":3600}"#,
        )
        .await;
        let endpoints = ProbeEndpoints {
            claude_usage: usage_url,
            claude_token: token_url,
            ..Default::default()
        };
        let accounts =
            AgentAccounts::with_endpoints(config(tmp.path()), endpoints, Default::default());
        write_live_claude(tmp.path(), "acct-a", "a@example.com", "live");
        accounts.list(false).await.unwrap();
        write(&config(tmp.path()).claude_config_file, "{\"oauthAcc");

        accounts.list(true).await.unwrap();
        assert_eq!(refreshes.load(std::sync::atomic::Ordering::SeqCst), 0);
        let slot = accounts
            .read_slot(
                HarnessId::ClaudeCode,
                &slot_id_for(HarnessId::ClaudeCode, "acct-a"),
            )
            .unwrap();
        assert_eq!(slot.credentials["claudeAiOauth"]["refreshToken"], "rt");
    }

    #[tokio::test]
    async fn a_saved_claude_slot_refresh_records_the_new_refresh_token_lifetime() {
        let tmp = tempfile::tempdir().unwrap();
        let (token_url, _) = fixed_server(
            "200 OK",
            r#"{"access_token":"fresh","refresh_token":"rt2","expires_in":3600,"refresh_token_expires_in":86400}"#,
        )
        .await;
        let endpoints = ProbeEndpoints {
            claude_token: token_url,
            ..Default::default()
        };
        let accounts =
            AgentAccounts::with_endpoints(config(tmp.path()), endpoints, Default::default());
        let mut slot = claude_slot("acct-b", "b@example.com", "rt1", now_ms() - 60_000);
        slot.credentials["claudeAiOauth"]["refreshTokenExpiresAt"] = 1.into();
        accounts.write_slot(&slot).unwrap();

        let fresh = accounts.revive_claude_slot(slot).await.unwrap();
        let oauth = &fresh.credentials["claudeAiOauth"];
        assert_eq!(oauth["accessToken"], "fresh");
        assert_eq!(oauth["refreshToken"], "rt2");
        assert!(oauth["refreshTokenExpiresAt"].as_i64().unwrap() > now_ms() + 80_000_000);
    }

    #[tokio::test]
    async fn re_signing_in_the_live_account_replaces_its_dead_tokens() {
        let tmp = tempfile::tempdir().unwrap();
        let (token_url, _server) = token_server().await;
        let accounts = loopback_accounts(tmp.path(), token_url);
        write_live_claude(tmp.path(), "acct-new", "new@example.com", "dead");
        accounts.list(false).await.unwrap();

        sign_in_new_account(&accounts).await;

        let creds = read_json(&config(tmp.path()).claude_creds_file()).unwrap();
        assert_eq!(creds["claudeAiOauth"]["accessToken"], "access");
        assert_eq!(creds["mcpOAuth"]["server"], "keep");
        let snapshot = accounts.list(false).await.unwrap();
        let rows: Vec<_> = snapshot
            .accounts
            .iter()
            .filter(|a| a.harness == HarnessId::ClaudeCode)
            .collect();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].active);
        let slot = accounts
            .read_slots(HarnessId::ClaudeCode)
            .into_iter()
            .next()
            .unwrap();
        assert_eq!(slot.credentials["claudeAiOauth"]["accessToken"], "access");
    }

    #[tokio::test]
    async fn signing_in_another_account_leaves_the_live_login_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let (token_url, _server) = token_server().await;
        let accounts = loopback_accounts(tmp.path(), token_url);
        write_live_claude(tmp.path(), "acct-bob", "bob@example.com", "bob-token");
        accounts.list(false).await.unwrap();

        sign_in_new_account(&accounts).await;

        let creds = read_json(&config(tmp.path()).claude_creds_file()).unwrap();
        assert_eq!(creds["claudeAiOauth"]["accessToken"], "bob-token");
        let snapshot = accounts.list(false).await.unwrap();
        assert!(
            snapshot
                .accounts
                .iter()
                .any(|a| a.email.as_deref() == Some("new@example.com") && !a.active)
        );
        assert!(
            snapshot
                .accounts
                .iter()
                .any(|a| a.email.as_deref() == Some("bob@example.com") && a.active)
        );
    }

    #[tokio::test]
    async fn a_failed_claude_exchange_never_echoes_the_response_body() {
        let tmp = tempfile::tempdir().unwrap();
        let (token_url, _server) = token_server().await;
        let endpoints = ProbeEndpoints {
            claude_loopback_token: token_url,
            claude_profile: "http://127.0.0.1:9/profile".into(),
            ..Default::default()
        };
        let accounts =
            AgentAccounts::with_endpoints(config(tmp.path()), endpoints, Default::default());
        let start = accounts.start_login(HarnessId::ClaudeCode).await.unwrap();
        let port = start.callback_port.unwrap();
        let state = reqwest::Url::parse(&start.url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let page = browser_get(port, &format!("/callback?code=leaky-code&state={state}")).await;
        assert!(page.starts_with("HTTP/1.1 400"), "{page}");
        assert!(!page.contains("LEAKED"), "{page}");
        assert!(!page.contains("invalid_grant"), "{page}");
        assert!(
            page.contains("Anthropic rejected the code (400 Bad Request) — try again."),
            "{page}"
        );
        let poll = poll_until_settled(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Error);
        let message = poll.message.unwrap();
        assert_eq!(
            message,
            "Anthropic rejected the code (400 Bad Request) — try again."
        );
    }

    #[tokio::test]
    async fn a_refused_claude_callback_is_an_error_not_a_silent_reset() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(tmp.path()));
        let start = accounts.start_login(HarnessId::ClaudeCode).await.unwrap();
        let port = start.callback_port.unwrap();
        let state = reqwest::Url::parse(&start.url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let response = browser_get(
            port,
            &format!(
                "/callback?error=access_denied&error_description=User%20declined&state={state}"
            ),
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 400"), "{response}");
        let poll = poll_until_settled(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Error);
        assert!(poll.message.unwrap().contains("User declined"));
    }

    #[tokio::test]
    async fn a_relayed_callback_reaches_only_the_requesters_login_port() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let tmp = tempfile::tempdir().unwrap();
        let routes = zeron_preview::login::CallbackRoutes::default();
        let accounts = AgentAccounts::with_callback_routes(config(tmp.path()), routes.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let cli = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            socket
                .write_all(b"HTTP/1.1 302 Found\r\nLocation: https://example.com/done\r\n\r\n")
                .await
                .unwrap();
            request
        });
        routes.register("login-1", port, "phone", Duration::from_secs(60));
        for (login, requester, path) in [
            ("login-1", "laptop", "/callback"),
            ("login-2", "phone", "/callback"),
            ("login-1", "phone", "/callback HTTP/1.1\r\nX: y"),
            ("login-1", "phone", "http://evil/"),
        ] {
            let refused = accounts.relay_callback(login, requester, path).await;
            assert!(refused.is_err(), "{login} {requester} {path:?}");
        }
        let relayed = accounts
            .relay_callback("login-1", "phone", "/callback?code=abc&state=xyz")
            .await
            .unwrap();
        assert_eq!(relayed.status, 302);
        assert_eq!(
            relayed.location.as_deref(),
            Some("https://example.com/done")
        );
        let request = cli.await.unwrap();
        assert!(request.starts_with("GET /callback?code=abc&state=xyz HTTP/1.1\r\n"));
    }

    #[tokio::test]
    async fn a_login_for_another_device_publishes_its_callback_until_it_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let routes = zeron_preview::login::CallbackRoutes::default();
        let accounts = AgentAccounts::with_callback_routes(config(tmp.path()), routes.clone());
        let local = accounts.start_login(HarnessId::ClaudeCode).await.unwrap();
        assert!(!routes.is_registered(&local.login_id));
        accounts.cancel_login(&local.login_id);
        let remote = accounts
            .start_login_for(HarnessId::ClaudeCode, Some("device-a"))
            .await
            .unwrap();
        assert!(remote.callback_port.is_some());
        assert!(routes.is_registered(&remote.login_id));
        accounts.cancel_login(&remote.login_id);
        assert!(!routes.is_registered(&remote.login_id));
    }

    fn recording_sink(
        fail: Option<&'static str>,
    ) -> (CaptureSink, Arc<Mutex<Vec<serde_json::Value>>>) {
        let got = Arc::new(Mutex::new(Vec::new()));
        let log = got.clone();
        let sink: CaptureSink = Arc::new(move |value| {
            let log = log.clone();
            Box::pin(async move {
                lock(&log).push(value);
                fail.map_or(Ok(()), |message| Err(message.to_string()))
            })
        });
        (sink, got)
    }

    async fn poll_until_settled_slowly(accounts: &AgentAccounts, login_id: &str) -> AgentLoginPoll {
        for _ in 0..200 {
            let poll = accounts.poll_login(login_id).await.unwrap();
            if poll.status != AgentLoginStatus::Pending {
                return poll;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("login never settled");
    }

    fn no_sign_in_homes_left(root: &Path) -> bool {
        std::fs::read_dir(config(root).root_dir())
            .map(|entries| {
                entries
                    .flatten()
                    .all(|e| !e.file_name().to_string_lossy().starts_with(".login-"))
            })
            .unwrap_or(true)
    }

    #[tokio::test]
    async fn claude_capture_hands_off_tokens_without_touching_this_device() {
        let tmp = tempfile::tempdir().unwrap();
        let (token_url, _server) = token_server().await;
        let accounts = loopback_accounts(tmp.path(), token_url);
        let (sink, captured) = recording_sink(None);
        let start = accounts
            .start_capture_login(HarnessId::ClaudeCode, None, sink)
            .await
            .unwrap();
        assert_eq!(start.mode, AgentLoginMode::Browser);
        let port = start.callback_port.unwrap();
        let state = reqwest::Url::parse(&start.url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let response = browser_get(port, &format!("/callback?code=good-code&state={state}")).await;
        assert!(response.starts_with("HTTP/1.1 302"), "{response}");
        let poll = poll_until_settled(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Done, "{:?}", poll.message);

        let captured = lock(&captured).clone();
        assert_eq!(captured.len(), 1);
        let credential = &captured[0]["credential"];
        assert_eq!(credential["accessToken"], "access");
        assert_eq!(credential["refreshToken"], "refresh");
        assert!(credential["expiresAt"].as_i64().unwrap() > now_ms());
        assert!(
            credential["scopes"]
                .as_array()
                .is_some_and(|s| !s.is_empty())
        );
        assert!(captured[0]["profile"].is_object());
        let config = config(tmp.path());
        assert!(!config.claude_creds_file().exists());
        assert!(!config.claude_config_file.exists());
        assert!(accounts.read_slots(HarnessId::ClaudeCode).is_empty());
        let snapshot = accounts.list(false).await.unwrap();
        assert!(
            !snapshot
                .accounts
                .iter()
                .any(|a| a.harness == HarnessId::ClaudeCode)
        );
    }

    #[tokio::test]
    async fn claude_capture_keeps_the_live_login_and_reports_upload_failures() {
        let tmp = tempfile::tempdir().unwrap();
        let (token_url, _server) = token_server().await;
        let accounts = loopback_accounts(tmp.path(), token_url);
        write_live_claude(tmp.path(), "acct-bob", "bob@example.com", "bob-token");
        accounts.list(false).await.unwrap();
        let live_before = std::fs::read_to_string(config(tmp.path()).claude_creds_file()).unwrap();
        let slots_before = accounts.read_slots(HarnessId::ClaudeCode).len();

        let (sink, captured) = recording_sink(Some("The vault refused that sign-in."));
        let start = accounts
            .start_capture_login(HarnessId::ClaudeCode, None, sink)
            .await
            .unwrap();
        let state = reqwest::Url::parse(&start.url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let page = browser_get(
            start.callback_port.unwrap(),
            &format!("/callback?code=good-code&state={state}"),
        )
        .await;
        assert!(page.starts_with("HTTP/1.1 400"), "{page}");
        assert!(page.contains("The vault refused that sign-in."), "{page}");
        let poll = poll_until_settled(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Error);
        assert_eq!(
            poll.message.as_deref(),
            Some("The vault refused that sign-in.")
        );
        assert_eq!(lock(&captured).len(), 1);
        assert_eq!(
            std::fs::read_to_string(config(tmp.path()).claude_creds_file()).unwrap(),
            live_before,
            "the live login is never rewritten"
        );
        assert_eq!(
            accounts.read_slots(HarnessId::ClaudeCode).len(),
            slots_before
        );
    }

    #[cfg(unix)]
    fn fake_codex(root: &Path, auth_json: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = root.join("fake-codex");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n\
                 echo 'Starting local login server on http://localhost:1455.' >&2\n\
                 echo 'https://auth.openai.com/oauth/authorize?response_type=code&state=s' >&2\n\
                 sleep 0.3\n\
                 printf '%s' '{auth_json}' > \"$CODEX_HOME/auth.json\"\n\
                 sleep 0.2\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_capture_uploads_auth_json_and_shreds_the_throwaway_home() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(tmp.path()));
        accounts.override_cli(
            HarnessId::Codex,
            fake_codex(
                tmp.path(),
                r#"{"tokens":{"id_token":"id","access_token":"at","refresh_token":"rt","account_id":"acct"},"last_refresh":"2026-10-01T00:00:00Z"}"#,
            ),
        );
        let (sink, captured) = recording_sink(None);
        let start = accounts
            .start_capture_login(HarnessId::Codex, None, sink)
            .await
            .unwrap();
        assert!(
            start.url.starts_with("https://auth.openai.com/"),
            "{}",
            start.url
        );
        let poll = poll_until_settled_slowly(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Done, "{:?}", poll.message);

        let captured = lock(&captured).clone();
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0]["tokens"]["refresh_token"], "rt");
        assert!(no_sign_in_homes_left(tmp.path()));
        assert!(!config(tmp.path()).codex_auth_file().exists());
        assert!(accounts.read_slots(HarnessId::Codex).is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_capture_refuses_an_api_key_login() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(tmp.path()));
        accounts.override_cli(
            HarnessId::Codex,
            fake_codex(tmp.path(), r#"{"OPENAI_API_KEY":"sk-test"}"#),
        );
        let (sink, captured) = recording_sink(None);
        let start = accounts
            .start_capture_login(HarnessId::Codex, None, sink)
            .await
            .unwrap();
        let poll = poll_until_settled_slowly(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Error);
        assert!(poll.message.unwrap().contains("API key"));
        assert!(lock(&captured).is_empty(), "nothing is uploaded");
        assert!(no_sign_in_homes_left(tmp.path()));
    }

    #[cfg(unix)]
    fn fake_login_cli(
        root: &Path,
        name: &str,
        home_var: &str,
        url: &str,
        contents: &str,
    ) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = root.join(name);
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n\
                 echo 'Open {url} and enter the code ABCD-EFGH' >&2\n\
                 sleep 0.3\n\
                 printf '%s' '{contents}' > \"${home_var}/auth.json\"\n\
                 sleep 0.2\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn grok_capture_uploads_the_token_set_and_leaves_this_device_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(tmp.path()));
        let auth = r#"{"https://auth.x.ai::client-1":{"key":"at","refresh_token":"rt","expires_at":"2030-01-01T00:00:00Z","oidc_issuer":"https://auth.x.ai","oidc_client_id":"client-1","user_id":"u1","email":"ada@x.ai","first_name":"Ada","subscription_tier":"SUBSCRIPTION_TIER_SUPER_GROK"}}"#;
        accounts.override_cli(
            HarnessId::Grok,
            fake_login_cli(
                tmp.path(),
                "fake-grok",
                "GROK_HOME",
                "https://accounts.x.ai/device",
                auth,
            ),
        );
        let (sink, captured) = recording_sink(None);
        let start = accounts
            .start_capture_login(HarnessId::Grok, None, sink)
            .await
            .unwrap();
        assert!(
            start.url.starts_with("https://accounts.x.ai/"),
            "{}",
            start.url
        );
        let poll = poll_until_settled_slowly(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Done, "{:?}", poll.message);
        let captured = lock(&captured).clone();
        assert_eq!(captured.len(), 1);
        let upload = &captured[0];
        assert_eq!(upload["provider"], "grok");
        assert_eq!(upload["material"]["scope"], "https://auth.x.ai::client-1");
        assert_eq!(upload["material"]["grokAuth"]["refresh_token"], "rt");
        assert_eq!(upload["profile"]["email"], "ada@x.ai");
        assert!(no_sign_in_homes_left(tmp.path()));
        assert!(accounts.read_slots(HarnessId::Grok).is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn hermes_capture_uploads_its_nous_login_and_leaves_this_device_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(tmp.path()));
        let live = accounts.inner.config.hermes_home.join("auth.json");
        std::fs::create_dir_all(live.parent().unwrap()).unwrap();
        std::fs::write(&live, r#"{"version":1,"providers":{}}"#).unwrap();
        let auth = r#"{"version":1,"providers":{"nous":{"access_token":"nat","refresh_token":"nrt","expires_at":"2030-01-01T00:00:00Z","client_id":"hermes-cli","portal_base_url":"https://portal.nousresearch.com","inference_base_url":"https://inference-api.nousresearch.com/v1","scope":"inference:invoke"}}}"#;
        accounts.override_cli(
            HarnessId::Hermes,
            fake_login_cli(
                tmp.path(),
                "fake-hermes",
                "HERMES_HOME",
                "https://portal.nousresearch.com/device",
                auth,
            ),
        );
        let (sink, captured) = recording_sink(None);
        let start = accounts
            .start_capture_login(HarnessId::Hermes, Some("nous"), sink)
            .await
            .unwrap();
        let poll = poll_until_settled_slowly(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Done, "{:?}", poll.message);
        let captured = lock(&captured).clone();
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0]["provider"], "nous");
        assert_eq!(captured[0]["material"]["nousAuth"]["refresh_token"], "nrt");
        assert_eq!(
            captured[0]["material"]["nousAuth"]["portal_base_url"],
            "https://portal.nousresearch.com"
        );
        assert_eq!(
            std::fs::read_to_string(&live).unwrap(),
            r#"{"version":1,"providers":{}}"#
        );
        assert!(no_sign_in_homes_left(tmp.path()));
    }

    #[test]
    fn hermes_xai_antigravity_and_muse_captures_are_their_own_records() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let claims = |claims: serde_json::Value| {
            format!(
                "h.{}.s",
                BASE64_URL.encode(serde_json::to_vec(&claims).unwrap())
            )
        };
        assert_eq!(hermes_xai_capture(home), Ok(None));
        let id_token = claims(serde_json::json!({ "email": "ada@x.ai" }));
        let auth = serde_json::json!({ "providers": { "xai-oauth": {
            "tokens": { "access_token": "xat", "refresh_token": "xrt", "id_token": id_token },
            "auth_mode": "oauth_device_code",
            "discovery": { "token_endpoint": "https://auth.x.ai/oauth2/token" },
        } } });
        std::fs::write(home.join("auth.json"), auth.to_string()).unwrap();
        let xai = hermes_xai_capture(home).unwrap().unwrap();
        assert_eq!(xai["provider"], "xai-oauth");
        assert_eq!(xai["material"]["xaiOauth"]["tokens"]["refresh_token"], "xrt");
        assert_eq!(xai["profile"]["email"], "ada@x.ai");
        assert_eq!(hermes_nous_capture(home), Ok(None), "no Nous login there");
        assert_eq!(antigravity_capture(home), Ok(None));
        let acp = home.join("antigravity-acp");
        std::fs::create_dir_all(&acp).unwrap();
        std::fs::write(
            acp.join("acp_token.json"),
            r#"{"client_id":"cid","client_secret":"cs","refresh_token":"grt","token_uri":"https://oauth2.googleapis.com/token","scopes":["openid"],"project_id":"p1"}"#,
        )
        .unwrap();
        let google = antigravity_capture(home).unwrap().unwrap();
        assert_eq!(google["provider"], "antigravity");
        assert_eq!(google["material"]["antigravityToken"]["project_id"], "p1");
        let muse = home.join("muse.json");
        assert_eq!(muse_capture(&muse), None);
        std::fs::write(
            &muse,
            r#"{"schema_version":2,"providers":{"meta":{"mechanism":"oauth","access_token":"mat","expires_at":1900000000,"user_email":"ada@meta.com","user_full_name":"Ada L"}}}"#,
        )
        .unwrap();
        let meta = muse_capture(&muse).unwrap();
        assert_eq!(meta["provider"], "muse");
        assert_eq!(meta["material"]["museAuth"]["schema_version"], 2);
        assert_eq!(meta["profile"]["email"], "ada@meta.com");
        assert_eq!(meta["profile"]["displayName"], "Ada L");
        std::fs::write(
            &muse,
            r#"{"schema_version":3,"accounts":{"default":{"meta":{"access_token":"mat2"}}}}"#,
        )
        .unwrap();
        assert_eq!(
            muse_capture(&muse).unwrap()["material"]["museAuth"]["schema_version"],
            3,
            "found deeper, wherever Muse puts it"
        );
    }

    #[test]
    fn a_cursor_capture_is_its_key_and_expiry() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(cursor_capture(tmp.path()), Ok(None), "nothing minted yet");
        std::fs::write(
            tmp.path().join("auth.json"),
            r#"{"apiKey":"key_1","apiKeyExpiresAtMs":1900000000000,"email":"ada@example.com"}"#,
        )
        .unwrap();
        assert_eq!(
            cursor_capture(tmp.path()).unwrap(),
            Some(serde_json::json!({
                "provider": "cursor-key",
                "material": {"key": "key_1", "expiresAt": 1900000000000i64},
                "profile": {"email": "ada@example.com"},
            }))
        );
        std::fs::write(
            tmp.path().join("auth.json"),
            r#"{"https://auth.x.ai::c":{"key":"at","user_id":"u"}}"#,
        )
        .unwrap();
        assert_eq!(grok_capture(tmp.path()), Ok(None));
    }

    #[tokio::test]
    async fn capture_is_offered_only_for_sign_ins_cloud_takes() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(tmp.path()));
        let (sink, _) = recording_sink(None);
        for (harness, provider) in [
            (HarnessId::Hermes, Some("qwen-oauth")),
            (HarnessId::Opencode, Some("anthropic")),
            (HarnessId::Pi, Some("kimi-coding")),
            (HarnessId::Fx, None),
            (HarnessId::Mock, None),
        ] {
            assert!(
                accounts
                    .start_capture_login(harness, provider, sink.clone())
                    .await
                    .is_err(),
                "{harness:?} {provider:?}"
            );
        }
        assert!(no_sign_in_homes_left(tmp.path()));
    }
}

#[cfg(test)]
mod snapshot_watch_tests {
    use super::*;

    fn write(path: &Path, contents: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    #[tokio::test]
    async fn a_list_publishes_its_snapshot_once_per_change() {
        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(dir.path());
        write(
            &config.claude_config_file,
            &serde_json::json!({ "oauthAccount": { "accountUuid": "u-1", "emailAddress": "one@example.com" } }).to_string(),
        );
        write(
            &config.claude_creds_file(),
            &serde_json::json!({ "claudeAiOauth": { "accountUuid": "u-1", "accessToken": "at", "refreshToken": "rt", "expiresAt": 1 } }).to_string(),
        );
        let accounts = AgentAccounts::new(config);
        let mut watch = accounts.watch_snapshots();
        assert!(watch.borrow_and_update().is_none(), "nothing listed yet");
        let listed = accounts.list(false).await.unwrap();
        assert!(watch.has_changed().unwrap());
        assert_eq!(watch.borrow_and_update().as_ref(), Some(&listed));
        let text = serde_json::to_string(&listed).unwrap();
        assert!(!text.contains("\"at\"") && !text.contains("\"rt\""), "no credential in a snapshot: {text}");
        accounts.list(false).await.unwrap();
        assert!(!watch.has_changed().unwrap(), "the same snapshot again isn't a change");
    }

    #[tokio::test]
    async fn claude_credentials_cache_never_pins_empty_or_transient_failures() {
        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(dir.path());
        write(
            &config.claude_config_file,
            &serde_json::json!({ "oauthAccount": { "accountUuid": "u-1", "emailAddress": "one@example.com" } }).to_string(),
        );
        let accounts = AgentAccounts::new(config.clone());
        let first = accounts.list(false).await.unwrap();
        assert_eq!(first.accounts.len(), 1);
        assert!(!first.accounts[0].switchable);

        write(
            &config.claude_creds_file(),
            &serde_json::json!({ "claudeAiOauth": { "accountUuid": "u-1", "accessToken": "at", "refreshToken": "rt", "expiresAt": 1 } }).to_string(),
        );
        let second = accounts.list(false).await.unwrap();
        assert_eq!(second.accounts.len(), 1);
        assert!(second.accounts[0].switchable);
        assert!(second.accounts[0].active);
    }

    #[tokio::test]
    async fn detect_claude_waits_out_a_mid_rewrite_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(dir.path());
        write(&config.claude_config_file, "{\"oauthAccount\":");
        write(
            &config.claude_creds_file(),
            &serde_json::json!({ "claudeAiOauth": { "accountUuid": "u-2", "accessToken": "at", "refreshToken": "rt", "expiresAt": 1 } }).to_string(),
        );
        let target = config.claude_config_file.clone();
        let writer = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            std::fs::write(
                target,
                serde_json::json!({ "oauthAccount": { "accountUuid": "u-2", "emailAddress": "two@example.com" } }).to_string(),
            )
            .unwrap();
        });
        let accounts = AgentAccounts::new(config);
        let listed = accounts.list(false).await.unwrap();
        writer.await.unwrap();
        assert_eq!(listed.accounts.len(), 1);
        assert_eq!(listed.accounts[0].email.as_deref(), Some("two@example.com"));
        assert!(listed.accounts[0].active);
    }

    #[test]
    fn keychain_account_falls_back_from_empty_env_to_logname_and_passwd() {
        assert_eq!(
            resolve_keychain_account(
                |k| (k == "USER").then(|| "alice".into()),
                || Some("pw".into()),
            ),
            "alice"
        );
        assert_eq!(
            resolve_keychain_account(
                |k| match k {
                    "USER" => Some("".into()),
                    "LOGNAME" => Some("bob".into()),
                    _ => None,
                },
                || Some("pw".into()),
            ),
            "bob"
        );
        assert_eq!(
            resolve_keychain_account(|_| None, || Some("pw-user".into())),
            "pw-user"
        );
        assert_eq!(resolve_keychain_account(|_| None, || None), "unknown");
    }

    #[test]
    fn keychain_target_parser_extracts_account_and_keychain_and_rejects_ambiguous_output() {
        let sample = "keychain: \"/Users/alice/Library/Keychains/login.keychain-db\"\n\
                      class: \"genp\"\n\
                      attributes:\n\
                          \"acct\"<blob>=\"legacy-alice\"\n\
                          \"svce\"<blob>=\"Claude Code-credentials\"\n";
        assert_eq!(
            parse_keychain_item_target(sample),
            Some(KeychainItemTarget {
                account: "legacy-alice".into(),
                keychain: "/Users/alice/Library/Keychains/login.keychain-db".into(),
            })
        );
        assert_eq!(
            parse_keychain_item_target("    \"acct\"<blob>=\"legacy-alice\"\n"),
            None
        );
        assert_eq!(
            parse_keychain_path(sample).as_deref(),
            Some("/Users/alice/Library/Keychains/login.keychain-db")
        );
        assert_eq!(
            parse_keychain_path("keychain: \"/a\"\nkeychain: \"/b\"\n"),
            None
        );
        assert_eq!(
            parse_keychain_item_target("    \"acct\"<blob>=<NULL>\n"),
            None
        );
        assert_eq!(
            parse_keychain_item_target("    \"acct\"<blob>=0x616263\n"),
            None
        );
        assert_eq!(
            parse_keychain_item_target(
                "    \"acct\"<blob>=\"one\"\n    \"acct\"<blob>=\"two\"\n"
            ),
            None
        );
    }

    #[tokio::test]
    async fn detect_claude_resamples_identity_when_account_switches_mid_credentials_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(dir.path());
        write(
            &config.claude_config_file,
            &serde_json::json!({ "oauthAccount": { "accountUuid": "u-a", "emailAddress": "a@example.com" } }).to_string(),
        );
        write(&config.claude_creds_file(), "{\"claudeAiOauth\":");
        let cfg_path = config.claude_config_file.clone();
        let creds_path = config.claude_creds_file();
        let switcher = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(35)).await;
            std::fs::write(
                &creds_path,
                serde_json::json!({ "claudeAiOauth": { "accountUuid": "u-b", "accessToken": "at-b", "refreshToken": "rt-b", "expiresAt": 99999 } }).to_string(),
            )
            .unwrap();
            std::fs::write(
                &cfg_path,
                serde_json::json!({ "oauthAccount": { "accountUuid": "u-b", "emailAddress": "b@example.com" } }).to_string(),
            )
            .unwrap();
        });
        let accounts = AgentAccounts::new(config);
        let listed = accounts.list(false).await.unwrap();
        switcher.await.unwrap();
        assert_eq!(listed.accounts.len(), 1);
        assert_eq!(listed.accounts[0].email.as_deref(), Some("b@example.com"));
        assert!(listed.accounts[0].active);
        assert!(listed.accounts[0].switchable);
        let slots = accounts.read_slots(HarnessId::ClaudeCode);
        assert!(slots.iter().all(|s| s.account_key != "u-a"));
        let b_slot = slots
            .iter()
            .find(|s| s.account_key == "u-b")
            .expect("B slot saved cleanly");
        assert_eq!(
            b_slot.credentials["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-b")
        );
    }

    #[tokio::test]
    async fn claude_credential_writes_guard_against_newly_appeared_or_unreadable_files() {
        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(dir.path());
        let accounts = AgentAccounts::new(config.clone());
        let (read, warning, source) = accounts.read_claude_credentials_with_source().await;
        assert!(read.is_none());
        assert!(warning.is_none());
        assert_eq!(source, CredentialSource::Missing);

        write(
            &config.claude_creds_file(),
            &serde_json::json!({ "mcpOAuth": { "srv": { "token": "keep" } } }).to_string(),
        );
        let next = serde_json::json!({ "claudeAiOauth": { "accessToken": "at-1", "refreshToken": "rt-1" } });
        assert!(matches!(
            accounts
                .write_claude_credentials_for_source(&next, &source)
                .await,
            Err(StoreWriteError::StoreChanged)
        ));

        write(&config.claude_creds_file(), "{broken");
        let (bad_read, bad_warning, bad_source) =
            accounts.read_claude_credentials_with_source().await;
        assert!(bad_read.is_none());
        assert!(bad_warning.is_some());
        assert_eq!(bad_source, CredentialSource::UnreadableFile);
        assert!(matches!(
            accounts
                .write_claude_credentials_for_source(&next, &bad_source)
                .await,
            Err(StoreWriteError::Failed(_))
        ));
    }

    #[tokio::test]
    async fn detect_claude_verifies_credential_ownership_during_pause_between_writes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let profile_url = format!("http://{}/api/oauth/profile", listener.local_addr().unwrap());
        let profile_hits = Arc::new(AtomicUsize::new(0));
        let hits = profile_hits.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut req = vec![0u8; 8192];
                let n = socket.read(&mut req).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&req[..n]);
                hits.fetch_add(1, Ordering::SeqCst);
                let (status, body) = if text.contains("Bearer at-b") {
                    (
                        "200 OK",
                        serde_json::json!({
                            "account": { "uuid": "u-b", "email_address": "b@example.com" }
                        })
                        .to_string(),
                    )
                } else if text.contains("Bearer at-a") {
                    (
                        "200 OK",
                        serde_json::json!({
                            "account": { "uuid": "u-a", "email_address": "a@example.com" }
                        })
                        .to_string(),
                    )
                } else {
                    ("401 Unauthorized", "{}".to_string())
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(dir.path());
        let endpoints = ProbeEndpoints {
            claude_profile: profile_url.clone(),
            ..Default::default()
        };
        let accounts = AgentAccounts::with_endpoints(config.clone(), endpoints, Default::default());

        write(
            &config.claude_config_file,
            &serde_json::json!({ "oauthAccount": { "accountUuid": "u-a", "emailAddress": "a@example.com" } }).to_string(),
        );
        write(
            &config.claude_creds_file(),
            &serde_json::json!({ "claudeAiOauth": { "accessToken": "at-b", "refreshToken": "rt-b", "expiresAt": 9_999_999 } }).to_string(),
        );

        let paused = accounts.list(false).await.unwrap();
        assert_eq!(paused.accounts.len(), 1);
        assert_eq!(paused.accounts[0].email.as_deref(), Some("a@example.com"));
        assert!(paused.accounts[0].active);
        assert!(!paused.accounts[0].switchable);
        assert!(accounts.read_slots(HarnessId::ClaudeCode).is_empty());
        assert_eq!(profile_hits.load(Ordering::SeqCst), 1);

        let slot_a = Slot {
            id: slot_id_for(HarnessId::ClaudeCode, "u-a"),
            harness: HarnessId::ClaudeCode,
            account_key: "u-a".into(),
            profile: SlotProfile {
                email: "a@example.com".into(),
                display_name: None,
                organization: None,
                plan: None,
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: serde_json::json!({ "claudeAiOauth": { "accessToken": "at-a", "refreshToken": "rt-a", "expiresAt": 100 } }),
            claude_config: Some(serde_json::json!({ "oauthAccount": { "accountUuid": "u-a", "emailAddress": "a@example.com" } })),
            saved_at: now_ms(),
            created_at: None,
            store_key: None,
            credentials_verified: true,
            source_fingerprint: None,
            user_id: None,
        };
        accounts.write_slot(&slot_a).unwrap();

        let _paused_with_slot = accounts.list(false).await.unwrap();
        let preserved_a = accounts
            .read_slot(HarnessId::ClaudeCode, &slot_a.id)
            .expect("slot A kept");
        assert_eq!(
            preserved_a.credentials["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-a")
        );

        write(
            &config.claude_config_file,
            &serde_json::json!({ "oauthAccount": { "accountUuid": "u-b", "emailAddress": "b@example.com" } }).to_string(),
        );
        let settled = accounts.list(false).await.unwrap();
        let b_row = settled
            .accounts
            .iter()
            .find(|a| a.email.as_deref() == Some("b@example.com"))
            .expect("B detected after config write");
        assert!(b_row.active);
        assert!(b_row.switchable);
        let b_slot = accounts
            .read_slot(HarnessId::ClaudeCode, &slot_id_for(HarnessId::ClaudeCode, "u-b"))
            .expect("B slot saved cleanly");
        assert_eq!(
            b_slot.credentials["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-b")
        );
        assert_eq!(profile_hits.load(Ordering::SeqCst), 1);

        write(
            &config.claude_config_file,
            &serde_json::json!({ "oauthAccount": { "accountUuid": "u-a", "emailAddress": "a@example.com" } }).to_string(),
        );
        write(
            &config.claude_creds_file(),
            &serde_json::json!({ "claudeAiOauth": { "accountUuid": "u-b", "accessToken": "at-c", "refreshToken": "rt-c", "expiresAt": 99_999_999 } }).to_string(),
        );
        accounts.list(false).await.unwrap();
        assert_eq!(
            accounts
                .read_slot(HarnessId::ClaudeCode, &slot_a.id)
                .unwrap()
                .credentials["claudeAiOauth"]["accessToken"]
                .as_str(),
            Some("at-a")
        );
        assert_eq!(profile_hits.load(Ordering::SeqCst), 1);

        let offline_dir = tempfile::tempdir().unwrap();
        let offline_cfg = AgentAccountsConfig::isolated(offline_dir.path());
        write(
            &offline_cfg.claude_config_file,
            &serde_json::json!({ "oauthAccount": { "accountUuid": "u-off", "emailAddress": "off@example.com" } }).to_string(),
        );
        write(
            &offline_cfg.claude_creds_file(),
            &serde_json::json!({ "claudeAiOauth": { "accessToken": "at-unknown", "refreshToken": "rt-unknown", "expiresAt": 999 } }).to_string(),
        );
        let offline = AgentAccounts::with_endpoints(
            offline_cfg,
            ProbeEndpoints {
                claude_profile: "http://127.0.0.1:9/profile".into(),
                ..Default::default()
            },
            Default::default(),
        );
        let offline_listed = offline.list(false).await.unwrap();
        assert_eq!(offline_listed.accounts.len(), 1);
        assert!(offline_listed.accounts[0].active);
        assert!(!offline_listed.accounts[0].switchable);
        assert!(offline.read_slots(HarnessId::ClaudeCode).is_empty());

        server.abort();
    }

    #[tokio::test]
    async fn claude_missing_credential_commit_never_overwrites_concurrent_creation() {
        let _guard = CREATE_NEW_TEST_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(dir.path());
        let accounts = AgentAccounts::new(config.clone());
        let creds_path = config.claude_creds_file();
        let concurrent = serde_json::json!({ "mcpOAuth": { "srv": { "token": "after-preflight" } } });

        let race_path = creds_path.clone();
        let race_body = concurrent.to_string();
        *lock(&BEFORE_CREATE_NEW_COMMIT) = Some(Box::new(move || {
            std::fs::write(&race_path, race_body).unwrap();
        }));
        let next = serde_json::json!({ "claudeAiOauth": { "accountUuid": "u-b", "accessToken": "at-b", "refreshToken": "rt-b" } });
        let result = accounts
            .write_claude_credentials_for_source(&next, &CredentialSource::Missing)
            .await;
        *lock(&BEFORE_CREATE_NEW_COMMIT) = None;
        assert!(matches!(result, Err(StoreWriteError::StoreChanged)));
        assert_eq!(read_json(&creds_path), Some(concurrent));

        std::fs::remove_file(&creds_path).unwrap();
        let merged_race = serde_json::json!({ "mcpOAuth": { "srv": { "token": "merged-on-retry" } } });
        let race_path = creds_path.clone();
        let race_body = merged_race.to_string();
        *lock(&BEFORE_CREATE_NEW_COMMIT) = Some(Box::new(move || {
            std::fs::write(&race_path, race_body).unwrap();
        }));
        let slot_b = Slot {
            id: slot_id_for(HarnessId::ClaudeCode, "u-b"),
            harness: HarnessId::ClaudeCode,
            account_key: "u-b".into(),
            profile: SlotProfile {
                email: "b@example.com".into(),
                display_name: None,
                organization: None,
                plan: None,
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: next,
            claude_config: Some(serde_json::json!({ "oauthAccount": { "accountUuid": "u-b", "emailAddress": "b@example.com" } })),
            saved_at: now_ms(),
            created_at: None,
            store_key: None,
            credentials_verified: true,
            source_fingerprint: None,
            user_id: None,
        };
        accounts.activate_claude(&slot_b).await.unwrap();
        *lock(&BEFORE_CREATE_NEW_COMMIT) = None;
        let final_creds = read_json(&creds_path).unwrap();
        assert_eq!(
            final_creds["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-b")
        );
        assert_eq!(
            final_creds["mcpOAuth"]["srv"]["token"].as_str(),
            Some("merged-on-retry")
        );

        let adopt_dir = tempfile::tempdir().unwrap();
        let adopt_cfg = AgentAccountsConfig::isolated(adopt_dir.path());
        let adopt_accounts = AgentAccounts::new(adopt_cfg.clone());
        let adopt_creds_path = adopt_cfg.claude_creds_file();
        let adopt_cfg_path = adopt_cfg.claude_config_file.clone();
        let race_creds = serde_json::json!({
            "claudeAiOauth": { "accountUuid": "u-b", "accessToken": "at-b-live", "refreshToken": "rt-b-live" }
        })
        .to_string();
        let race_cfg = serde_json::json!({
            "oauthAccount": { "accountUuid": "u-b", "emailAddress": "b@example.com" }
        })
        .to_string();
        *lock(&BEFORE_CREATE_NEW_COMMIT) = Some(Box::new(move || {
            std::fs::write(&adopt_creds_path, race_creds).unwrap();
            std::fs::write(&adopt_cfg_path, race_cfg).unwrap();
        }));
        let slot_a = Slot {
            id: slot_id_for(HarnessId::ClaudeCode, "u-a"),
            harness: HarnessId::ClaudeCode,
            account_key: "u-a".into(),
            profile: SlotProfile {
                email: "a@example.com".into(),
                display_name: None,
                organization: None,
                plan: None,
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: serde_json::json!({
                "claudeAiOauth": { "accountUuid": "u-a", "accessToken": "at-a", "refreshToken": "rt-a" }
            }),
            claude_config: Some(serde_json::json!({
                "oauthAccount": { "accountUuid": "u-a", "emailAddress": "a@example.com" }
            })),
            saved_at: now_ms(),
            created_at: None,
            store_key: None,
            credentials_verified: true,
            source_fingerprint: None,
            user_id: None,
        };
        adopt_accounts.adopt_if_live(&slot_a).await.unwrap();
        *lock(&BEFORE_CREATE_NEW_COMMIT) = None;
        let kept_creds = read_json(&adopt_cfg.claude_creds_file()).unwrap();
        assert_eq!(
            kept_creds["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-b-live")
        );
        let kept_cfg = read_json(&adopt_cfg.claude_config_file).unwrap();
        assert_eq!(
            kept_cfg["oauthAccount"]["accountUuid"].as_str(),
            Some("u-b")
        );

        let adopt_creds_only_dir = tempfile::tempdir().unwrap();
        let adopt_creds_only_cfg = AgentAccountsConfig::isolated(adopt_creds_only_dir.path());
        let adopt_creds_only = AgentAccounts::with_endpoints(
            adopt_creds_only_cfg.clone(),
            ProbeEndpoints {
                claude_profile: "http://127.0.0.1:9/profile".into(),
                ..Default::default()
            },
            Default::default(),
        );
        let race_creds_only_path = adopt_creds_only_cfg.claude_creds_file();
        let competing_opaque = serde_json::json!({
            "claudeAiOauth": { "accessToken": "at-b-before-cfg", "refreshToken": "rt-b-before-cfg" }
        })
        .to_string();
        *lock(&BEFORE_CREATE_NEW_COMMIT) = Some(Box::new(move || {
            std::fs::write(&race_creds_only_path, competing_opaque).unwrap();
        }));
        adopt_creds_only.adopt_if_live(&slot_a).await.unwrap();
        *lock(&BEFORE_CREATE_NEW_COMMIT) = None;
        let kept_competing = read_json(&adopt_creds_only_cfg.claude_creds_file()).unwrap();
        assert_eq!(
            kept_competing["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-b-before-cfg")
        );
        assert!(!adopt_creds_only_cfg.claude_config_file.exists());

        let switch_dir = tempfile::tempdir().unwrap();
        let switch_cfg = AgentAccountsConfig::isolated(switch_dir.path());
        let switch_accounts = AgentAccounts::with_endpoints(
            switch_cfg.clone(),
            ProbeEndpoints {
                claude_profile: "http://127.0.0.1:9/profile".into(),
                ..Default::default()
            },
            Default::default(),
        );
        let switch_race_path = switch_cfg.claude_creds_file();
        let switch_competing = serde_json::json!({
            "claudeAiOauth": { "accessToken": "at-b-competing", "refreshToken": "rt-b-competing" }
        })
        .to_string();
        *lock(&BEFORE_CREATE_NEW_COMMIT) = Some(Box::new(move || {
            std::fs::write(&switch_race_path, switch_competing).unwrap();
        }));
        let err = switch_accounts.activate_claude(&slot_a).await.unwrap_err();
        *lock(&BEFORE_CREATE_NEW_COMMIT) = None;
        assert!(err.to_string().contains("Another Claude Code login"), "{err}");
        let switch_kept = read_json(&switch_cfg.claude_creds_file()).unwrap();
        assert_eq!(
            switch_kept["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-b-competing")
        );

        let store_change_dir = tempfile::tempdir().unwrap();
        let store_change_cfg = AgentAccountsConfig::isolated(store_change_dir.path());
        let store_change_accounts = AgentAccounts::new(store_change_cfg.clone());
        let store_change_path = store_change_cfg.claude_creds_file();
        let initial_oauth = serde_json::json!({
            "claudeAiOauth": { "accessToken": "at-a-live", "refreshToken": "rt-a-live", "expiresAt": 1000 }
        });
        write(&store_change_path, &initial_oauth.to_string());
        let competing_store = serde_json::json!({
            "claudeAiOauth": { "accessToken": "at-c-competing", "refreshToken": "rt-c-competing", "expiresAt": 2000 }
        })
        .to_string();
        let hook_path = store_change_path.clone();
        *lock(&BEFORE_EXISTING_WRITE_COMMIT) = Some(Box::new(move || {
            std::fs::write(&hook_path, competing_store).unwrap();
            true
        }));
        let err = store_change_accounts.activate_claude(&slot_b).await.unwrap_err();
        *lock(&BEFORE_EXISTING_WRITE_COMMIT) = None;
        assert!(err.to_string().contains("Another Claude Code login"), "{err}");
        assert_eq!(
            read_json(&store_change_path)
                .unwrap()["claudeAiOauth"]["accessToken"]
                .as_str(),
            Some("at-c-competing")
        );

        write(&store_change_path, &initial_oauth.to_string());
        write(
            &store_change_cfg.claude_config_file,
            &serde_json::json!({
                "oauthAccount": { "accountUuid": "u-a", "emailAddress": "a@example.com" }
            })
            .to_string(),
        );
        let adopt_competing = serde_json::json!({
            "claudeAiOauth": { "accessToken": "at-c-adopt-competing", "refreshToken": "rt-c-adopt-competing", "expiresAt": 2000 }
        })
        .to_string();
        let hook_path = store_change_path.clone();
        *lock(&BEFORE_EXISTING_WRITE_COMMIT) = Some(Box::new(move || {
            std::fs::write(&hook_path, adopt_competing).unwrap();
            true
        }));
        store_change_accounts.adopt_if_live(&slot_a).await.unwrap();
        *lock(&BEFORE_EXISTING_WRITE_COMMIT) = None;
        assert_eq!(
            read_json(&store_change_path)
                .unwrap()["claudeAiOauth"]["accessToken"]
                .as_str(),
            Some("at-c-adopt-competing")
        );

        write(&store_change_path, &initial_oauth.to_string());
        let mirrored_same_oauth = serde_json::json!({
            "claudeAiOauth": { "accessToken": "at-a-live", "refreshToken": "rt-a-live", "expiresAt": 1000 },
            "mcpOAuth": { "srv": { "token": "mirrored-sibling" } }
        })
        .to_string();
        let hook_path = store_change_path.clone();
        *lock(&BEFORE_EXISTING_WRITE_COMMIT) = Some(Box::new(move || {
            std::fs::write(&hook_path, mirrored_same_oauth).unwrap();
            true
        }));
        store_change_accounts.activate_claude(&slot_b).await.unwrap();
        *lock(&BEFORE_EXISTING_WRITE_COMMIT) = None;
        let final_mirrored = read_json(&store_change_path).unwrap();
        assert_eq!(
            final_mirrored["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-b")
        );
        assert_eq!(
            final_mirrored["mcpOAuth"]["srv"]["token"].as_str(),
            Some("mirrored-sibling")
        );

        let signout_dir = tempfile::tempdir().unwrap();
        let signout_cfg = AgentAccountsConfig::isolated(signout_dir.path());
        let signout_accounts = AgentAccounts::new(signout_cfg.clone());
        let signout_creds_path = signout_cfg.claude_creds_file();
        write(&signout_creds_path, &initial_oauth.to_string());
        write(
            &signout_cfg.claude_config_file,
            &serde_json::json!({
                "oauthAccount": { "accountUuid": "u-a", "emailAddress": "a@example.com" }
            })
            .to_string(),
        );
        let signout_competing = serde_json::json!({
            "claudeAiOauth": { "accessToken": "at-b-signout-competing", "refreshToken": "rt-b-signout-competing", "expiresAt": 2000 }
        })
        .to_string();
        let hook_path = signout_creds_path.clone();
        *lock(&BEFORE_EXISTING_WRITE_COMMIT) = Some(Box::new(move || {
            std::fs::write(&hook_path, signout_competing).unwrap();
            true
        }));
        let err = signout_accounts
            .sign_out(HarnessId::ClaudeCode, None, "u-a")
            .await
            .unwrap_err();
        *lock(&BEFORE_EXISTING_WRITE_COMMIT) = None;
        assert!(err.to_string().contains("The live login changed"), "{err}");
        assert_eq!(
            read_json(&signout_creds_path)
                .unwrap()["claudeAiOauth"]["accessToken"]
                .as_str(),
            Some("at-b-signout-competing")
        );
        assert_eq!(
            read_json(&signout_cfg.claude_config_file)
                .unwrap()["oauthAccount"]["accountUuid"]
                .as_str(),
            Some("u-a")
        );

        write(&signout_creds_path, &initial_oauth.to_string());
        let signout_mirrored = serde_json::json!({
            "claudeAiOauth": { "accessToken": "at-a-live", "refreshToken": "rt-a-live", "expiresAt": 1000 },
            "mcpOAuth": { "srv": { "token": "kept-on-signout" } }
        })
        .to_string();
        let hook_path = signout_creds_path.clone();
        *lock(&BEFORE_EXISTING_WRITE_COMMIT) = Some(Box::new(move || {
            std::fs::write(&hook_path, signout_mirrored).unwrap();
            true
        }));
        signout_accounts
            .sign_out(HarnessId::ClaudeCode, None, "u-a")
            .await
            .unwrap();
        *lock(&BEFORE_EXISTING_WRITE_COMMIT) = None;
        let signed_out_creds = read_json(&signout_creds_path).unwrap();
        assert!(signed_out_creds.get("claudeAiOauth").is_none());
        assert_eq!(
            signed_out_creds["mcpOAuth"]["srv"]["token"].as_str(),
            Some("kept-on-signout")
        );
        assert!(
            read_json(&signout_cfg.claude_config_file)
                .unwrap()
                .get("oauthAccount")
                .is_none()
        );
    }

    #[tokio::test]
    async fn detect_claude_rechecks_credentials_after_async_profile_lookup_when_tokens_rotate() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(dir.path());
        write(
            &config.claude_config_file,
            &serde_json::json!({ "oauthAccount": { "accountUuid": "u-a", "emailAddress": "a@example.com" } }).to_string(),
        );
        write(
            &config.claude_creds_file(),
            &serde_json::json!({ "claudeAiOauth": { "accessToken": "at-a1", "refreshToken": "rt-a1", "expiresAt": 1000 } }).to_string(),
        );

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let profile_url = format!("http://{}/api/oauth/profile", listener.local_addr().unwrap());
        let rotated = Arc::new(AtomicBool::new(false));
        let rotated_flag = rotated.clone();
        let creds_path = config.claude_creds_file();
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut req = vec![0u8; 8192];
                let n = socket.read(&mut req).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&req[..n]);
                if text.contains("Bearer at-a1") && !rotated_flag.swap(true, Ordering::SeqCst) {
                    std::fs::write(
                        &creds_path,
                        serde_json::json!({ "claudeAiOauth": { "accessToken": "at-a2", "refreshToken": "rt-a2", "expiresAt": 2000 } }).to_string(),
                    )
                    .unwrap();
                }
                let body = serde_json::json!({
                    "account": { "uuid": "u-a", "email_address": "a@example.com" }
                })
                .to_string();
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });

        let accounts = AgentAccounts::with_endpoints(
            config,
            ProbeEndpoints {
                claude_profile: profile_url,
                ..Default::default()
            },
            Default::default(),
        );
        let listed = accounts.list(false).await.unwrap();
        assert_eq!(listed.accounts.len(), 1);
        assert!(listed.accounts[0].active);
        assert!(listed.accounts[0].switchable);
        let saved = accounts
            .read_slot(HarnessId::ClaudeCode, &slot_id_for(HarnessId::ClaudeCode, "u-a"))
            .expect("slot saved");
        assert_eq!(
            saved.credentials["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-a2")
        );
        let cached = lock(&accounts.inner.claude_credentials)
            .as_ref()
            .and_then(|c| c.read.0.clone())
            .expect("fresh credentials cached");
        assert_eq!(
            cached["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-a2")
        );

        server.abort();
    }

    #[tokio::test]
    async fn cancelling_claude_activate_keeps_locks_and_completes_config_update() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(dir.path());
        write(
            &config.claude_config_file,
            &serde_json::json!({
                "oauthAccount": { "accountUuid": "u-a", "emailAddress": "a@example.com" }
            })
            .to_string(),
        );
        write(
            &config.claude_creds_file(),
            &serde_json::json!({
                "claudeAiOauth": {
                    "accessToken": "at-a-live",
                    "refreshToken": "rt-a-live",
                    "expiresAt": now_ms() + 3_600_000,
                    "accountUuid": "u-a"
                }
            })
            .to_string(),
        );

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let token_url = format!("http://{}/v1/oauth/token", listener.local_addr().unwrap());
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req = vec![0u8; 4096];
            let _ = socket.read(&mut req).await;
            let _ = entered_tx.send(());
            let _ = release_rx.await;
            let body = serde_json::json!({
                "access_token": "at-b-fresh",
                "refresh_token": "rt-b-fresh",
                "expires_in": 3600
            })
            .to_string();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        });

        let accounts = AgentAccounts::with_endpoints(
            config.clone(),
            ProbeEndpoints {
                claude_token: token_url,
                claude_profile: "http://127.0.0.1:9/profile".into(),
                ..Default::default()
            },
            Default::default(),
        );
        let slot_b_id = slot_id_for(HarnessId::ClaudeCode, "u-b");
        accounts
            .write_slot(&Slot {
                id: slot_b_id.clone(),
                harness: HarnessId::ClaudeCode,
                account_key: "u-b".into(),
                profile: SlotProfile {
                    email: "b@example.com".into(),
                    display_name: None,
                    organization: None,
                    plan: None,
                    auth_kind: AgentAuthKind::Oauth,
                },
                credentials: serde_json::json!({
                    "claudeAiOauth": {
                        "accessToken": "at-b-expired",
                        "refreshToken": "rt-b-old",
                        "expiresAt": now_ms() - 60_000,
                        "accountUuid": "u-b"
                    }
                }),
                claude_config: Some(serde_json::json!({
                    "oauthAccount": { "accountUuid": "u-b", "emailAddress": "b@example.com" }
                })),
                saved_at: now_ms(),
                created_at: None,
                store_key: None,
                credentials_verified: true,
                source_fingerprint: None,
                user_id: None,
            })
            .unwrap();

        let caller = tokio::spawn({
            let accounts = accounts.clone();
            let slot_b_id = slot_b_id.clone();
            async move { accounts.activate(HarnessId::ClaudeCode, &slot_b_id).await }
        });
        tokio::time::timeout(Duration::from_secs(5), entered_rx)
            .await
            .unwrap()
            .unwrap();
        caller.abort();
        let _ = caller.await;
        assert!(
            accounts.inner.ops.try_lock().is_err(),
            "operation lock must remain held until the detached activation completes"
        );
        let _ = release_tx.send(());
        let _ops = tokio::time::timeout(Duration::from_secs(5), accounts.inner.ops.lock())
            .await
            .expect("detached activation completes and releases locks");
        let creds = read_json(&config.claude_creds_file()).unwrap();
        assert_eq!(creds["claudeAiOauth"]["accessToken"].as_str(), Some("at-b-fresh"));
        let cfg = read_json(&config.claude_config_file).unwrap();
        assert_eq!(cfg["oauthAccount"]["accountUuid"].as_str(), Some("u-b"));
        server.abort();
    }

    #[test]
    fn startup_restores_verified_claude_bindings_from_saved_slots_only_for_unambiguous_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(dir.path());
        let first = AgentAccounts::new(config.clone());
        let slot_a = Slot {
            id: slot_id_for(HarnessId::ClaudeCode, "restore-acct-a"),
            harness: HarnessId::ClaudeCode,
            account_key: "restore-acct-a".into(),
            profile: SlotProfile {
                email: "a@example.com".into(),
                display_name: None,
                organization: None,
                plan: None,
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: serde_json::json!({
                "claudeAiOauth": {
                    "accessToken": "restore-unique-at-a",
                    "refreshToken": "restore-unique-rt-a",
                    "expiresAt": 1000
                }
            }),
            claude_config: Some(serde_json::json!({
                "oauthAccount": {
                    "accountUuid": "restore-acct-a",
                    "organizationUuid": "restore-org-a",
                    "emailAddress": "a@example.com"
                }
            })),
            saved_at: 100,
            created_at: None,
            store_key: None,
            credentials_verified: true,
            source_fingerprint: None,
            user_id: None,
        };
        let legacy_slot = Slot {
            id: slot_id_for(HarnessId::ClaudeCode, "restore-legacy-acct"),
            harness: HarnessId::ClaudeCode,
            account_key: "restore-legacy-acct".into(),
            profile: SlotProfile {
                email: "legacy@example.com".into(),
                display_name: None,
                organization: None,
                plan: None,
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: serde_json::json!({
                "claudeAiOauth": {
                    "accessToken": "restore-legacy-unique-at",
                    "refreshToken": "restore-legacy-unique-rt",
                    "expiresAt": 1000
                }
            }),
            claude_config: Some(serde_json::json!({
                "oauthAccount": {
                    "accountUuid": "restore-legacy-acct",
                    "organizationUuid": "restore-legacy-org",
                    "emailAddress": "legacy@example.com"
                }
            })),
            saved_at: 150,
            created_at: None,
            store_key: None,
            credentials_verified: false,
            source_fingerprint: None,
            user_id: None,
        };
        let slot_b = Slot {
            id: slot_id_for(HarnessId::ClaudeCode, "restore-acct-b"),
            harness: HarnessId::ClaudeCode,
            account_key: "restore-acct-b".into(),
            profile: SlotProfile {
                email: "b@example.com".into(),
                display_name: None,
                organization: None,
                plan: None,
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: serde_json::json!({
                "claudeAiOauth": {
                    "accessToken": "restore-shared-token",
                    "refreshToken": "restore-unique-rt-b",
                    "expiresAt": 1000
                }
            }),
            claude_config: None,
            saved_at: 200,
            created_at: None,
            store_key: None,
            credentials_verified: true,
            source_fingerprint: None,
            user_id: None,
        };
        let slot_c = Slot {
            id: slot_id_for(HarnessId::ClaudeCode, "restore-acct-c"),
            harness: HarnessId::ClaudeCode,
            account_key: "restore-acct-c".into(),
            profile: SlotProfile {
                email: "c@example.com".into(),
                display_name: None,
                organization: None,
                plan: None,
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: serde_json::json!({
                "claudeAiOauth": {
                    "accessToken": "restore-shared-token",
                    "refreshToken": "restore-unique-rt-c",
                    "expiresAt": 1000
                }
            }),
            claude_config: None,
            saved_at: 300,
            created_at: None,
            store_key: None,
            credentials_verified: true,
            source_fingerprint: None,
            user_id: None,
        };
        first.write_slot(&slot_a).unwrap();
        first.write_slot(&legacy_slot).unwrap();
        first.write_slot(&slot_b).unwrap();
        first.write_slot(&slot_c).unwrap();
        drop(first);

        let _restarted = AgentAccounts::new(config);
        assert_eq!(
            zeron_harness::model_context::verified_claude_binding_for_test(
                &serde_json::json!({
                    "claudeAiOauth": {
                        "accessToken": "restore-rotated-at-a",
                        "refreshToken": "restore-unique-rt-a"
                    }
                })
            ),
            Some(("restore-acct-a".into(), Some("restore-org-a".into()))),
            "restarted engine must restore verified opaque binding before first catalog lookup"
        );
        assert_eq!(
            zeron_harness::model_context::verified_claude_binding_for_test(
                &serde_json::json!({
                    "claudeAiOauth": {
                        "accessToken": "restore-legacy-unique-at",
                        "refreshToken": "restore-legacy-unique-rt"
                    }
                })
            ),
            None,
            "legacy slots without verified ownership provenance must not be restored as verified bindings"
        );
        assert_eq!(
            zeron_harness::model_context::verified_claude_binding_for_test(
                &serde_json::json!({
                    "claudeAiOauth": {
                        "accessToken": "restore-shared-token"
                    }
                })
            ),
            None,
            "tokens shared across multiple accounts must not be restored as verified bindings"
        );
        assert_eq!(
            zeron_harness::model_context::verified_claude_binding_for_test(
                &serde_json::json!({
                    "claudeAiOauth": {
                        "accessToken": "restore-never-seen-token"
                    }
                })
            ),
            None
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stdin_helper_passes_secret_via_stdin_and_kills_stalled_helper_on_timeout() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let captured_stdin = dir.path().join("stdin.txt");
        let captured_argv = dir.path().join("argv.txt");
        let helper = dir.path().join("helper.sh");
        std::fs::write(
            &helper,
            format!(
                "#!/bin/sh\n\
                 printf '%s' \"$*\" > '{}'\n\
                 cat > '{}'\n\
                 case \"$1\" in\n\
                   ok) exit 0 ;;\n\
                   missing) exit 44 ;;\n\
                   hang) sleep 10 ;;\n\
                   *) echo 'update failed' >&2; exit 1 ;;\n\
                 esac\n",
                captured_argv.display(),
                captured_stdin.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();

        let secret_payload = br#"{"secret":"top-secret-token"}"#;
        let (code, _, timed_out) =
            run_stdin_helper(&helper, &["ok"], secret_payload, Duration::from_secs(2)).await;
        assert_eq!(code, Some(0));
        assert!(!timed_out);
        assert_eq!(std::fs::read(&captured_stdin).unwrap(), secret_payload);
        assert!(
            !std::fs::read_to_string(&captured_argv)
                .unwrap()
                .contains("top-secret-token")
        );

        let (code, _, timed_out) =
            run_stdin_helper(&helper, &["missing"], secret_payload, Duration::from_secs(2)).await;
        assert_eq!(code, Some(44));
        assert!(!timed_out);

        let started = Instant::now();
        let (code, _, timed_out) = run_stdin_helper(
            &helper,
            &["hang"],
            secret_payload,
            Duration::from_millis(200),
        )
        .await;
        assert_eq!(code, None);
        assert!(timed_out);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn claude_org_switch_discards_cached_credentials_and_verifies_fresh_org() {
        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(dir.path());
        std::fs::create_dir_all(config.claude_creds_file().parent().unwrap()).unwrap();
        std::fs::write(
            &config.claude_config_file,
            serde_json::json!({
                "oauthAccount": {
                    "accountUuid": "org-switch-user",
                    "organizationUuid": "org-a",
                    "emailAddress": "user@example.com"
                }
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            config.claude_creds_file(),
            serde_json::json!({
                "claudeAiOauth": {
                    "accessToken": "at-org-a",
                    "refreshToken": "rt-org-a",
                    "expiresAt": now_ms() + 60_000,
                    "accountUuid": "org-switch-user",
                    "organizationUuid": "org-a"
                }
            })
            .to_string(),
        )
        .unwrap();

        let accounts = AgentAccounts::new(config.clone());
        let first = accounts.list(false).await.unwrap();
        assert_eq!(first.accounts.len(), 1);
        assert!(first.accounts[0].switchable);
        let slot_id = slot_id_for(HarnessId::ClaudeCode, "org-switch-user");
        let saved_a = accounts.read_slot(HarnessId::ClaudeCode, &slot_id).unwrap();
        assert_eq!(
            saved_a.credentials["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-org-a")
        );

        std::fs::write(
            &config.claude_config_file,
            serde_json::json!({
                "oauthAccount": {
                    "accountUuid": "org-switch-user",
                    "organizationUuid": "org-b",
                    "emailAddress": "user@example.com"
                }
            })
            .to_string(),
        )
        .unwrap();
        let mid_switch = accounts.list(false).await.unwrap();
        assert_eq!(mid_switch.accounts.len(), 1);
        let saved_mid = accounts.read_slot(HarnessId::ClaudeCode, &slot_id).unwrap();
        assert_eq!(
            saved_mid.claude_config.as_ref().and_then(|c| c["oauthAccount"]["organizationUuid"].as_str()),
            Some("org-a"),
            "switching organization before credentials rotate must not reuse cached org-a credentials under org-b"
        );

        std::fs::write(
            config.claude_creds_file(),
            serde_json::json!({
                "claudeAiOauth": {
                    "accessToken": "at-org-b",
                    "refreshToken": "rt-org-b",
                    "expiresAt": now_ms() + 30_000,
                    "accountUuid": "org-switch-user",
                    "organizationUuid": "org-b"
                }
            })
            .to_string(),
        )
        .unwrap();
        let after_switch = accounts.list(false).await.unwrap();
        assert_eq!(after_switch.accounts.len(), 1);
        assert!(after_switch.accounts[0].switchable);
        let saved_b = accounts.read_slot(HarnessId::ClaudeCode, &slot_id).unwrap();
        assert_eq!(
            saved_b.credentials["claudeAiOauth"]["accessToken"].as_str(),
            Some("at-org-b")
        );
        assert_eq!(
            saved_b.claude_config.as_ref().and_then(|c| c["oauthAccount"]["organizationUuid"].as_str()),
            Some("org-b")
        );
    }
}
