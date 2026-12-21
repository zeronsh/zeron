mod antigravity_proxy;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use serde::Deserialize;
use serde_json::{Value, json};

use zeron_proto::providers::{CloudDelivery, cloud_credentials};
use zeron_proto::{GithubRepo, HarnessId, RunRequest, VaultProvider};

use crate::http_error::describe_http_error;
use crate::runner::{EdgeErrorBody, RunnerIdentity, write_private_atomic};

pub const GITHUB_NOT_CONNECTED: &str =
    "github_not_connected: GitHub isn't connected for this device — connect it in Settings → Cloud";

const GITHUB_SESSION_REFUSALS: [&str; 3] = [
    "github_account_needs_reconnect:",
    "github_account_disconnected:",
    "github_account_no_access:",
];

pub fn github_session_refusal(reason: &str) -> Option<String> {
    GITHUB_SESSION_REFUSALS.iter().find_map(|prefix| {
        let at = reason.find(prefix)?;
        Some(reason[at + prefix.len()..].trim().to_owned())
    })
}

pub const CODEX_NOT_SIGNED_IN: &str = "Codex isn't signed in on Cloud. Sign in with ChatGPT, pick an \
     account or add an OpenAI API key in Settings → Providers → Cloud, then send again.";
pub const CLAUDE_NOT_SIGNED_IN: &str = "Claude Code isn't signed in on Cloud. Sign in with Claude, pick an \
     account or add an Anthropic API key in Settings → Providers → Cloud, then send again.";

const GRANT_SLACK: Duration = Duration::from_secs(5 * 60);
const REFRESH_AHEAD: Duration = Duration::from_secs(10 * 60);
const MISSING_TTL: Duration = Duration::from_secs(30);
const RUN_REVALIDATE: Duration = Duration::from_secs(30);
const REFRESH_TICK: Duration = Duration::from_secs(60);
const GITHUB_PROBE_EVERY: Duration = Duration::from_secs(5 * 60);
const OFFLINE_MIN_VALIDITY: Duration = Duration::from_secs(30);
const ANTIGRAVITY_MIN_LIFE: Duration = Duration::from_secs(50 * 60);
const XAI_OAUTH_AHEAD: Duration = Duration::from_secs(75 * 60);

fn run_min_validity(provider: VaultProvider) -> Duration {
    match provider {
        VaultProvider::Antigravity => ANTIGRAVITY_MIN_LIFE,
        VaultProvider::XaiOauth => XAI_OAUTH_AHEAD,
        _ => GRANT_SLACK,
    }
}

fn refresh_ahead(provider: VaultProvider) -> Duration {
    match provider {
        VaultProvider::Antigravity => ANTIGRAVITY_MIN_LIFE,
        VaultProvider::XaiOauth => XAI_OAUTH_AHEAD,
        _ => REFRESH_AHEAD,
    }
}
const GITHUB_MAX_PAGES: usize = 10;
const HOSTS_MARKER: &str =
    "# Managed by Zeron Cloud (GitHub grant) — delete this line to manage gh yourself.";

pub fn managed_codex_home(data_dir: &Path) -> PathBuf {
    data_dir.join("cloud").join("codex-home")
}

pub fn git_credentials_path(data_dir: &Path) -> PathBuf {
    data_dir.join("cloud").join("git-credentials")
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    #[serde(default)]
    pub provider: String,
    pub access_token: String,
    pub expires_at: i64,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub id_token: Option<String>,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub scopes: Option<Vec<String>>,
    #[serde(default)]
    pub subscription_type: Option<String>,
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
    #[serde(default)]
    pub generation: i64,
    #[serde(default)]
    pub slot: Option<String>,
}

fn credential_part(provider: &str, grant: &Grant) -> String {
    match &grant.slot {
        Some(slot) => format!("{provider}@{slot}:{}", grant.generation),
        None => format!("{provider}:{}", grant.generation),
    }
}

pub fn credential_accounts(credential: &str) -> Option<String> {
    let mut accounts = credential
        .split(',')
        .map(|part| {
            let part = part.strip_suffix(":expiring").unwrap_or(part);
            let (account, generation) = part.rsplit_once(':')?;
            (account.contains('@') && generation.parse::<i64>().is_ok()).then_some(account)
        })
        .collect::<Option<Vec<_>>>()?;
    accounts.sort_unstable();
    (!accounts.is_empty()).then(|| accounts.join(","))
}

impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grant")
            .field("provider", &self.provider)
            .field("expires_at", &self.expires_at)
            .field("account", &self.account)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Grant {
    fn remaining_ms(&self) -> i64 {
        self.expires_at - crate::now_ms()
    }
}

#[derive(Debug, Clone)]
pub enum GrantOutcome {
    Granted(Grant),
    NotConnected(String),
    Unavailable(String),
}

enum Cached {
    Granted { grant: Grant, at: Instant },
    Missing { at: Instant, reason: String },
}

#[derive(Debug, Clone)]
pub struct BrokerConfig {
    pub data_dir: PathBuf,
    pub home: PathBuf,
    pub github_api: String,
    pub claude_config_dir: PathBuf,
    pub claude_config_file: PathBuf,
    pub claude_env_login: bool,
    pub codex_env_login: bool,
    pub github_repo: Option<String>,
    pub agents: AgentPaths,
    pub env_logins: BTreeSet<String>,
    pub install_missing: bool,
    /// Optional broker-owned fixed upstream URL for the Antigravity CCPA auth proxy
    /// (used in tests; `None` in production resolves trusted Google CCPA endpoints).
    pub antigravity_ccpa_upstream: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AgentPaths {
    pub grok_home: PathBuf,
    pub pi_agent_dir: PathBuf,
    pub devin_dir: PathBuf,
    pub antigravity_home: Option<PathBuf>,
    pub opencode_dir: PathBuf,
    pub hermes_home: PathBuf,
    pub muse_dir: PathBuf,
    pub muse_auth_file: PathBuf,
    pub cursor_sdk_auth: PathBuf,
}

impl AgentPaths {
    pub fn under(home: &Path) -> Self {
        let data = home.join(".local").join("share");
        Self {
            grok_home: home.join(".grok"),
            pi_agent_dir: home.join(".pi").join("agent"),
            devin_dir: data.join("devin"),
            antigravity_home: Some(home.join(".gemini")),
            opencode_dir: data.join("opencode"),
            hermes_home: home.join(".hermes"),
            muse_dir: home.join(".config").join("muse"),
            muse_auth_file: home.join(".config").join("muse").join("auth.json"),
            cursor_sdk_auth: home.join(".cursor").join("sdk").join("auth.json"),
        }
    }

    pub fn detect(home: &Path) -> Self {
        let env = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let data = env("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local").join("share"));
        let config = env("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        let defaults = Self::under(home);
        Self {
            grok_home: env("GROK_HOME").unwrap_or(defaults.grok_home),
            pi_agent_dir: env("PI_CODING_AGENT_DIR").unwrap_or(defaults.pi_agent_dir),
            devin_dir: data.join("devin"),
            antigravity_home: zeron_harness::acp::antigravity_home().ok(),
            opencode_dir: data.join("opencode"),
            hermes_home: env("HERMES_HOME").unwrap_or(defaults.hermes_home),
            muse_auth_file: env("MUSE_AUTH_PATH")
                .unwrap_or_else(|| config.join("muse").join("auth.json")),
            muse_dir: config.join("muse"),
            cursor_sdk_auth: defaults.cursor_sdk_auth,
        }
    }
}

fn credential_env_names() -> BTreeSet<&'static str> {
    HarnessId::ALL
        .iter()
        .flat_map(|h| cloud_credentials(*h))
        .filter_map(|c| match c.delivery {
            CloudDelivery::Env(names) => Some(names),
            CloudDelivery::File | CloudDelivery::Api => None,
        })
        .flatten()
        .copied()
        .collect()
}

impl BrokerConfig {
    pub fn detect(data_dir: &Path) -> Self {
        let home = crate::repos::home_dir();
        let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let claude_dir = env("CLAUDE_CONFIG_DIR").map(PathBuf::from);
        Self {
            agents: AgentPaths::detect(&home),
            env_logins: credential_env_names()
                .into_iter()
                .filter(|name| env(name).is_some())
                .map(str::to_owned)
                .collect(),
            install_missing: true,
            data_dir: data_dir.to_path_buf(),
            claude_config_file: claude_dir
                .as_ref()
                .map(|dir| dir.join(".claude.json"))
                .unwrap_or_else(|| home.join(".claude.json")),
            claude_config_dir: claude_dir.unwrap_or_else(|| home.join(".claude")),
            claude_env_login: [
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "CLAUDE_CODE_OAUTH_TOKEN",
            ]
            .iter()
            .any(|name| env(name).is_some()),
            codex_env_login: ["OPENAI_API_KEY", "CODEX_API_KEY"]
                .iter()
                .any(|name| env(name).is_some()),
            github_api: env("ZERON_GITHUB_API_URL")
                .unwrap_or_else(|| "https://api.github.com".into()),
            github_repo: crate::runner::session()
                .and_then(crate::runner::CloudSession::github_repo),
            home,
            antigravity_ccpa_upstream: None,
        }
    }
}

