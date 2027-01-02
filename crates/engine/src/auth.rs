use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use futures::FutureExt;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

use crate::EngineError;
use crate::http_error::describe_http_error;
use zeron_rpc::TokenError;

const SIGN_IN_TTL: Duration = Duration::from_secs(15 * 60);
const TOKEN_SLACK: Duration = Duration::from_secs(30);
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const REFRESH_RETRY_BASE: Duration = Duration::from_secs(1);
const RUNNER_RETRY_BASE: Duration = Duration::from_millis(250);
const RUNNER_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REFRESH_RETRY_CAP: Duration = Duration::from_secs(5);
const RUNNER_REJECTED_RETRY: Duration = Duration::from_secs(60);

type RefreshFlight =
    futures::future::Shared<futures::future::BoxFuture<'static, Result<Option<String>, String>>>;

#[derive(Default)]
struct RefreshRetry {
    generation: u64,
    failures: u32,
    failure: Option<RefreshFailure>,
}

struct RefreshFailure {
    message: String,
    at: tokio::time::Instant,
    wall: std::time::SystemTime,
    delay: Duration,
}

impl RefreshFailure {
    fn remaining(&self) -> Duration {
        let wall = self.wall.elapsed().unwrap_or(Duration::ZERO);
        self.delay.saturating_sub(self.at.elapsed().max(wall))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthUser {
    pub id: String,
    pub email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrgMembership {
    pub id: String,
    pub organization_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AuthState {
    SignedOut,
    NeedsOrganization {
        user: AuthUser,
    },
    SignedIn {
        user: AuthUser,
        org_id: Option<String>,
    },
}

impl AuthState {
    pub fn is_signed_in(&self) -> bool {
        matches!(self, AuthState::SignedIn { .. })
    }

    pub fn org_id(&self) -> Option<&str> {
        match self {
            AuthState::SignedIn { org_id, .. } => org_id.as_deref(),
            _ => None,
        }
    }

    pub fn user(&self) -> Option<&AuthUser> {
        match self {
            AuthState::SignedIn { user, .. } | AuthState::NeedsOrganization { user } => Some(user),
            AuthState::SignedOut => None,
        }
    }

    pub fn to_proto(&self) -> zeron_proto::AuthState {
        let profile = |user: &AuthUser| zeron_proto::UserProfile {
            id: user.id.clone(),
            email: user.email.clone(),
            name: user.name.clone(),
        };
        match self {
            AuthState::SignedOut => zeron_proto::AuthState::SignedOut,
            AuthState::NeedsOrganization { user } => zeron_proto::AuthState::NeedsOrganization {
                user: profile(user),
            },
            AuthState::SignedIn { user, org_id } => zeron_proto::AuthState::SignedIn {
                user: profile(user),
                org_id: org_id.clone(),
            },
        }
    }
}

impl Serialize for AuthState {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_proto().serialize(serializer)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScreenHint {
    #[serde(rename = "sign-in")]
    SignIn,
    #[serde(rename = "sign-up")]
    SignUp,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInOptions {
    #[serde(default)]
    pub screen_hint: Option<ScreenHint>,
    #[serde(default)]
    pub fresh: bool,
}

impl SignInOptions {
    fn query(&self) -> String {
        let mut query = String::new();
        match self.screen_hint {
            Some(ScreenHint::SignIn) => query.push_str("&screen_hint=sign-in"),
            Some(ScreenHint::SignUp) => query.push_str("&screen_hint=sign-up"),
            None => {}
        }
        if self.fresh {
            query.push_str("&max_age=0");
        }
        query
    }
}

#[derive(Debug, Clone)]
pub struct AuthConfig {
    pub edge_url: String,
    pub data_dir: PathBuf,
    pub workos_client_id: Option<String>,
    pub workos_api_base: String,
    pub dev_user_id: String,
    pub callback_port: Option<u16>,
}

impl AuthConfig {
    pub fn new(edge_url: impl Into<String>, data_dir: impl Into<PathBuf>) -> Self {
        Self {
            edge_url: edge_url.into(),
            data_dir: data_dir.into(),
            workos_client_id: None,
            workos_api_base: "https://api.workos.com".into(),
            dev_user_id: "dev-user".into(),
            callback_port: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredSession {
    refresh_token: String,
    user: AuthUser,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    org_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workos_client_id: Option<String>,
}

struct AccessEntry {
    token: String,
    ttl: Duration,
    got_at: Instant,
    got_wall: std::time::SystemTime,
}

impl AccessEntry {
    fn fresh(token: String) -> Self {
        let ttl = jwt_claims(&token)
            .and_then(|c| match (c.exp, c.iat) {
                (Some(exp), Some(iat)) if exp > iat => {
                    Some(Duration::from_secs((exp - iat) as u64))
                }
                _ => None,
            })
            .unwrap_or(Duration::from_secs(240));
        Self {
            token,
            ttl,
            got_at: Instant::now(),
            got_wall: std::time::SystemTime::now(),
        }
    }

    fn with_ttl(token: String, ttl: Duration) -> Self {
        Self {
            token,
            ttl,
            got_at: Instant::now(),
            got_wall: std::time::SystemTime::now(),
        }
    }

    fn remaining(&self) -> Duration {
        let monotonic = self.got_at.elapsed();
        let wall = std::time::SystemTime::now()
            .duration_since(self.got_wall)
            .unwrap_or(Duration::ZERO);
        self.ttl.saturating_sub(monotonic.max(wall))
    }
}

struct AuthInner {
    config: AuthConfig,
    workos: Option<String>,
    loaded_workos_session: bool,
    http: reqwest::Client,
    state_tx: watch::Sender<AuthState>,
    token_tx: watch::Sender<u64>,
    stored: Mutex<Option<StoredSession>>,
    access: Mutex<Option<AccessEntry>>,
    sign_in: Mutex<SignInLifecycle>,
    refresh_gate: tokio::sync::Mutex<()>,
    refresh_flight: Mutex<Option<RefreshFlight>>,
    refresh_quiesced: std::sync::atomic::AtomicBool,
    refresh_retry: Mutex<RefreshRetry>,
    retry_tx: watch::Sender<u64>,
    loopback: tokio::sync::Mutex<Option<u16>>,
    runner: Option<Arc<crate::runner::RunnerIdentity>>,
    runner_rejected: std::sync::atomic::AtomicBool,
    step_up: Mutex<Option<(String, Instant)>>,
    step_up_states: Mutex<std::collections::HashSet<String>>,
    fresh_ticket: Mutex<Option<FreshTicketHook>>,
}

const STEP_UP_TTL: Duration = Duration::from_secs(10 * 60);
const FRESH_TICKET_WAIT: Duration = Duration::from_secs(8);

pub type FreshTicketHook =
    Arc<dyn Fn(String) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send + Sync>;

#[derive(Debug)]
pub enum DeleteAccountError {
    StepUpRequired,
    SignedOut,
    Offline(String),
    Refused { code: String, organization: Option<String> },
}

impl DeleteAccountError {
    pub fn code(&self) -> &str {
        match self {
            DeleteAccountError::StepUpRequired => "step_up_required",
            DeleteAccountError::SignedOut => "signed_out",
            DeleteAccountError::Offline(_) => "offline",
            DeleteAccountError::Refused { code, .. } => code,
        }
    }
}

impl std::fmt::Display for DeleteAccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DeleteAccountError::StepUpRequired => write!(f, "Sign in again to confirm it's you, then delete the account"),
            DeleteAccountError::SignedOut => write!(f, "Sign in first"),
            DeleteAccountError::Offline(why) => write!(f, "Zeron couldn't reach its server: {why}"),
            DeleteAccountError::Refused { code, organization } => match (code.as_str(), organization) {
                ("invalid", _) => write!(f, "That isn't this account's email address"),
                ("last_admin", Some(org)) => write!(f, "You're the only admin of {org}: make someone else an admin first"),
                ("last_admin", None) => write!(f, "You're the only admin of an organization others are in: make someone else an admin first"),
                ("busy", _) => write!(f, "Another change to your organizations is under way; try again in a moment"),
                _ => write!(f, "The account couldn't be deleted right now; try again later"),
            },
        }
    }
}

#[derive(Default)]
struct SignInLifecycle {
    generation: u64,
    pending: HashMap<String, Instant>,
}

#[derive(Clone)]
pub struct Auth {
    inner: Arc<AuthInner>,
}

impl Auth {
    pub fn new(config: AuthConfig) -> Self {
        let workos = config
            .workos_client_id
            .clone()
            .filter(|s| !s.trim().is_empty());
        let session_file = config.data_dir.join("session.json");
        let stored = workos.as_ref().and_then(|client| {
            let mut session: StoredSession = std::fs::read_to_string(&session_file)
                .ok()
                .and_then(|raw| serde_json::from_str(&raw).ok())?;
            session
                .workos_client_id
                .get_or_insert_with(|| client.clone());
            Some(session)
        });
        let initial = match (&workos, &stored) {
            (None, _) => AuthState::SignedIn {
                user: AuthUser {
                    id: config.dev_user_id.clone(),
                    email: config.dev_user_id.clone(),
                    name: None,
                },
                org_id: None,
            },
            (Some(_), Some(session)) => state_for(session.user.clone(), session.org_id.clone()),
            (Some(_), None) => AuthState::SignedOut,
        };
        let loaded_workos_session = workos.is_some() && stored.is_some();
        Self::assemble(config, workos, loaded_workos_session, stored, initial, None)
    }

    pub fn new_runner(config: AuthConfig, identity: Arc<crate::runner::RunnerIdentity>) -> Self {
        let initial = AuthState::SignedIn {
            user: AuthUser {
                id: identity.user_id().to_string(),
                email: String::new(),
                name: None,
            },
            org_id: Some(identity.org_id().to_string()),
        };
        Self::assemble(config, None, false, None, initial, Some(identity))
    }

    fn assemble(
        config: AuthConfig,
        workos: Option<String>,
        loaded_workos_session: bool,
        stored: Option<StoredSession>,
        initial: AuthState,
        runner: Option<Arc<crate::runner::RunnerIdentity>>,
    ) -> Self {
        let (state_tx, _) = watch::channel(initial);
        let (token_tx, _) = watch::channel(0);
        let (retry_tx, _) = watch::channel(0);
        let mut http = reqwest::Client::builder().timeout(HTTP_TIMEOUT);
        if runner.is_some() {
            http = http.connect_timeout(RUNNER_CONNECT_TIMEOUT);
        }
        let http = http.build().unwrap_or_else(|_| reqwest::Client::new());
        Self {
            inner: Arc::new(AuthInner {
                config,
                workos,
                loaded_workos_session,
                http,
                state_tx,
                token_tx,
                stored: Mutex::new(stored),
                access: Mutex::new(None),
                sign_in: Mutex::new(SignInLifecycle::default()),
                refresh_gate: tokio::sync::Mutex::new(()),
                refresh_flight: Mutex::new(None),
                refresh_quiesced: std::sync::atomic::AtomicBool::new(false),
                refresh_retry: Mutex::new(RefreshRetry::default()),
                retry_tx,
                loopback: tokio::sync::Mutex::new(None),
                runner,
                runner_rejected: std::sync::atomic::AtomicBool::new(false),
                step_up: Mutex::new(None),
                step_up_states: Mutex::new(std::collections::HashSet::new()),
                fresh_ticket: Mutex::new(None),
            }),
        }
    }

    pub fn is_runner(&self) -> bool {
        self.inner.runner.is_some()
    }

    pub fn runner_identity(&self) -> Option<Arc<crate::runner::RunnerIdentity>> {
        self.inner.runner.clone()
    }

    fn runner_rejected(&self) -> bool {
        self.inner
            .runner_rejected
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub async fn detect(mut config: AuthConfig) -> Self {
        if config.workos_client_id.is_some() {
            #[derive(Deserialize)]
            struct Health {
                auth: Option<String>,
            }
            let url = format!("{}/health", config.edge_url.trim_end_matches('/'));
            let probe = async {
                reqwest::Client::new()
                    .get(&url)
                    .timeout(Duration::from_secs(3))
                    .send()
                    .await
                    .ok()?
                    .json::<Health>()
                    .await
                    .ok()
            };
            if let Some(health) = probe.await
                && health.auth.as_deref() == Some("dev")
            {
                tracing::info!("auth: edge is in dev mode — using dev bearer");
                config.workos_client_id = None;
            }
        }
        Self::new(config)
    }

    pub fn edge_url(&self) -> &str {
        &self.inner.config.edge_url
    }

    pub fn workos_enabled(&self) -> bool {
        self.inner.workos.is_some()
    }

    pub fn foreign_session(&self) -> Option<String> {
        let stored = lock(&self.inner.stored);
        let theirs = stored.as_ref()?.workos_client_id.as_deref()?;
        let ours = self.inner.workos.as_deref()?;
        (ours != theirs).then(|| {
            format!(
                "{} was signed in through WorkOS client {theirs}, but this engine signs in \
                 through {ours} at {}; refusing to start so that session isn't signed out. \
                 Start Zeron with the ZERON_EDGE_URL and ZERON_WORKOS_CLIENT_ID it was signed \
                 in with, or give this edge a ZERON_DATA_DIR of its own.",
                self.session_file().display(),
                self.inner.config.edge_url,
            )
        })
    }

    pub fn refuse_foreign_session(&self) -> Result<(), EngineError> {
        match self.foreign_session() {
            Some(refusal) => {
                tracing::error!("auth: {refusal}");
                Err(EngineError::Other(refusal))
            }
            None => Ok(()),
        }
    }

    pub fn loaded_workos_session(&self) -> bool {
        self.inner.loaded_workos_session
    }

    pub fn keeps_chats_local(&self) -> bool {
        zeron_proto::keeps_chats_local(&self.inner.config.data_dir)
    }

    pub fn watch_state(&self) -> watch::Receiver<AuthState> {
        self.inner.state_tx.subscribe()
    }

    pub fn state(&self) -> AuthState {
        self.inner.state_tx.borrow().clone()
    }

    pub fn user_id(&self) -> Option<String> {
        if let Some(runner) = &self.inner.runner {
            return Some(runner.user_id().to_string());
        }
        if self.inner.workos.is_none() {
            let dev = &self.inner.config.dev_user_id;
            return Some(dev.split('@').next().unwrap_or(dev).to_string());
        }
        self.state().user().map(|u| u.id.clone())
    }

    pub async fn access_token(&self) -> Result<String, TokenError> {
        if self.inner.runner.is_some() {
            return self.runner_access_token().await;
        }
        if self.inner.workos.is_none() {
            return Ok(self.inner.config.dev_user_id.clone());
        }
        if let Some(entry) = &*lock(&self.inner.access)
            && entry.remaining() > TOKEN_SLACK
        {
            return Ok(entry.token.clone());
        }
        let result = self.refresh(None).await;
        let _session = lock(&self.inner.sign_in);
        if lock(&self.inner.stored).is_none() {
            return Err(TokenError::SignedOut);
        }
        if let Some(entry) = &*lock(&self.inner.access)
            && entry.remaining() > TOKEN_SLACK
        {
            return Ok(entry.token.clone());
        }
        result
            .map_err(|e| TokenError::TemporarilyUnavailable(e.to_string()))?
            .ok_or_else(|| {
                TokenError::TemporarilyUnavailable("session changed during refresh; retry".into())
            })
    }

    pub fn retry_refresh(&self) {
        let mut retry = lock(&self.inner.refresh_retry);
        retry.generation = retry.generation.wrapping_add(1);
        retry.failures = 0;
        retry.failure = None;
        self.inner.retry_tx.send_replace(retry.generation);
    }

    pub fn spawn_refresh_loop(&self) -> tokio::task::JoinHandle<()> {
        let auth = self.clone();
        tokio::spawn(async move {
            if auth.inner.workos.is_none() && auth.inner.runner.is_none() {
                return;
            }
            let mut state_rx = auth.watch_state();
            let mut wake = zeron_sync::wake::subscribe();
            let mut online = zeron_sync::wake::subscribe_online();
            let mut retry_rx = auth.inner.retry_tx.subscribe();
            loop {
                if !state_rx.borrow().is_signed_in() {
                    if state_rx.changed().await.is_err() {
                        return;
                    }
                    continue;
                }
                let remaining = lock(&auth.inner.access)
                    .as_ref()
                    .map(AccessEntry::remaining)
                    .unwrap_or(Duration::ZERO);
                let wait = remaining.saturating_sub(TOKEN_SLACK);
                if wait > Duration::ZERO {
                    let wait = wait.min(Duration::from_secs(60));
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => { continue; }
                        changed = state_rx.changed() => {
                            if changed.is_err() { return; }
                            continue;
                        }
                        _ = wake.recv() => {}
                    }
                }
                if auth.refresh(None).await.is_err() {
                    while online.try_recv().is_ok() {}
                    let wait = lock(&auth.inner.refresh_retry)
                        .failure
                        .as_ref()
                        .map(RefreshFailure::remaining)
                        .unwrap_or(Duration::ZERO);
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = wake.recv() => { auth.retry_refresh(); }
                        _ = online.recv() => { auth.retry_refresh(); }
                        _ = retry_rx.changed() => {}
                    }
                }
            }
        })
    }

    pub async fn start_sign_in(&self) -> Result<String, EngineError> {
        self.start_sign_in_with(SignInOptions::default()).await
    }

    pub async fn start_sign_in_with(&self, options: SignInOptions) -> Result<String, EngineError> {
        if self.inner.workos.is_none() {
            return Ok(String::new());
        }
        let port = self.ensure_loopback().await?;
        Ok(self.begin_sign_in(&format!("http://127.0.0.1:{port}/callback"), options))
    }

    pub async fn access_token_with_expiry(&self) -> Result<(String, Option<i64>), TokenError> {
        let token = self.access_token().await?;
        let expires_at = jwt_claims(&token).and_then(|claims| claims.exp);
        Ok((token, expires_at))
    }

    pub fn start_headless_sign_in(&self) -> String {
        if self.inner.workos.is_none() {
            return String::new();
        }
        let edge = self.inner.config.edge_url.trim_end_matches('/');
        self.begin_sign_in(
            &format!("{edge}/auth/cli/callback"),
            SignInOptions::default(),
        )
    }

    pub async fn complete_sign_in(&self, pasted: &str) -> Result<(), EngineError> {
        if self.inner.workos.is_none() {
            return Ok(());
        }
        let trimmed = pasted.trim();
        let (state, code) = trimmed.split_once('.').unwrap_or(("", ""));
        if state.is_empty() || code.is_empty() {
            return Err(EngineError::Other(
                "invalid or expired sign-in code — start sign-in again and paste the full code"
                    .into(),
            ));
        }
        let Some(generation) = self.take_pending(state) else {
            return Err(EngineError::Other(
                "invalid or expired sign-in code — start sign-in again and paste the full code"
                    .into(),
            ));
        };
        let result = self.exchange_code(code).await?;
        self.finish_exchange(state, result, generation).await
    }

    pub fn on_fresh_ticket(&self, hook: FreshTicketHook) {
        *lock(&self.inner.fresh_ticket) = Some(hook);
    }

    async fn run_fresh_ticket(&self, user_id: String) {
        let hook = lock(&self.inner.fresh_ticket).clone();
        if let Some(hook) = hook
            && tokio::time::timeout(FRESH_TICKET_WAIT, hook(user_id)).await.is_err()
        {
            tracing::warn!("auth: what a fresh sign-in runs took too long; signing in anyway");
        }
    }

    pub fn step_up(&self) -> Option<String> {
        let mut slot = lock(&self.inner.step_up);
        match slot.as_ref() {
            Some((ticket, until)) if Instant::now() < *until => Some(ticket.clone()),
            _ => {
                *slot = None;
                None
            }
        }
    }

    pub async fn start_step_up(&self) -> Result<String, EngineError> {
        if self.inner.workos.is_none() || self.user_id().is_none() {
            return Err(EngineError::Other("Sign in first".into()));
        }
        let port = self.ensure_loopback().await?;
        let url = self.begin_sign_in(
            &format!("http://127.0.0.1:{port}/callback"),
            SignInOptions { fresh: true, ..SignInOptions::default() },
        );
        if let Some(state) = url.split("&state=").nth(1).and_then(|rest| rest.split('&').next()) {
            lock(&self.inner.step_up_states).insert(state.to_owned());
        }
        Ok(url)
    }

    pub async fn delete_account(&self, confirm: &str) -> Result<(), DeleteAccountError> {
        if self.user_id().is_none() {
            return Err(DeleteAccountError::SignedOut);
        }
        let Some(ticket) = self.step_up() else {
            return Err(DeleteAccountError::StepUpRequired);
        };
        let res = self
            .authed_send(
                reqwest::Method::DELETE,
                "/auth/me",
                Some(serde_json::json!({ "confirm": confirm, "stepUp": ticket })),
            )
            .await
            .map_err(|e| DeleteAccountError::Offline(e.to_string()))?;
        let status = res.status().as_u16();
        if (200..300).contains(&status) {
            *lock(&self.inner.step_up) = None;
            let mut sign_in = lock(&self.inner.sign_in);
            self.clear_session(&mut sign_in);
            return Ok(());
        }
        let body: serde_json::Value = res.json().await.unwrap_or_default();
        match (status, body["error"].as_str().unwrap_or_default()) {
            (403, "step_up_required") => {
                *lock(&self.inner.step_up) = None;
                Err(DeleteAccountError::StepUpRequired)
            }
            (_, code) => Err(DeleteAccountError::Refused {
                code: match code {
                    "invalid" | "last_admin" | "busy" => code.to_owned(),
                    _ => "upstream".to_owned(),
                },
                organization: body["organization"].as_str().map(str::to_owned),
            }),
        }
    }

    async fn finish_exchange(&self, state: &str, result: SignInResult, generation: u64) -> Result<(), EngineError> {
        if lock(&self.inner.step_up_states).remove(state) {
            if self.user_id().as_deref() != Some(result.user.id.as_str()) {
                return Err(EngineError::Other("That was another account: sign in as the one using Zeron here".into()));
            }
            let fresh = result.step_up.is_some();
            self.keep_step_up(result.step_up);
            if fresh {
                self.run_fresh_ticket(result.user.id).await;
            }
            return Ok(());
        }
        let (user, org_id) = self.commit_sign_in(result, generation)?;
        self.run_fresh_ticket(user.id.clone()).await;
        self.announce_sign_in(user, org_id, generation)
    }

    fn keep_step_up(&self, step_up: Option<(String, Duration)>) {
        *lock(&self.inner.step_up) = step_up.map(|(ticket, ttl)| (ticket, Instant::now() + ttl.min(STEP_UP_TTL)));
    }

    pub fn sign_out(&self) {
        if self.is_runner() {
            tracing::info!("auth: sign-out ignored on a Cloud runner");
            return;
        }
        let mut sign_in = lock(&self.inner.sign_in);
        self.clear_session(&mut sign_in);
    }

    fn clear_session(&self, sign_in: &mut SignInLifecycle) {
        sign_in.generation = sign_in.generation.wrapping_add(1);
        sign_in.pending.clear();
        *lock(&self.inner.step_up) = None;
        lock(&self.inner.step_up_states).clear();
        *lock(&self.inner.stored) = None;
        *lock(&self.inner.access) = None;
        self.retry_refresh();
        self.persist::<&StoredSession>(None);
        self.inner.state_tx.send_replace(AuthState::SignedOut);
        self.inner
            .token_tx
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
    }

    pub async fn list_orgs(&self) -> Result<Vec<OrgMembership>, EngineError> {
        if self.inner.workos.is_none() {
            return Ok(Vec::new());
        }
        #[derive(Deserialize)]
        struct Orgs {
            #[serde(default)]
            orgs: Vec<OrgMembership>,
        }
        let body: Orgs = self
            .authed_json(reqwest::Method::GET, "/auth/orgs", None)
            .await?;
        Ok(body.orgs)
    }

    pub async fn create_org(&self, name: &str) -> Result<(), EngineError> {
        if self.inner.workos.is_none() {
            return Ok(());
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Created {
            organization_id: Option<String>,
        }
        let res = self
            .authed_send(
                reqwest::Method::POST,
                "/auth/orgs",
                Some(serde_json::json!({ "name": name })),
            )
            .await?;
        let conflict = res.status() == reqwest::StatusCode::CONFLICT;
        if !conflict && !res.status().is_success() {
            return Err(EngineError::Other(format!(
                "workspace request failed ({})",
                res.status().as_u16()
            )));
        }
        let created: Created = res.json().await.map_err(|e| {
            EngineError::Other(format!("malformed response: {}", describe_http_error(e)))
        })?;
        match created.organization_id {
            Some(organization_id) => self.select_org(&organization_id).await,
            None if conflict => Err(EngineError::Other(
                "your workspace is still being created — try again in a moment".into(),
            )),
            None => Err(EngineError::Other(
                "malformed response: missing organizationId".into(),
            )),
        }
    }

    pub async fn select_org(&self, organization_id: &str) -> Result<(), EngineError> {
        if self.inner.workos.is_none() {
            return Ok(());
        }
        let token = self.refresh(Some(organization_id)).await?;
        let scoped = token
            .as_deref()
            .and_then(jwt_claims)
            .and_then(|c| c.org_id)
            .is_some_and(|org| org == organization_id);
        if !scoped {
            return Err(EngineError::Other(
                "could not switch to that workspace — you may no longer be a member".into(),
            ));
        }
        Ok(())
    }

    fn begin_sign_in(&self, redirect_uri: &str, options: SignInOptions) -> String {
        let state = uuid::Uuid::new_v4().to_string();
        {
            let mut sign_in = lock(&self.inner.sign_in);
            let cutoff = Instant::now();
            sign_in
                .pending
                .retain(|_, at| cutoff.duration_since(*at) < SIGN_IN_TTL);
            sign_in.pending.insert(state.clone(), cutoff);
        }
        let client_id = self.inner.workos.clone().unwrap_or_default();
        format!(
            "{}/user_management/authorize?response_type=code&client_id={}&redirect_uri={}&provider=authkit&state={}{}",
            self.inner.config.workos_api_base.trim_end_matches('/'),
            url_encode(&client_id),
            url_encode(redirect_uri),
            state,
            options.query()
        )
    }

    fn take_pending(&self, state: &str) -> Option<u64> {
        let mut sign_in = lock(&self.inner.sign_in);
        let now = Instant::now();
        sign_in
            .pending
            .retain(|_, at| now.duration_since(*at) < SIGN_IN_TTL);
        sign_in.pending.remove(state)?;
        Some(sign_in.generation)
    }

    async fn exchange_code(&self, code: &str) -> Result<SignInResult, EngineError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct WireUser {
            id: String,
            email: String,
            #[serde(default)]
            first_name: Option<String>,
            #[serde(default)]
            last_name: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct StepUp {
            token: String,
            #[serde(default)]
            expires_at: i64,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Exchange {
            user: WireUser,
            access_token: String,
            refresh_token: String,
            #[serde(default)]
            step_up: Option<StepUp>,
        }
        let url = format!(
            "{}/auth/exchange",
            self.inner.config.edge_url.trim_end_matches('/')
        );
        let res = self
            .inner
            .http
            .post(&url)
            .json(&serde_json::json!({ "code": code }))
            .send()
            .await
            .map_err(|e| {
                EngineError::Other(format!(
                    "the edge is unreachable: {}",
                    describe_http_error(e)
                ))
            })?;
        if !res.status().is_success() {
            return Err(EngineError::Other(format!(
                "sign-in failed during token exchange ({}) — the code may have expired; start again",
                res.status().as_u16()
            )));
        }
        let body: Exchange = res.json().await.map_err(|e| {
            EngineError::Other(format!(
                "malformed exchange response: {}",
                describe_http_error(e)
            ))
        })?;
        let name = [body.user.first_name, body.user.last_name]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        Ok(SignInResult {
            user: AuthUser {
                id: body.user.id,
                email: body.user.email,
                name: (!name.is_empty()).then_some(name),
            },
            access_token: body.access_token,
            refresh_token: body.refresh_token,
            step_up: body.step_up.filter(|s| !s.token.is_empty()).map(|s| {
                let left_ms = s.expires_at - chrono::Utc::now().timestamp_millis();
                let ttl = if s.expires_at > 0 { Duration::from_millis(left_ms.max(0) as u64) } else { STEP_UP_TTL };
                (s.token, ttl)
            }),
        })
    }

    fn commit_sign_in(&self, result: SignInResult, generation: u64) -> Result<(AuthUser, Option<String>), EngineError> {
        let sign_in = lock(&self.inner.sign_in);
        if sign_in.generation != generation {
            return Err(EngineError::Other(
                "sign-in was canceled — start again from Zeron".into(),
            ));
        }
        let org_id = jwt_claims(&result.access_token).and_then(|c| c.org_id);
        self.keep_step_up(result.step_up.clone());
        *lock(&self.inner.access) = Some(AccessEntry::fresh(result.access_token));
        let session = StoredSession {
            refresh_token: result.refresh_token,
            user: result.user.clone(),
            org_id: org_id.clone(),
            workos_client_id: self.inner.workos.clone(),
        };
        self.persist(Some(&session));
        *lock(&self.inner.stored) = Some(session);
        self.retry_refresh();
        Ok((result.user, org_id))
    }

    fn announce_sign_in(&self, user: AuthUser, org_id: Option<String>, generation: u64) -> Result<(), EngineError> {
        let sign_in = lock(&self.inner.sign_in);
        if sign_in.generation != generation {
            return Err(EngineError::Other(
                "sign-in was canceled — start again from Zeron".into(),
            ));
        }
        tracing::info!(email = %user.email, org = org_id.as_deref().unwrap_or("<none>"),
            "auth: signed in");
        self.inner
            .state_tx
            .send_replace(state_for(user, org_id));
        self.inner
            .token_tx
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
        Ok(())
    }

    async fn refresh(&self, organization_id: Option<&str>) -> Result<Option<String>, EngineError> {
        if organization_id.is_some() {
            return self.refresh_serialized(organization_id).await;
        }
        let flight = {
            let mut active = lock(&self.inner.refresh_flight);
            if let Some(flight) = active.as_ref() {
                flight.clone()
            } else {
                let auth = self.clone();
                let task = tokio::spawn(async move {
                    let result = auth
                        .refresh_serialized(None)
                        .await
                        .map_err(|e| e.to_string());
                    *lock(&auth.inner.refresh_flight) = None;
                    result
                });
                let flight = async move {
                    task.await
                        .map_err(|e| format!("refresh task stopped: {e}"))?
                }
                .boxed()
                .shared();
                *active = Some(flight.clone());
                flight
            }
        };
        flight.await.map_err(EngineError::Other)
    }

    pub async fn quiesce_refresh(&self, limit: std::time::Duration) {
        let gate = tokio::time::timeout(limit, self.inner.refresh_gate.lock()).await;
        self.inner
            .refresh_quiesced
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if gate.is_err() {
            tracing::warn!("a token refresh was still running at shutdown");
        }
    }

    async fn refresh_serialized(
        &self,
        organization_id: Option<&str>,
    ) -> Result<Option<String>, EngineError> {
        let _gate = self.inner.refresh_gate.lock().await;
        if self
            .inner
            .refresh_quiesced
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Ok(None);
        }
        if organization_id.is_none()
            && let Some(entry) = &*lock(&self.inner.access)
            && entry.remaining() > TOKEN_SLACK
        {
            return Ok(Some(entry.token.clone()));
        }
        let generation = {
            let retry = lock(&self.inner.refresh_retry);
            if organization_id.is_none()
                && let Some(failure) = &retry.failure
                && !failure.remaining().is_zero()
            {
                return Err(EngineError::Other(failure.message.clone()));
            }
            retry.generation
        };
        let result = self.refresh_locked(organization_id).await;
        let mut retry = lock(&self.inner.refresh_retry);
        if retry.generation == generation {
            match &result {
                Err(err) if organization_id.is_none() => {
                    retry.failures = retry.failures.saturating_add(1);
                    let base = if self.inner.runner.is_some() {
                        RUNNER_RETRY_BASE
                    } else {
                        REFRESH_RETRY_BASE
                    };
                    let backoff = base.saturating_mul(1 << (retry.failures - 1).min(8));
                    let jitter =
                        Duration::from_millis(u64::from(uuid::Uuid::new_v4().as_bytes()[0]));
                    let delay = if self.runner_rejected() {
                        RUNNER_REJECTED_RETRY
                    } else {
                        (backoff + jitter).min(REFRESH_RETRY_CAP)
                    };
                    tracing::warn!(error = %err, retry_ms = delay.as_millis() as u64,
                        "auth: refresh failed; cooling down");
                    retry.failure = Some(RefreshFailure {
                        message: err.to_string(),
                        at: tokio::time::Instant::now(),
                        wall: std::time::SystemTime::now(),
                        delay,
                    });
                }
                Ok(_) => {
                    retry.failures = 0;
                    retry.failure = None;
                }
                Err(_) => {}
            }
        }
        result
    }

    async fn refresh_locked(
        &self,
        organization_id: Option<&str>,
    ) -> Result<Option<String>, EngineError> {
        if let Some(runner) = self.inner.runner.clone() {
            return self.refresh_runner_locked(&runner).await;
        }
        let (generation, refresh_token) = {
            let sign_in = lock(&self.inner.sign_in);
            let Some(refresh_token) = lock(&self.inner.stored)
                .as_ref()
                .map(|s| s.refresh_token.clone())
            else {
                return Ok(None);
            };
            (sign_in.generation, refresh_token)
        };
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct RefreshBody<'a> {
            refresh_token: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            organization_id: Option<&'a str>,
        }
        let url = format!(
            "{}/auth/refresh",
            self.inner.config.edge_url.trim_end_matches('/')
        );
        let res = self
            .inner
            .http
            .post(&url)
            .json(&RefreshBody {
                refresh_token: &refresh_token,
                organization_id,
            })
            .send()
            .await;
        let res = match res {
            Ok(res) => res,
            Err(err) => {
                return Err(EngineError::Other(format!(
                    "could not reach the edge during refresh: {}",
                    describe_http_error(err)
                )));
            }
        };
        let status = res.status().as_u16();
        if (400..500).contains(&status) && !matches!(status, 408 | 429) && organization_id.is_none()
        {
            let mut sign_in = lock(&self.inner.sign_in);
            if sign_in.generation != generation
                || lock(&self.inner.stored)
                    .as_ref()
                    .is_none_or(|s| s.refresh_token != refresh_token)
            {
                return Ok(None);
            }
            tracing::warn!(
                status,
                "auth: refresh rejected — session revoked; signing out"
            );
            self.clear_session(&mut sign_in);
            return Ok(None);
        }
        if !res.status().is_success() {
            return Err(EngineError::Other(format!("refresh failed ({status})")));
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Tokens {
            access_token: String,
            refresh_token: String,
        }
        let tokens: Tokens = res.json().await.map_err(|e| {
            EngineError::Other(format!(
                "malformed refresh response: {}",
                describe_http_error(e)
            ))
        })?;
        let sign_in = lock(&self.inner.sign_in);
        if sign_in.generation != generation
            || lock(&self.inner.stored)
                .as_ref()
                .is_none_or(|s| s.refresh_token != refresh_token)
        {
            return Ok(None);
        }
        let org_id = jwt_claims(&tokens.access_token).and_then(|c| c.org_id);
        let entry = AccessEntry::fresh(tokens.access_token.clone());
        tracing::info!(ttl_s = entry.ttl.as_secs(), "auth: access token refreshed");
        *lock(&self.inner.access) = Some(entry);
        let (user, org_changed) = {
            let mut stored = lock(&self.inner.stored);
            match stored.as_mut() {
                Some(session) => {
                    let changed = session.org_id != org_id;
                    session.refresh_token = tokens.refresh_token;
                    session.org_id = org_id.clone();
                    (session.user.clone(), changed)
                }
                None => return Ok(None),
            }
        };
        self.persist(lock(&self.inner.stored).as_ref());
        if org_changed {
            self.inner.state_tx.send_replace(state_for(user, org_id));
        }
        self.inner
            .token_tx
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
        Ok(Some(tokens.access_token))
    }

    async fn runner_access_token(&self) -> Result<String, TokenError> {
        let fresh = || {
            lock(&self.inner.access)
                .as_ref()
                .filter(|entry| entry.remaining() > TOKEN_SLACK)
                .map(|entry| entry.token.clone())
        };
        if let Some(token) = fresh() {
            return Ok(token);
        }
        let result = self.refresh(None).await;
        if let Some(token) = fresh() {
            return Ok(token);
        }
        match result {
            Ok(Some(token)) => Ok(token),
            _ if self.runner_rejected() => Err(TokenError::SignedOut),
            Ok(None) => Err(TokenError::TemporarilyUnavailable(
                "runner token unavailable".into(),
            )),
            Err(err) => Err(TokenError::TemporarilyUnavailable(err.to_string())),
        }
    }

    async fn refresh_runner_locked(
        &self,
        runner: &crate::runner::RunnerIdentity,
    ) -> Result<Option<String>, EngineError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct RunnerToken {
            access_token: String,
            #[serde(default)]
            expires_at: Option<i64>,
        }
        let url = format!("{}/runner/token", runner.edge_url());
        let mut attempt = 0;
        let res = loop {
            attempt += 1;
            let res = self
                .inner
                .http
                .post(&url)
                .json(&runner.token_request())
                .send()
                .await
                .map_err(|err| {
                    EngineError::Other(format!(
                        "could not reach the edge for a runner token: {}",
                        describe_http_error(err)
                    ))
                })?;
            let status = res.status().as_u16();
            if res.status().is_success() {
                crate::wake_trace::mark(crate::wake_trace::Stage::Token);
                break res;
            }
            let body = crate::runner::EdgeErrorBody::read(res).await;
            if body.error == "stale" && attempt == 1 {
                continue;
            }
            if (400..500).contains(&status) && !matches!(status, 408 | 429) && body.error != "stale"
            {
                if !self
                    .inner
                    .runner_rejected
                    .swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    tracing::error!(
                        status,
                        detail = %body.describe(),
                        device = %runner.device_id(),
                        "auth: the edge REJECTED this Cloud runner's key — the device was \
                         deleted or revoked; it stays offline until re-provisioned"
                    );
                }
                *lock(&self.inner.access) = None;
                return Err(EngineError::Other(format!(
                    "runner credentials rejected ({status}): {}",
                    body.describe()
                )));
            }
            return Err(EngineError::Other(format!(
                "runner token request failed ({status}): {}",
                body.describe()
            )));
        };
        let token: RunnerToken = res.json().await.map_err(|err| {
            EngineError::Other(format!(
                "malformed runner token response: {}",
                describe_http_error(err)
            ))
        })?;
        if self
            .inner
            .runner_rejected
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            tracing::info!("auth: runner credentials accepted again");
        }
        let jwt_ttl = jwt_claims(&token.access_token).and_then(|c| match (c.exp, c.iat) {
            (Some(exp), Some(iat)) if exp > iat => Some(Duration::from_secs((exp - iat) as u64)),
            _ => None,
        });
        let ttl = jwt_ttl.unwrap_or_else(|| {
            let remaining_ms = token
                .expires_at
                .map(|at| at - crate::now_ms())
                .unwrap_or(240_000);
            Duration::from_millis(remaining_ms.max(60_000) as u64)
        });
        tracing::info!(ttl_s = ttl.as_secs(), "auth: runner token refreshed");
        *lock(&self.inner.access) = Some(AccessEntry::with_ttl(token.access_token.clone(), ttl));
        self.inner
            .token_tx
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
        Ok(Some(token.access_token))
    }

    fn session_file(&self) -> PathBuf {
        self.inner.config.data_dir.join("session.json")
    }

    fn persist<S: std::borrow::Borrow<StoredSession>>(&self, session: Option<S>) {
        let path = self.session_file();
        let outcome = match session {
            Some(session) => serde_json::to_vec(session.borrow())
                .map_err(std::io::Error::other)
                .and_then(|bytes| write_private(&path, &bytes)),
            None => match std::fs::remove_file(&path) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
                _ => Ok(()),
            },
        };
        if let Err(err) = outcome {
            tracing::warn!(error = %err, "auth: failed to persist session");
        }
    }

    async fn authed_json<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T, EngineError> {
        let res = self.authed_send(method, path, body).await?;
        if !res.status().is_success() {
            return Err(EngineError::Other(format!(
                "workspace request failed ({})",
                res.status().as_u16()
            )));
        }
        res.json::<T>().await.map_err(|e| {
            EngineError::Other(format!("malformed response: {}", describe_http_error(e)))
        })
    }

    async fn authed_send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<reqwest::Response, EngineError> {
        let token = self.access_token().await?;
        let url = format!(
            "{}{}",
            self.inner.config.edge_url.trim_end_matches('/'),
            path
        );
        let mut req = self.inner.http.request(method, &url).bearer_auth(token);
        if let Some(body) = body {
            req = req.json(&body);
        }
        req.send().await.map_err(|e| {
            EngineError::Other(format!(
                "the edge is unreachable: {}",
                describe_http_error(e)
            ))
        })
    }

    async fn ensure_loopback(&self) -> Result<u16, EngineError> {
        let mut slot = self.inner.loopback.lock().await;
        if let Some(port) = *slot {
            return Ok(port);
        }
        let requested = self.inner.config.callback_port.unwrap_or(0);
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", requested))
            .await
            .map_err(|e| EngineError::Other(format!("sign-in callback bind failed: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| EngineError::Other(format!("sign-in callback addr: {e}")))?
            .port();
        *slot = Some(port);
        let weak = Arc::downgrade(&self.inner);
        tokio::spawn(loopback_loop(listener, weak));
        tracing::info!(port, "auth: sign-in callback listening");
        Ok(port)
    }
}

struct SignInResult {
    user: AuthUser,
    access_token: String,
    refresh_token: String,
    step_up: Option<(String, Duration)>,
}

fn state_for(user: AuthUser, org_id: Option<String>) -> AuthState {
    match org_id {
        Some(org_id) => AuthState::SignedIn {
            user,
            org_id: Some(org_id),
        },
        None => AuthState::NeedsOrganization { user },
    }
}

struct SessionBearer(Auth);

#[async_trait::async_trait]
impl zeron_rpc::TokenSource for SessionBearer {
    async fn token(&self) -> Result<String, TokenError> {
        self.0.access_token().await
    }
}

impl Auth {
    pub fn session_bearer(&self) -> Arc<dyn zeron_rpc::TokenSource> {
        Arc::new(SessionBearer(self.clone()))
    }
}

#[async_trait::async_trait]
impl zeron_rpc::TokenSource for Auth {
    async fn token(&self) -> Result<String, TokenError> {
        if self.inner.workos.is_some() && !self.state().is_signed_in() {
            return Err(TokenError::SignedOut);
        }
        self.access_token().await
    }

    fn subscribe(&self) -> Option<watch::Receiver<u64>> {
        Some(self.inner.token_tx.subscribe())
    }
}

async fn loopback_loop(listener: tokio::net::TcpListener, inner: Weak<AuthInner>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            break;
        };
        let Some(inner) = inner.upgrade() else { break };
        tokio::spawn(async move {
            if let Err(err) = handle_loopback_conn(stream, Auth { inner }).await {
                tracing::debug!(error = %err, "auth: callback connection failed");
            }
        });
    }
}

async fn handle_loopback_conn(
    mut stream: tokio::net::TcpStream,
    auth: Auth,
) -> Result<(), std::io::Error> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk))
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "header read"))??;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 16 * 1024 {
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let request_line = head.lines().next().unwrap_or_default();
    let target = request_line.split_whitespace().nth(1).unwrap_or("");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));

    let (status, body) = if path != "/callback" {
        ("404 Not Found", page("Not found."))
    } else {
        let params: HashMap<String, String> = query
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .map(|(k, v)| (k.to_string(), url_decode(v)))
            .collect();
        let code = params.get("code");
        let state = params.get("state");
        let invalid_callback = || {
            (
                "400 Bad Request",
                page("Invalid or expired sign-in link. Start again from Zeron."),
            )
        };
        match (code, state) {
            (Some(code), Some(state)) => match auth.take_pending(state) {
                Some(generation) => match auth.exchange_code(code).await {
                    Ok(result) => match auth.finish_exchange(state, result, generation).await {
                        Ok(()) => (
                            "200 OK",
                            page("Signed in. You can close this tab and return to Zeron."),
                        ),
                        Err(err) => {
                            tracing::info!(error = %err, "auth: discarded canceled callback exchange");
                            (
                                "409 Conflict",
                                page(
                                    "This sign-in was canceled. Start again from Zeron if you still want to enable sync.",
                                ),
                            )
                        }
                    },
                    Err(err) => {
                        tracing::warn!(error = %err, "auth: loopback code exchange failed");
                        (
                            "502 Bad Gateway",
                            page("Sign-in failed during token exchange — check the Zeron logs."),
                        )
                    }
                },
                None => invalid_callback(),
            },
            _ => invalid_callback(),
        }
    };
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await
}