#[derive(Default)]
struct FileState {
    git_helper_configured: bool,
    last_github_probe: Option<Instant>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AntigravityProxyKey {
    slot: Option<String>,
    fixed_upstream: Option<String>,
}

#[derive(Debug)]
enum ProxyEnsureError {
    StaleSlot,
    StartFailed(std::io::Error),
}

enum FetchGrantResult {
    Outcome(Box<GrantOutcome>),
    SlotMismatch(String),
}

fn antigravity_slot_is_current(
    cache: &HashMap<VaultProvider, Cached>,
    expected_slot: &Option<String>,
) -> bool {
    matches!(
        cache.get(&VaultProvider::Antigravity),
        Some(Cached::Granted { grant, .. }) if grant.slot == *expected_slot
    )
}

struct Inner {
    config: BrokerConfig,
    identity: Arc<RunnerIdentity>,
    tokens: Arc<dyn zeron_rpc::TokenSource>,
    http: reqwest::Client,
    cache: Mutex<HashMap<VaultProvider, Cached>>,
    files: tokio::sync::Mutex<FileState>,
    git_identity: tokio::sync::Mutex<Option<(String, GitIdentity)>>,
    refresher: Mutex<Option<tokio::task::JoinHandle<()>>>,
    codex_check: tokio::sync::Mutex<CodexCheck>,
    installs: Mutex<HashMap<HarnessId, Arc<tokio::sync::Mutex<InstallCheck>>>>,
    usage_reported: Mutex<HashMap<String, (Instant, String)>>,
    antigravity_proxies: Mutex<HashMap<AntigravityProxyKey, antigravity_proxy::AntigravityProxy>>,
    antigravity_proxy_init: tokio::sync::Mutex<()>,
}

#[derive(Default)]
enum InstallCheck {
    #[default]
    Unchecked,
    Passed,
    FailedAt(Instant, String),
}

const INSTALL_RETRY: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
enum CodexCheck {
    #[default]
    Unchecked,
    Passed,
    FailedAt(Instant),
}

const CODEX_REPAIR_RETRY: Duration = Duration::from_secs(10 * 60);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
pub struct CredentialBroker {
    inner: Arc<Inner>,
}

impl CredentialBroker {
    pub fn new(
        config: BrokerConfig,
        identity: Arc<RunnerIdentity>,
        tokens: Arc<dyn zeron_rpc::TokenSource>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                config,
                identity,
                tokens,
                http: crate::runner::http_client(),
                cache: Mutex::new(HashMap::new()),
                files: tokio::sync::Mutex::new(FileState::default()),
                git_identity: tokio::sync::Mutex::new(None),
                refresher: Mutex::new(None),
                codex_check: tokio::sync::Mutex::new(CodexCheck::Unchecked),
                installs: Mutex::new(HashMap::new()),
                usage_reported: Mutex::new(HashMap::new()),
                antigravity_proxies: Mutex::new(HashMap::new()),
                antigravity_proxy_init: tokio::sync::Mutex::new(()),
            }),
        }
    }

    pub fn config(&self) -> &BrokerConfig {
        &self.inner.config
    }

    pub fn start(&self) {
        let mut slot = lock(&self.inner.refresher);
        if slot.is_some() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        *slot = Some(tokio::spawn(async move {
            let mut first = true;
            loop {
                let Some(inner) = weak.upgrade() else { return };
                let broker = CredentialBroker { inner };
                if std::mem::take(&mut first) {
                    tokio::join!(broker.refresh_due(), broker.prime_for_first_run());
                } else {
                    broker.refresh_due().await;
                }
                drop(broker);
                tokio::time::sleep(REFRESH_TICK).await;
            }
        }));
    }

    async fn prime_for_first_run(&self) {
        if let Some(grant) = self.github_grant().await {
            let _ = self.git_identity(&grant).await;
        }
        for provider in [VaultProvider::Claude, VaultProvider::Codex] {
            let granted = self.grant_for_run(provider).await;
            if let (VaultProvider::Codex, GrantOutcome::Granted(grant)) = (provider, granted) {
                self.report_codex_usage(&grant).await;
            }
        }
    }

    async fn report_codex_usage(&self, grant: &Grant) {
        let reply = self
            .inner
            .http
            .get(CODEX_USAGE_URL)
            .bearer_auth(&grant.access_token)
            .header("chatgpt-account-id", grant.account_id.as_deref().unwrap_or_default())
            .timeout(Duration::from_secs(15))
            .send()
            .await;
        let body = match reply {
            Ok(res) if res.status().is_success() => res.json::<Value>().await.ok(),
            _ => None,
        };
        let Some((windows, plan)) = body
            .as_ref()
            .and_then(|body| crate::agent_accounts::usage_windows_from_reply(HarnessId::Codex, body))
        else {
            tracing::debug!("ChatGPT usage unreadable here");
            return;
        };
        self.report_usage(&credential_part("codex", grant), windows, plan).await;
    }

    pub fn shutdown(&self) {
        if let Some(task) = lock(&self.inner.refresher).take() {
            task.abort();
        }
        lock(&self.inner.antigravity_proxies).clear();
    }

    fn has_antigravity_proxy_for_slot(&self, slot: Option<&str>) -> bool {
        lock(&self.inner.antigravity_proxies)
            .keys()
            .any(|k| k.slot.as_deref() == slot)
    }

    fn publish_antigravity_proxy(
        &self,
        key: AntigravityProxyKey,
        proxy: antigravity_proxy::AntigravityProxy,
    ) -> Result<String, ProxyEnsureError> {
        let cache = lock(&self.inner.cache);
        if !antigravity_slot_is_current(&cache, &key.slot) {
            drop(proxy);
            return Err(ProxyEnsureError::StaleSlot);
        }
        let url = proxy.base_url().to_owned();
        let mut proxies = lock(&self.inner.antigravity_proxies);
        // Retire listeners bound to any superseded Vault slot only after confirming
        // `key.slot` is still the broker's current Antigravity slot.
        proxies.retain(|existing, _| existing.slot == key.slot);
        proxies.insert(key, proxy);
        Ok(url)
    }

    async fn ensure_antigravity_proxy(
        &self,
        expected_slot: Option<String>,
        fixed_upstream: Option<String>,
    ) -> Result<String, ProxyEnsureError> {
        let key = AntigravityProxyKey {
            slot: expected_slot,
            fixed_upstream: fixed_upstream
                .as_deref()
                .map(|u| u.trim_end_matches('/').to_owned()),
        };
        {
            let cache = lock(&self.inner.cache);
            if !antigravity_slot_is_current(&cache, &key.slot) {
                return Err(ProxyEnsureError::StaleSlot);
            }
            if let Some(proxy) = lock(&self.inner.antigravity_proxies).get(&key) {
                return Ok(proxy.base_url().to_owned());
            }
        }
        let _guard = self.inner.antigravity_proxy_init.lock().await;
        {
            let cache = lock(&self.inner.cache);
            if !antigravity_slot_is_current(&cache, &key.slot) {
                return Err(ProxyEnsureError::StaleSlot);
            }
            if let Some(proxy) = lock(&self.inner.antigravity_proxies).get(&key) {
                return Ok(proxy.base_url().to_owned());
            }
        }
        let proxy = antigravity_proxy::AntigravityProxy::start(
            Arc::downgrade(&self.inner),
            key.slot.clone(),
            key.fixed_upstream.clone(),
        )
        .await
        .map_err(ProxyEnsureError::StartFailed)?;
        self.publish_antigravity_proxy(key, proxy)
    }

    async fn antigravity_proxy_grant(
        &self,
        force_refresh: bool,
        expected_slot: Option<&str>,
    ) -> GrantOutcome {
        if !force_refresh {
            return self
                .grant_within(VaultProvider::Antigravity, GRANT_SLACK, Some(RUN_REVALIDATE))
                .await;
        }
        let _gate = self.inner.identity.lock_grant().await;
        match self
            .fetch_with_refresh(VaultProvider::Antigravity, true, expected_slot)
            .await
        {
            FetchGrantResult::Outcome(fetched) => self.record(VaultProvider::Antigravity, *fetched),
            FetchGrantResult::SlotMismatch(reason) => {
                // Only evict the superseded slot's proxy/cache entry — never clear a newer
                // active account's proxy or mark Antigravity as disconnected.
                let mut cache = lock(&self.inner.cache);
                lock(&self.inner.antigravity_proxies)
                    .retain(|key, _| key.slot.as_deref() != expected_slot);
                let cache_matches_stale = matches!(
                    cache.get(&VaultProvider::Antigravity),
                    Some(Cached::Granted { grant, .. }) if grant.slot.as_deref() == expected_slot
                );
                if cache_matches_stale {
                    cache.remove(&VaultProvider::Antigravity);
                }
                GrantOutcome::NotConnected(reason)
            }
        }
    }

    pub async fn grant(&self, provider: VaultProvider) -> GrantOutcome {
        self.grant_within(provider, GRANT_SLACK, None).await
    }

    async fn grant_for_run(&self, provider: VaultProvider) -> GrantOutcome {
        self.grant_within(provider, run_min_validity(provider), Some(RUN_REVALIDATE))
            .await
    }

    async fn grant_within(
        &self,
        provider: VaultProvider,
        min_validity: Duration,
        max_age: Option<Duration>,
    ) -> GrantOutcome {
        if let Some(hit) = self.cached(provider, min_validity, max_age) {
            return hit;
        }
        let _gate = self.inner.identity.lock_grant().await;
        if let Some(hit) = self.cached(provider, min_validity, max_age) {
            return hit;
        }
        let fetched = self.fetch(provider).await;
        self.record(provider, fetched)
    }

    async fn grants_for_run(
        &self,
        providers: &[VaultProvider],
    ) -> HashMap<VaultProvider, GrantOutcome> {
        let mut out = HashMap::new();
        let mut wanted: Vec<VaultProvider> = Vec::new();
        let hit = |p| self.cached(p, run_min_validity(p), Some(RUN_REVALIDATE));
        for &provider in providers {
            if provider == VaultProvider::Github || wanted.contains(&provider) {
                continue;
            }
            match hit(provider) {
                Some(outcome) => {
                    out.insert(provider, outcome);
                }
                None => wanted.push(provider),
            }
        }
        if wanted.len() <= 1 {
            for provider in wanted {
                out.insert(provider, self.grant_for_run(provider).await);
            }
            return out;
        }
        let _gate = self.inner.identity.lock_grant().await;
        wanted.retain(|&provider| match hit(provider) {
            Some(outcome) => {
                out.insert(provider, outcome);
                false
            }
            None => true,
        });
        if wanted.is_empty() {
            return out;
        }
        let fetched = match self.fetch_many(&wanted).await {
            Some(fetched) => fetched,
            None => {
                let mut one_by_one = HashMap::new();
                for &provider in &wanted {
                    one_by_one.insert(provider, self.fetch(provider).await);
                }
                one_by_one
            }
        };
        for provider in wanted {
            let outcome = fetched.get(&provider).cloned().unwrap_or_else(|| {
                GrantOutcome::Unavailable(format!(
                    "the vault answered without {}",
                    provider.as_str()
                ))
            });
            out.insert(provider, self.record(provider, outcome));
        }
        out
    }

    async fn fetch_many(
        &self,
        providers: &[VaultProvider],
    ) -> Option<HashMap<VaultProvider, GrantOutcome>> {
        let all = |outcome: GrantOutcome| {
            Some(
                providers
                    .iter()
                    .map(|p| (*p, outcome.clone()))
                    .collect::<HashMap<_, _>>(),
            )
        };
        let bearer = match self.inner.tokens.token().await {
            Ok(token) => token,
            Err(err) => return all(GrantOutcome::Unavailable(format!("no runner token: {err}"))),
        };
        let identity = &self.inner.identity;
        let url = format!("{}/vault/{}/grants", identity.edge_url(), identity.org_id());
        let names: Vec<&str> = providers.iter().map(|p| p.as_str()).collect();
        for attempt in 0..2 {
            let body = identity.grants_request(&names);
            let res = match self
                .inner
                .http
                .post(&url)
                .bearer_auth(&bearer)
                .json(&body)
                .send()
                .await
            {
                Ok(res) => res,
                Err(err) => return all(GrantOutcome::Unavailable(describe_http_error(err))),
            };
            let status = res.status().as_u16();
            if res.status().is_success() {
                return match res.json::<GrantsReply>().await {
                    Ok(reply) => Some(reply.outcomes(providers)),
                    Err(err) => all(GrantOutcome::Unavailable(format!(
                        "malformed grants: {}",
                        describe_http_error(err)
                    ))),
                };
            }
            if status == 404 {
                tracing::info!("credentials: the edge has no batch grants; asking one at a time");
                return None;
            }
            let body = EdgeErrorBody::read(res).await;
            if body.error == "stale" && attempt == 0 {
                continue;
            }
            return all(classify_grant_failure(status, &body));
        }
        all(GrantOutcome::Unavailable(
            "vault grant timestamp refused".into(),
        ))
    }

    fn record(&self, provider: VaultProvider, fetched: GrantOutcome) -> GrantOutcome {
        match fetched {
            GrantOutcome::Granted(grant) => {
                tracing::info!(
                    provider = provider.as_str(),
                    generation = grant.generation,
                    expires_in_s = grant.remaining_ms() / 1000,
                    "credentials: vault grant"
                );
                let mut cache = lock(&self.inner.cache);
                if provider == VaultProvider::Antigravity {
                    lock(&self.inner.antigravity_proxies)
                        .retain(|key, _| key.slot == grant.slot);
                }
                cache.insert(
                    provider,
                    Cached::Granted {
                        grant: grant.clone(),
                        at: Instant::now(),
                    },
                );
                GrantOutcome::Granted(grant)
            }
            GrantOutcome::NotConnected(reason) => {
                tracing::info!(provider = provider.as_str(), %reason, "credentials: provider not connected");
                let mut cache = lock(&self.inner.cache);
                if provider == VaultProvider::Antigravity {
                    lock(&self.inner.antigravity_proxies).clear();
                }
                cache.insert(
                    provider,
                    Cached::Missing {
                        at: Instant::now(),
                        reason: reason.clone(),
                    },
                );
                GrantOutcome::NotConnected(reason)
            }
            GrantOutcome::Unavailable(reason) => {
                if let Some(Cached::Granted { grant, .. }) = lock(&self.inner.cache).get(&provider)
                    && grant.remaining_ms() > OFFLINE_MIN_VALIDITY.as_millis() as i64
                {
                    tracing::warn!(provider = provider.as_str(), %reason,
                        "credentials: vault unreachable; using the cached grant");
                    return GrantOutcome::Granted(grant.clone());
                }
                tracing::warn!(provider = provider.as_str(), %reason, "credentials: vault unreachable");
                GrantOutcome::Unavailable(reason)
            }
        }
    }

    fn cached(
        &self,
        provider: VaultProvider,
        min_validity: Duration,
        max_age: Option<Duration>,
    ) -> Option<GrantOutcome> {
        match lock(&self.inner.cache).get(&provider)? {
            Cached::Granted { grant, at }
                if grant.remaining_ms() > min_validity.as_millis() as i64
                    && max_age.is_none_or(|max| at.elapsed() < max) =>
            {
                Some(GrantOutcome::Granted(grant.clone()))
            }
            Cached::Missing { at, reason } if at.elapsed() < MISSING_TTL => {
                Some(GrantOutcome::NotConnected(reason.clone()))
            }
            _ => None,
        }
    }

    fn cached_grant(&self, provider: VaultProvider) -> Option<Grant> {
        match lock(&self.inner.cache).get(&provider)? {
            Cached::Granted { grant, .. } => Some(grant.clone()),
            Cached::Missing { .. } => None,
        }
    }

    async fn fetch(&self, provider: VaultProvider) -> GrantOutcome {
        match self.fetch_with_refresh(provider, false, None).await {
            FetchGrantResult::Outcome(outcome) => *outcome,
            FetchGrantResult::SlotMismatch(reason) => GrantOutcome::NotConnected(reason),
        }
    }

    async fn fetch_with_refresh(
        &self,
        provider: VaultProvider,
        force_refresh: bool,
        expected_slot: Option<&str>,
    ) -> FetchGrantResult {
        let repo = match provider {
            VaultProvider::Github => match self.inner.config.github_repo.as_deref() {
                Some(repo) => Some(repo),
                None => {
                    return FetchGrantResult::Outcome(Box::new(GrantOutcome::NotConnected(
                        "this Cloud device has no GitHub repository".into(),
                    )));
                }
            },
            _ => None,
        };
        let bearer = match self.inner.tokens.token().await {
            Ok(token) => token,
            Err(err) => {
                return FetchGrantResult::Outcome(Box::new(GrantOutcome::Unavailable(format!(
                    "no runner token: {err}"
                ))));
            }
        };
        let identity = &self.inner.identity;
        let url = format!("{}/vault/{}/grant", identity.edge_url(), identity.org_id());
        for attempt in 0..2 {
            let body = identity.grant_request_with_refresh(
                provider.as_str(),
                repo,
                force_refresh,
                expected_slot,
            );
            let res = match self
                .inner
                .http
                .post(&url)
                .bearer_auth(&bearer)
                .json(&body)
                .send()
                .await
            {
                Ok(res) => res,
                Err(err) => {
                    return FetchGrantResult::Outcome(Box::new(GrantOutcome::Unavailable(
                        describe_http_error(err),
                    )));
                }
            };
            let status = res.status().as_u16();
            if res.status().is_success() {
                return FetchGrantResult::Outcome(Box::new(match res.json::<Grant>().await {
                    Ok(grant) if !grant.access_token.is_empty() => GrantOutcome::Granted(grant),
                    Ok(_) => GrantOutcome::Unavailable("the vault returned an empty grant".into()),
                    Err(err) => GrantOutcome::Unavailable(format!(
                        "malformed grant: {}",
                        describe_http_error(err)
                    )),
                }));
            }
            let body = EdgeErrorBody::read(res).await;
            if body.error == "slot_mismatch" {
                return FetchGrantResult::SlotMismatch(body.describe());
            }
            if body.error == "stale" && attempt == 0 {
                continue;
            }
            return FetchGrantResult::Outcome(Box::new(classify_grant_failure(status, &body)));
        }
        FetchGrantResult::Outcome(Box::new(GrantOutcome::Unavailable(
            "vault grant timestamp refused".into(),
        )))
    }

    pub async fn prepare(
        &self,
        harness: HarnessId,
        request: &mut RunRequest,
    ) -> Result<(), String> {
        match self.grant_for_run(VaultProvider::Github).await {
            GrantOutcome::Granted(grant) => {
                self.sync_github_files(&grant).await;
                if let Some(identity) = self.git_identity(&grant).await {
                    for (key, value) in identity.env() {
                        request.env.insert(key.into(), value);
                    }
                }
            }
            GrantOutcome::NotConnected(reason) => {
                self.clear_github_files().await;
                if let Some(message) = github_session_refusal(&reason) {
                    return Err(message);
                }
            }
            GrantOutcome::Unavailable(_) => {}
        }
        if harness == HarnessId::Codex {
            self.ensure_codex_starts().await;
        }
        match harness {
            HarnessId::Codex => match self.codex_home().await {
                Some(home) => {
                    request
                        .env
                        .insert("CODEX_HOME".into(), home.to_string_lossy().into_owned());
                }
                None if self.codex_native_login() => {}
                None => return Err(CODEX_NOT_SIGNED_IN.into()),
            },
            HarnessId::ClaudeCode => match self.prepare_claude_grant().await {
                Some(grant) => {
                    if let Some(url) = grant.settings.get("baseUrl") {
                        request.env.insert("ANTHROPIC_BASE_URL".into(), url.clone());
                    }
                    request.env.insert("ANTHROPIC_API_KEY".into(), grant.access_token);
                }
                None if self.claude_has_login() => {}
                None => return Err(CLAUDE_NOT_SIGNED_IN.into()),
            },
            other if !cloud_credentials(other).is_empty() => {
                self.ensure_installed(other).await?;
                self.prepare_agent(other, request).await?;
            }
            _ => {}
        }
        Ok(())
    }

    fn resolve_antigravity_upstream(&self, request: &RunRequest) -> Result<Option<String>, String> {
        let broker_upstream = self
            .inner
            .config
            .antigravity_ccpa_upstream
            .as_deref()
            .map(|u| u.trim().trim_end_matches('/'))
            .filter(|u| !u.is_empty());
        let mut selected: Option<String> = None;
        for name in [
            antigravity_proxy::CLOUD_CODE_URL_ENV,
            antigravity_proxy::CCPA_BASE_URL_ENV,
        ] {
            let Some(raw) = request.env.get(name) else {
                continue;
            };
            let trimmed = raw.trim().trim_end_matches('/');
            if trimmed.is_empty() {
                continue;
            }
            let allowed = if let Some(canonical) =
                antigravity_proxy::canonical_trusted_ccpa_upstream(trimmed)
            {
                canonical.to_owned()
            } else if broker_upstream == Some(trimmed) {
                trimmed.to_owned()
            } else {
                return Err(format!(
                    "Disallowed Antigravity CCPA upstream override in {name}; only trusted Google CCPA endpoints are allowed."
                ));
            };
            if selected.is_none() {
                selected = Some(allowed);
            }
        }
        Ok(selected.or_else(|| broker_upstream.map(str::to_owned)))
    }

    async fn prepare_agent(
        &self,
        harness: HarnessId,
        request: &mut RunRequest,
    ) -> Result<(), String> {
        let mut plan = AgentPlan::default();
        let mut antigravity_proxy_url: Option<String> = None;
        for attempt in 0..2 {
            plan = self.plan(harness).await;
            antigravity_proxy_url = None;
            if harness == HarnessId::Antigravity
                && let Some((_, grant)) = plan
                    .use_grants
                    .iter()
                    .find(|(c, _)| c.vault == VaultProvider::Antigravity)
            {
                let fixed_upstream = self.resolve_antigravity_upstream(request)?;
                match self
                    .ensure_antigravity_proxy(grant.slot.clone(), fixed_upstream)
                    .await
                {
                    Ok(url) => antigravity_proxy_url = Some(url),
                    Err(ProxyEnsureError::StaleSlot) if attempt == 0 => continue,
                    Err(ProxyEnsureError::StaleSlot) => {
                        return Err(
                            "Antigravity account changed while preparing the run — retry.".into(),
                        );
                    }
                    Err(ProxyEnsureError::StartFailed(error)) => {
                        tracing::warn!(
                            %error,
                            "credentials: failed to start Antigravity CCPA auth proxy; falling back to static token"
                        );
                    }
                }
            }
            break;
        }
        let mut handoffs: Vec<Value> = Vec::new();
        for (credential, grant) in &plan.use_grants {
            match credential.delivery {
                CloudDelivery::Env(names) => {
                    for name in names {
                        request
                            .env
                            .insert((*name).into(), grant.access_token.clone());
                    }
                }
                CloudDelivery::File => {
                    if credential.vault == VaultProvider::GeminiKey {
                        request
                            .env
                            .insert("GEMINI_API_KEY".into(), grant.access_token.clone());
                    }
                    let antigravity_proxied = if harness == HarnessId::Antigravity
                        && credential.vault == VaultProvider::Antigravity
                    {
                        if let Some(proxy_url) = &antigravity_proxy_url {
                            request.env.insert(
                                antigravity_proxy::CCPA_BASE_URL_ENV.into(),
                                proxy_url.clone(),
                            );
                            request.env.insert(
                                antigravity_proxy::CLOUD_CODE_URL_ENV.into(),
                                proxy_url.clone(),
                            );
                        }
                        let ssh = request
                            .env
                            .entry("SSH_CONNECTION".into())
                            .or_insert_with(|| {
                                zeron_harness::acp::ANTIGRAVITY_SSH_FILE_STORAGE_VALUE.into()
                            });
                        if ssh.as_str() == zeron_harness::acp::ANTIGRAVITY_SSH_FILE_STORAGE_VALUE {
                            request.env.insert(
                                zeron_harness::acp::ANTIGRAVITY_FORCE_FILE_TOKEN_STORAGE_ENV.into(),
                                "1".into(),
                            );
                        }
                        antigravity_proxy_url.is_some()
                    } else {
                        false
                    };
                    self.write_agent_file_with_proxy(
                        harness,
                        credential.vault,
                        grant,
                        antigravity_proxied,
                    )
                    .await;
                }
                CloudDelivery::Api => {
                    if let Some(value) = opencode_value(credential.vault, grant) {
                        handoffs.push(json!({
                            "integrationID": credential.group,
                            "value": value,
                        }));
                    }
                }
            }
        }
        if cloud_credentials(harness)
            .iter()
            .any(|c| c.delivery == CloudDelivery::Api)
        {
            request.env.insert(
                zeron_harness::opencode::CREDENTIALS_ENV.into(),
                Value::Array(handoffs).to_string(),
            );
        }
        match harness {
            HarnessId::Hermes => {
                let shared = hermes_shared_dir(&self.inner.config.data_dir);
                if private_dir(&shared).is_ok() {
                    request.env.insert(
                        "HERMES_SHARED_AUTH_DIR".into(),
                        shared.to_string_lossy().into_owned(),
                    );
                }
            }
            HarnessId::Muse => {
                request
                    .env
                    .insert("TBH_CREDENTIAL_BACKEND".into(), "file".into());
            }
            _ => {}
        }
        for vault in &plan.cleared_files {
            self.clear_agent_file(harness, *vault).await;
        }
        if plan.use_grants.is_empty() && !plan.unavailable && !self.agent_native_login(harness) {
            return Err(not_signed_in(harness));
        }
        Ok(())
    }

    async fn plan(&self, harness: HarnessId) -> AgentPlan {
        let credentials = cloud_credentials(harness);
        let providers: Vec<VaultProvider> = credentials.iter().map(|c| c.vault).collect();
        let outcomes = self.grants_for_run(&providers).await;
        let mut plan = AgentPlan::default();
        let mut filled: HashSet<&str> = HashSet::new();
        for credential in credentials {
            match outcomes.get(&credential.vault) {
                Some(GrantOutcome::Granted(grant)) => {
                    if credential.vault == VaultProvider::AnthropicKey && grant.settings.contains_key("baseUrl") {
                        if credential.delivery == CloudDelivery::File {
                            plan.cleared_files.push(credential.vault);
                        }
                        continue;
                    }
                    if filled.contains(credential.group) {
                        continue;
                    }
                    if credential.delivery == CloudDelivery::File
                        && self.native_file_login(harness, credential.vault, grant)
                    {
                        filled.insert(credential.group);
                        plan.native = true;
                        continue;
                    }
                    filled.insert(credential.group);
                    plan.use_grants.push((*credential, grant.clone()));
                }
                Some(GrantOutcome::NotConnected(_)) => {
                    if credential.delivery == CloudDelivery::File {
                        plan.cleared_files.push(credential.vault);
                    }
                }
                Some(GrantOutcome::Unavailable(_)) | None => plan.unavailable = true,
            }
        }
        plan
    }

    pub async fn credential(&self, harness: HarnessId) -> Option<String> {
        let (login, key, native) = match harness {
            HarnessId::Codex => (
                VaultProvider::Codex,
                VaultProvider::OpenaiKey,
                self.codex_native_login(),
            ),
            HarnessId::ClaudeCode => (
                VaultProvider::Claude,
                VaultProvider::AnthropicKey,
                self.claude_native_login(),
            ),
            other if !cloud_credentials(other).is_empty() => {
                let plan = self.plan(other).await;
                let mut used: Vec<String> = plan
                    .use_grants
                    .iter()
                    .map(|(c, g)| {
                        let mut id = credential_part(c.vault.as_str(), g);
                        if c.vault == VaultProvider::Antigravity
                            && !self.has_antigravity_proxy_for_slot(g.slot.as_deref())
                            && g.remaining_ms() < ANTIGRAVITY_MIN_LIFE.as_millis() as i64
                        {
                            id.push_str(":expiring");
                        }
                        id
                    })
                    .collect();
                if !used.is_empty() {
                    used.sort();
                    return Some(used.join(","));
                }
                if plan.unavailable {
                    return None;
                }
                return Some(
                    if plan.native || self.agent_native_login(other) {
                        "native"
                    } else {
                        "none"
                    }
                    .into(),
                );
            }
            _ => return None,
        };
        let generation = |grant: Grant| credential_part(&grant.provider, &grant);
        match self.grant_for_run(login).await {
            GrantOutcome::Granted(grant) => return Some(generation(grant)),
            GrantOutcome::Unavailable(_) => return None,
            GrantOutcome::NotConnected(_) => {}
        }
        if native {
            return Some("native".into());
        }
        match self.grant_for_run(key).await {
            GrantOutcome::Granted(grant) => Some(generation(grant)),
            GrantOutcome::NotConnected(_) => Some("none".into()),
            GrantOutcome::Unavailable(_) => None,
        }
    }

    async fn ensure_codex_starts(&self) {
        let mut check = self.inner.codex_check.lock().await;
        match *check {
            CodexCheck::Passed => return,
            CodexCheck::FailedAt(at) if at.elapsed() < CODEX_REPAIR_RETRY => return,
            _ => {}
        }
        *check = match zeron_harness::codex::npm_repair::repair().await {
            Ok(zeron_harness::codex::npm_repair::Repair::NotNeeded) => CodexCheck::Passed,
            Ok(zeron_harness::codex::npm_repair::Repair::Repaired { version }) => {
                tracing::info!(%version, "reinstalled Codex with its native binary");
                CodexCheck::Passed
            }
            Err(error) => {
                tracing::warn!(%error, "Codex is missing its native binary and the reinstall failed");
                CodexCheck::FailedAt(Instant::now())
            }
        };
    }

    fn codex_native_login(&self) -> bool {
        self.inner
            .config
            .home
            .join(".codex")
            .join("auth.json")
            .exists()
            || self.inner.config.codex_env_login
    }

    fn claude_has_login(&self) -> bool {
        self.claude_native_login()
            || read_json(&self.claude_credentials_file()).is_some_and(|value| {
                value["claudeAiOauth"]["accessToken"]
                    .as_str()
                    .is_some_and(|token| !token.is_empty())
            })
    }

    pub async fn github_token(&self) -> Option<String> {
        self.github_grant().await.map(|grant| grant.access_token)
    }

    async fn github_grant(&self) -> Option<Grant> {
        match self.grant(VaultProvider::Github).await {
            GrantOutcome::Granted(grant) => {
                self.sync_github_files(&grant).await;
                Some(grant)
            }
            GrantOutcome::NotConnected(_) => {
                self.clear_github_files().await;
                None
            }
            GrantOutcome::Unavailable(_) => None,
        }
    }

    pub async fn ensure_git_credentials(&self) -> Result<(), String> {
        match self.grant(VaultProvider::Github).await {
            GrantOutcome::Granted(grant) => {
                self.sync_github_files(&grant).await;
                Ok(())
            }
            GrantOutcome::NotConnected(reason) => {
                self.clear_github_files().await;
                Err(github_session_refusal(&reason).unwrap_or(reason))
            }
            GrantOutcome::Unavailable(reason) => Err(reason),
        }
    }

    pub async fn codex_home(&self) -> Option<PathBuf> {
        let home = managed_codex_home(&self.inner.config.data_dir);
        let auth_file = home.join("auth.json");
        match self.grant_for_run(VaultProvider::Codex).await {
            GrantOutcome::Granted(grant) => {
                return self
                    .write_codex_auth(&home, codex_chatgpt_auth_json(&grant, chrono::Utc::now()))
                    .await
                    .then_some(home);
            }
            GrantOutcome::Unavailable(_) => {
                return auth_file.exists().then_some(home);
            }
            GrantOutcome::NotConnected(_) => {}
        }
        match self.grant_for_run(VaultProvider::OpenaiKey).await {
            GrantOutcome::Granted(grant) => self
                .write_codex_auth(&home, codex_api_key_auth_json(&grant.access_token))
                .await
                .then_some(home),
            GrantOutcome::Unavailable(_) => auth_file.exists().then_some(home),
            GrantOutcome::NotConnected(_) => {
                let _files = self.inner.files.lock().await;
                if auth_file.exists() {
                    let _ = std::fs::remove_file(&auth_file);
                    tracing::info!("credentials: removed the managed Codex login (no grant)");
                }
                None
            }
        }
    }

    pub async fn prepare_claude(&self) -> Option<String> {
        self.prepare_claude_grant().await.map(|grant| grant.access_token)
    }

    async fn prepare_claude_grant(&self) -> Option<Grant> {
        match self.grant_for_run(VaultProvider::Claude).await {
            GrantOutcome::Granted(grant) => {
                if self.write_claude_credentials(&grant).await {
                    return None;
                }
            }
            GrantOutcome::NotConnected(_) => self.clear_claude_credentials().await,
            GrantOutcome::Unavailable(_) => {}
        }
        if self.claude_native_login() {
            return None;
        }
        match self.grant_for_run(VaultProvider::AnthropicKey).await {
            GrantOutcome::Granted(grant) => Some(grant),
            _ => None,
        }
    }

    fn claude_credentials_file(&self) -> PathBuf {
        claude_credentials_file(&self.inner.config)
    }

    fn claude_native_backup(&self) -> PathBuf {
        claude_native_backup(&self.inner.config)
    }

    fn claude_native_login(&self) -> bool {
        self.inner.config.claude_env_login
            || read_json(&self.claude_credentials_file())
                .is_some_and(|value| is_native_claude_oauth(&value["claudeAiOauth"]))
    }

    async fn write_claude_credentials(&self, grant: &Grant) -> bool {
        let _files = self.inner.files.lock().await;
        let path = self.claude_credentials_file();
        let mut value = match read_json_guarded(&path) {
            Ok(value) => value.unwrap_or_else(|| json!({})),
            Err(()) => {
                tracing::warn!(path = %path.display(),
                    "credentials: Claude credentials file is unreadable; not touching it");
                return false;
            }
        };
        let Some(map) = value.as_object_mut() else {
            return false;
        };
        let desired = claude_oauth_json(grant);
        if map.get("claudeAiOauth") == Some(&desired) {
            return true;
        }
        if let Some(native) = map.get("claudeAiOauth")
            && is_native_claude_oauth(native)
        {
            let backup = self.claude_native_backup();
            if !backup.exists() {
                match serde_json::to_vec(native)
                    .map_err(|err| crate::EngineError::Other(err.to_string()))
                    .and_then(|bytes| write_private_atomic(&backup, &bytes))
                {
                    Ok(()) => tracing::warn!(
                        "credentials: a vault Claude grant replaces this sandbox's own Claude \
                         login; the native login was backed up and returns if the grant goes away"
                    ),
                    Err(err) => {
                        tracing::warn!(error = %err,
                            "credentials: cannot back up the native Claude login; leaving it in place");
                        return false;
                    }
                }
            }
        }
        map.insert("claudeAiOauth".into(), desired);
        let written = private_dir(&self.inner.config.claude_config_dir)
            .map_err(crate::EngineError::from)
            .and_then(|()| {
                serde_json::to_vec_pretty(&value)
                    .map_err(|err| crate::EngineError::Other(err.to_string()))
            })
            .and_then(|bytes| write_private_atomic(&path, &bytes));
        match written {
            Ok(()) => {
                tracing::info!(
                    expires_in_s = grant.remaining_ms() / 1000,
                    "credentials: wrote the vault Claude login"
                );
                ensure_claude_onboarded(&self.inner.config.claude_config_file);
                true
            }
            Err(err) => {
                tracing::warn!(error = %err, "credentials: failed to write the Claude login");
                false
            }
        }
    }

    async fn clear_claude_credentials(&self) {
        let _files = self.inner.files.lock().await;
        clear_managed_claude(&self.inner.config);
    }

    async fn write_codex_auth(&self, home: &Path, desired: Value) -> bool {
        let _files = self.inner.files.lock().await;
        if let Err(err) = private_dir(home) {
            tracing::warn!(error = %err, "credentials: cannot create the managed CODEX_HOME");
            return false;
        }
        seed_codex_config(
            home,
            &self.inner.config.home.join(".codex").join("config.toml"),
        );
        let path = home.join("auth.json");
        let current = std::fs::read(&path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok());
        if current
            .as_ref()
            .is_some_and(|current| same_codex_credential(current, &desired))
        {
            return true;
        }
        let bytes = match serde_json::to_vec_pretty(&desired) {
            Ok(bytes) => bytes,
            Err(_) => return false,
        };
        match write_private_atomic(&path, &bytes) {
            Ok(()) => {
                tracing::info!("credentials: wrote the managed Codex login");
                true
            }
            Err(err) => {
                tracing::warn!(error = %err, "credentials: failed to write the managed Codex login");
                false
            }
        }
    }

    async fn sync_github_files(&self, grant: &Grant) {
        let mut files = self.inner.files.lock().await;
        let config = &self.inner.config;
        let store = git_credentials_path(&config.data_dir);
        let line = format!("https://x-access-token:{}@github.com\n", grant.access_token);
        if std::fs::read_to_string(&store).ok().as_deref() != Some(line.as_str())
            && let Err(err) = store
                .parent()
                .map_or(Ok(()), private_dir)
                .map_err(crate::EngineError::from)
                .and_then(|()| write_private_atomic(&store, line.as_bytes()))
        {
            tracing::warn!(error = %err, "credentials: failed to write git credentials");
        }
        if !files.git_helper_configured {
            files.git_helper_configured = configure_git_helper(&config.home, &store).await;
        }
        write_gh_hosts(&config.home, grant);
    }

    async fn git_identity(&self, grant: &Grant) -> Option<GitIdentity> {
        let login = grant
            .account
            .as_deref()
            .map(str::trim)
            .filter(|login| is_github_login(login))?;
        let mut cached = self.inner.git_identity.lock().await;
        if let Some((known, identity)) = cached.as_ref()
            && known == login
        {
            return Some(identity.clone());
        }
        let api = self.inner.config.github_api.trim_end_matches('/');
        let user = match github_get(
            &self.inner.http,
            &format!("{api}/users/{login}"),
            &grant.access_token,
        )
        .await
        {
            Ok(user) => user,
            Err(err) => {
                let error = match err {
                    GithubError::Unauthorized => "unauthorized".to_string(),
                    GithubError::Other(error) => error,
                };
                tracing::warn!(%error, login, "credentials: GitHub user lookup failed");
                return None;
            }
        };
        let identity = GitIdentity::from_user(login, &user)?;
        configure_git_identity(&self.inner.config.home, &identity).await;
        *cached = Some((login.to_string(), identity.clone()));
        Some(identity)
    }

    async fn clear_github_files(&self) {
        let _files = self.inner.files.lock().await;
        let store = git_credentials_path(&self.inner.config.data_dir);
        if store.exists() {
            let _ = std::fs::remove_file(&store);
            tracing::info!("credentials: removed git credentials (GitHub not connected)");
        }
        let hosts = gh_hosts_path(&self.inner.config.home);
        if is_managed_hosts(&hosts) {
            let _ = std::fs::remove_file(&hosts);
        }
    }

    pub async fn refresh_due(&self) {
        let github_due = match self.cached_grant(VaultProvider::Github) {
            Some(grant) => grant.remaining_ms() <= REFRESH_AHEAD.as_millis() as i64,
            None => {
                let mut files = self.inner.files.lock().await;
                let due = files
                    .last_github_probe
                    .is_none_or(|at| at.elapsed() >= GITHUB_PROBE_EVERY);
                if due {
                    files.last_github_probe = Some(Instant::now());
                }
                due
            }
        };
        if github_due {
            match self
                .grant_within(VaultProvider::Github, REFRESH_AHEAD, None)
                .await
            {
                GrantOutcome::Granted(grant) => self.sync_github_files(&grant).await,
                GrantOutcome::NotConnected(_) => self.clear_github_files().await,
                GrantOutcome::Unavailable(_) => {}
            }
        }
        if let Some(grant) = self.cached_grant(VaultProvider::Claude)
            && grant.remaining_ms() <= REFRESH_AHEAD.as_millis() as i64
        {
            match self
                .grant_within(VaultProvider::Claude, REFRESH_AHEAD, None)
                .await
            {
                GrantOutcome::Granted(grant) => {
                    self.write_claude_credentials(&grant).await;
                    if pi_entry_managed(&self.inner.config.agents.pi_agent_dir, PI_CLAUDE_ENTRY) {
                        self.write_agent_file(HarnessId::Pi, VaultProvider::Claude, &grant)
                            .await;
                    }
                }
                GrantOutcome::NotConnected(_) => {
                    self.clear_claude_credentials().await;
                    self.clear_agent_file(HarnessId::Pi, VaultProvider::Claude)
                        .await;
                }
                GrantOutcome::Unavailable(_) => {}
            }
        }
        if let Some(grant) = self.cached_grant(VaultProvider::Codex)
            && grant.remaining_ms() <= REFRESH_AHEAD.as_millis() as i64
        {
            let home = managed_codex_home(&self.inner.config.data_dir);
            match self
                .grant_within(VaultProvider::Codex, REFRESH_AHEAD, None)
                .await
            {
                GrantOutcome::Granted(grant) => {
                    self.write_codex_auth(
                        &home,
                        codex_chatgpt_auth_json(&grant, chrono::Utc::now()),
                    )
                    .await;
                    if pi_codex_managed(&self.inner.config.agents.pi_agent_dir) {
                        self.write_agent_file(HarnessId::Pi, VaultProvider::Codex, &grant)
                            .await;
                    }
                    if hermes_record_managed(&self.inner.config.agents.hermes_home, VaultProvider::Codex) {
                        self.write_agent_file(HarnessId::Hermes, VaultProvider::Codex, &grant)
                            .await;
                    }
                }
                GrantOutcome::NotConnected(_) => {
                    {
                        let _files = self.inner.files.lock().await;
                        let _ = std::fs::remove_file(home.join("auth.json"));
                    }
                    self.clear_agent_file(HarnessId::Pi, VaultProvider::Codex)
                        .await;
                    self.clear_agent_file(HarnessId::Hermes, VaultProvider::Codex)
                        .await;
                }
                GrantOutcome::Unavailable(_) => {}
            }
        }
        if let Some(grant) = self.cached_grant(VaultProvider::Grok)
            && grant.remaining_ms() <= REFRESH_AHEAD.as_millis() as i64
        {
            match self
                .grant_within(VaultProvider::Grok, REFRESH_AHEAD, None)
                .await
            {
                GrantOutcome::Granted(grant) => {
                    if !self.native_file_login(HarnessId::Grok, VaultProvider::Grok, &grant) {
                        self.write_agent_file(HarnessId::Grok, VaultProvider::Grok, &grant)
                            .await;
                    }
                }
                GrantOutcome::NotConnected(_) => {
                    self.clear_agent_file(HarnessId::Grok, VaultProvider::Grok)
                        .await;
                }
                GrantOutcome::Unavailable(_) => {}
            }
        }
        for (harness, provider) in [
            (HarnessId::Hermes, VaultProvider::XaiOauth),
            (HarnessId::Hermes, VaultProvider::Nous),
            (HarnessId::Antigravity, VaultProvider::Antigravity),
        ] {
            let ahead = refresh_ahead(provider);
            let Some(grant) = self.cached_grant(provider) else {
                continue;
            };
            if grant.remaining_ms() > ahead.as_millis() as i64 {
                continue;
            }
            match self.grant_within(provider, ahead, None).await {
                GrantOutcome::Granted(grant) => {
                    if !self.native_file_login(harness, provider, &grant) {
                        self.write_agent_file(harness, provider, &grant).await;
                    }
                }
                GrantOutcome::NotConnected(_) => self.clear_agent_file(harness, provider).await,
                GrantOutcome::Unavailable(_) => {}
            }
        }
    }

    pub async fn list_github_repos(&self, query: Option<&str>) -> Result<Vec<GithubRepo>, String> {
        let token = match self.grant(VaultProvider::Github).await {
            GrantOutcome::Granted(grant) => {
                self.sync_github_files(&grant).await;
                grant.access_token
            }
            GrantOutcome::NotConnected(_) => return Err(GITHUB_NOT_CONNECTED.into()),
            GrantOutcome::Unavailable(reason) => {
                return Err(format!("Couldn't reach the credential vault: {reason}"));
            }
        };
        let repos =
            match fetch_github_repos(&self.inner.http, &self.inner.config.github_api, &token).await
            {
                Ok(repos) => repos,
                Err(GithubError::Unauthorized) => {
                    lock(&self.inner.cache).remove(&VaultProvider::Github);
                    return Err(
                    "GitHub rejected this device's token — reconnect GitHub in Settings → Cloud"
                        .into(),
                );
                }
                Err(GithubError::Other(message)) => return Err(message),
            };
        Ok(filter_and_sort_repos(repos, query))
    }
}

#[derive(Default)]
struct AgentPlan {
    use_grants: Vec<(zeron_proto::providers::CloudCredential, Grant)>,
    cleared_files: Vec<VaultProvider>,
    native: bool,
    unavailable: bool,
}

impl CredentialBroker {
    async fn ensure_installed(&self, harness: HarnessId) -> Result<(), String> {
        if !self.inner.config.install_missing
            || matches!(
                harness,
                HarnessId::ClaudeCode | HarnessId::Codex | HarnessId::Cursor | HarnessId::Mock
            )
        {
            return Ok(());
        }
        let slot = lock(&self.inner.installs)
            .entry(harness)
            .or_default()
            .clone();
        let mut check = slot.lock().await;
        match &*check {
            InstallCheck::Passed => return Ok(()),
            InstallCheck::FailedAt(at, why) if at.elapsed() < INSTALL_RETRY => {
                return Err(why.clone());
            }
            _ => {}
        }
        let name = zeron_proto::providers::provider_name(harness);
        if zeron_harness::install::installed(harness) {
            *check = InstallCheck::Passed;
            return Ok(());
        }
        if !zeron_harness::install::can_install(harness) {
            let why = format!(
                "{name} isn't installed on this Cloud machine, and it has no installer here."
            );
            *check = InstallCheck::FailedAt(Instant::now(), why.clone());
            return Err(why);
        }
        tracing::info!(
            harness = harness.as_str(),
            "credentials: installing a missing agent CLI"
        );
        let started = Instant::now();
        match zeron_harness::install::install_harness(
            harness,
            zeron_harness::CancellationToken::new(),
        )
        .await
        {
            Ok(()) => {
                tracing::info!(
                    harness = harness.as_str(),
                    elapsed_s = started.elapsed().as_secs(),
                    "credentials: installed the agent CLI"
                );
                *check = InstallCheck::Passed;
                Ok(())
            }
            Err(error) => {
                tracing::warn!(harness = harness.as_str(), %error, "credentials: installing the agent CLI failed");
                let why = format!("Couldn't install {name} on this Cloud machine: {error}");
                *check = InstallCheck::FailedAt(Instant::now(), why.clone());
                Err(why)
            }
        }
    }