fn page(message: &str) -> String {
    format!("<html><body style='font-family:sans-serif;padding:2rem'>{message}</body></html>")
}

#[derive(Debug, Default, Deserialize)]
struct JwtClaims {
    #[serde(default)]
    exp: Option<i64>,
    #[serde(default)]
    iat: Option<i64>,
    #[serde(default)]
    org_id: Option<String>,
}

fn jwt_claims(token: &str) -> Option<JwtClaims> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64url_decode(payload)?;
    serde_json::from_slice(&bytes).ok()
}

fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4 + 3);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn url_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        file.write_all(bytes)
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_dns_failure_is_shared_with_http_and_room_consumers() {
        use crate::http_error::test_support::FailingDns;
        use std::sync::atomic::Ordering;

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("session.json"),
            r#"{"refreshToken":"refresh-secret","user":{"id":"user_1","email":"u@example.com"},"orgId":"org_1"}"#,
        ).unwrap();
        let mut config = AuthConfig::new("https://edge.invalid", dir.path());
        config.workos_client_id = Some("client_test".into());
        let mut auth = Auth::new(config);
        let dns = Arc::new(FailingDns::default());
        Arc::get_mut(&mut auth.inner).unwrap().http = dns.client();

        let barrier = Arc::new(tokio::sync::Barrier::new(20));
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..20 {
            let auth = auth.clone();
            let barrier = barrier.clone();
            tasks.spawn(async move {
                barrier.wait().await;
                auth.access_token().await
            });
        }
        let mut failures = Vec::new();
        while let Some(result) = tasks.join_next().await {
            match result.unwrap() {
                Err(TokenError::TemporarilyUnavailable(reason)) => failures.push(reason),
                other => panic!("DNS failure misclassified: {other:?}"),
            }
        }
        let reason = &failures[0];
        assert!(reason.contains("injected DNS lookup failure"), "{reason}");
        assert!(!reason.contains("refresh-secret"));
        assert!(failures.iter().all(|failure| failure == reason));

        let edge = crate::EdgeConfig::new("https://edge.invalid", Arc::new(auth.clone()));
        assert!(matches!(
            edge.room_url("/registry/org_1/ws").url().await,
            Err(zeron_sync::SyncError::TemporarilyUnavailable(message)) if &message == reason
        ));
        assert!(matches!(
            auth.list_orgs().await,
            Err(EngineError::Token(TokenError::TemporarilyUnavailable(message))) if &message == reason
        ));
        assert_eq!(
            dns.calls.load(Ordering::SeqCst),
            1,
            "cooldown must cover all consumers"
        );
        assert!(auth.state().is_signed_in());
        assert!(dir.path().join("session.json").exists());
    }

    #[test]
    fn base64url_round_trips_jwt_payload() {
        let payload = br#"{"exp":100,"iat":40,"org_id":"org_1"}"#;
        let encoded = {
            const ALPHABET: &[u8] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
            let mut out = String::new();
            for chunk in payload.chunks(3) {
                let b = [
                    chunk[0],
                    *chunk.get(1).unwrap_or(&0),
                    *chunk.get(2).unwrap_or(&0),
                ];
                let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
                out.push(ALPHABET[(n >> 18) as usize & 63] as char);
                out.push(ALPHABET[(n >> 12) as usize & 63] as char);
                if chunk.len() > 1 {
                    out.push(ALPHABET[(n >> 6) as usize & 63] as char);
                }
                if chunk.len() > 2 {
                    out.push(ALPHABET[n as usize & 63] as char);
                }
            }
            out
        };
        assert_eq!(
            base64url_decode(&encoded).as_deref(),
            Some(payload.as_slice())
        );
        let token = format!("h.{encoded}.sig");
        let claims = jwt_claims(&token).expect("claims decode");
        assert_eq!(claims.exp, Some(100));
        assert_eq!(claims.iat, Some(40));
        assert_eq!(claims.org_id.as_deref(), Some("org_1"));
    }

    #[test]
    fn url_coding_round_trips() {
        let raw = "http://127.0.0.1:1234/callback?x=a b&y=%";
        assert_eq!(url_decode(&url_encode(raw)), raw);
        assert_eq!(url_encode("a b"), "a%20b");
    }

    #[test]
    fn auth_state_serializes_as_proto_shape() {
        let user = AuthUser {
            id: "u1".into(),
            email: "u@x".into(),
            name: None,
        };
        let signed_in = AuthState::SignedIn {
            user: user.clone(),
            org_id: Some("org_1".into()),
        };
        let value = serde_json::to_value(&signed_in).expect("json");
        assert_eq!(
            value,
            serde_json::json!({
                "state": "signedIn",
                "user": {"id": "u1", "email": "u@x", "name": null},
                "orgId": "org_1",
            })
        );
        let parsed: zeron_proto::AuthState = serde_json::from_value(value).expect("proto parse");
        assert!(matches!(parsed, zeron_proto::AuthState::SignedIn { .. }));
        assert_eq!(
            serde_json::to_value(AuthState::SignedOut).expect("json"),
            serde_json::json!({"state": "signedOut"})
        );
        assert_eq!(
            serde_json::to_value(AuthState::NeedsOrganization { user }).expect("json"),
            serde_json::json!({
                "state": "needsOrganization",
                "user": {"id": "u1", "email": "u@x", "name": null},
            })
        );
    }
}

#[async_trait::async_trait]
impl zeron_preview::signaling::TokenSource for Auth {
    async fn token(&self) -> anyhow::Result<String> {
        Ok(self.access_token().await?)
    }
}