    async fn write_agent_file(&self, harness: HarnessId, vault: VaultProvider, grant: &Grant) {
        let antigravity_proxied = self.has_antigravity_proxy_for_slot(grant.slot.as_deref());
        self.write_agent_file_with_proxy(harness, vault, grant, antigravity_proxied)
            .await;
    }

    async fn write_agent_file_with_proxy(
        &self,
        harness: HarnessId,
        vault: VaultProvider,
        grant: &Grant,
        antigravity_proxied: bool,
    ) {
        let _files = self.inner.files.lock().await;
        let agents = self.inner.config.agents.clone();
        let record = devin_record(&self.inner.config.data_dir);
        let grant = grant.clone();
        let muse_record = muse_record(&self.inner.config.data_dir);
        let written = tokio::task::spawn_blocking(move || match (harness, vault) {
            (HarnessId::Grok, VaultProvider::Grok) => write_grok_entry(&agents.grok_home, &grant),
            (HarnessId::Pi, VaultProvider::Codex) => write_pi_codex(&agents.pi_agent_dir, &grant),
            (HarnessId::Pi, VaultProvider::Claude) => write_pi_entry(
                &agents.pi_agent_dir,
                PI_CLAUDE_ENTRY,
                pi_claude_entry(&grant),
            ),
            (HarnessId::Hermes, VaultProvider::Codex | VaultProvider::Nous | VaultProvider::XaiOauth) => {
                write_hermes(&agents.hermes_home, vault, &grant, chrono::Utc::now())
            }
            (HarnessId::Antigravity, VaultProvider::Antigravity) => match &agents.antigravity_home {
                Some(home) => write_antigravity_login(home, &grant, antigravity_proxied),
                None => Ok(()),
            },
            (HarnessId::Muse, VaultProvider::Muse) => {
                write_muse(&agents.muse_auth_file, &muse_record, &grant)
            }
            (HarnessId::Devin, VaultProvider::Devin) => {
                write_devin(&agents.devin_dir, &record, &grant)
            }
            (HarnessId::Antigravity, VaultProvider::GeminiKey) => match &agents.antigravity_home {
                Some(home) => write_antigravity_key_method(home),
                None => Ok(()),
            },
            _ => Ok(()),
        })
        .await
        .unwrap_or_else(|join| Err(join.to_string()));
        if let Err(error) = written {
            tracing::warn!(harness = harness.as_str(), vault = vault.as_str(), %error,
                "credentials: failed to write the agent's login");
        }
    }

    async fn clear_agent_file(&self, harness: HarnessId, vault: VaultProvider) {
        let _files = self.inner.files.lock().await;
        let agents = self.inner.config.agents.clone();
        let record = devin_record(&self.inner.config.data_dir);
        let muse_record = muse_record(&self.inner.config.data_dir);
        let _ = tokio::task::spawn_blocking(move || match (harness, vault) {
            (HarnessId::Grok, VaultProvider::Grok) => clear_grok_managed(&agents.grok_home),
            (HarnessId::Pi, VaultProvider::Codex) => clear_pi_codex(&agents.pi_agent_dir),
            (HarnessId::Pi, VaultProvider::Claude) => {
                clear_pi_entry(&agents.pi_agent_dir, PI_CLAUDE_ENTRY)
            }
            (HarnessId::Hermes, VaultProvider::Codex | VaultProvider::Nous | VaultProvider::XaiOauth) => {
                clear_hermes(&agents.hermes_home, vault)
            }
            (HarnessId::Antigravity, VaultProvider::Antigravity) => {
                if let Some(home) = &agents.antigravity_home {
                    clear_antigravity_login(home);
                }
            }
            (HarnessId::Muse, VaultProvider::Muse) => clear_muse(&agents.muse_auth_file, &muse_record),
            (HarnessId::Devin, VaultProvider::Devin) => clear_devin(&agents.devin_dir, &record),
            _ => {}
        })
        .await;
    }

    fn native_file_login(&self, harness: HarnessId, vault: VaultProvider, grant: &Grant) -> bool {
        let agents = &self.inner.config.agents;
        match (harness, vault) {
            (HarnessId::Grok, VaultProvider::Grok) => {
                grok_scope(grant).is_some_and(|scope| grok_native(&agents.grok_home, Some(&scope)))
            }
            (HarnessId::Pi, VaultProvider::Codex) => pi_codex_native(&agents.pi_agent_dir),
            (HarnessId::Pi, VaultProvider::Claude) => {
                pi_entry_native(&agents.pi_agent_dir, PI_CLAUDE_ENTRY)
            }
            (HarnessId::Hermes, VaultProvider::Codex | VaultProvider::Nous | VaultProvider::XaiOauth) => {
                hermes_record_native(&agents.hermes_home, vault)
            }
            (HarnessId::Antigravity, VaultProvider::Antigravity) => agents
                .antigravity_home
                .as_deref()
                .is_some_and(antigravity_token_exists),
            (HarnessId::Muse, VaultProvider::Muse) => muse_native(
                &agents.muse_auth_file,
                &muse_record(&self.inner.config.data_dir),
            ),
            (HarnessId::Devin, VaultProvider::Devin) => devin_native(
                &agents.devin_dir,
                &devin_record(&self.inner.config.data_dir),
            ),
            (HarnessId::Antigravity, VaultProvider::GeminiKey) => agents
                .antigravity_home
                .as_deref()
                .is_some_and(antigravity_token_exists),
            _ => false,
        }
    }

    fn agent_native_login(&self, harness: HarnessId) -> bool {
        let config = &self.inner.config;
        let in_env = cloud_credentials(harness).iter().any(|c| match c.delivery {
            CloudDelivery::Env(names) => names.iter().any(|n| config.env_logins.contains(*n)),
            CloudDelivery::File | CloudDelivery::Api => false,
        });
        if in_env {
            return true;
        }
        let agents = &config.agents;
        match harness {
            HarnessId::Cursor => agents.cursor_sdk_auth.is_file(),
            HarnessId::Devin => devin_native(&agents.devin_dir, &devin_record(&config.data_dir)),
            HarnessId::Grok => grok_native(&agents.grok_home, None),
            HarnessId::Pi => pi_native(&agents.pi_agent_dir),
            HarnessId::Opencode => {
                agents.opencode_dir.join("auth.json").exists()
                    || agents.opencode_dir.join("opencode.db").exists()
            }
            HarnessId::Hermes => {
                hermes_native(&agents.hermes_home) || agents.hermes_home.join(".env").exists()
            }
            HarnessId::Antigravity => agents
                .antigravity_home
                .as_deref()
                .is_some_and(antigravity_token_exists),
            HarnessId::Muse => muse_native(&agents.muse_auth_file, &muse_record(&config.data_dir)),
            _ => true,
        }
    }
}

pub fn not_signed_in(harness: HarnessId) -> String {
    use zeron_proto::providers::{cloud_key_providers, cloud_login_options, provider_name};
    let name = provider_name(harness);
    let logins: Vec<&str> = cloud_login_options(harness)
        .iter()
        .map(|o| o.label)
        .collect();
    let keys: Vec<&str> = cloud_key_providers(harness)
        .into_iter()
        .filter_map(VaultProvider::key_vendor)
        .collect();
    let article = |word: &str| {
        if word.starts_with(['A', 'E', 'I', 'O', 'U', 'x']) {
            "an"
        } else {
            "a"
        }
    };
    let key = match keys.as_slice() {
        [] => None,
        [one] => Some(format!("add {} {one} API key", article(one))),
        [a, b] => Some(format!("add {} {a} or {b} API key", article(a))),
        [a, b, c] => Some(format!("add {} {a}, {b} or {c} API key", article(a))),
        _ => Some("add an API key for one of its providers".to_string()),
    };
    let either = |words: &[&str]| match words {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    };
    let action = match (logins.is_empty(), key) {
        (false, Some(key)) if logins.len() == 1 => format!("Sign in with {} or {key}", logins[0]),
        (false, Some(key)) => format!("Sign in with {}, or {key},", either(&logins)),
        (false, None) => format!("Sign in with {}", either(&logins)),
        (true, Some(key)) => {
            let mut key = key;
            key.replace_range(..1, "A");
            key
        }
        (true, None) => "Connect it".to_string(),
    };
    format!(
        "{name} isn't signed in on Cloud. {action} in Settings → Providers → Cloud, then send again."
    )
}

const STORE_LOCK_WAIT: Duration = Duration::from_secs(5);

enum StoreGuard {
    Flock(#[allow(dead_code)] std::fs::File),
    Dir(PathBuf),
}

impl Drop for StoreGuard {
    fn drop(&mut self) {
        if let StoreGuard::Dir(path) = self {
            let _ = std::fs::remove_dir(path);
        }
    }
}

fn lock_file_of(file: &Path) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    file.with_file_name(name)
}

fn flock(path: &Path) -> Result<StoreGuard, String> {
    if let Some(dir) = path.parent() {
        private_dir(dir).map_err(|e| e.to_string())?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + STORE_LOCK_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(StoreGuard::Flock(file)),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(format!("{} is locked by the agent", path.display()));
            }
            Err(std::fs::TryLockError::Error(err)) => return Err(err.to_string()),
        }
    }
}

fn dir_lock(path: &Path) -> Result<StoreGuard, String> {
    if let Some(dir) = path.parent() {
        private_dir(dir).map_err(|e| e.to_string())?;
    }
    let deadline = Instant::now() + STORE_LOCK_WAIT;
    loop {
        match std::fs::create_dir(path) {
            Ok(()) => return Ok(StoreGuard::Dir(path.to_path_buf())),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = std::fs::metadata(path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|at| at.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(30));
                if stale {
                    let _ = std::fs::remove_dir(path);
                    continue;
                }
                if Instant::now() > deadline {
                    return Err(format!("{} is locked by the agent", path.display()));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) => return Err(err.to_string()),
        }
    }
}

fn update_json_store(
    file: &Path,
    guard: impl FnOnce(&Path) -> Result<StoreGuard, String>,
    change: impl FnOnce(&mut serde_json::Map<String, Value>) -> bool,
) -> Result<(), String> {
    update_json_store_at(file, &lock_file_of(file), guard, change)
}

fn update_json_store_at(
    file: &Path,
    lock: &Path,
    guard: impl FnOnce(&Path) -> Result<StoreGuard, String>,
    change: impl FnOnce(&mut serde_json::Map<String, Value>) -> bool,
) -> Result<(), String> {
    let _guard = guard(lock)?;
    let mut map = match read_json_guarded(file) {
        Ok(Some(Value::Object(map))) => map,
        Ok(_) => serde_json::Map::new(),
        Err(()) => {
            return Err(format!(
                "{} isn't a JSON object; left alone",
                file.display()
            ));
        }
    };
    if !change(&mut map) {
        return Ok(());
    }
    if let Some(dir) = file.parent() {
        private_dir(dir).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(&Value::Object(map)).map_err(|e| e.to_string())?;
    write_private_atomic(file, &bytes).map_err(|e| e.to_string())
}

fn has_refresh(entry: &Value, field: &str) -> bool {
    entry[field].as_str().is_some_and(|t| !t.trim().is_empty())
}

fn is_managed(entry: &Value, field: &str) -> bool {
    entry[field].as_str() == Some("")
}

fn rfc3339_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn grok_scope(grant: &Grant) -> Option<String> {
    if let Some(scope) = grant.settings.get("scope").filter(|s| s.contains("::")) {
        return Some(scope.clone());
    }
    let issuer = grant.settings.get("oidc_issuer")?;
    let client = grant.settings.get("oidc_client_id")?;
    Some(format!("{issuer}::{client}"))
}

fn grok_entry(grant: &Grant) -> Value {
    let mut entry = serde_json::Map::new();
    for (key, value) in &grant.settings {
        if !matches!(
            key.as_str(),
            "scope" | "key" | "refresh_token" | "expires_at"
        ) {
            entry.insert(key.clone(), json!(value));
        }
    }
    entry.insert("key".into(), json!(grant.access_token));
    entry.insert("refresh_token".into(), json!(""));
    entry.insert("expires_at".into(), json!(rfc3339_ms(grant.expires_at)));
    Value::Object(entry)
}

fn grok_auth_file(grok_home: &Path) -> PathBuf {
    grok_home.join("auth.json")
}

fn grok_native(grok_home: &Path, scope: Option<&str>) -> bool {
    let Some(Value::Object(map)) = read_json(&grok_auth_file(grok_home)) else {
        return false;
    };
    map.iter()
        .filter(|(key, _)| scope.is_none_or(|s| s == key.as_str()))
        .any(|(_, entry)| has_refresh(entry, "refresh_token"))
}

fn write_grok_entry(grok_home: &Path, grant: &Grant) -> Result<(), String> {
    let scope = grok_scope(grant).ok_or("the Grok grant names no scope")?;
    let desired = grok_entry(grant);
    update_json_store(&grok_auth_file(grok_home), flock, |map| {
        if map
            .get(&scope)
            .is_some_and(|e| !is_managed(e, "refresh_token"))
        {
            return false;
        }
        let stale: Vec<String> = map
            .iter()
            .filter(|(key, e)| **key != scope && is_managed(e, "refresh_token"))
            .map(|(key, _)| key.clone())
            .collect();
        let mut changed = !stale.is_empty();
        for key in stale {
            map.remove(&key);
        }
        if map.get(&scope) != Some(&desired) {
            map.insert(scope.clone(), desired);
            changed = true;
        }
        changed
    })
}

fn clear_grok_managed(grok_home: &Path) {
    let file = grok_auth_file(grok_home);
    if !file.exists() {
        return;
    }
    let result = update_json_store(&file, flock, |map| {
        let before = map.len();
        map.retain(|_, e| !is_managed(e, "refresh_token"));
        map.len() != before
    });
    if let Err(error) = result {
        tracing::warn!(%error, "credentials: failed to clear the managed Grok login");
    }
}

const PI_CODEX_ENTRY: &str = "openai-codex";

fn pi_auth_file(pi_dir: &Path) -> PathBuf {
    pi_dir.join("auth.json")
}

fn pi_codex_entry(grant: &Grant) -> Value {
    let account_id = grant.account_id.clone().or_else(|| {
        jwt_payload(&grant.access_token)?["https://api.openai.com/auth"]["chatgpt_account_id"]
            .as_str()
            .map(str::to_owned)
    });
    let mut entry = json!({
        "type": "oauth",
        "access": grant.access_token,
        "refresh": "",
        "expires": grant.expires_at,
    });
    if let Some(account_id) = account_id {
        entry["accountId"] = json!(account_id);
    }
    entry
}

fn pi_codex_native(pi_dir: &Path) -> bool {
    pi_entry_native(pi_dir, PI_CODEX_ENTRY)
}

fn pi_codex_managed(pi_dir: &Path) -> bool {
    pi_entry_managed(pi_dir, PI_CODEX_ENTRY)
}

const PI_CLAUDE_ENTRY: &str = "anthropic";

fn pi_claude_entry(grant: &Grant) -> Value {
    json!({
        "type": "oauth",
        "access": grant.access_token,
        "refresh": "",
        "expires": grant.expires_at,
    })
}

fn pi_entry_native(pi_dir: &Path, name: &str) -> bool {
    read_json(&pi_auth_file(pi_dir)).is_some_and(|v| has_refresh(&v[name], "refresh"))
}

fn pi_entry_managed(pi_dir: &Path, name: &str) -> bool {
    read_json(&pi_auth_file(pi_dir)).is_some_and(|v| is_managed(&v[name], "refresh"))
}

fn pi_native(pi_dir: &Path) -> bool {
    let Some(Value::Object(map)) = read_json(&pi_auth_file(pi_dir)) else {
        return false;
    };
    map.values().any(|entry| !is_managed(entry, "refresh"))
}

fn write_pi_codex(pi_dir: &Path, grant: &Grant) -> Result<(), String> {
    write_pi_entry(pi_dir, PI_CODEX_ENTRY, pi_codex_entry(grant))
}

fn write_pi_entry(pi_dir: &Path, name: &str, desired: Value) -> Result<(), String> {
    update_json_store(&pi_auth_file(pi_dir), dir_lock, |map| {
        match map.get(name) {
            Some(entry) if !is_managed(entry, "refresh") => false,
            Some(entry) if *entry == desired => false,
            _ => {
                map.insert(name.into(), desired);
                true
            }
        }
    })
}

fn clear_pi_codex(pi_dir: &Path) {
    clear_pi_entry(pi_dir, PI_CODEX_ENTRY);
}

fn clear_pi_entry(pi_dir: &Path, name: &str) {
    let file = pi_auth_file(pi_dir);
    if !file.exists() {
        return;
    }
    let result = update_json_store(&file, dir_lock, |map| {
        let managed = map.get(name).is_some_and(|e| is_managed(e, "refresh"));
        if managed {
            map.remove(name);
        }
        managed
    });
    if let Err(error) = result {
        tracing::warn!(%error, entry = name, "credentials: failed to clear a managed Pi login");
    }
}

fn hermes_auth_file(home: &Path) -> PathBuf {
    home.join("auth.json")
}

fn hermes_lock(home: &Path) -> PathBuf {
    home.join("auth.lock")
}

fn hermes_shared_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("cloud").join("hermes-shared")
}

fn hermes_id(vault: VaultProvider) -> Option<&'static str> {
    match vault {
        VaultProvider::Codex => Some("openai-codex"),
        VaultProvider::Nous => Some("nous"),
        VaultProvider::XaiOauth => Some("xai-oauth"),
        _ => None,
    }
}

fn hermes_refresh(record: &Value) -> Option<&str> {
    record["tokens"]["refresh_token"]
        .as_str()
        .or_else(|| record["refresh_token"].as_str())
}

fn hermes_access(record: &Value) -> Option<&str> {
    record["tokens"]["access_token"]
        .as_str()
        .or_else(|| record["access_token"].as_str())
}

fn hermes_record_of(home: &Path, vault: VaultProvider) -> Option<Value> {
    let id = hermes_id(vault)?;
    let auth = read_json(&hermes_auth_file(home))?;
    let record = auth["providers"][id].clone();
    record.is_object().then_some(record)
}

fn hermes_record_native(home: &Path, vault: VaultProvider) -> bool {
    hermes_record_of(home, vault)
        .is_some_and(|r| hermes_refresh(&r).is_some_and(|t| !t.trim().is_empty()))
}

fn hermes_record_managed(home: &Path, vault: VaultProvider) -> bool {
    hermes_record_of(home, vault).is_some_and(|r| hermes_refresh(&r) == Some(""))
}

fn hermes_native(home: &Path) -> bool {
    let Some(auth) = read_json(&hermes_auth_file(home)) else {
        return false;
    };
    let records = auth["providers"]
        .as_object()
        .is_some_and(|p| p.values().any(|r| hermes_refresh(r).is_some_and(|t| !t.trim().is_empty())));
    let pool = auth["credential_pool"].as_object().is_some_and(|pool| {
        pool.values().flat_map(|rows| rows.as_array().into_iter().flatten()).any(|row| {
            row["refresh_token"].as_str().is_some_and(|t| !t.trim().is_empty())
                || (row["auth_type"] == "api_key"
                    && !row["source"].as_str().is_some_and(|s| s.starts_with("env")))
        })
    });
    records || pool
}

fn iso_utc(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn hermes_record(vault: VaultProvider, grant: &Grant, now: chrono::DateTime<chrono::Utc>) -> Option<Value> {
    let now_iso = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let expires_in = ((grant.expires_at - now.timestamp_millis()) / 1000).max(0);
    let setting = |key: &str| grant.settings.get(key).filter(|v| !v.is_empty()).cloned();
    Some(match vault {
        VaultProvider::Codex => {
            let mut tokens = json!({
                "access_token": grant.access_token,
                "refresh_token": "",
            });
            if let Some(id_token) = grant.id_token.as_ref().filter(|t| !t.is_empty()) {
                tokens["id_token"] = json!(id_token);
            }
            if let Some(account) = grant.account_id.as_ref() {
                tokens["account_id"] = json!(account);
            }
            json!({ "tokens": tokens, "last_refresh": now_iso, "auth_mode": "chatgpt" })
        }
        VaultProvider::XaiOauth => {
            let mut tokens = json!({
                "access_token": grant.access_token,
                "refresh_token": "",
                "expires_in": expires_in,
                "token_type": setting("token_type").unwrap_or_else(|| "Bearer".into()),
            });
            if let Some(id_token) = setting("id_token") {
                tokens["id_token"] = json!(id_token);
            }
            let mut record = json!({
                "tokens": tokens,
                "last_refresh": now_iso,
                "auth_mode": "oauth_device_code",
            });
            if let Some(endpoint) = setting("token_endpoint") {
                record["discovery"] = json!({ "token_endpoint": endpoint });
            }
            record
        }
        VaultProvider::Nous => {
            let mut record = serde_json::Map::new();
            for (key, value) in &grant.settings {
                if !matches!(
                    key.as_str(),
                    "access_token" | "refresh_token" | "expires_at" | "expires_in" | "obtained_at"
                ) {
                    record.insert(key.clone(), json!(value));
                }
            }
            record.insert("access_token".into(), json!(grant.access_token));
            record.insert("refresh_token".into(), json!(""));
            record.insert("expires_at".into(), json!(iso_utc(grant.expires_at)));
            record.insert("expires_in".into(), json!(expires_in));
            record.insert("obtained_at".into(), json!(now_iso));
            record
                .entry("token_type")
                .or_insert_with(|| json!("Bearer"));
            Value::Object(record)
        }
        _ => return None,
    })
}

fn write_hermes(
    home: &Path,
    vault: VaultProvider,
    grant: &Grant,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    let id = hermes_id(vault).ok_or("not a Hermes login")?;
    let record = hermes_record(vault, grant, now).ok_or("not a Hermes login")?;
    let now_iso = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    update_json_store_at(&hermes_auth_file(home), &hermes_lock(home), flock, |map| {
        let mut changed = false;
        let current = map.get("providers").and_then(|p| p.get(id));
        let native = current.is_some_and(|r| hermes_refresh(r).is_some_and(|t| !t.trim().is_empty()));
        let fresh = current.is_some_and(|r| hermes_access(r) == Some(grant.access_token.as_str()));
        if !native && !fresh {
            let providers = map
                .entry("providers")
                .or_insert_with(|| json!({}));
            if !providers.is_object() {
                *providers = json!({});
            }
            providers[id] = record;
            changed = true;
        }
        let held = |name: &str| map.get("providers").and_then(|p| p.get(name)).is_some();
        let chosen = map
            .get("active_provider")
            .and_then(Value::as_str)
            .is_some_and(|name| held(name));
        if !chosen {
            map.insert("active_provider".into(), json!(id));
            changed = true;
        }
        if changed {
            map.entry("version").or_insert_with(|| json!(1));
            map.insert("updated_at".into(), json!(now_iso));
        }
        changed
    })
}

fn clear_hermes(home: &Path, vault: VaultProvider) {
    let Some(id) = hermes_id(vault) else { return };
    let file = hermes_auth_file(home);
    if !file.exists() {
        return;
    }
    let result = update_json_store_at(&file, &hermes_lock(home), flock, |map| {
        let Some(providers) = map.get_mut("providers").and_then(Value::as_object_mut) else {
            return false;
        };
        let managed = providers
            .get(id)
            .is_some_and(|r| hermes_refresh(r) == Some(""));
        if managed {
            providers.remove(id);
            if map.get("active_provider").and_then(Value::as_str) == Some(id) {
                map.remove("active_provider");
            }
        }
        managed
    });
    if let Err(error) = result {
        tracing::warn!(%error, provider = id, "credentials: failed to clear a managed Hermes login");
    }
}

fn devin_file(devin_dir: &Path) -> PathBuf {
    devin_dir.join("credentials.toml")
}

fn devin_record(data_dir: &Path) -> PathBuf {
    data_dir.join("cloud").join("devin-credentials.sha256")
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    format!("{:x}", sha2::Sha256::digest(bytes))
}

fn devin_native(devin_dir: &Path, record: &Path) -> bool {
    let Ok(bytes) = std::fs::read(devin_file(devin_dir)) else {
        return false;
    };
    std::fs::read_to_string(record)
        .ok()
        .as_deref()
        .map(str::trim)
        != Some(sha256_hex(&bytes).as_str())
}

fn devin_toml(grant: &Grant) -> Result<String, String> {
    let mut table = toml::Table::new();
    for (key, value) in &grant.settings {
        if !matches!(key.as_str(), "windsurf_api_key" | "devin_api_key") {
            table.insert(key.clone(), toml::Value::String(value.clone()));
        }
    }
    table.insert(
        "windsurf_api_key".into(),
        toml::Value::String(grant.access_token.clone()),
    );
    toml::to_string(&table).map_err(|e| e.to_string())
}

fn write_devin(devin_dir: &Path, record: &Path, grant: &Grant) -> Result<(), String> {
    if devin_native(devin_dir, record) {
        return Ok(());
    }
    let text = devin_toml(grant)?;
    let file = devin_file(devin_dir);
    if std::fs::read(&file).ok().as_deref() == Some(text.as_bytes()) {
        return Ok(());
    }
    private_dir(devin_dir).map_err(|e| e.to_string())?;
    if let Some(dir) = record.parent() {
        private_dir(dir).map_err(|e| e.to_string())?;
    }
    write_private_atomic(record, sha256_hex(text.as_bytes()).as_bytes())
        .map_err(|e| e.to_string())?;
    write_private_atomic(&file, text.as_bytes()).map_err(|e| e.to_string())
}

fn clear_devin(devin_dir: &Path, record: &Path) {
    let file = devin_file(devin_dir);
    if file.exists() && !devin_native(devin_dir, record) {
        let _ = std::fs::remove_file(&file);
        tracing::info!("credentials: removed the managed Devin login");
    }
    if !file.exists() {
        let _ = std::fs::remove_file(record);
    }
}

fn antigravity_token_file(home: &Path) -> PathBuf {
    home.join("antigravity-acp").join("acp_token.json")
}

fn antigravity_oauth_token_file(home: &Path) -> PathBuf {
    zeron_harness::acp::antigravity_oauth_token_file(home)
}

fn has_nested_refresh(doc: &Value) -> bool {
    doc.get("token")
        .is_some_and(|token| has_refresh(token, "refresh_token"))
}

fn is_managed_oauth_token(doc: &Value) -> bool {
    let Some(token) = doc.get("token").filter(|v| v.is_object()) else {
        return false;
    };
    !has_refresh(token, "refresh_token")
        && token
            .get("access_token")
            .and_then(Value::as_str)
            .is_some()
}

fn antigravity_token_exists(home: &Path) -> bool {
    let business = home.join("antigravity-acp").join("acp_business_token.json");
    business.is_file()
        || read_json(&antigravity_token_file(home))
            .is_some_and(|token| has_refresh(&token, "refresh_token"))
        || read_json(&antigravity_oauth_token_file(home))
            .is_some_and(|token| has_nested_refresh(&token))
}

fn write_antigravity_key_method(home: &Path) -> Result<(), String> {
    write_antigravity_method(home, "gemini-api-key")
}

fn antigravity_token_json(grant: &Grant, proxied: bool) -> Value {
    let expiry = if proxied {
        antigravity_proxy::PROXIED_TOKEN_EXPIRY.to_owned()
    } else {
        chrono::DateTime::from_timestamp_millis(grant.expires_at)
            .unwrap_or_default()
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string()
    };
    let scopes: Vec<&str> = grant
        .settings
        .get("scopes")
        .map(|s| s.split_whitespace().collect())
        .unwrap_or_default();
    json!({
        "token": grant.access_token,
        "expiry": expiry,
        "refresh_token": "",
        "client_id": grant.settings.get("client_id").cloned().unwrap_or_default(),
        "client_secret": "",
        "scopes": scopes,
        "project_id": grant.settings.get("project_id").cloned().unwrap_or_default(),
    })
}

fn antigravity_oauth_token_json(grant: &Grant, proxied: bool) -> Value {
    let expiry = if proxied {
        antigravity_proxy::PROXIED_TOKEN_EXPIRY_RFC3339.to_owned()
    } else {
        chrono::DateTime::from_timestamp_millis(grant.expires_at)
            .unwrap_or_default()
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    };
    json!({
        "token": {
            "access_token": grant.access_token,
            "token_type": "Bearer",
            "expiry": expiry,
        },
        "auth_method": "consumer",
    })
}

fn write_antigravity_login(home: &Path, grant: &Grant, proxied: bool) -> Result<(), String> {
    if antigravity_token_exists(home) {
        return Ok(());
    }
    for (file, desired) in [
        (
            antigravity_oauth_token_file(home),
            antigravity_oauth_token_json(grant, proxied),
        ),
        (
            antigravity_token_file(home),
            antigravity_token_json(grant, proxied),
        ),
    ] {
        if read_json(&file).as_ref() != Some(&desired) {
            if let Some(dir) = file.parent() {
                private_dir(dir).map_err(|e| e.to_string())?;
            }
            let bytes = serde_json::to_vec_pretty(&desired).map_err(|e| e.to_string())?;
            write_private_atomic(&file, &bytes).map_err(|e| e.to_string())?;
        }
    }
    write_antigravity_method(home, "oauth-personal")
}

fn clear_antigravity_login(home: &Path) {
    let mut removed = false;
    let legacy = antigravity_token_file(home);
    if read_json(&legacy).is_some_and(|token| is_managed(&token, "refresh_token")) {
        let _ = std::fs::remove_file(&legacy);
        removed = true;
    }
    let oauth = antigravity_oauth_token_file(home);
    if read_json(&oauth).is_some_and(|token| is_managed_oauth_token(&token)) {
        let _ = std::fs::remove_file(&oauth);
        removed = true;
    }
    if removed {
        tracing::info!("credentials: removed the managed Antigravity login");
    }
}

fn write_antigravity_method(home: &Path, method: &str) -> Result<(), String> {
    let file = home.join("antigravity-acp").join("settings.json");
    let mut value = match read_json_guarded(&file) {
        Ok(Some(value)) => value,
        Ok(None) => json!({}),
        Err(()) => return Ok(()),
    };
    if value["auth"]["type"] == json!(method) {
        return Ok(());
    }
    if !value["auth"].is_object() {
        value["auth"] = json!({});
    }
    value["auth"]["type"] = json!(method);
    if let Some(dir) = file.parent() {
        private_dir(dir).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?;
    write_private_atomic(&file, &bytes).map_err(|e| e.to_string())
}

fn muse_record(data_dir: &Path) -> PathBuf {
    data_dir.join("cloud").join("muse-auth.sha256")
}

fn foreign_file(file: &Path, record: &Path) -> bool {
    let Ok(bytes) = std::fs::read(file) else {
        return false;
    };
    std::fs::read_to_string(record)
        .ok()
        .as_deref()
        .map(str::trim)
        != Some(sha256_hex(&bytes).as_str())
}

fn muse_native(file: &Path, record: &Path) -> bool {
    foreign_file(file, record)
}

fn blank_refresh_tokens(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, field) in map.iter_mut() {
                if key == "refresh_token" && field.is_string() {
                    *field = json!("");
                } else {
                    blank_refresh_tokens(field);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(blank_refresh_tokens),
        _ => {}
    }
}

fn muse_document(grant: &Grant) -> Result<String, String> {
    let raw = grant
        .settings
        .get("document")
        .ok_or("the Muse grant carries no login document")?;
    let mut document: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    if !document.is_object() {
        return Err("the Muse login document isn't a JSON object".into());
    }
    blank_refresh_tokens(&mut document);
    serde_json::to_string_pretty(&document).map_err(|e| e.to_string())
}

fn write_muse(file: &Path, record: &Path, grant: &Grant) -> Result<(), String> {
    if muse_native(file, record) {
        return Ok(());
    }
    let text = muse_document(grant)?;
    if std::fs::read(file).ok().as_deref() == Some(text.as_bytes()) {
        return Ok(());
    }
    if let Some(dir) = file.parent() {
        private_dir(dir).map_err(|e| e.to_string())?;
    }
    if let Some(dir) = record.parent() {
        private_dir(dir).map_err(|e| e.to_string())?;
    }
    write_private_atomic(record, sha256_hex(text.as_bytes()).as_bytes())
        .map_err(|e| e.to_string())?;
    write_private_atomic(file, text.as_bytes()).map_err(|e| e.to_string())
}

fn clear_muse(file: &Path, record: &Path) {
    if file.exists() && !muse_native(file, record) {
        let _ = std::fs::remove_file(file);
        tracing::info!("credentials: removed the managed Muse login");
    }
    if !file.exists() {
        let _ = std::fs::remove_file(record);
    }
}

fn opencode_value(vault: VaultProvider, grant: &Grant) -> Option<Value> {
    match vault {
        VaultProvider::Codex => {
            let mut value = json!({
                "type": "oauth",
                "refresh": "",
                "access": grant.access_token,
                "expires": grant.expires_at,
            });
            let account = grant.account_id.clone().or_else(|| {
                jwt_payload(&grant.access_token)?["https://api.openai.com/auth"]
                    ["chatgpt_account_id"]
                    .as_str()
                    .map(str::to_owned)
            });
            if let Some(account) = account {
                value["metadata"] = json!({ "accountID": account });
            }
            Some(value)
        }
        VaultProvider::Copilot => Some(json!({
            "type": "oauth",
            "refresh": grant.access_token,
            "access": grant.access_token,
            "expires": 0,
        })),
        _ => None,
    }
}

#[derive(Deserialize)]
struct GrantsReply {
    #[serde(default)]
    grants: Vec<Grant>,
    #[serde(default)]
    missing: Vec<MissingGrant>,
}

#[derive(Deserialize)]
struct MissingGrant {
    provider: String,
    #[serde(default)]
    error: String,
    #[serde(default)]
    message: String,
}

impl GrantsReply {
    fn outcomes(self, providers: &[VaultProvider]) -> HashMap<VaultProvider, GrantOutcome> {
        let mut out = HashMap::new();
        for grant in self.grants {
            if let Some(provider) = VaultProvider::parse(&grant.provider)
                .filter(|p| providers.contains(p))
                .filter(|_| !grant.access_token.is_empty())
            {
                out.insert(provider, GrantOutcome::Granted(grant));
            }
        }
        for missing in self.missing {
            let Some(provider) = VaultProvider::parse(&missing.provider) else {
                continue;
            };
            let status = match missing.error.as_str() {
                "upstream" => 502,
                "unavailable" => 503,
                _ => 403,
            };
            let body = EdgeErrorBody {
                error: missing.error,
                message: missing.message,
            };
            out.entry(provider)
                .or_insert_with(|| classify_grant_failure(status, &body));
        }
        out
    }
}

fn classify_grant_failure(status: u16, body: &EdgeErrorBody) -> GrantOutcome {
    let detail = body.describe();
    let error = body.error.as_str();
    if error == "disabled" || error == "bad_signature" {
        return GrantOutcome::NotConnected(detail);
    }
    if status >= 500 || matches!(status, 401 | 408 | 429) {
        return GrantOutcome::Unavailable(format!("vault grant failed ({status}): {detail}"));
    }
    GrantOutcome::NotConnected(detail)
}

#[async_trait::async_trait]
impl crate::registry::RunEnvironment for CredentialBroker {
    async fn prepare(
        &self,
        harness: HarnessId,
        _chat_id: Option<&str>,
        request: &mut RunRequest,
    ) -> Result<(), String> {
        CredentialBroker::prepare(self, harness, request).await
    }

    async fn credential(&self, harness: HarnessId, _chat_id: Option<&str>) -> Option<String> {
        CredentialBroker::credential(self, harness).await
    }

    async fn record_usage(
        &self,
        _harness: HarnessId,
        credential: &str,
        windows: Vec<zeron_proto::AgentUsageWindow>,
        plan_label: Option<String>,
    ) {
        CredentialBroker::report_usage(self, credential, windows, plan_label).await;
    }
}

const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

const USAGE_REPORT_SAME: Duration = Duration::from_secs(60);
const USAGE_REPORT_GAP: Duration = Duration::from_secs(10);

impl CredentialBroker {
    pub async fn report_usage(
        &self,
        credential: &str,
        windows: Vec<zeron_proto::AgentUsageWindow>,
        plan_label: Option<String>,
    ) {
        let Some(body) = usage_report(credential, &windows, plan_label.as_deref()) else {
            return;
        };
        let account = body["accounts"].as_str().unwrap_or_default().to_owned();
        let said = body.to_string();
        {
            let mut reported = self.inner.usage_reported.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((at, last)) = reported.get(&account)
                && (at.elapsed() < USAGE_REPORT_GAP || (*last == said && at.elapsed() < USAGE_REPORT_SAME))
            {
                return;
            }
            reported.insert(account, (Instant::now(), said));
        }
        let Ok(bearer) = self.inner.tokens.token().await else {
            return;
        };
        let url = format!("{}/runner/usage", self.inner.identity.edge_url());
        match self.inner.http.post(&url).bearer_auth(bearer).json(&body).send().await {
            Ok(res) if res.status().is_success() || res.status().as_u16() == 404 => {}
            Ok(res) => tracing::warn!(status = res.status().as_u16(), "usage report refused"),
            Err(err) => tracing::warn!(error = %describe_http_error(err), "usage report failed"),
        }
    }
}

fn usage_report(
    credential: &str,
    windows: &[zeron_proto::AgentUsageWindow],
    plan_label: Option<&str>,
) -> Option<Value> {
    let account = credential_accounts(credential).filter(|a| !a.contains(','))?;
    if windows.is_empty() {
        return None;
    }
    let mut body = serde_json::json!({ "accounts": account, "windows": windows });
    if let Some(plan) = plan_label.filter(|p| !p.is_empty()) {
        body["planLabel"] = Value::String(plan.to_owned());
    }
    Some(body)
}

pub fn codex_chatgpt_auth_json(grant: &Grant, now: chrono::DateTime<chrono::Utc>) -> Value {
    let access_claims = jwt_payload(&grant.access_token).unwrap_or(Value::Null);
    let account_id = grant.account_id.clone().or_else(|| {
        access_claims["https://api.openai.com/auth"]["chatgpt_account_id"]
            .as_str()
            .map(str::to_owned)
    });
    let id_token = grant
        .id_token
        .clone()
        .filter(|token| !token.trim().is_empty())
        .unwrap_or_else(|| synthesize_id_token(&access_claims, account_id.as_deref(), grant));
    json!({
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": id_token,
            "access_token": grant.access_token,
            "refresh_token": "",
            "account_id": account_id,
        },
        "last_refresh": now.to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    })
}

pub fn codex_api_key_auth_json(key: &str) -> Value {
    json!({ "OPENAI_API_KEY": key })
}

fn same_codex_credential(current: &Value, desired: &Value) -> bool {
    current.get("OPENAI_API_KEY") == desired.get("OPENAI_API_KEY")
        && current.get("tokens") == desired.get("tokens")
}

fn synthesize_id_token(access_claims: &Value, account_id: Option<&str>, grant: &Grant) -> String {
    let mut auth = access_claims["https://api.openai.com/auth"].clone();
    if !auth.is_object() {
        auth = json!({});
    }
    if let Some(account_id) = account_id {
        auth["chatgpt_account_id"] = json!(account_id);
    }
    let email = grant
        .account
        .clone()
        .filter(|account| account.contains('@'))
        .or_else(|| {
            access_claims["https://api.openai.com/profile"]["email"]
                .as_str()
                .map(str::to_owned)
        });
    let payload = json!({ "email": email, "https://api.openai.com/auth": auth });
    format!(
        "{}.{}.unsigned",
        B64URL.encode(br#"{"alg":"none","typ":"JWT"}"#),
        B64URL.encode(payload.to_string().as_bytes())
    )
}

fn jwt_payload(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = B64URL.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn seed_codex_config(home: &Path, user_config: &Path) {
    let path = home.join("config.toml");
    if path.exists() {
        return;
    }
    let user = std::fs::read_to_string(user_config).unwrap_or_default();
    let mut seeded = String::new();
    if !user.contains("cli_auth_credentials_store") {
        seeded.push_str("cli_auth_credentials_store = \"file\"\n");
    }
    seeded.push_str(&user);
    if let Err(err) = std::fs::write(&path, seeded) {
        tracing::warn!(error = %err, "credentials: failed to seed the managed codex config.toml");
    }
}

fn claude_credentials_file(config: &BrokerConfig) -> PathBuf {
    config.claude_config_dir.join(".credentials.json")
}

fn claude_native_backup(config: &BrokerConfig) -> PathBuf {
    config
        .data_dir
        .join("cloud")
        .join("claude-native-credentials.json")
}

fn clear_managed_claude(config: &BrokerConfig) {
    let path = claude_credentials_file(config);
    let Ok(Some(mut value)) = read_json_guarded(&path) else {
        return;
    };
    let Some(map) = value.as_object_mut() else {
        return;
    };
    let managed = map
        .get("claudeAiOauth")
        .is_some_and(|oauth| oauth.is_object() && !is_native_claude_oauth(oauth));
    if !managed {
        return;
    }
    let backup = claude_native_backup(config);
    match read_json(&backup) {
        Some(native) => {
            map.insert("claudeAiOauth".into(), native);
        }
        None => {
            map.remove("claudeAiOauth");
        }
    }
    let result = serde_json::to_vec_pretty(&value)
        .map_err(|err| crate::EngineError::Other(err.to_string()))
        .and_then(|bytes| write_private_atomic(&path, &bytes));
    match result {
        Ok(()) => {
            let _ = std::fs::remove_file(&backup);
            tracing::info!("credentials: removed the vault Claude login");
        }
        Err(err) => tracing::warn!(error = %err, "credentials: failed to clear the Claude login"),
    }
}

pub fn discard_managed_credentials(config: &BrokerConfig) {
    let codex = managed_codex_home(&config.data_dir);
    if codex.exists() {
        match std::fs::remove_dir_all(&codex) {
            Ok(()) => tracing::info!("credentials: discarded a previous managed CODEX_HOME"),
            Err(err) => {
                tracing::warn!(error = %err, "credentials: failed to remove the managed CODEX_HOME")
            }
        }
    }
    if std::fs::remove_file(git_credentials_path(&config.data_dir)).is_ok() {
        tracing::info!("credentials: discarded previous git credentials");
    }
    let hosts = gh_hosts_path(&config.home);
    if is_managed_hosts(&hosts) {
        let _ = std::fs::remove_file(&hosts);
    }
    clear_managed_claude(config);
    let agents = &config.agents;
    clear_grok_managed(&agents.grok_home);
    clear_pi_codex(&agents.pi_agent_dir);
    clear_pi_entry(&agents.pi_agent_dir, PI_CLAUDE_ENTRY);
    clear_devin(&agents.devin_dir, &devin_record(&config.data_dir));
    for vault in [VaultProvider::Codex, VaultProvider::Nous, VaultProvider::XaiOauth] {
        clear_hermes(&agents.hermes_home, vault);
    }
    if let Some(home) = &agents.antigravity_home {
        clear_antigravity_login(home);
    }
    clear_muse(&agents.muse_auth_file, &muse_record(&config.data_dir));
}

pub fn claude_oauth_json(grant: &Grant) -> Value {
    json!({
        "accessToken": grant.access_token,
        "refreshToken": "",
        "expiresAt": grant.expires_at,
        "scopes": grant.scopes.clone().unwrap_or_default(),
        "subscriptionType": grant.subscription_type,
    })
}

fn is_native_claude_oauth(oauth: &Value) -> bool {
    oauth["refreshToken"]
        .as_str()
        .is_some_and(|token| !token.trim().is_empty())
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn read_json_guarded(path: &Path) -> Result<Option<Value>, ()> {
    match std::fs::read(path) {
        Ok(raw) => match serde_json::from_slice::<Value>(&raw) {
            Ok(value) if value.is_object() => Ok(Some(value)),
            _ => Err(()),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

fn ensure_claude_onboarded(file: &Path) {
    let Ok(existing) = read_json_guarded(file) else {
        return;
    };
    let mut value = existing.unwrap_or_else(|| json!({}));
    let Some(map) = value.as_object_mut() else {
        return;
    };
    if map.get("hasCompletedOnboarding") == Some(&Value::Bool(true)) {
        return;
    }
    map.insert("hasCompletedOnboarding".into(), Value::Bool(true));
    if let Err(err) = serde_json::to_vec_pretty(&value)
        .map_err(|err| crate::EngineError::Other(err.to_string()))
        .and_then(|bytes| write_private_atomic(file, &bytes))
    {
        tracing::warn!(error = %err, "credentials: failed to mark Claude Code onboarded");
    }
}

async fn configure_git_helper(home: &Path, store: &Path) -> bool {
    let key = "credential.https://github.com.helper";
    let value = format!("store --file=\"{}\"", store.display());
    let git = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new("git");
        cmd.args(args)
            .env("HOME", home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.as_std_mut().creation_flags(0x0800_0000);
        }
        cmd
    };
    let wanted = format!("\n{value}\n");
    if let Ok(out) = git(&["config", "--global", "--get-all", key])
        .output()
        .await
        && out.status.success()
        && String::from_utf8_lossy(&out.stdout) == wanted
    {
        return true;
    }
    let run = |args: Vec<String>| async move {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        git(&args).output().await
    };
    let steps = [
        vec![
            "config".into(),
            "--global".into(),
            "--replace-all".into(),
            key.into(),
            String::new(),
        ],
        vec![
            "config".into(),
            "--global".into(),
            "--add".into(),
            key.into(),
            value.clone(),
        ],
    ];
    for step in steps {
        match run(step).await {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                tracing::warn!(stderr = %String::from_utf8_lossy(&out.stderr).trim(),
                    "credentials: git config failed");
                return false;
            }
            Err(err) => {
                tracing::warn!(error = %err, "credentials: git is not runnable");
                return false;
            }
        }
    }
    tracing::info!("credentials: git credential helper configured for github.com");
    true
}

fn gh_hosts_path(home: &Path) -> PathBuf {
    home.join(".config").join("gh").join("hosts.yml")
}

fn is_managed_hosts(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .is_some_and(|raw| raw.lines().next() == Some(HOSTS_MARKER))
}

fn write_gh_hosts(home: &Path, grant: &Grant) {
    let path = gh_hosts_path(home);
    if path.exists() && !is_managed_hosts(&path) {
        return;
    }
    let user = grant
        .account
        .clone()
        .filter(|login| !login.trim().is_empty() && !login.contains(['\n', ':', '"']))
        .unwrap_or_else(|| "x-access-token".into());
    let token = &grant.access_token;
    let body = format!(
        "{HOSTS_MARKER}\ngithub.com:\n    users:\n        {user}:\n            oauth_token: {token}\n    git_protocol: https\n    oauth_token: {token}\n    user: {user}\n"
    );
    if std::fs::read_to_string(&path).ok().as_deref() == Some(body.as_str()) {
        return;
    }
    if let Some(dir) = path.parent()
        && let Err(err) = std::fs::create_dir_all(dir)
    {
        tracing::warn!(error = %err, "credentials: cannot create the gh config dir");
        return;
    }
    if let Err(err) = write_private_atomic(&path, body.as_bytes()) {
        tracing::warn!(error = %err, "credentials: failed to write gh hosts.yml");
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitIdentity {
    pub name: String,
    pub email: String,
}

impl GitIdentity {
    fn from_user(login: &str, user: &Value) -> Option<Self> {
        let id = user["id"].as_u64()?;
        let login = user["login"]
            .as_str()
            .filter(|l| is_github_login(l))
            .unwrap_or(login);
        let name = user["name"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty() && !name.contains(['\n', '<', '>']))
            .unwrap_or(login);
        Some(Self {
            name: name.to_string(),
            email: format!("{id}+{login}@users.noreply.github.com"),
        })
    }

    fn env(&self) -> [(&'static str, String); 4] {
        [
            ("GIT_AUTHOR_NAME", self.name.clone()),
            ("GIT_AUTHOR_EMAIL", self.email.clone()),
            ("GIT_COMMITTER_NAME", self.name.clone()),
            ("GIT_COMMITTER_EMAIL", self.email.clone()),
        ]
    }
}

fn is_github_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 39
        && login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

async fn configure_git_identity(home: &Path, identity: &GitIdentity) {
    let own_home = std::env::var_os("HOME").is_some_and(|own| Path::new(&own) == home);
    let xdg_config = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|dir| own_home || dir.starts_with(home))
        .unwrap_or_else(|| home.join(".config"));
    let git = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new("git");
        cmd.args(args)
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", &xdg_config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.as_std_mut().creation_flags(0x0800_0000);
        }
        cmd
    };
    let current = match git(&["config", "--global", "user.email"]).output().await {
        Ok(out) => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        Err(_) => return,
    };
    if !current.is_empty() && !current.contains("[bot]") {
        return;
    }
    for (key, value) in [
        ("user.name", &identity.name),
        ("user.email", &identity.email),
    ] {
        if let Err(err) = git(&["config", "--global", key, value]).output().await {
            tracing::warn!(error = %err, "credentials: setting the git identity failed");
            return;
        }
    }
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

enum GithubError {
    Unauthorized,
    Other(String),
}

async fn github_get(http: &reqwest::Client, url: &str, token: &str) -> Result<Value, GithubError> {
    let res = http
        .get(url)
        .bearer_auth(token)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|err| {
            GithubError::Other(format!(
                "GitHub is unreachable: {}",
                describe_http_error(err)
            ))
        })?;
    let status = res.status().as_u16();
    if status == 401 {
        return Err(GithubError::Unauthorized);
    }
    if !res.status().is_success() {
        return Err(GithubError::Other(format!(
            "GitHub request failed ({status})"
        )));
    }
    res.json::<Value>().await.map_err(|err| {
        GithubError::Other(format!(
            "malformed GitHub reply: {}",
            describe_http_error(err)
        ))
    })
}

async fn github_pages(
    http: &reqwest::Client,
    url: &str,
    token: &str,
    items: impl Fn(&Value) -> Vec<Value>,
) -> Result<Vec<Value>, GithubError> {
    let mut out = Vec::new();
    for page in 1..=GITHUB_MAX_PAGES {
        let reply = github_get(http, &format!("{url}&page={page}"), token).await?;
        let batch = items(&reply);
        let full = batch.len() >= 100;
        out.extend(batch);
        if !full {
            break;
        }
    }
    Ok(out)
}

async fn fetch_github_repos(
    http: &reqwest::Client,
    api: &str,
    token: &str,
) -> Result<Vec<GithubRepo>, GithubError> {
    let api = api.trim_end_matches('/');
    let raw = github_pages(
        http,
        &format!("{api}/installation/repositories?per_page=100"),
        token,
        |reply| {
            reply["repositories"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        },
    )
    .await?;
    Ok(raw.iter().filter_map(parse_github_repo).collect())
}

fn parse_github_repo(value: &Value) -> Option<GithubRepo> {
    let full_name = value["full_name"].as_str()?.to_owned();
    Some(GithubRepo {
        clone_url: value["clone_url"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("https://github.com/{full_name}.git")),
        default_branch: value["default_branch"]
            .as_str()
            .unwrap_or("main")
            .to_owned(),
        private: value["private"].as_bool().unwrap_or(false),
        description: value["description"]
            .as_str()
            .filter(|d| !d.trim().is_empty())
            .map(str::to_owned),
        pushed_at: value["pushed_at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.timestamp_millis())
            .unwrap_or(0),
        full_name,
        ..Default::default()
    })
}

pub fn filter_and_sort_repos(repos: Vec<GithubRepo>, query: Option<&str>) -> Vec<GithubRepo> {
    let needle = query
        .map(|q| q.trim().to_lowercase())
        .filter(|q| !q.is_empty());
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<GithubRepo> = repos
        .into_iter()
        .filter(|repo| seen.insert(repo.full_name.to_lowercase()))
        .filter(|repo| {
            needle
                .as_deref()
                .is_none_or(|needle| repo.full_name.to_lowercase().contains(needle))
        })
        .collect();
    out.sort_by(|a, b| {
        b.pushed_at
            .cmp(&a.pushed_at)
            .then_with(|| a.full_name.cmp(&b.full_name))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::{GitIdentity, configure_git_identity};

    #[tokio::test]
    async fn the_machine_identity_never_overrides_the_users_own() {
        let home = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .env("HOME", home.path())
                .env("XDG_CONFIG_HOME", home.path().join(".config"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let user = GitIdentity {
            name: "Octo Cat".into(),
            email: "583231+octo@users.noreply.github.com".into(),
        };
        git(&[
            "config",
            "--global",
            "user.email",
            "346184242+zeronsh[bot]@users.noreply.github.com",
        ]);
        configure_git_identity(home.path(), &user).await;
        assert_eq!(git(&["config", "--global", "user.email"]), user.email);
        git(&["config", "--global", "user.email", "me@example.com"]);
        configure_git_identity(home.path(), &user).await;
        assert_eq!(git(&["config", "--global", "user.email"]), "me@example.com");
    }

    #[test]
    fn identity_comes_from_the_github_profile() {
        let user = serde_json::json!({"login": "octo", "id": 7, "name": "  "});
        let identity = GitIdentity::from_user("octo", &user).unwrap();
        assert_eq!(
            identity.name, "octo",
            "a blank name falls back to the login"
        );
        assert_eq!(identity.email, "7+octo@users.noreply.github.com");
        assert!(GitIdentity::from_user("octo", &serde_json::json!({"login": "octo"})).is_none());
    }
    use super::*;

    fn grant(access_token: &str) -> Grant {
        Grant {
            provider: "codex".into(),
            access_token: access_token.into(),
            expires_at: crate::now_ms() + 3_600_000,
            account_id: Some("acct_1".into()),
            id_token: Some("h.p.s".into()),
            account: Some("u@example.com".into()),
            scopes: None,
            subscription_type: None,
            settings: BTreeMap::new(),
            generation: 3,
            slot: Some("s1".into()),
        }
    }

    #[test]
    fn a_runs_usage_is_its_one_accounts() {
        let windows = vec![zeron_proto::AgentUsageWindow { label: "5h".into(), used_fraction: 0.25, resets_at: None }];
        let body = usage_report("codex@c1:7", &windows, Some("ChatGPT Pro")).unwrap();
        assert_eq!(body["accounts"], "codex@c1");
        assert_eq!(body["windows"][0]["usedFraction"], 0.25);
        assert_eq!(body["planLabel"], "ChatGPT Pro");
        assert!(usage_report("codex@c1:7", &[], None).is_none());
        assert!(usage_report("claude@a1:2,codex@c1:7", &windows, None).is_none());
        assert!(usage_report("native", &windows, None).is_none());
        assert!(usage_report("codex:7", &windows, None).is_none(), "an older vault names no account");
    }

    #[test]
    fn a_fingerprints_accounts_drop_their_versions() {
        let mut g = grant("at");
        assert_eq!(credential_part("codex", &g), "codex@s1:3");
        g.slot = None;
        assert_eq!(credential_part("codex", &g), "codex:3", "an older vault names no account");
        assert_eq!(credential_accounts("pi-key@k2:4,codex@s1:7").as_deref(), Some("codex@s1,pi-key@k2"));
        assert_eq!(credential_accounts("antigravity@a:9:expiring").as_deref(), Some("antigravity@a"));
        assert_eq!(credential_accounts("codex@s1:8"), credential_accounts("codex@s1:3"));
        assert_ne!(credential_accounts("codex@s2:3"), credential_accounts("codex@s1:3"));
        for unnamed in ["codex:3", "codex@s1:3,claude:2", "native", "none", ""] {
            assert_eq!(credential_accounts(unnamed), None, "{unnamed}");
        }
    }

    #[test]
    fn codex_auth_json_has_an_empty_refresh_token_and_no_api_key() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-10-01T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let value = codex_chatgpt_auth_json(&grant("at-1"), now);
        assert_eq!(value["OPENAI_API_KEY"], Value::Null);
        assert!(value.as_object().unwrap().contains_key("OPENAI_API_KEY"));
        let tokens = value["tokens"].as_object().unwrap();
        assert_eq!(tokens["access_token"], "at-1");
        assert_eq!(tokens["id_token"], "h.p.s");
        assert_eq!(tokens["account_id"], "acct_1");
        assert_eq!(tokens.get("refresh_token"), Some(&json!("")));
        assert!(
            value["last_refresh"]
                .as_str()
                .unwrap()
                .starts_with("2026-10-01T12:00:00")
        );
        assert_eq!(
            codex_api_key_auth_json("sk-x"),
            json!({ "OPENAI_API_KEY": "sk-x" })
        );
    }

    #[test]
    fn missing_id_token_is_synthesized_from_the_access_token_claims() {
        let claims = json!({
            "https://api.openai.com/auth": {"chatgpt_account_id": "acct_9", "chatgpt_plan_type": "pro"},
            "https://api.openai.com/profile": {"email": "p@example.com"},
        });
        let access = format!("e30.{}.sig", B64URL.encode(claims.to_string().as_bytes()));
        let mut g = grant(&access);
        g.id_token = None;
        g.account_id = None;
        g.account = None;
        let value = codex_chatgpt_auth_json(&g, chrono::Utc::now());
        assert_eq!(value["tokens"]["account_id"], "acct_9");
        let id = jwt_payload(value["tokens"]["id_token"].as_str().unwrap()).unwrap();
        assert_eq!(id["email"], "p@example.com");
        assert_eq!(
            id["https://api.openai.com/auth"]["chatgpt_plan_type"],
            "pro"
        );
        assert_eq!(
            id["https://api.openai.com/auth"]["chatgpt_account_id"],
            "acct_9"
        );
    }

    #[test]
    fn credential_comparison_ignores_last_refresh() {
        let a = codex_chatgpt_auth_json(&grant("at-1"), chrono::Utc::now());
        let mut b = a.clone();
        b["last_refresh"] = json!("1999-01-01T00:00:00Z");
        assert!(same_codex_credential(&a, &b));
        let c = codex_chatgpt_auth_json(&grant("at-2"), chrono::Utc::now());
        assert!(!same_codex_credential(&a, &c));
    }

    #[test]
    fn vault_failures_classify_per_the_contract() {
        let body = |error: &str| EdgeErrorBody {
            error: error.into(),
            message: String::new(),
        };
        let not_connected = |status, error: &str| {
            matches!(
                classify_grant_failure(status, &body(error)),
                GrantOutcome::NotConnected(_)
            )
        };
        let unavailable = |status, error: &str| {
            matches!(
                classify_grant_failure(status, &body(error)),
                GrantOutcome::Unavailable(_)
            )
        };
        for error in [
            "device_unknown",
            "device_revoked",
            "not_authorized",
            "forbidden",
            "disabled",
        ] {
            assert!(not_connected(403, error), "{error}");
        }
        assert!(not_connected(409, "needs_reconnect"));
        assert!(not_connected(404, "not_found"));
        assert!(not_connected(401, "bad_signature"));
        assert!(not_connected(503, "disabled"));
        assert!(unavailable(502, "upstream"));
        assert!(unavailable(503, "unavailable"));
        assert!(unavailable(429, ""));
        assert!(unavailable(401, "stale"));
        assert!(unavailable(401, "unauthorized"));
    }

    #[test]
    fn a_batch_reply_says_per_provider_what_a_single_grant_would() {
        let reply: GrantsReply = serde_json::from_value(json!({
            "grants": [
                {"provider": "xai-key", "accessToken": "k", "expiresAt": 1, "generation": 2},
                {"provider": "openrouter-key", "accessToken": "", "expiresAt": 1},
                {"provider": "not-asked", "accessToken": "x", "expiresAt": 1}
            ],
            "missing": [
                {"provider": "gemini-key", "error": "upstream", "message": "down"},
                {"provider": "deepseek-key", "error": "not_authorized"},
                {"provider": "some-later-provider", "error": "not_found"}
            ]
        }))
        .unwrap();
        let out = reply.outcomes(&[
            VaultProvider::XaiKey,
            VaultProvider::OpenrouterKey,
            VaultProvider::GeminiKey,
            VaultProvider::DeepseekKey,
        ]);
        assert!(
            matches!(out.get(&VaultProvider::XaiKey), Some(GrantOutcome::Granted(g)) if g.generation == 2)
        );
        assert!(
            !out.contains_key(&VaultProvider::OpenrouterKey),
            "an empty grant is no grant"
        );
        assert!(matches!(
            out.get(&VaultProvider::GeminiKey),
            Some(GrantOutcome::Unavailable(_))
        ));
        assert!(matches!(
            out.get(&VaultProvider::DeepseekKey),
            Some(GrantOutcome::NotConnected(_))
        ));
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn agent_files_carry_the_token_never_a_refresh_token() {
        let mut g = grant("tok");
        g.settings = BTreeMap::from([
            ("oidc_issuer".to_string(), "https://auth.x.ai".to_string()),
            ("oidc_client_id".to_string(), "c1".to_string()),
            ("refresh_token".to_string(), "must-not-leak".to_string()),
        ]);
        assert_eq!(grok_scope(&g).as_deref(), Some("https://auth.x.ai::c1"));
        let entry = grok_entry(&g);
        assert_eq!(entry["key"], "tok");
        assert_eq!(entry["refresh_token"], "");
        g.settings = BTreeMap::from([
            (
                "api_server_url".to_string(),
                "https://server.codeium.com".to_string(),
            ),
            ("devin_api_key".to_string(), "old".to_string()),
        ]);
        let toml: toml::Table = devin_toml(&g).unwrap().parse().unwrap();
        assert_eq!(toml["windsurf_api_key"].as_str(), Some("tok"));
        assert!(toml.get("devin_api_key").is_none());
        let pi = pi_codex_entry(&g);
        assert_eq!(pi["refresh"], "");
        assert_eq!(pi["accountId"], "acct_1");
        assert_eq!(pi["expires"], g.expires_at);
    }

    #[test]
    fn pis_claude_entry_runs_on_the_claude_login_and_its_own_stays() {
        let dir = tempfile::tempdir().unwrap();
        let mut g = grant("claude-access");
        g.provider = "claude".into();
        write_pi_entry(dir.path(), PI_CLAUDE_ENTRY, pi_claude_entry(&g)).unwrap();
        let auth = read_json(&dir.path().join("auth.json")).unwrap();
        assert_eq!(
            auth["anthropic"],
            json!({"type": "oauth", "access": "claude-access", "refresh": "", "expires": g.expires_at})
        );
        assert!(pi_entry_managed(dir.path(), PI_CLAUDE_ENTRY));
        assert!(!pi_native(dir.path()), "only the broker's entry is there");
        std::fs::write(
            dir.path().join("auth.json"),
            r#"{"anthropic":{"type":"oauth","access":"own","refresh":"rt","expires":1}}"#,
        )
        .unwrap();
        assert!(pi_entry_native(dir.path(), PI_CLAUDE_ENTRY));
        write_pi_entry(dir.path(), PI_CLAUDE_ENTRY, pi_claude_entry(&g)).unwrap();
        clear_pi_entry(dir.path(), PI_CLAUDE_ENTRY);
        let auth = read_json(&dir.path().join("auth.json")).unwrap();
        assert_eq!(auth["anthropic"]["access"], "own");
        assert!(pi_native(dir.path()));
        assert!(!dir.path().join("auth.json.lock").exists());
    }

    #[test]
    fn hermes_records_carry_no_refresh_token_and_a_fresh_last_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::write(
            home.join("auth.json"),
            r#"{"version":1,"active_provider":"nous","providers":{"anthropic":{"tokens":{"access_token":"own","refresh_token":"own-rt"}}},"credential_pool":{"openrouter":[{"id":"x","auth_type":"api_key","source":"env:OPENROUTER_API_KEY"}]}}"#,
        )
        .unwrap();
        let now = chrono::Utc::now();
        write_hermes(home, VaultProvider::Codex, &grant("chatgpt-at"), now).unwrap();
        let mut xai = grant("xai-at");
        xai.settings = BTreeMap::from([
            ("token_endpoint".to_string(), "https://auth.x.ai/oauth2/token".to_string()),
            ("id_token".to_string(), "i.d.t".to_string()),
        ]);
        write_hermes(home, VaultProvider::XaiOauth, &xai, now).unwrap();
        let mut nous = grant("nous-at");
        nous.settings = BTreeMap::from([
            ("portal_base_url".to_string(), "https://portal.nousresearch.com".to_string()),
            ("inference_base_url".to_string(), "https://inference-api.nousresearch.com/v1".to_string()),
            ("client_id".to_string(), "hermes-cli".to_string()),
            ("scope".to_string(), "inference:invoke".to_string()),
            ("refresh_token".to_string(), "must-not-leak".to_string()),
        ]);
        write_hermes(home, VaultProvider::Nous, &nous, now).unwrap();
        let auth = read_json(&home.join("auth.json")).unwrap();
        let providers = &auth["providers"];
        let iso = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        assert_eq!(providers["openai-codex"]["tokens"]["access_token"], "chatgpt-at");
        assert_eq!(providers["openai-codex"]["tokens"]["refresh_token"], "");
        assert_eq!(providers["openai-codex"]["tokens"]["account_id"], "acct_1");
        assert_eq!(providers["openai-codex"]["last_refresh"], iso);
        assert_eq!(providers["openai-codex"]["auth_mode"], "chatgpt");
        assert_eq!(providers["xai-oauth"]["tokens"]["refresh_token"], "");
        assert_eq!(providers["xai-oauth"]["tokens"]["id_token"], "i.d.t");
        assert_eq!(
            providers["xai-oauth"]["discovery"]["token_endpoint"],
            "https://auth.x.ai/oauth2/token"
        );
        assert!(providers["xai-oauth"]["tokens"]["expires_in"].as_i64().unwrap() > 3000);
        assert_eq!(providers["nous"]["access_token"], "nous-at");
        assert_eq!(providers["nous"]["refresh_token"], "");
        assert_eq!(providers["nous"]["client_id"], "hermes-cli");
        assert_eq!(providers["nous"]["portal_base_url"], "https://portal.nousresearch.com");
        assert!(!auth.to_string().contains("must-not-leak"));
        assert_eq!(providers["anthropic"]["tokens"]["refresh_token"], "own-rt");
        assert_eq!(auth["active_provider"], "openai-codex");
        assert_eq!(auth["credential_pool"]["openrouter"][0]["id"], "x");
        assert_eq!(auth["updated_at"], iso);
        assert!(hermes_record_managed(home, VaultProvider::Nous));
        let before = std::fs::read(home.join("auth.json")).unwrap();
        write_hermes(home, VaultProvider::Codex, &grant("chatgpt-at"), now + chrono::Duration::minutes(5)).unwrap();
        assert_eq!(std::fs::read(home.join("auth.json")).unwrap(), before);
        assert!(hermes_native(home));
        clear_hermes(home, VaultProvider::Codex);
        clear_hermes(home, VaultProvider::XaiOauth);
        clear_hermes(home, VaultProvider::Nous);
        let auth = read_json(&home.join("auth.json")).unwrap();
        assert!(auth["providers"].get("openai-codex").is_none());
        assert!(auth["providers"].get("nous").is_none());
        assert!(auth.get("active_provider").is_none(), "it named a login now gone");
        assert_eq!(auth["providers"]["anthropic"]["tokens"]["access_token"], "own");
        assert!(home.join("auth.lock").exists());
    }

    #[test]
    fn a_provider_hermes_was_set_to_stays_its_choice() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("auth.json"),
            r#"{"active_provider":"anthropic","providers":{"anthropic":{"tokens":{"access_token":"own","refresh_token":"own-rt"}}}}"#,
        )
        .unwrap();
        write_hermes(dir.path(), VaultProvider::Codex, &grant("chatgpt-at"), chrono::Utc::now()).unwrap();
        let auth = read_json(&dir.path().join("auth.json")).unwrap();
        assert_eq!(auth["active_provider"], "anthropic");
        assert_eq!(auth["providers"]["openai-codex"]["tokens"]["access_token"], "chatgpt-at");
    }

    #[test]
    fn an_env_key_hermes_pooled_isnt_its_own_login() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("auth.json"),
            r#"{"credential_pool":{"openrouter":[{"auth_type":"api_key","source":"env:OPENROUTER_API_KEY"}]}}"#,
        )
        .unwrap();
        assert!(!hermes_native(dir.path()));
        std::fs::write(
            dir.path().join("auth.json"),
            r#"{"credential_pool":{"openrouter":[{"auth_type":"api_key","source":"manual"}]}}"#,
        )
        .unwrap();
        assert!(hermes_native(dir.path()));
    }

    #[test]
    fn antigravity_runs_on_an_access_token_file_with_empty_refresh_fields() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let mut g = grant("ya29.token");
        g.expires_at = chrono::DateTime::parse_from_rfc3339("2026-11-18T13:04:05Z")
            .unwrap()
            .timestamp_millis();
        g.settings = BTreeMap::from([
            ("client_id".to_string(), "1071.apps.googleusercontent.com".to_string()),
            ("project_id".to_string(), "proj-1".to_string()),
            ("scopes".to_string(), "https://www.googleapis.com/auth/cloud-platform openid".to_string()),
        ]);
        write_antigravity_login(home, &g, false).unwrap();
        let token = read_json(&antigravity_token_file(home)).unwrap();
        assert_eq!(
            token,
            json!({
                "token": "ya29.token",
                "expiry": "2026-11-18T13:04:05",
                "refresh_token": "",
                "client_id": "1071.apps.googleusercontent.com",
                "client_secret": "",
                "scopes": ["https://www.googleapis.com/auth/cloud-platform", "openid"],
                "project_id": "proj-1",
            })
        );
        let oauth_token = read_json(&antigravity_oauth_token_file(home)).unwrap();
        assert_eq!(
            oauth_token,
            json!({
                "token": {
                    "access_token": "ya29.token",
                    "token_type": "Bearer",
                    "expiry": "2026-11-18T13:04:05Z",
                },
                "auth_method": "consumer",
            })
        );
        write_antigravity_login(home, &g, true).unwrap();
        let proxied_token = read_json(&antigravity_token_file(home)).unwrap();
        assert_eq!(proxied_token["expiry"], antigravity_proxy::PROXIED_TOKEN_EXPIRY);
        assert_eq!(proxied_token["token"], "ya29.token");
        assert_eq!(proxied_token["refresh_token"], "");
        let proxied_oauth = read_json(&antigravity_oauth_token_file(home)).unwrap();
        assert_eq!(
            proxied_oauth["token"]["expiry"],
            antigravity_proxy::PROXIED_TOKEN_EXPIRY_RFC3339
        );
        assert_eq!(proxied_oauth["token"]["access_token"], "ya29.token");
        assert_eq!(proxied_oauth["auth_method"], "consumer");
        assert!(proxied_oauth["token"].get("refresh_token").is_none());
        let settings = read_json(&home.join("antigravity-acp/settings.json")).unwrap();
        assert_eq!(settings["auth"]["type"], "oauth-personal");
        assert!(!antigravity_token_exists(home));
        clear_antigravity_login(home);
        assert!(!antigravity_token_file(home).exists());
        assert!(!antigravity_oauth_token_file(home).exists());
        std::fs::write(antigravity_token_file(home), r#"{"refresh_token":"1//own"}"#).unwrap();
        assert!(antigravity_token_exists(home));
        write_antigravity_login(home, &g, true).unwrap();
        clear_antigravity_login(home);
        assert_eq!(read_json(&antigravity_token_file(home)).unwrap()["refresh_token"], "1//own");
        std::fs::remove_file(antigravity_token_file(home)).unwrap();
        std::fs::write(
            antigravity_oauth_token_file(home),
            r#"{"token":{"access_token":"ya29.own","refresh_token":"1//own-cli"},"auth_method":"consumer"}"#,
        )
        .unwrap();
        assert!(antigravity_token_exists(home));
        write_antigravity_login(home, &g, true).unwrap();
        clear_antigravity_login(home);
        assert_eq!(
            read_json(&antigravity_oauth_token_file(home)).unwrap()["token"]["refresh_token"],
            "1//own-cli"
        );
    }

    #[test]
    fn muse_gets_its_document_without_refresh_tokens_and_keeps_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config/muse/auth.json");
        let record = dir.path().join("data/cloud/muse-auth.sha256");
        let mut g = grant("meta-at");
        g.settings = BTreeMap::from([(
            "document".to_string(),
            json!({"schema_version": 3, "providers": {"meta": {
                "mechanism": "oauth", "access_token": "meta-at", "refresh_token": "leak", "expires_at": 1_900_000_000
            }}})
            .to_string(),
        )]);
        write_muse(&file, &record, &g).unwrap();
        let written = read_json(&file).unwrap();
        assert_eq!(written["providers"]["meta"]["access_token"], "meta-at");
        assert_eq!(written["providers"]["meta"]["refresh_token"], "");
        assert_eq!(written["schema_version"], 3);
        assert!(!muse_native(&file, &record));
        clear_muse(&file, &record);
        assert!(!file.exists() && !record.exists());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, r#"{"providers":{"meta":{"access_token":"own"}}}"#).unwrap();
        assert!(muse_native(&file, &record));
        write_muse(&file, &record, &g).unwrap();
        clear_muse(&file, &record);
        assert_eq!(read_json(&file).unwrap()["providers"]["meta"]["access_token"], "own");
        g.settings.insert("document".into(), "[1]".into());
        assert!(muse_document(&g).is_err());
    }

    #[test]
    fn opencode_takes_chatgpt_with_no_refresh_token_and_copilot_as_it_keeps_it() {
        let chatgpt = opencode_value(VaultProvider::Codex, &grant("at")).unwrap();
        assert_eq!(chatgpt["type"], "oauth");
        assert_eq!(chatgpt["refresh"], "");
        assert_eq!(chatgpt["access"], "at");
        assert_eq!(chatgpt["metadata"]["accountID"], "acct_1");
        let copilot = opencode_value(VaultProvider::Copilot, &grant("gho_token")).unwrap();
        assert_eq!(
            copilot,
            json!({"type": "oauth", "refresh": "gho_token", "access": "gho_token", "expires": 0})
        );
        assert!(opencode_value(VaultProvider::Grok, &grant("x")).is_none());
    }

    #[test]
    fn grants_that_must_outlive_an_agents_own_refresh_are_asked_for_ahead() {
        assert_eq!(run_min_validity(VaultProvider::Antigravity), ANTIGRAVITY_MIN_LIFE);
        assert_eq!(run_min_validity(VaultProvider::XaiOauth), XAI_OAUTH_AHEAD);
        assert_eq!(run_min_validity(VaultProvider::Codex), GRANT_SLACK);
        assert!(refresh_ahead(VaultProvider::XaiOauth) > Duration::from_secs(3600));
        assert_eq!(refresh_ahead(VaultProvider::Grok), REFRESH_AHEAD);
    }

    #[test]
    fn an_antigravity_settings_file_that_isnt_json_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("antigravity-acp/settings.json");
        write_antigravity_key_method(dir.path()).unwrap();
        assert_eq!(read_json(&file).unwrap()["auth"]["type"], "gemini-api-key");
        std::fs::write(&file, "{ // hjson\n auth: {type: oauth-personal} }").unwrap();
        write_antigravity_key_method(dir.path()).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("hjson"));
    }

    #[test]
    fn grant_debug_never_prints_secrets() {
        let printed = format!("{:?}", grant("super-secret-access"));
        assert!(!printed.contains("super-secret-access"));
        assert!(!printed.contains("h.p.s"));
    }

    #[test]
    fn repos_dedupe_filter_and_sort_newest_first() {
        let repo = |name: &str, pushed_at: i64| GithubRepo {
            full_name: name.into(),
            clone_url: format!("https://github.com/{name}.git"),
            default_branch: "main".into(),
            private: false,
            description: None,
            pushed_at,
            ..Default::default()
        };
        let repos = vec![
            repo("acme/old", 1),
            repo("acme/New-App", 30),
            repo("other/thing", 20),
            repo("acme/new-app", 30),
        ];
        let all = filter_and_sort_repos(repos.clone(), None);
        assert_eq!(
            all.iter().map(|r| r.full_name.as_str()).collect::<Vec<_>>(),
            ["acme/New-App", "other/thing", "acme/old"]
        );
        let filtered = filter_and_sort_repos(repos, Some(" ACME/ "));
        assert_eq!(
            filtered
                .iter()
                .map(|r| r.full_name.as_str())
                .collect::<Vec<_>>(),
            ["acme/New-App", "acme/old"]
        );
    }

    #[test]
    fn github_repo_parsing_tolerates_missing_fields() {
        let parsed = parse_github_repo(&json!({
            "full_name": "acme/app",
            "private": true,
            "description": "",
            "pushed_at": "2026-09-01T00:00:00Z",
        }))
        .unwrap();
        assert_eq!(parsed.clone_url, "https://github.com/acme/app.git");
        assert_eq!(parsed.default_branch, "main");
        assert!(parsed.private);
        assert_eq!(parsed.description, None);
        assert!(parsed.pushed_at > 0);
        assert!(parse_github_repo(&json!({"name": "x"})).is_none());
    }

    #[test]
    fn config_seed_pins_file_credentials_and_keeps_the_users_config() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user-config.toml");
        std::fs::write(
            &user,
            "model = \"gpt-6\"\n[mcp_servers.x]\ncommand = \"y\"\n",
        )
        .unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        seed_codex_config(&home, &user);
        let seeded = std::fs::read_to_string(home.join("config.toml")).unwrap();
        assert!(seeded.starts_with("cli_auth_credentials_store = \"file\"\n"));
        assert!(seeded.contains("[mcp_servers.x]"));
        assert!(seeded.parse::<toml::Table>().is_ok(), "{seeded}");
        std::fs::write(home.join("config.toml"), "model = \"mine\"\n").unwrap();
        seed_codex_config(&home, &user);
        assert_eq!(
            std::fs::read_to_string(home.join("config.toml")).unwrap(),
            "model = \"mine\"\n"
        );
    }

    #[tokio::test]
    async fn stale_antigravity_proxy_publication_cannot_retire_current_slot_proxy() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        struct DummyTokens;
        #[async_trait::async_trait]
        impl zeron_rpc::TokenSource for DummyTokens {
            async fn token(&self) -> Result<String, zeron_rpc::TokenError> {
                Ok("runner-tok".into())
            }
        }

        // Start a mock upstream that replies 200 OK so we can verify slot-b's proxy stays alive.
        let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream.local_addr().unwrap();
        let upstream_task = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = upstream.accept().await else { break };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let resp = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.flush().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let identity = Arc::new(
            crate::runner::RunnerIdentity::generate_for_test(
                "org-1",
                "user-1",
                "cloud-1",
                "http://127.0.0.1:9",
            ),
        );
        let config = BrokerConfig {
            data_dir: dir.path().join("data"),
            home: dir.path().join("home"),
            github_api: "http://127.0.0.1:9".into(),
            claude_config_dir: dir.path().join("home/.claude"),
            claude_config_file: dir.path().join("home/.claude.json"),
            claude_env_login: false,
            codex_env_login: false,
            github_repo: None,
            agents: AgentPaths::under(&dir.path().join("home")),
            env_logins: BTreeSet::new(),
            install_missing: false,
            antigravity_ccpa_upstream: Some(format!("http://{upstream_addr}")),
        };
        let broker = CredentialBroker::new(config, identity, Arc::new(DummyTokens));

        let grant_b = Grant {
            provider: "antigravity".into(),
            access_token: "ya29.slot-b".into(),
            expires_at: crate::now_ms() + 3_600_000,
            account_id: None,
            id_token: None,
            account: None,
            scopes: None,
            subscription_type: None,
            settings: BTreeMap::new(),
            generation: 2,
            slot: Some("slot-b".into()),
        };
        broker.record(VaultProvider::Antigravity, GrantOutcome::Granted(grant_b));
        let url_b = broker
            .ensure_antigravity_proxy(Some("slot-b".into()), Some(format!("http://{upstream_addr}")))
            .await
            .expect("current slot proxy starts");

        // 1. Pre-start check rejects a stale slot-a request without evicting slot-b.
        assert!(matches!(
            broker
                .ensure_antigravity_proxy(Some("slot-a".into()), Some(format!("http://{upstream_addr}")))
                .await,
            Err(ProxyEnsureError::StaleSlot)
        ));

        // 2. Post-listener-start publication race: a stale slot-a listener finishes starting
        // after slot-b is already current. Publishing it must fail StaleSlot, discard the new
        // listener, and keep slot-b's live listener running.
        let stale_listener = antigravity_proxy::AntigravityProxy::start(
            Arc::downgrade(&broker.inner),
            Some("slot-a".into()),
            Some(format!("http://{upstream_addr}")),
        )
        .await
        .unwrap();
        let stale_url = stale_listener.base_url().to_owned();
        let stale_key = AntigravityProxyKey {
            slot: Some("slot-a".into()),
            fixed_upstream: Some(format!("http://{upstream_addr}")),
        };
        assert!(matches!(
            broker.publish_antigravity_proxy(stale_key, stale_listener),
            Err(ProxyEnsureError::StaleSlot)
        ));
        assert!(broker.has_antigravity_proxy_for_slot(Some("slot-b")));
        assert!(!broker.has_antigravity_proxy_for_slot(Some("slot-a")));

        // Verify slot-b's proxy is still alive and serving requests, while stale_listener was shut down.
        let client = reqwest::Client::new();
        let ok_resp = client
            .post(format!("{url_b}/v1internal:generateContent"))
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), reqwest::StatusCode::OK);
        assert!(
            client
                .post(format!("{stale_url}/v1internal:generateContent"))
                .body("{}")
                .send()
                .await
                .is_err(),
            "discarded stale listener must not accept connections"
        );

        broker.shutdown();
        upstream_task.abort();
    }
}
