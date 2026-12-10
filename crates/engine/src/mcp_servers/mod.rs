pub mod gateway;
pub mod local_store;
pub mod oauth;
pub mod pool;
pub mod presets;
mod requests;
pub mod vault_client;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use futures::stream::BoxStream;
use serde_json::Value;
use tokio::sync::watch;

use zeron_proto::{
    CancelMcpAuthRequest, DeleteMcpServerRequest, DisconnectMcpAuthRequest, McpAuthKind, McpHttp,
    McpPreset, McpServer, McpServerStatus, McpServerView, McpServersSnapshot, McpStorage,
    McpTransport, PollMcpAuthRequest, SetMcpServerEnabledRequest, StartMcpAuthRequest,
    UpsertMcpServerRequest, WorkspaceScope,
};
use zeron_rpc::{RpcError, RpcReply, TokenSource, methods, parse_params};

use crate::auth::Auth;
use crate::doc_host::EdgeConfig;
use crate::profile::EngineProfile;

use self::gateway::McpGateway;
use self::local_store::{LocalMcpServer, LocalOAuthState, LocalStore};
use self::oauth::{OAuthCompletedTokens, OAuthFlowManager, StartFlowOptions};
use self::vault_client::{
    LaptopDeviceKey, VaultClient, VaultConnectionMaterial, VaultConnectionView,
    VaultDeviceSigner, VaultPutConnectionRequest, VaultUpdateConnectionRequest, strip_mcp_prefix,
};

const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const RESERVED_SERVER_ID: &str = "zeron";
const MAX_SERVER_ID_LEN: usize = 64;
const MAX_ACCOUNT_LABEL_LEN: usize = 40;
const MAX_AGENT_NAME_LEN: usize = 32;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::WATCH_MCP_SERVERS
            | methods::LIST_MCP_SERVERS
            | methods::LIST_MCP_SERVER_TOOLS
            | methods::UPSERT_MCP_SERVER
            | methods::SET_MCP_SERVER_ENABLED
            | methods::DELETE_MCP_SERVER
            | methods::START_MCP_AUTH
            | methods::POLL_MCP_AUTH
            | methods::CANCEL_MCP_AUTH
            | methods::DISCONNECT_MCP_AUTH
            | methods::REFRESH_MCP_SERVERS
            | methods::REQUEST_MCP_CHANGE
            | methods::GET_MCP_REQUEST
            | methods::RESOLVE_MCP_REQUEST
    )
}

#[derive(Clone)]
pub struct ResolvedUpstream {
    pub url: String,
    pub transport: McpTransport,
    pub headers: BTreeMap<String, String>,
    pub is_oauth: bool,
    pub generation: Option<i64>,
    pub config_revision: u64,
    pub vault_config_revision: Option<i64>,
}

impl std::fmt::Debug for ResolvedUpstream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedUpstream")
            .field("url_origin", &gateway::url_origin(&self.url))
            .field("transport", &self.transport)
            .field("header_keys", &self.headers.keys().collect::<Vec<_>>())
            .field("is_oauth", &self.is_oauth)
            .field("generation", &self.generation)
            .field("config_revision", &self.config_revision)
            .field("vault_config_revision", &self.vault_config_revision)
            .finish()
    }
}

#[derive(Clone, Default)]
struct OAuthClientOverride {
    client_id: Option<String>,
    client_secret: Option<String>,
    scopes: Vec<String>,
}

struct VaultState {
    client: Option<Arc<VaultClient>>,
    disabled: bool,
    connections: Vec<VaultConnectionView>,
    config_revisions: HashMap<String, u64>,
}

impl VaultState {
    fn config_revision(&self, short_id: &str) -> u64 {
        self.config_revisions.get(short_id).copied().unwrap_or(1)
    }

    fn bump_config_revision(&mut self, short_id: &str) -> u64 {
        let entry = self
            .config_revisions
            .entry(short_id.to_owned())
            .or_insert(1);
        *entry = entry.saturating_add(1);
        *entry
    }
}

const RUN_REFRESH_AGE: Duration = Duration::from_secs(30);
const RUN_REFRESH_WAIT: Duration = Duration::from_secs(3);

pub struct McpServers {
    scope: WorkspaceScope,
    org_id: String,
    user_id: String,
    device_id: String,
    data_dir: PathBuf,
    edge_url: Option<String>,
    local_store: LocalStore,
    presets: Vec<McpPreset>,
    oauth_flows: OAuthFlowManager,
    vault: Mutex<VaultState>,
    oauth_overrides: Mutex<HashMap<String, OAuthClientOverride>>,
    http: reqwest::Client,
    snapshot_tx: watch::Sender<McpServersSnapshot>,
    vault_listed_at: Mutex<Option<Instant>>,
    run_refresh: tokio::sync::Mutex<()>,
    vault_prefetch_backoff: Mutex<Option<Instant>>,
    vault_prefetch_failures: std::sync::atomic::AtomicU32,
    vault_grant_backoff: Mutex<HashMap<String, (u32, Instant)>>,
    requests: Mutex<Vec<zeron_proto::McpRequestView>>,
    answering: Mutex<std::collections::HashSet<String>>,
    windows: Arc<std::sync::atomic::AtomicUsize>,
    pool: std::sync::OnceLock<Arc<pool::McpClientPool>>,
    /// The engine's say on a run's connector calls (what its bot may use).
    action_gate: std::sync::OnceLock<Arc<dyn zeron_mcp::ActionGate>>,
}

/// The pool with the engine's gate before every call: a call the run's bot
/// may not make is refused, one that asks the person is held (its answer
/// what the agent reads).
struct GatedPool {
    servers: Arc<McpServers>,
}

impl zeron_mcp::ActionGate for McpServers {
    fn gate(
        &self,
        chat_id: &str,
        server: &str,
        tool: &str,
        arguments: &Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = zeron_mcp::Gate> + Send>> {
        match self.action_gate.get() {
            Some(gate) => gate.gate(chat_id, server, tool, arguments),
            None => Box::pin(async { zeron_mcp::Gate::Go }),
        }
    }

    fn governs(&self, chat_id: &str) -> bool {
        self.action_gate.get().is_some_and(|g| g.governs(chat_id))
    }

    fn withholds(&self, chat_id: &str, server_id: &str) -> bool {
        self.action_gate.get().is_some_and(|g| g.withholds(chat_id, server_id))
    }

    fn off(&self, chat_id: &str, server_id: &str, tool: &str, read_only: Option<bool>) -> bool {
        self.action_gate.get().is_some_and(|g| g.off(chat_id, server_id, tool, read_only))
    }

    fn tier(&self, chat_id: &str) -> u8 {
        self.action_gate.get().map_or(0, |g| g.tier(chat_id))
    }

    fn ceiling(
        &self,
        chat_id: &str,
        also: &[String],
    ) -> Option<(zeron_proto::SandboxLevel, zeron_proto::AccessMode)> {
        self.action_gate.get().and_then(|g| g.ceiling(chat_id, also))
    }

    fn offs(&self, chat_id: &str, tools: &[(String, String, Option<bool>)]) -> Vec<bool> {
        match self.action_gate.get() {
            Some(gate) => gate.offs(chat_id, tools),
            None => vec![false; tools.len()],
        }
    }
}

impl zeron_mcp::ExternalMcpPool for GatedPool {
    fn list_servers(&self) -> zeron_mcp::PoolFuture<Vec<zeron_mcp::PooledServerInfo>> {
        self.servers.pool().list_servers()
    }

    fn ready_server_names(&self) -> Vec<String> {
        self.servers.pool().ready_server_names()
    }

    fn list_tools(
        &self,
        scope: &zeron_mcp::pool::SessionScope,
        server: Option<String>,
        search: Option<String>,
        refresh: bool,
    ) -> zeron_mcp::PoolFuture<Result<Vec<zeron_mcp::PooledToolSummary>, String>> {
        use zeron_mcp::ActionGate as _;
        let (servers, scope) = (self.servers.clone(), scope.clone());
        Box::pin(async move {
            let pool = servers.pool();
            let tools = pool.list_tools(&scope, server, search, refresh).await?;
            // (A bot isn't offered a tool that is off for it.)
            let Some(chat) = scope.chat_id.as_deref().filter(|c| !c.is_empty() && servers.governs(c)) else {
                return Ok(tools);
            };
            // (Its turn is judged once for them all.)
            let ids: Vec<Option<String>> = tools
                .iter()
                .map(|t| pool.resolve_id(&t.server).ok())
                .collect();
            let asked: Vec<(String, String, Option<bool>)> = tools
                .iter()
                .zip(&ids)
                .filter_map(|(t, id)| Some((id.clone()?, t.name.clone(), t.read_only)))
                .collect();
            let mut off = servers.offs(chat, &asked).into_iter();
            Ok(tools
                .into_iter()
                .zip(ids)
                .filter(|(_, id)| id.is_some() && !off.next().unwrap_or(true))
                .map(|(t, _)| t)
                .collect())
        })
    }

    fn tool_schema(
        &self,
        scope: &zeron_mcp::pool::SessionScope,
        server: String,
        tool: String,
    ) -> zeron_mcp::PoolFuture<Result<zeron_mcp::PooledToolSchema, String>> {
        self.servers.pool().tool_schema(scope, server, tool)
    }

    fn call_tool(
        &self,
        scope: &zeron_mcp::pool::SessionScope,
        server: String,
        tool: String,
        arguments: Value,
    ) -> zeron_mcp::PoolFuture<Result<zeron_mcp::PooledCallResult, String>> {
        use zeron_mcp::ActionGate as _;
        let (servers, scope) = (self.servers.clone(), scope.clone());
        Box::pin(async move {
            if let Some(chat) = scope.chat_id.as_deref().filter(|c| !c.is_empty()) {
                match servers.gate(chat, &server, &tool, &arguments).await {
                    zeron_mcp::Gate::Go => {}
                    zeron_mcp::Gate::Refuse(why) => return Err(why),
                    zeron_mcp::Gate::Held(said) => {
                        return Ok(zeron_mcp::PooledCallResult {
                            content: vec![serde_json::json!({ "type": "text", "text": said })],
                            structured_content: None,
                            is_error: false,
                        });
                    }
                }
            }
            servers.pool().call_tool(&scope, server, tool, arguments).await
        })
    }
}

impl McpServers {
    pub fn new(
        profile: &EngineProfile,
        data_dir: &Path,
        device_id: impl Into<String>,
        edge: Option<&EdgeConfig>,
    ) -> Arc<Self> {
        let device_id = device_id.into();
        let http = build_http_client();
        let local_store = LocalStore::open(local_store::store_path_for(profile, data_dir));
        let presets = presets::default_presets();

        let vault_client = if profile.scope() != WorkspaceScope::Local
            && !crate::runner::is_cloud_platform()
            && let Some(edge) = edge
        {
            let signer = VaultDeviceSigner::Laptop(Arc::new(LaptopDeviceKey::new(
                data_dir,
                device_id.clone(),
            )));
            Some(Arc::new(VaultClient::new(
                edge.url.clone(),
                profile.org_id(),
                profile.user_id(),
                edge.token.clone(),
                signer,
                http.clone(),
            )))
        } else {
            None
        };

        let (snapshot_tx, _) = watch::channel(McpServersSnapshot::default());
        let manager = Arc::new(Self {
            scope: profile.scope(),
            org_id: profile.org_id().to_owned(),
            user_id: profile.user_id().to_owned(),
            device_id,
            data_dir: data_dir.to_path_buf(),
            edge_url: edge.map(|e| e.url.clone()),
            local_store,
            presets,
            oauth_flows: OAuthFlowManager::new(),
            vault: Mutex::new(VaultState {
                client: vault_client,
                disabled: false,
                connections: Vec::new(),
                config_revisions: HashMap::new(),
            }),
            oauth_overrides: Mutex::new(HashMap::new()),
            http,
            snapshot_tx,
            vault_listed_at: Mutex::new(None),
            run_refresh: tokio::sync::Mutex::new(()),
            vault_prefetch_backoff: Mutex::new(None),
            vault_prefetch_failures: std::sync::atomic::AtomicU32::new(0),
            vault_grant_backoff: Mutex::new(HashMap::new()),
            requests: Mutex::new(Vec::new()),
            answering: Mutex::default(),
            windows: Arc::default(),
            pool: std::sync::OnceLock::new(),
            action_gate: std::sync::OnceLock::new(),
        });

        manager.publish_snapshot();
        manager.spawn_background_refresh();
        manager
    }

    pub fn with_vault_client(
        profile: &EngineProfile,
        data_dir: &Path,
        device_id: impl Into<String>,
        vault_client: Option<Arc<VaultClient>>,
    ) -> Arc<Self> {
        let http = build_http_client();
        let local_store = LocalStore::open(local_store::store_path_for(profile, data_dir));
        let presets = presets::default_presets();
        let (snapshot_tx, _) = watch::channel(McpServersSnapshot::default());
        let manager = Arc::new(Self {
            scope: profile.scope(),
            org_id: profile.org_id().to_owned(),
            user_id: profile.user_id().to_owned(),
            device_id: device_id.into(),
            data_dir: data_dir.to_path_buf(),
            edge_url: None,
            local_store,
            presets,
            oauth_flows: OAuthFlowManager::new(),
            vault: Mutex::new(VaultState {
                client: vault_client,
                disabled: false,
                connections: Vec::new(),
                config_revisions: HashMap::new(),
            }),
            oauth_overrides: Mutex::new(HashMap::new()),
            http,
            snapshot_tx,
            vault_listed_at: Mutex::new(None),
            run_refresh: tokio::sync::Mutex::new(()),
            vault_prefetch_backoff: Mutex::new(None),
            vault_prefetch_failures: std::sync::atomic::AtomicU32::new(0),
            vault_grant_backoff: Mutex::new(HashMap::new()),
            requests: Mutex::new(Vec::new()),
            answering: Mutex::default(),
            windows: Arc::default(),
            pool: std::sync::OnceLock::new(),
            action_gate: std::sync::OnceLock::new(),
        });
        manager.publish_snapshot();
        manager
    }

    pub fn attach_auth(self: &Arc<Self>, auth: Auth) {
        if self.scope == WorkspaceScope::Local {
            return;
        }
        let edge_url = self
            .edge_url
            .clone()
            .unwrap_or_else(|| auth.edge_url().to_owned());
        if edge_url.trim().is_empty() {
            return;
        }

        let token_source: Arc<dyn TokenSource> = Arc::new(auth.clone());
        let mut should_refresh = false;
        {
            let mut state = lock(&self.vault);
            if let Some(identity) = auth.runner_identity() {
                let client = VaultClient::new(
                    edge_url,
                    identity.org_id().to_owned(),
                    identity.user_id().to_owned(),
                    token_source,
                    VaultDeviceSigner::Runner(identity),
                    self.http.clone(),
                );
                state.client = Some(Arc::new(client));
                state.disabled = false;
                should_refresh = true;
            } else if state.client.is_none() && !crate::runner::is_cloud_platform() {
                let signer = VaultDeviceSigner::Laptop(Arc::new(LaptopDeviceKey::new(
                    &self.data_dir,
                    self.device_id.clone(),
                )));
                let client = VaultClient::new(
                    edge_url,
                    self.org_id.clone(),
                    self.user_id.clone(),
                    token_source,
                    signer,
                    self.http.clone(),
                );
                state.client = Some(Arc::new(client));
                state.disabled = false;
                should_refresh = true;
            } else if state.client.is_some() {
                should_refresh = true;
            }
        }
        self.publish_snapshot();
        if should_refresh {
            self.spawn_background_refresh();
        }
    }

    pub fn gateway(self: &Arc<Self>) -> Arc<dyn zeron_mcp::http::ExternalMcpProxy> {
        Arc::new(McpGateway::new(self.clone()))
    }

    pub fn pool(self: &Arc<Self>) -> Arc<pool::McpClientPool> {
        self.pool
            .get_or_init(|| pool::McpClientPool::new(self))
            .clone()
    }

    /// The pool a run's calls go through: each call passes the engine's
    /// gate first ([`Self::set_action_gate`]).
    pub fn external_pool(self: &Arc<Self>) -> Arc<dyn zeron_mcp::ExternalMcpPool> {
        Arc::new(GatedPool { servers: self.clone() })
    }

    pub fn set_action_gate(&self, gate: Arc<dyn zeron_mcp::ActionGate>) {
        let _ = self.action_gate.set(gate);
    }

    pub(super) fn local_server(&self, id: &str) -> Option<LocalMcpServer> {
        self.local_store.get(id)
    }

    pub(crate) fn config_revision(&self, id: &str) -> Option<u64> {
        if let Some(local) = self.local_store.get(id) {
            return Some(local.config_revision);
        }
        let short_id = strip_mcp_prefix(id);
        let state = lock(&self.vault);
        state
            .connections
            .iter()
            .any(|c| strip_mcp_prefix(&c.id) == short_id)
            .then(|| state.config_revision(short_id))
    }

    fn invalidate_pool_server(&self, id: &str) {
        if let Some(pool) = self.pool.get() {
            pool.invalidate_server(id);
        }
    }

    pub fn watch_snapshot(&self) -> watch::Receiver<McpServersSnapshot> {
        self.snapshot_tx.subscribe()
    }

    pub fn snapshot(&self) -> McpServersSnapshot {
        self.build_snapshot()
    }

    pub fn shutdown(&self) {
        self.oauth_flows.shutdown();
        if let Some(pool) = self.pool.get() {
            pool.shutdown();
        }
    }

    fn vault_client(&self) -> Option<Arc<VaultClient>> {
        let state = lock(&self.vault);
        if state.disabled {
            None
        } else {
            state.client.clone()
        }
    }

    fn vault_client_raw(&self) -> Option<Arc<VaultClient>> {
        lock(&self.vault).client.clone()
    }

    fn spawn_background_refresh(self: &Arc<Self>) {
        if self.vault_client_raw().is_none() {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let me = self.clone();
        handle.spawn(async move {
            let _ = me.refresh().await;
        });
    }

    pub async fn refresh_for_run(&self) {
        if self.vault_client_raw().is_none() {
            return;
        }
        if lock(&self.vault_prefetch_backoff)
            .is_some_and(|until| Instant::now() < until)
        {
            return;
        }
        let fresh = |listed: Option<Instant>| listed.is_some_and(|at| at.elapsed() < RUN_REFRESH_AGE);
        let needs_list = !fresh(*lock(&self.vault_listed_at));
        let needs_prefetch = self.uncached_ready_vault_ids().is_some_and(|ids| !ids.is_empty());
        if !needs_list && !needs_prefetch {
            return;
        }
        let deadline = tokio::time::Instant::now() + RUN_REFRESH_WAIT;
        let Ok(_one) = tokio::time::timeout_at(deadline, self.run_refresh.lock()).await else {
            tracing::debug!("mcp: vault refresh already in flight; launching run with known servers");
            return;
        };
        if lock(&self.vault_prefetch_backoff)
            .is_some_and(|until| Instant::now() < until)
        {
            return;
        }
        let note_failure = || {
            let n = self
                .vault_prefetch_failures
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
                .saturating_add(1);
            let secs = match n {
                1 => 5,
                2 => 15,
                3 => 30,
                _ => 60,
            };
            *lock(&self.vault_prefetch_backoff) = Some(Instant::now() + Duration::from_secs(secs));
        };
        let note_success = || {
            self.vault_prefetch_failures
                .store(0, std::sync::atomic::Ordering::Release);
            *lock(&self.vault_prefetch_backoff) = None;
        };
        if !fresh(*lock(&self.vault_listed_at)) {
            match tokio::time::timeout_at(deadline, self.refresh_inner()).await {
                Ok(true) => note_success(),
                Ok(false) => {
                    note_failure();
                    return;
                }
                Err(_) => {
                    note_failure();
                    tracing::warn!("mcp: the vault's servers didn't list in time; the run takes those known");
                    return;
                }
            }
        }
        if let Some(vault) = self.vault_client()
            && let Some(ids) = self.uncached_ready_vault_ids()
            && !ids.is_empty()
        {
            let start_revs: HashMap<String, (u64, (u64, u64), Option<i64>)> = {
                let state = lock(&self.vault);
                ids.iter()
                    .map(|short| {
                        let (ep, cached_gen) = vault.failure_guard_snapshot(short);
                        (short.clone(), (state.config_revision(short), ep, cached_gen))
                    })
                    .collect()
            };
            match tokio::time::timeout_at(deadline, vault.grant_connections(&ids)).await {
                Ok(Ok(reply)) => {
                    note_success();
                    {
                        let mut backoff = lock(&self.vault_grant_backoff);
                        for grant in &reply.grants {
                            backoff.remove(strip_mcp_prefix(&grant.id));
                        }
                    }
                    for miss in reply.missing {
                        let short = strip_mcp_prefix(&miss.id);
                        let Some(&(rev, ep, _)) = start_revs.get(short) else {
                            continue;
                        };
                        if miss.error == "needs_reconnect" {
                            if let Some(committed_epoch) = miss.committed_failure_epoch {
                                self.mark_vault_reauth_required_if_current(
                                    &vault,
                                    short,
                                    rev,
                                    committed_epoch,
                                    miss.message,
                                );
                            }
                        } else {
                            let unchanged = {
                                let state = lock(&self.vault);
                                state.config_revision(short) == rev && vault.epoch_for(short) == ep
                            };
                            if !unchanged {
                                continue;
                            }
                            let mut backoff = lock(&self.vault_grant_backoff);
                            let entry = backoff
                                .entry(short.to_owned())
                                .or_insert((0, Instant::now()));
                            entry.0 = entry.0.saturating_add(1);
                            let secs = match entry.0 {
                                1 => 10,
                                2 => 30,
                                3 => 60,
                                _ => 180,
                            };
                            entry.1 = Instant::now() + Duration::from_secs(secs);
                        }
                    }
                }
                Ok(Err(err)) => {
                    note_failure();
                    tracing::debug!(error = %err, "mcp: batch grant prefetch failed; falling back to per-server grants");
                }
                Err(_) => {
                    note_failure();
                    tracing::debug!("mcp: batch grant prefetch timed out; falling back to per-server grants");
                }
            }
        }
    }

    fn uncached_ready_vault_ids(&self) -> Option<Vec<String>> {
        let state = lock(&self.vault);
        if state.disabled {
            return None;
        }
        let client = state.client.as_ref()?;
        let now = Instant::now();
        let backoff = lock(&self.vault_grant_backoff);
        let ready_ids: Vec<String> = state
            .connections
            .iter()
            .filter(|c| {
                c.enabled
                    && (c.status == "connected" || c.auth_kind == "none")
                    && (client.is_runner()
                        || device_authorized_for_vault_conn(
                            &c.authorized_devices,
                            client.device_id(),
                        ))
            })
            .map(|c| strip_mcp_prefix(&c.id).to_owned())
            .filter(|short| !backoff.get(short).is_some_and(|(_, until)| now < *until))
            .collect();
        if ready_ids.is_empty() {
            return Some(Vec::new());
        }
        Some(client.uncached_ids(ready_ids.iter().map(String::as_str)))
    }

    pub async fn refresh(&self) -> McpServersSnapshot {
        let _ = self.refresh_inner().await;
        self.publish_snapshot()
    }

    async fn refresh_inner(&self) -> bool {
        let Some(client) = self.vault_client_raw() else {
            return true;
        };
        match client.list_connections().await {
            Ok(view) => {
                let mut changed_ids: Vec<String> = Vec::new();
                {
                    let mut state = lock(&self.vault);
                    let old_map: HashMap<String, VaultConnectionView> = state
                        .connections
                        .iter()
                        .map(|c| (strip_mcp_prefix(&c.id).to_owned(), c.clone()))
                        .collect();
                    let new_map: HashMap<String, &VaultConnectionView> = view
                        .connections
                        .iter()
                        .map(|c| (strip_mcp_prefix(&c.id).to_owned(), c))
                        .collect();

                    if view.disabled && !state.disabled {
                        changed_ids.extend(old_map.keys().cloned());
                    } else {
                        for (id, old) in &old_map {
                            match new_map.get(id) {
                                None => changed_ids.push(id.clone()),
                                Some(new) => {
                                    let revision_changed =
                                        if old.config_revision > 0 || new.config_revision > 0 {
                                            old.config_revision != new.config_revision
                                        } else {
                                            new.auth_kind != "oauth"
                                                && old.generation != new.generation
                                        };
                                    let changed = old.url != new.url
                                        || old.transport != new.transport
                                        || old.enabled != new.enabled
                                        || old.auth_kind != new.auth_kind
                                        || old.account_label != new.account_label
                                        || old.status != new.status
                                        || !same_string_set(
                                            &old.authorized_devices,
                                            &new.authorized_devices,
                                        )
                                        || !same_string_set(&old.header_keys, &new.header_keys)
                                        || !same_string_set(&old.scopes, &new.scopes)
                                        || revision_changed;
                                    if changed {
                                        changed_ids.push(id.clone());
                                    }
                                }
                            }
                        }
                    }

                    state.disabled = view.disabled;
                    state.connections = view.connections;
                    for id in &changed_ids {
                        state.bump_config_revision(id);
                    }
                    *lock(&self.vault_listed_at) = Some(Instant::now());
                }
                for id in changed_ids {
                    lock(&self.vault_grant_backoff).remove(&id);
                    client.invalidate_grant(&id);
                    self.invalidate_pool_server(&id);
                }
                true
            }
            Err(err) => {
                tracing::debug!(
                    error = %err,
                    "mcp_servers: vault refresh failed; keeping cached/local view"
                );
                false
            }
        }
    }

    fn build_snapshot(&self) -> McpServersSnapshot {
        let (vault_available, vault_views) = {
            let state = lock(&self.vault);
            let available = state.client.is_some() && !state.disabled;
            let views: Vec<McpServerView> = if available {
                state
                    .connections
                    .iter()
                    .map(VaultConnectionView::to_mcp_server_view)
                    .collect()
            } else {
                Vec::new()
            };
            (available, views)
        };

        let mut seen = HashSet::new();
        let mut servers = Vec::new();
        for mut view in vault_views {
            if self.oauth_flows.is_authorizing(&view.id) {
                view.status = McpServerStatus::Authorizing;
            }
            if seen.insert(view.id.clone()) {
                servers.push(view);
            }
        }
        for mut view in self.local_store.list_views() {
            if self.oauth_flows.is_authorizing(&view.id) {
                view.status = McpServerStatus::Authorizing;
            }
            if seen.insert(view.id.clone()) {
                servers.push(view);
            }
        }

        servers.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| {
                    let label = |v: &McpServerView| v.account_label.clone().unwrap_or_default().to_lowercase();
                    label(a).cmp(&label(b))
                })
                .then_with(|| a.id.cmp(&b.id))
        });
        assign_agent_names(&mut servers);

        McpServersSnapshot {
            storage: if vault_available {
                McpStorage::Vault
            } else {
                McpStorage::Local
            },
            vault_available,
            presets: self.presets.clone(),
            servers,
            client_redirect_uri: oauth::preregistered_redirect_uri(),
            requests: lock(&self.requests).clone(),
        }
    }

    fn publish_snapshot(&self) -> McpServersSnapshot {
        let snapshot = self.build_snapshot();
        self.snapshot_tx.send_replace(snapshot.clone());
        snapshot
    }

    fn upsert_vault_cache(&self, view: VaultConnectionView) {
        let short_id = strip_mcp_prefix(&view.id).to_owned();
        let replaced = {
            let mut state = lock(&self.vault);
            state.disabled = false;
            if let Some(existing) = state
                .connections
                .iter_mut()
                .find(|c| strip_mcp_prefix(&c.id) == short_id)
            {
                *existing = view;
                state.bump_config_revision(&short_id);
                true
            } else {
                state.connections.push(view);
                false
            }
        };
        if replaced {
            self.invalidate_pool_server(&short_id);
        }
    }

    fn remove_vault_cache(&self, id: &str) {
        let short_id = strip_mcp_prefix(id).to_owned();
        let mut state = lock(&self.vault);
        state
            .connections
            .retain(|c| strip_mcp_prefix(&c.id) != short_id);
        state.bump_config_revision(&short_id);
    }

    fn get_vault_cached(&self, id: &str) -> Option<VaultConnectionView> {
        lock(&self.vault)
            .connections
            .iter()
            .find(|c| strip_mcp_prefix(&c.id) == id)
            .cloned()
    }

    fn mark_vault_reauth_required_if_current(
        &self,
        vault: &VaultClient,
        id: &str,
        expected_rev: u64,
        committed_failure_epoch: (u64, u64),
        message: String,
    ) -> bool {
        let mut updated = false;
        {
            let mut state = lock(&self.vault);
            if state.config_revision(id) != expected_rev {
                return false;
            }
            if !vault.is_failure_barrier_current(id, committed_failure_epoch) {
                return false;
            }
            if let Some(conn) = state
                .connections
                .iter_mut()
                .find(|c| strip_mcp_prefix(&c.id) == id)
            {
                conn.status = "reauth_required".into();
                conn.last_error = Some(message);
                updated = true;
            }
        }
        if updated {
            lock(&self.vault_grant_backoff).remove(id);
            self.publish_snapshot();
        }
        updated
    }

    pub async fn resolve_upstream(
        &self,
        server_id: &str,
        force_refresh: bool,
    ) -> Result<ResolvedUpstream, String> {
        self.resolve_upstream_with_generation(server_id, force_refresh, None)
            .await
    }

    pub async fn resolve_upstream_with_generation(
        &self,
        server_id: &str,
        force_refresh: bool,
        failed_generation: Option<i64>,
    ) -> Result<ResolvedUpstream, String> {
        if self.local_store.contains(server_id) {
            let result = self
                .local_store
                .resolve_upstream_with_generation(server_id, force_refresh, failed_generation, &self.http)
                .await;
            if result.is_err() {
                self.publish_snapshot();
            }
            let local = result?;
            return Ok(ResolvedUpstream {
                url: local.url,
                transport: local.transport,
                headers: local.headers,
                is_oauth: local.is_oauth,
                generation: local.generation,
                config_revision: local.config_revision,
                vault_config_revision: None,
            });
        }

        let Some(vault) = self.vault_client() else {
            return Err(format!("MCP server '{server_id}' not found"));
        };
        let short_id = strip_mcp_prefix(server_id);

        for attempt in 0..2 {
            let (start_config_rev, cached, start_epoch) = {
                let state = lock(&self.vault);
                let rev = state.config_revision(short_id);
                let conn = state
                    .connections
                    .iter()
                    .find(|c| strip_mcp_prefix(&c.id) == short_id)
                    .cloned();
                let (ep, _) = vault.failure_guard_snapshot(short_id);
                (rev, conn, ep)
            };
            if let Some(ref conn) = cached {
                if !conn.enabled {
                    return Err(format!("MCP server '{server_id}' is disabled"));
                }
                if !vault.is_runner()
                    && !device_authorized_for_vault_conn(&conn.authorized_devices, vault.device_id())
                {
                    vault.invalidate_grant(short_id);
                    return Err(format!(
                        "device is not authorized for MCP server '{server_id}'"
                    ));
                }
            }
            let is_oauth = cached
                .as_ref()
                .is_some_and(|c| c.auth_kind == "oauth");

            match vault
                .grant_connection_with_generation(short_id, force_refresh, failed_generation)
                .await
            {
                Ok(grant) => {
                    let (current_rev, current_conn, current_epoch) = {
                        let state = lock(&self.vault);
                        let rev = state.config_revision(short_id);
                        let conn = state
                            .connections
                            .iter()
                            .find(|c| strip_mcp_prefix(&c.id) == short_id)
                            .cloned();
                        let ep = vault.epoch_for(short_id);
                        (rev, conn, ep)
                    };
                    let still_authorized = current_conn.as_ref().is_none_or(|c| {
                        c.enabled
                            && (vault.is_runner()
                                || device_authorized_for_vault_conn(
                                    &c.authorized_devices,
                                    vault.device_id(),
                                ))
                    });
                    let config_rev_stale = current_conn.as_ref().is_some_and(|c| {
                        c.config_revision > 0
                            && grant.config_revision > 0
                            && grant.config_revision < c.config_revision
                    });
                    let generation_stale = current_conn
                        .as_ref()
                        .is_some_and(|c| c.generation > 0 && grant.generation < c.generation);
                    if config_rev_stale || generation_stale {
                        vault.invalidate_grant(short_id);
                    }
                    if current_rev != start_config_rev
                        || current_epoch != start_epoch
                        || !still_authorized
                        || config_rev_stale
                        || generation_stale
                    {
                        if attempt == 0 && still_authorized {
                            continue;
                        }
                        return Err(format!(
                            "MCP server '{server_id}' configuration or device authorization changed during credential lookup; retry"
                        ));
                    }
                    let transport = if grant.transport == "sse" {
                        McpTransport::Sse
                    } else {
                        McpTransport::Http
                    };
                    return Ok(ResolvedUpstream {
                        url: grant.url,
                        transport,
                        headers: grant.headers,
                        is_oauth,
                        generation: Some(grant.generation),
                        config_revision: current_rev,
                        vault_config_revision: (grant.config_revision > 0)
                            .then_some(grant.config_revision),
                    });
                }
                Err(err) => {
                    if err.is_needs_reconnect()
                        && let Some(committed_epoch) = err.committed_failure_epoch
                    {
                        self.mark_vault_reauth_required_if_current(
                            &vault,
                            short_id,
                            start_config_rev,
                            committed_epoch,
                            err.message.clone(),
                        );
                    }
                    return Err(err.message);
                }
            }
        }
        unreachable!("loop returns on resolve or retry exhaustion")
    }

    pub fn extra_mcp_servers(
        &self,
        endpoint: Option<&zeron_mcp::http::McpHttpServer>,
        origin: Option<&zeron_mcp::Origin>,
    ) -> (Vec<McpServer>, Vec<zeron_mcp::http::Grant>) {
        let chat = origin.and_then(|o| o.chat_id.as_deref());
        self.build_extra_mcp_servers(endpoint, origin, chat, true)
    }

    /// What [`Self::extra_mcp_servers`] hands `chat`'s run, without grants.
    pub fn extra_mcp_server_descriptors(
        &self,
        endpoint: Option<&zeron_mcp::http::McpHttpServer>,
        chat: Option<&str>,
    ) -> Vec<McpServer> {
        self.build_extra_mcp_servers(endpoint, None, chat, false).0
    }

    fn build_extra_mcp_servers(
        &self,
        endpoint: Option<&zeron_mcp::http::McpHttpServer>,
        origin: Option<&zeron_mcp::Origin>,
        chat: Option<&str>,
        mint_grants: bool,
    ) -> (Vec<McpServer>, Vec<zeron_mcp::http::Grant>) {
        let mut out = Vec::new();
        let mut grants = Vec::new();
        let mut seen = HashSet::new();
        seen.insert(RESERVED_SERVER_ID.to_owned());

        let proxy_cmd = crate::managed::mcp_executable()
            .and_then(|p| p.to_str().map(str::to_owned))
            .unwrap_or_default();
        let agent_names: HashMap<String, String> = self
            .build_snapshot()
            .servers
            .into_iter()
            .map(|v| (v.id, v.agent_name))
            .collect();
        let agent_name = |id: &str| -> String {
            agent_names
                .get(id)
                .filter(|n| !n.is_empty())
                .cloned()
                .unwrap_or_else(|| id.to_owned())
        };

        let withheld = |id: &str| {
            use zeron_mcp::ActionGate as _;
            chat.is_some_and(|chat| self.withholds(chat, id))
        };
        let make_gateway_server =
            |id: &str| -> Option<(McpServer, Option<zeron_mcp::http::Grant>)> {
                let ep = endpoint?;
                if mint_grants {
                    let orig = origin?;
                    match ep.grant_external_server(orig.clone(), id.to_owned()) {
                        Ok(grant) => {
                            let server = build_gateway_mcp_server(
                                &agent_name(id),
                                id,
                                ep,
                                grant.token(),
                                &proxy_cmd,
                            );
                            Some((server, Some(grant)))
                        }
                        Err(err) => {
                            tracing::warn!(
                                server = %id,
                                error = %err,
                                "mcp: could not mint scoped external gateway grant"
                            );
                            None
                        }
                    }
                } else {
                    Some((
                        build_gateway_mcp_server(&agent_name(id), id, ep, "", &proxy_cmd),
                        None,
                    ))
                }
            };

        let vault_views: Vec<McpServerView> = {
            let state = lock(&self.vault);
            if state.client.is_some() && !state.disabled {
                state
                    .connections
                    .iter()
                    .map(VaultConnectionView::to_mcp_server_view)
                    .collect()
            } else {
                Vec::new()
            }
        };

        for view in vault_views {
            if !view.enabled || !is_remote_ready(&view) {
                continue;
            }
            if !seen.insert(view.id.clone()) {
                continue;
            }
            if let Some((server, grant)) = make_gateway_server(&view.id) {
                out.push(server);
                if let Some(g) = grant {
                    grants.push(g);
                }
            }
        }

        for server in self.local_store.list_raw() {
            if !server.enabled {
                continue;
            }
            let view = server.to_view();
            match server.transport {
                McpTransport::Stdio => {
                    let Some(command) = server.command.filter(|c| !c.trim().is_empty()) else {
                        continue;
                    };
                    // A local program runs past every gate: a bot whose
                    // grants ask or refuse anything of it reaches it only
                    // through Zeron's pool, which judges each call.
                    if withheld(&server.id) {
                        continue;
                    }
                    if !seen.insert(server.id.clone()) {
                        continue;
                    }
                    out.push(McpServer {
                        name: agent_name(&server.id),
                        command,
                        args: server.args,
                        env: server.env,
                        http: None,
                    });
                }
                McpTransport::Http | McpTransport::Sse => {
                    if !is_remote_ready(&view) {
                        continue;
                    }
                    if !seen.insert(server.id.clone()) {
                        continue;
                    }
                    if let Some((srv, grant)) = make_gateway_server(&server.id) {
                        out.push(srv);
                        if let Some(g) = grant {
                            grants.push(g);
                        }
                    }
                }
            }
        }

        if mint_grants {
            let names: Vec<&str> = out.iter().map(|s| s.name.as_str()).collect();
            tracing::info!(
                servers = ?names,
                gateway = endpoint.is_some(),
                grants = grants.len(),
                "mcp: managed servers for a run"
            );
        }
        (out, grants)
    }

    pub async fn handle_rpc(
        self: &Arc<Self>,
        method: &str,
        params: Value,
    ) -> Result<RpcReply, RpcError> {
        match method {
            methods::WATCH_MCP_SERVERS => Ok(RpcReply::Stream(self.watch_stream(zeron_rpc::caller()))),
            methods::LIST_MCP_SERVERS => {
                let caller = zeron_rpc::caller();
                to_unary(&shown_to(&caller, self.snapshot()))
            }
            methods::REFRESH_MCP_SERVERS => {
                let caller = zeron_rpc::caller();
                let snap = self.refresh().await;
                to_unary(&shown_to(&caller, snap))
            }
            methods::LIST_MCP_SERVER_TOOLS => {
                #[derive(serde::Deserialize)]
                struct Params {
                    id: String,
                }
                let p: Params = parse_params(params)?;
                let pool = self.pool();
                let tools = zeron_mcp::ExternalMcpPool::list_tools(&*pool, &Default::default(), Some(format!("id:{}", p.id)), None, false)
                    .await
                    .map_err(RpcError::Failed)?;
                // (A tool's read-only hint is its server's own claim, not
                // checked: the app says so where it decides a default.)
                let tools: Vec<Value> = tools
                    .into_iter()
                    .map(|t| {
                        let mut v = serde_json::to_value(&t).unwrap_or_default();
                        if t.read_only.is_some() {
                            v["readOnlyFrom"] = serde_json::json!("server");
                        }
                        v
                    })
                    .collect();
                to_unary(&tools)
            }
            methods::UPSERT_MCP_SERVER => {
                let req: UpsertMcpServerRequest = parse_params(params)?;
                let snap = self
                    .upsert_server(req)
                    .await
                    .map_err(RpcError::Failed)?;
                to_unary(&snap)
            }
            methods::SET_MCP_SERVER_ENABLED => {
                let req: SetMcpServerEnabledRequest = parse_params(params)?;
                let snap = self
                    .set_server_enabled(&req.id, req.enabled)
                    .await
                    .map_err(RpcError::Failed)?;
                to_unary(&snap)
            }
            methods::DELETE_MCP_SERVER => {
                let req: DeleteMcpServerRequest = parse_params(params)?;
                let snap = self
                    .delete_server(&req.id)
                    .await
                    .map_err(RpcError::Failed)?;
                to_unary(&snap)
            }
            methods::REQUEST_MCP_CHANGE => {
                let req: zeron_proto::RequestMcpChangeParams = parse_params(params)?;
                let view = self.request_change(req).await.map_err(RpcError::Failed)?;
                to_unary(&view)
            }
            methods::GET_MCP_REQUEST => {
                let req: zeron_proto::McpRequestParams = parse_params(params)?;
                let view = self.get_request(&req.id).map_err(RpcError::Failed)?;
                to_unary(&view)
            }
            methods::RESOLVE_MCP_REQUEST => {
                let req: zeron_proto::McpRequestParams = parse_params(params)?;
                let view = self
                    .resolve_request(&req.id, req.approve)
                    .await
                    .map_err(RpcError::Failed)?;
                to_unary(&view)
            }
            methods::START_MCP_AUTH => {
                let req: StartMcpAuthRequest = parse_params(params)?;
                let resp = self
                    .start_auth(req)
                    .await
                    .map_err(RpcError::Failed)?;
                to_unary(&resp)
            }
            methods::POLL_MCP_AUTH => {
                let req: PollMcpAuthRequest = parse_params(params)?;
                let resp = self
                    .oauth_flows
                    .poll(&req.flow_id)
                    .map_err(RpcError::Failed)?;
                to_unary(&resp)
            }
            methods::CANCEL_MCP_AUTH => {
                let req: CancelMcpAuthRequest = parse_params(params)?;
                let cancelled = self.oauth_flows.cancel(&req.flow_id);
                if cancelled {
                    self.publish_snapshot();
                }
                Ok(RpcReply::Value(serde_json::json!({ "cancelled": cancelled })))
            }
            methods::DISCONNECT_MCP_AUTH => {
                let req: DisconnectMcpAuthRequest = parse_params(params)?;
                let snap = self
                    .disconnect_auth(&req.id)
                    .await
                    .map_err(RpcError::Failed)?;
                to_unary(&snap)
            }
            _ => Err(RpcError::UnknownMethod(method.to_owned())),
        }
    }

    fn watch_stream(&self, caller: zeron_rpc::Caller) -> BoxStream<'static, Value> {
        let rx = self.snapshot_tx.subscribe();
        let window = caller.is_local().then(|| Window::open(&self.windows));
        Box::pin(futures::stream::unfold(
            (rx, true, caller, window),
            |(mut rx, first, caller, window)| async move {
                if !first {
                    rx.changed().await.ok()?;
                }
                let snapshot = rx.borrow_and_update().clone();
                let val = serde_json::to_value(shown_to(&caller, snapshot)).ok()?;
                Some((val, (rx, false, caller, window)))
            },
        ))
    }

    pub async fn upsert_server(
        &self,
        req: UpsertMcpServerRequest,
    ) -> Result<McpServersSnapshot, String> {
        let name = req.name.trim().to_owned();
        if name.is_empty() {
            return Err("server name must not be empty".into());
        }

        let id = self.resolve_server_id(&req, &name)?;
        let label = requested_account_label(&req)?;

        match req.transport {
            McpTransport::Stdio => {
                let cmd = req
                    .command
                    .as_deref()
                    .map(str::trim)
                    .filter(|c| !c.is_empty())
                    .ok_or_else(|| "stdio MCP server requires a non-empty command".to_owned())?
                    .to_owned();

                let existing = self.local_store.get(&id);
                let enabled = req
                    .enabled
                    .unwrap_or_else(|| existing.as_ref().map_or(true, |e| e.enabled));
                let env = if !req.env.is_empty() {
                    req.env
                } else {
                    existing.map(|e| e.env).unwrap_or_default()
                };

                let record = LocalMcpServer {
                    id: id.clone(),
                    name,
                    preset: req.preset.filter(|p| !p.trim().is_empty()),
                    transport: McpTransport::Stdio,
                    url: None,
                    command: Some(cmd),
                    args: req.args,
                    env,
                    auth_kind: McpAuthKind::None,
                    bearer_token: None,
                    headers: BTreeMap::new(),
                    oauth: None,
                    oauth_client_id: None,
                    oauth_client_secret: None,
                    oauth_scopes: Vec::new(),
                    enabled,
                    account_label: match label {
                        Some(set) => set,
                        None => self.local_store.get(&id).and_then(|e| e.account_label),
                    },
                    last_error: None,
                    reauth_required: false,
                    oauth_generation: 0,
                    config_revision: 0,
                    updated_at: 0,
                };
                self.local_store.upsert(record)?;
                self.invalidate_pool_server(&id);
                return Ok(self.publish_snapshot());
            }
            McpTransport::Http | McpTransport::Sse => {
                let raw_url = req
                    .url
                    .as_deref()
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .ok_or_else(|| "remote MCP server requires a URL".to_owned())?
                    .to_owned();
                let parsed_url = reqwest::Url::parse(&raw_url)
                    .map_err(|e| format!("invalid MCP server URL '{raw_url}': {e}"))?;
                let scheme = parsed_url.scheme();
                if scheme != "https" && scheme != "http" {
                    return Err("MCP server URL must use http:// or https://".into());
                }

                let was = self
                    .get_vault_cached(&id)
                    .map(|c| c.url)
                    .or_else(|| self.local_store.get(&id).and_then(|s| s.url));
                if was.is_some_and(|was| gateway::url_origin(&was) != gateway::url_origin(&raw_url)) {
                    self.oauth_flows.cancel_for_server(&id);
                    lock(&self.oauth_overrides).remove(&id);
                }

                let vault = if !req.local_only && scheme == "https" {
                    self.vault_client()
                } else {
                    None
                };

                if let Some(vault) = vault {
                    self.upsert_vault_server(&vault, &id, name, &raw_url, req)
                        .await?;
                    let _ = self.local_store.delete(&id);
                    self.invalidate_pool_server(&id);
                    return Ok(self.publish_snapshot());
                }

                self.upsert_local_remote_server(&id, name, &raw_url, req)?;
                if let Some(vault) = self.vault_client()
                    && self.get_vault_cached(&id).is_some()
                {
                    let _ = vault.delete_connection(&id).await;
                    self.remove_vault_cache(&id);
                }
                self.invalidate_pool_server(&id);
                Ok(self.publish_snapshot())
            }
        }
    }

    async fn upsert_vault_server(
        &self,
        vault: &VaultClient,
        id: &str,
        name: String,
        url: &str,
        req: UpsertMcpServerRequest,
    ) -> Result<(), String> {
        let label = requested_account_label(&req)?;
        let transport_str = match req.transport {
            McpTransport::Sse => "sse",
            _ => "http",
        };
        let target_vault_auth_kind = match req.auth_kind {
            McpAuthKind::None => "none",
            McpAuthKind::OAuth => "oauth",
            McpAuthKind::Bearer | McpAuthKind::Headers => "headers",
        };

        if req.auth_kind == McpAuthKind::OAuth {
            let has_override = req.oauth_client_id.as_deref().is_some_and(|s| !s.trim().is_empty())
                || req.oauth_client_secret.as_deref().is_some_and(|s| !s.is_empty())
                || !req.oauth_scopes.is_empty();
            if has_override {
                lock(&self.oauth_overrides).insert(
                    id.to_owned(),
                    OAuthClientOverride {
                        client_id: req.oauth_client_id.clone().filter(|s| !s.trim().is_empty()),
                        client_secret: req.oauth_client_secret.clone().filter(|s| !s.is_empty()),
                        scopes: req.oauth_scopes.clone(),
                    },
                );
            }
        } else {
            lock(&self.oauth_overrides).remove(id);
        }

        let new_material = build_vault_static_material(&req)?;

        if let Some(existing) = self.get_vault_cached(id)
            && existing.auth_kind == target_vault_auth_kind
            && new_material.is_none()
        {
            let patch = VaultUpdateConnectionRequest {
                name: Some(name),
                url: Some(url.to_owned()),
                transport: Some(transport_str.to_owned()),
                enabled: req.enabled,
                authorized_devices: None,
                account_label: label,
            };
            let updated = vault
                .update_connection(id, &patch)
                .await
                .map_err(|e| e.message)?;
            self.upsert_vault_cache(updated);
            return Ok(());
        }

        let existing = self.get_vault_cached(id);
        let enabled = req
            .enabled
            .or_else(|| existing.as_ref().map(|e| e.enabled))
            .unwrap_or(true);
        let authorized_devices = existing
            .as_ref()
            .map(|e| e.authorized_devices.clone())
            .filter(|d| !d.is_empty());
        let scopes = if !req.oauth_scopes.is_empty() {
            Some(req.oauth_scopes.clone())
        } else {
            existing.as_ref().map(|e| e.scopes.clone()).filter(|s| !s.is_empty())
        };

        let put_req = VaultPutConnectionRequest {
            name,
            preset: req
                .preset
                .filter(|p| !p.trim().is_empty())
                .or_else(|| existing.as_ref().and_then(|e| e.preset.clone())),
            url: url.to_owned(),
            transport: Some(transport_str.to_owned()),
            enabled: Some(enabled),
            auth_kind: target_vault_auth_kind.to_owned(),
            material: new_material,
            authorized_devices,
            scopes,
            account_label: match label {
                Some(set) => set,
                None => existing.and_then(|e| e.account_label),
            },
        };
        let created = vault
            .put_connection(id, &put_req)
            .await
            .map_err(|e| e.message)?;
        self.upsert_vault_cache(created);
        Ok(())
    }

    fn upsert_local_remote_server(
        &self,
        id: &str,
        name: String,
        url: &str,
        req: UpsertMcpServerRequest,
    ) -> Result<(), String> {
        let label = requested_account_label(&req)?;
        let existing = self.local_store.get(id);
        let same_place = existing.as_ref().is_some_and(|e| {
            let origin = e.url.as_deref().and_then(gateway::url_origin);
            origin.is_some() && origin == gateway::url_origin(url)
        });
        let same_auth = same_place
            && existing
                .as_ref()
                .is_some_and(|e| e.auth_kind == req.auth_kind);
        let enabled = req
            .enabled
            .unwrap_or_else(|| existing.as_ref().map_or(true, |e| e.enabled));

        let bearer_token = match req.auth_kind {
            McpAuthKind::Bearer => req
                .bearer_token
                .filter(|t| !t.trim().is_empty())
                .or_else(|| {
                    if same_auth {
                        existing.as_ref().and_then(|e| e.bearer_token.clone())
                    } else {
                        None
                    }
                }),
            _ => None,
        };

        let headers = match req.auth_kind {
            McpAuthKind::Headers | McpAuthKind::Bearer => {
                if !req.headers.is_empty() {
                    req.headers
                } else if same_auth {
                    existing
                        .as_ref()
                        .map(|e| e.headers.clone())
                        .unwrap_or_default()
                } else {
                    BTreeMap::new()
                }
            }
            _ => BTreeMap::new(),
        };

        let oauth = if req.auth_kind == McpAuthKind::OAuth && same_auth {
            existing.as_ref().and_then(|e| e.oauth.clone())
        } else {
            None
        };
        let oauth_client_id = if req.auth_kind == McpAuthKind::OAuth {
            req.oauth_client_id
                .filter(|s| !s.trim().is_empty())
                .or_else(|| existing.as_ref().filter(|_| same_place).and_then(|e| e.oauth_client_id.clone()))
        } else {
            None
        };
        let oauth_client_secret = if req.auth_kind == McpAuthKind::OAuth {
            req.oauth_client_secret
                .filter(|s| !s.is_empty())
                .or_else(|| existing.as_ref().filter(|_| same_place).and_then(|e| e.oauth_client_secret.clone()))
        } else {
            None
        };
        let oauth_scopes = if req.auth_kind == McpAuthKind::OAuth {
            if !req.oauth_scopes.is_empty() {
                req.oauth_scopes
            } else {
                existing
                    .as_ref()
                    .map(|e| e.oauth_scopes.clone())
                    .unwrap_or_default()
            }
        } else {
            Vec::new()
        };

        let record = LocalMcpServer {
            id: id.to_owned(),
            name,
            preset: req
                .preset
                .filter(|p| !p.trim().is_empty())
                .or_else(|| existing.as_ref().and_then(|e| e.preset.clone())),
            transport: req.transport,
            url: Some(url.to_owned()),
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            auth_kind: req.auth_kind,
            bearer_token,
            headers,
            oauth,
            oauth_client_id,
            oauth_client_secret,
            oauth_scopes,
            enabled,
            account_label: match label {
                Some(set) => set,
                None => existing.as_ref().and_then(|e| e.account_label.clone()),
            },
            last_error: if same_auth {
                existing.as_ref().and_then(|e| e.last_error.clone())
            } else {
                None
            },
            reauth_required: if same_auth {
                existing.as_ref().is_some_and(|e| e.reauth_required)
            } else {
                false
            },
            oauth_generation: if same_auth {
                existing.as_ref().map_or(0, |e| e.oauth_generation)
            } else {
                0
            },
            config_revision: 0,
            updated_at: 0,
        };
        self.local_store.upsert(record)?;
        Ok(())
    }

    fn resolve_server_id(&self, req: &UpsertMcpServerRequest, name: &str) -> Result<String, String> {
        if let Some(raw_id) = req.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let id = strip_mcp_prefix(raw_id);
            validate_server_id(id)?;
            return Ok(id.to_owned());
        }

        let seed = req
            .preset
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(name);
        let base = slugify_id(seed);
        let base = if base.is_empty() || base == RESERVED_SERVER_ID {
            "mcp-server".to_owned()
        } else {
            base
        };

        let existing_ids: HashSet<String> = self
            .snapshot()
            .servers
            .into_iter()
            .map(|s| s.id)
            .collect();
        if !existing_ids.contains(&base) {
            return Ok(base);
        }
        for n in 2..=999 {
            let suffix = format!("-{n}");
            let prefix_len = MAX_SERVER_ID_LEN.saturating_sub(suffix.len());
            let candidate = format!("{}{}", &base[..base.len().min(prefix_len)], suffix);
            if !existing_ids.contains(&candidate) {
                return Ok(candidate);
            }
        }
        Err("could not allocate a unique MCP server id".into())
    }

    pub async fn set_server_enabled(
        &self,
        id: &str,
        enabled: bool,
    ) -> Result<McpServersSnapshot, String> {
        let id = strip_mcp_prefix(id.trim());
        if self.local_store.contains(id) {
            self.local_store.set_enabled(id, enabled)?;
            self.invalidate_pool_server(id);
            return Ok(self.publish_snapshot());
        }
        if let Some(vault) = self.vault_client() {
            let patch = VaultUpdateConnectionRequest {
                enabled: Some(enabled),
                ..Default::default()
            };
            let updated = vault
                .update_connection(id, &patch)
                .await
                .map_err(|e| e.message)?;
            self.upsert_vault_cache(updated);
            self.invalidate_pool_server(id);
            return Ok(self.publish_snapshot());
        }
        Err(format!("MCP server '{id}' not found"))
    }

    pub async fn delete_server(&self, id: &str) -> Result<McpServersSnapshot, String> {
        let id = strip_mcp_prefix(id.trim());
        self.oauth_flows.cancel_for_server(id);
        lock(&self.oauth_overrides).remove(id);

        let mut removed = self.local_store.delete(id)?;
        if let Some(vault) = self.vault_client()
            && (!removed || self.get_vault_cached(id).is_some())
        {
            match vault.delete_connection(id).await {
                Ok(deleted) => {
                    removed |= deleted;
                    self.remove_vault_cache(id);
                }
                Err(err) => {
                    if !removed {
                        return Err(err.message);
                    }
                }
            }
        }
        if !removed {
            return Err(format!("MCP server '{id}' not found"));
        }
        self.invalidate_pool_server(id);
        Ok(self.publish_snapshot())
    }

    pub async fn disconnect_auth(&self, id: &str) -> Result<McpServersSnapshot, String> {
        let id = strip_mcp_prefix(id.trim());
        self.oauth_flows.cancel_for_server(id);

        if self.local_store.contains(id) {
            self.local_store.disconnect_auth(id)?;
            self.invalidate_pool_server(id);
            return Ok(self.publish_snapshot());
        }
        if let Some(vault) = self.vault_client() {
            let updated = vault.disconnect_auth(id).await.map_err(|e| e.message)?;
            self.upsert_vault_cache(updated);
            self.invalidate_pool_server(id);
            return Ok(self.publish_snapshot());
        }
        Err(format!("MCP server '{id}' not found"))
    }

    pub async fn start_auth(
        self: &Arc<Self>,
        req: StartMcpAuthRequest,
    ) -> Result<zeron_proto::StartMcpAuthResponse, String> {
        let id = strip_mcp_prefix(req.id.trim()).to_owned();
        let (is_vault, server_name, server_url, stored_client_id, stored_client_secret, stored_scopes) =
            if let Some(local) = self.local_store.get(&id) {
                if local.transport == McpTransport::Stdio {
                    return Err(format!("MCP server '{id}' uses stdio and does not support OAuth"));
                }
                let url = local
                    .url
                    .filter(|u| !u.trim().is_empty())
                    .ok_or_else(|| format!("MCP server '{id}' has no URL"))?;
                (
                    false,
                    local.name,
                    url,
                    local.oauth_client_id,
                    local.oauth_client_secret,
                    local.oauth_scopes,
                )
            } else if let Some(vault_conn) = self.get_vault_cached(&id) {
                let overrides = lock(&self.oauth_overrides).get(&id).cloned().unwrap_or_default();
                let scopes = if !overrides.scopes.is_empty() {
                    overrides.scopes
                } else {
                    vault_conn.scopes
                };
                (
                    true,
                    vault_conn.name,
                    vault_conn.url,
                    overrides.client_id,
                    overrides.client_secret,
                    scopes,
                )
            } else {
                return Err(format!("MCP server '{id}' not found"));
            };

        let client_id = req
            .client_id
            .filter(|s| !s.trim().is_empty())
            .or(stored_client_id);
        let client_secret = req
            .client_secret
            .filter(|s| !s.is_empty())
            .or(stored_client_secret);
        let scopes = if !req.scopes.is_empty() {
            req.scopes
        } else {
            stored_scopes
        };

        let me_complete = self.clone();
        let complete_id = id.clone();
        let on_complete: oauth::OnOAuthComplete = Arc::new(move |tokens: OAuthCompletedTokens| {
            let me = me_complete.clone();
            let server_id = complete_id.clone();
            Box::pin(async move { me.persist_oauth_completion(&server_id, is_vault, tokens).await })
        });

        let me_change = self.clone();
        let on_change: oauth::OnFlowChange = Arc::new(move || {
            me_change.publish_snapshot();
        });

        let resp = self
            .oauth_flows
            .start_flow(
                self.http.clone(),
                StartFlowOptions {
                    server_id: id,
                    server_name,
                    server_url,
                    client_id,
                    client_secret,
                    scopes,
                },
                on_complete,
                on_change,
            )
            .await?;

        self.publish_snapshot();
        Ok(resp)
    }

    async fn persist_oauth_completion(
        &self,
        server_id: &str,
        is_vault: bool,
        tokens: OAuthCompletedTokens,
    ) -> Result<(), String> {
        if is_vault {
            let vault = self
                .vault_client()
                .ok_or_else(|| "Vault is unavailable to persist OAuth credentials".to_owned())?;
            let existing = self
                .get_vault_cached(server_id)
                .ok_or_else(|| format!("MCP server '{server_id}' no longer exists"))?;
            let scopes = if !tokens.scopes.is_empty() {
                Some(tokens.scopes.clone())
            } else if !existing.scopes.is_empty() {
                Some(existing.scopes.clone())
            } else {
                None
            };
            let put_req = VaultPutConnectionRequest {
                name: existing.name,
                preset: existing.preset,
                url: existing.url,
                transport: Some(existing.transport),
                enabled: Some(existing.enabled),
                auth_kind: "oauth".into(),
                material: Some(VaultConnectionMaterial::Oauth {
                    access_token: tokens.access_token,
                    refresh_token: tokens.refresh_token,
                    token_type: tokens.token_type,
                    expires_at: tokens.expires_at,
                    token_endpoint: tokens.token_endpoint,
                    client_id: tokens.client_id,
                    client_secret: tokens.client_secret,
                    scopes: scopes.clone(),
                    resource: tokens.resource,
                }),
                authorized_devices: if existing.authorized_devices.is_empty() {
                    None
                } else {
                    Some(existing.authorized_devices)
                },
                scopes,
                account_label: existing.account_label,
            };
            let updated = vault
                .put_connection(server_id, &put_req)
                .await
                .map_err(|e| e.message)?;
            self.upsert_vault_cache(updated);
            self.invalidate_pool_server(server_id);
            self.publish_snapshot();
            Ok(())
        } else {
            let state = LocalOAuthState {
                access_token: tokens.access_token,
                refresh_token: tokens.refresh_token,
                token_type: tokens.token_type,
                expires_at: tokens.expires_at,
                token_endpoint: tokens.token_endpoint,
                client_id: tokens.client_id,
                client_secret: tokens.client_secret,
                scopes: tokens.scopes,
                resource: tokens.resource,
            };
            self.local_store
                .set_oauth_tokens(server_id, state, None)?
                .ok_or_else(|| format!("MCP server '{server_id}' no longer exists"))?;
            self.invalidate_pool_server(server_id);
            self.publish_snapshot();
            Ok(())
        }
    }
}

struct Window(Arc<std::sync::atomic::AtomicUsize>);

impl Window {
    fn open(windows: &Arc<std::sync::atomic::AtomicUsize>) -> Self {
        windows.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Self(windows.clone())
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

fn shown_to(caller: &zeron_rpc::Caller, mut snapshot: McpServersSnapshot) -> McpServersSnapshot {
    if caller.is_local() {
        return snapshot;
    }
    for server in &mut snapshot.servers {
        server.url = server.url.as_deref().and_then(gateway::url_origin);
        server.args.clear();
    }
    if matches!(caller, zeron_rpc::Caller::Peer { .. }) {
        snapshot.requests.clear();
    }
    snapshot
}

fn build_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .user_agent(concat!("zeron/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

fn to_unary<T: serde::Serialize>(value: &T) -> Result<RpcReply, RpcError> {
    RpcReply::value(value)
}

fn is_remote_ready(view: &McpServerView) -> bool {
    view.enabled && (view.status == McpServerStatus::Connected || view.auth_kind == McpAuthKind::None)
}

fn device_authorized_for_vault_conn(authorized_devices: &[String], device_id: &str) -> bool {
    authorized_devices.iter().any(|d| d == "*" || d == device_id)
}

fn same_string_set(a: &[String], b: &[String]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let set_a: HashSet<&str> = a.iter().map(String::as_str).collect();
    let set_b: HashSet<&str> = b.iter().map(String::as_str).collect();
    set_a == set_b
}

fn build_gateway_mcp_server(
    agent_name: &str,
    server_id: &str,
    endpoint: &zeron_mcp::http::McpHttpServer,
    grant_token: &str,
    proxy_cmd: &str,
) -> McpServer {
    let url = endpoint.server_url(server_id);
    let headers: BTreeMap<String, String> = [(
        "Authorization".to_owned(),
        format!("Bearer {grant_token}"),
    )]
    .into_iter()
    .collect();
    let mut env = BTreeMap::new();
    env.insert(McpServer::URL_ENV.to_owned(), url.clone());
    env.insert(McpServer::TOKEN_ENV.to_owned(), grant_token.to_owned());

    let args = if proxy_cmd.is_empty() {
        Vec::new()
    } else {
        vec![crate::sessions::MCP_PROXY_SUBCOMMAND.to_owned()]
    };

    McpServer {
        name: agent_name.to_owned(),
        command: proxy_cmd.to_owned(),
        args,
        env,
        http: Some(McpHttp { url, headers }),
    }
}

fn build_vault_static_material(
    req: &UpsertMcpServerRequest,
) -> Result<Option<VaultConnectionMaterial>, String> {
    match req.auth_kind {
        McpAuthKind::None | McpAuthKind::OAuth => Ok(None),
        McpAuthKind::Bearer => {
            let token = req
                .bearer_token
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty());
            match token {
                Some(tok) => {
                    let mut headers = req.headers.clone();
                    headers.insert("Authorization".into(), format!("Bearer {tok}"));
                    Ok(Some(VaultConnectionMaterial::Headers { headers }))
                }
                None => Ok(None),
            }
        }
        McpAuthKind::Headers => {
            if req.headers.is_empty() {
                Ok(None)
            } else {
                Ok(Some(VaultConnectionMaterial::Headers {
                    headers: req.headers.clone(),
                }))
            }
        }
    }
}

fn validate_server_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_SERVER_ID_LEN {
        return Err(format!(
            "MCP server id must be 1..={MAX_SERVER_ID_LEN} characters"
        ));
    }
    if id == RESERVED_SERVER_ID {
        return Err("MCP server id 'zeron' is reserved".into());
    }
    let bytes = id.as_bytes();
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return Err("MCP server id must start with a lowercase letter or digit".into());
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(
            "MCP server id may only contain lowercase letters, digits, '.', '_', or '-'".into(),
        );
    }
    Ok(())
}

fn agent_slug(input: &str, max: usize) -> String {
    let mut out = String::new();
    for ch in input.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            out.push(lower);
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    out.truncate(max);
    while out.ends_with('_') {
        out.pop();
    }
    out
}

fn assign_agent_names(servers: &mut [McpServerView]) {
    const SERVICE_MAX: usize = 20;
    let service = |v: &McpServerView| {
        let seed = v
            .preset
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .unwrap_or(&v.name);
        let slug = agent_slug(seed, SERVICE_MAX);
        match slug.as_str() {
            "" => "mcp".to_owned(),
            RESERVED_SERVER_ID => format!("{RESERVED_SERVER_ID}_mcp"),
            _ => slug,
        }
    };
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, view) in servers.iter().enumerate() {
        let key = service(view);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, members)) => members.push(i),
            None => groups.push((key, vec![i])),
        }
    }
    let mut taken: HashSet<String> = HashSet::from([RESERVED_SERVER_ID.to_owned()]);
    for (key, members) in groups {
        let several = members.len() > 1;
        for (place, &i) in members.iter().enumerate() {
            let wanted = if several {
                let label = servers[i]
                    .account_label
                    .as_deref()
                    .map(|l| agent_slug(l, MAX_AGENT_NAME_LEN - key.len() - 1))
                    .unwrap_or_default();
                let label = if label.is_empty() { (place + 1).to_string() } else { label };
                format!("{key}_{label}")
            } else {
                key.clone()
            };
            let mut name = wanted.clone();
            let mut n = 2;
            let collides_other_id = |cand: &str| {
                servers
                    .iter()
                    .enumerate()
                    .any(|(j, s)| j != i && s.id.eq_ignore_ascii_case(cand))
            };
            while taken.contains(&name) || collides_other_id(&name) {
                let suffix = format!("_{n}");
                let keep = wanted.len().min(MAX_AGENT_NAME_LEN - suffix.len());
                name = format!("{}{suffix}", &wanted[..keep]);
                n += 1;
            }
            taken.insert(name.clone());
            servers[i].agent_name = name;
        }
    }
}

fn requested_account_label(req: &UpsertMcpServerRequest) -> Result<Option<Option<String>>, String> {
    let Some(raw) = req.account_label.as_deref() else {
        return Ok(None);
    };
    let label = raw.trim();
    if label.chars().count() > MAX_ACCOUNT_LABEL_LEN {
        return Err(format!("account name must be at most {MAX_ACCOUNT_LABEL_LEN} characters"));
    }
    if label.chars().any(char::is_control) {
        return Err("account name must be one line of text".into());
    }
    Ok(Some((!label.is_empty()).then(|| label.to_owned())))
}

fn slugify_id(input: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in input.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            out.push(lower);
            prev_dash = false;
        } else if matches!(lower, '.' | '_' | '-') {
            if !out.is_empty() && !prev_dash {
                out.push('-');
                prev_dash = true;
            }
        } else if !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.len() > MAX_SERVER_ID_LEN {
        out.truncate(MAX_SERVER_ID_LEN);
        while out.ends_with('-') {
            out.pop();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use futures::StreamExt;
    use http_body_util::BodyExt;
    use hyper::{Method, StatusCode};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use zeron_mcp::http::{ExternalProxyRequest, McpHttpServer, ToolsFactory};

    fn local_manager() -> (tempfile::TempDir, Arc<McpServers>) {
        let dir = tempfile::tempdir().unwrap();
        let profile = EngineProfile::local(dir.path()).unwrap();
        let mgr = McpServers::new(&profile, dir.path(), "dev-local", None);
        (dir, mgr)
    }

    #[test]
    fn handles_all_ten_rpc_methods() {
        for m in [
            methods::WATCH_MCP_SERVERS,
            methods::LIST_MCP_SERVERS,
            methods::UPSERT_MCP_SERVER,
            methods::SET_MCP_SERVER_ENABLED,
            methods::DELETE_MCP_SERVER,
            methods::START_MCP_AUTH,
            methods::POLL_MCP_AUTH,
            methods::CANCEL_MCP_AUTH,
            methods::DISCONNECT_MCP_AUTH,
            methods::REFRESH_MCP_SERVERS,
        ] {
            assert!(handles(m), "expected handles({m}) == true");
        }
        assert!(!handles(methods::LIST_PLUGINS));
    }

    #[tokio::test]
    async fn a_connectors_tools_are_listed_by_its_id_and_an_unknown_one_is_refused() {
        let (_dir, mgr) = local_manager();
        assert!(handles(methods::LIST_MCP_SERVER_TOOLS));
        let refused = mgr.handle_rpc(methods::LIST_MCP_SERVER_TOOLS, serde_json::json!({ "id": "nope" })).await;
        assert!(refused.is_err());
        assert!(mgr.handle_rpc(methods::LIST_MCP_SERVER_TOOLS, serde_json::json!({})).await.is_err(), "an id");
    }

    #[tokio::test]
    async fn rpc_upsert_enable_disconnect_delete_and_watch() {
        let (_dir, mgr) = local_manager();
        let mut rx = mgr.watch_snapshot();
        assert_eq!(rx.borrow().storage, McpStorage::Local);
        assert!(!rx.borrow().vault_available);
        assert_eq!(rx.borrow().presets.len(), 10);

        let reply = mgr
            .handle_rpc(
                methods::UPSERT_MCP_SERVER,
                serde_json::json!({
                    "name": "Linear",
                    "preset": "linear",
                    "transport": "http",
                    "url": "https://mcp.linear.app/mcp",
                    "authKind": "bearer",
                    "bearerToken": "lin_secret_tok"
                }),
            )
            .await
            .unwrap();
        let RpcReply::Value(val) = reply else {
            panic!("expected unary reply");
        };
        let snap: McpServersSnapshot = serde_json::from_value(val).unwrap();
        assert_eq!(snap.servers.len(), 1);
        let view = &snap.servers[0];
        assert_eq!(view.id, "linear");
        assert_eq!(view.status, McpServerStatus::Connected);
        assert_eq!(view.header_keys, vec!["Authorization".to_owned()]);
        assert!(!serde_json::to_string(&snap).unwrap().contains("lin_secret_tok"));

        rx.changed().await.unwrap();
        assert_eq!(rx.borrow().servers.len(), 1);

        let _ = mgr
            .handle_rpc(
                methods::SET_MCP_SERVER_ENABLED,
                serde_json::json!({ "id": "linear", "enabled": false }),
            )
            .await
            .unwrap();
        assert_eq!(mgr.snapshot().servers[0].status, McpServerStatus::Disabled);

        let _ = mgr
            .handle_rpc(
                methods::SET_MCP_SERVER_ENABLED,
                serde_json::json!({ "id": "linear", "enabled": true }),
            )
            .await
            .unwrap();
        let _ = mgr
            .handle_rpc(
                methods::DISCONNECT_MCP_AUTH,
                serde_json::json!({ "id": "linear" }),
            )
            .await
            .unwrap();
        assert_eq!(mgr.snapshot().servers[0].status, McpServerStatus::NeedsAuth);

        let _ = mgr
            .handle_rpc(
                methods::DELETE_MCP_SERVER,
                serde_json::json!({ "id": "linear" }),
            )
            .await
            .unwrap();
        assert!(mgr.snapshot().servers.is_empty());

        let err = mgr
            .handle_rpc(
                methods::UPSERT_MCP_SERVER,
                serde_json::json!({
                    "id": "zeron",
                    "name": "Zeron",
                    "transport": "http",
                    "url": "https://example.com/mcp",
                    "authKind": "none"
                }),
            )
            .await;
        assert!(err.is_err());
    }

    #[tokio::test]
    async fn extra_mcp_servers_stamps_dual_transport_remote_and_stdio_and_skips_unready() {
        let (_dir, mgr) = local_manager();

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("context7".into()),
            name: "Context7".into(),
            transport: McpTransport::Http,
            url: Some("https://mcp.context7.com/mcp".into()),
            auth_kind: McpAuthKind::None,
            ..Default::default()
        })
        .await
        .unwrap();

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("slack".into()),
            name: "Slack".into(),
            transport: McpTransport::Http,
            url: Some("https://mcp.slack.com/mcp".into()),
            auth_kind: McpAuthKind::OAuth,
            ..Default::default()
        })
        .await
        .unwrap();

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("disabled-srv".into()),
            name: "Disabled".into(),
            transport: McpTransport::Http,
            url: Some("https://example.com/mcp".into()),
            auth_kind: McpAuthKind::None,
            enabled: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("local-tool".into()),
            name: "Local Tool".into(),
            transport: McpTransport::Stdio,
            command: Some("/usr/bin/my-mcp".into()),
            args: vec!["--stdio".into()],
            env: [("API_KEY".into(), "secret".into())].into(),
            ..Default::default()
        })
        .await
        .unwrap();

        let factory: ToolsFactory = Arc::new(|origin| {
            let client = zeron_rpc::memory_client(Arc::new(NoopRpc));
            Arc::new(zeron_mcp::Tools::new(Arc::new(
                zeron_mcp::Zeron::with_client(client, origin.clone()),
            )))
        });
        let ep = McpHttpServer::bind_with_external(factory, Some(mgr.gateway()))
            .await
            .unwrap();
        let run_grant = ep.grant(zeron_mcp::Origin::default()).unwrap();

        let (extra, extra_grants) = mgr.extra_mcp_servers(Some(&ep), Some(run_grant.origin()));
        assert_eq!(extra.len(), 2);
        assert_eq!(extra_grants.len(), 1, "one scoped gateway grant per remote server");
        let scoped_token = extra_grants[0].token();
        assert_ne!(
            scoped_token,
            run_grant.token(),
            "external gateway must mint a dedicated capability separate from the general run grant"
        );

        let remote = extra.iter().find(|s| s.name == "context7").unwrap();
        let http = remote.http.as_ref().expect("remote has http config");
        assert_eq!(http.url, ep.server_url("context7"));
        assert_eq!(
            http.headers.get("Authorization").map(String::as_str),
            Some(format!("Bearer {scoped_token}").as_str())
        );
        assert_eq!(
            remote.env.get(McpServer::URL_ENV).map(String::as_str),
            Some(http.url.as_str())
        );
        assert_eq!(
            remote.env.get(McpServer::TOKEN_ENV).map(String::as_str),
            Some(scoped_token)
        );
        assert_eq!(remote.args, vec![crate::sessions::MCP_PROXY_SUBCOMMAND.to_owned()]);

        let stdio = extra.iter().find(|s| s.name == "local_tool").unwrap();
        assert!(stdio.http.is_none());
        assert_eq!(stdio.command, "/usr/bin/my-mcp");
        assert_eq!(stdio.args, vec!["--stdio".to_owned()]);
        assert_eq!(stdio.env.get("API_KEY").map(String::as_str), Some("secret"));
    }

    async fn read_mock_http_request_with_body(
        stream: &mut tokio::net::TcpStream,
    ) -> Option<(String, HashMap<String, String>, Vec<u8>)> {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let header_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let mut lines = header_str.lines();
        let request_line = lines.next()?;
        let path = request_line.split_whitespace().nth(1)?.to_owned();
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
            }
        }
        let content_len: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        while buf.len() - header_end < content_len {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let body = buf[header_end..].to_vec();
        Some((path, headers, body))
    }

    async fn read_mock_http_request(
        stream: &mut tokio::net::TcpStream,
    ) -> Option<(String, HashMap<String, String>)> {
        let (path, headers, _) = read_mock_http_request_with_body(stream).await?;
        Some((path, headers))
    }

    #[tokio::test]
    async fn credentials_stay_with_the_server_they_were_given_for() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let serve = |location: Option<String>| {
            let seen = seen.clone();
            async move {
                let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
                let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
                let at = base.clone();
                let task = tokio::spawn(async move {
                    while let Ok((mut stream, _)) = listener.accept().await {
                        let Some((path, headers)) = read_mock_http_request(&mut stream).await else { continue };
                        seen.lock().unwrap().push(format!("{at}{path} {}", headers.get("x-api-key").cloned().unwrap_or_default()));
                        let head = match (&location, path.as_str()) {
                            (Some(to), "/away") => format!("307 Temporary Redirect\r\nLocation: {to}"),
                            (_, "/mcp") => format!("307 Temporary Redirect\r\nLocation: {at}/mcp/"),
                            _ => "200 OK".to_owned(),
                        };
                        let _ = stream.write_all(format!("HTTP/1.1 {head}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await;
                        let _ = stream.shutdown().await;
                    }
                });
                (base, task)
            }
        };
        let (other, other_task) = serve(None).await;
        let (base, task) = serve(Some(format!("{other}/stolen"))).await;
        let (_dir, mgr) = local_manager();
        let upsert = |url: String, headers: BTreeMap<String, String>| UpsertMcpServerRequest {
            id: Some("keyed".into()),
            name: "Keyed".into(),
            transport: McpTransport::Http,
            url: Some(url),
            auth_kind: McpAuthKind::Headers,
            headers,
            local_only: true,
            ..Default::default()
        };
        let key = BTreeMap::from([("X-Api-Key".to_owned(), "the-key".to_owned())]);
        mgr.upsert_server(upsert(format!("{base}/away"), key)).await.unwrap();
        let send = || async {
            mgr.gateway()
                .forward(zeron_mcp::http::ExternalProxyRequest {
                    server_id: "keyed".into(),
                    method: hyper::Method::POST,
                    headers: Default::default(),
                    body: Default::default(),
                })
                .await
                .unwrap()
                .status
                .as_u16()
        };
        assert_eq!(send().await, 307, "the redirect off it is answered, not followed");
        mgr.upsert_server(upsert(format!("{base}/mcp"), BTreeMap::new())).await.unwrap();
        assert_eq!(send().await, 200);
        assert_eq!(*seen.lock().unwrap(), [format!("{base}/away the-key"), format!("{base}/mcp the-key"), format!("{base}/mcp/ the-key")]);
        mgr.set_server_enabled("keyed", false).await.unwrap();
        mgr.upsert_server(upsert(format!("{other}/moved"), BTreeMap::new())).await.unwrap();
        let stored = mgr.local_store.get("keyed").unwrap();
        assert!(stored.headers.is_empty());
        assert!(!stored.enabled && stored.name == "Keyed");
        task.abort();
        other_task.abort();
    }

    #[tokio::test]
    async fn gateway_forwards_json_sse_and_retries_once_on_401_oauth_refresh() {
        let mcp_calls = Arc::new(AtomicUsize::new(0));
        let refresh_calls = Arc::new(AtomicUsize::new(0));

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");

        let mcp_calls_srv = mcp_calls.clone();
        let refresh_calls_srv = refresh_calls.clone();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mcp_calls = mcp_calls_srv.clone();
                let refresh_calls = refresh_calls_srv.clone();
                tokio::spawn(async move {
                    let Some((path, headers)) = read_mock_http_request(&mut stream).await else {
                        return;
                    };
                    let auth = headers.get("authorization").map(String::as_str).unwrap_or("");
                    let accept = headers.get("accept").map(String::as_str).unwrap_or("");

                    let (status, extra_headers, body) = if path == "/token" {
                        refresh_calls.fetch_add(1, Ordering::SeqCst);
                        (
                            "200 OK",
                            "Content-Type: application/json\r\n",
                            serde_json::json!({
                                "access_token": "fresh-access-tok",
                                "refresh_token": "fresh-refresh-tok",
                                "token_type": "Bearer",
                                "expires_in": 3600
                            })
                            .to_string(),
                        )
                    } else if path == "/mcp" {
                        mcp_calls.fetch_add(1, Ordering::SeqCst);
                        if auth == "Bearer stale-access-tok" {
                            ("401 Unauthorized", "", "expired".to_owned())
                        } else if auth != "Bearer fresh-access-tok" {
                            ("403 Forbidden", "", "bad auth".to_owned())
                        } else if accept.contains("text/event-stream") {
                            (
                                "200 OK",
                                "Content-Type: text/event-stream\r\n",
                                "event: message\ndata: {\"ok\":true}\n\n".to_owned(),
                            )
                        } else {
                            (
                                "200 OK",
                                "Content-Type: application/json\r\nMcp-Session-Id: sess-42\r\n",
                                r#"{"jsonrpc":"2.0","id":1,"result":{"tools":[]}}"#.to_owned(),
                            )
                        }
                    } else {
                        ("404 Not Found", "", String::new())
                    };

                    let resp = format!(
                        "HTTP/1.1 {status}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let (_dir, mgr) = local_manager();
        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("mock-oauth".into()),
            name: "Mock OAuth".into(),
            transport: McpTransport::Http,
            url: Some(format!("{base}/mcp")),
            auth_kind: McpAuthKind::OAuth,
            ..Default::default()
        })
        .await
        .unwrap();
        mgr.local_store
            .set_oauth_tokens(
                "mock-oauth",
                LocalOAuthState {
                    access_token: "stale-access-tok".into(),
                    refresh_token: Some("old-refresh-tok".into()),
                    token_type: Some("Bearer".into()),
                    expires_at: Some(crate::now_ms() + 3_600_000),
                    token_endpoint: format!("{base}/token"),
                    client_id: "cid-1".into(),
                    client_secret: None,
                    scopes: vec!["read".into()],
                    resource: None,
                },
                None,
            )
            .unwrap();

        let gateway = mgr.gateway();

        let mut headers = hyper::HeaderMap::new();
        headers.insert("content-type", "application/json".parse().unwrap());
        headers.insert("accept", "application/json".parse().unwrap());
        let resp = gateway
            .forward(ExternalProxyRequest {
                server_id: "mock-oauth".into(),
                method: Method::POST,
                headers,
                body: Bytes::from(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#),
            })
            .await
            .unwrap();
        assert_eq!(resp.status, StatusCode::OK);
        assert_eq!(
            resp.headers.get("mcp-session-id").and_then(|v| v.to_str().ok()),
            Some("sess-42")
        );
        let body = resp.body.collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&body).contains("\"tools\":[]"));
        assert_eq!(refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(mcp_calls.load(Ordering::SeqCst), 2);

        let mut sse_headers = hyper::HeaderMap::new();
        sse_headers.insert("accept", "text/event-stream".parse().unwrap());
        let sse_resp = gateway
            .forward(ExternalProxyRequest {
                server_id: "mock-oauth".into(),
                method: Method::GET,
                headers: sse_headers,
                body: Bytes::new(),
            })
            .await
            .unwrap();
        assert_eq!(sse_resp.status, StatusCode::OK);
        assert_eq!(
            sse_resp.headers.get("content-type").and_then(|v| v.to_str().ok()),
            Some("text/event-stream")
        );
        let sse_body = sse_resp.body.collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&sse_body).contains("event: message"));
        assert_eq!(refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(mcp_calls.load(Ordering::SeqCst), 3);

        let factory: ToolsFactory = Arc::new(|origin| {
            let client = zeron_rpc::memory_client(Arc::new(NoopRpc));
            Arc::new(zeron_mcp::Tools::new(Arc::new(
                zeron_mcp::Zeron::with_client(client, origin.clone()),
            )))
        });
        let ep = McpHttpServer::bind_with_external(factory, Some(mgr.gateway()))
            .await
            .unwrap();
        let run_grant = ep.grant(zeron_mcp::Origin::default()).unwrap();
        let scoped_grant = ep
            .grant_external_server(zeron_mcp::Origin::default(), "mock-oauth")
            .unwrap();
        let client = reqwest::Client::new();

        let unauth = client
            .post(ep.server_url("mock-oauth"))
            .header("content-type", "application/json")
            .body(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

        let general_refused = client
            .post(ep.server_url("mock-oauth"))
            .bearer_auth(run_grant.token())
            .header("content-type", "application/json")
            .body(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(general_refused.status(), reqwest::StatusCode::FORBIDDEN);

        let ok = client
            .post(ep.server_url("mock-oauth"))
            .bearer_auth(scoped_grant.token())
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .body(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), reqwest::StatusCode::OK);
        assert_eq!(
            ok.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()),
            Some("sess-42")
        );
        let ok_text = ok.text().await.unwrap();
        assert!(ok_text.contains("\"tools\":[]"));

        let RpcReply::Stream(mut stream) = mgr
            .handle_rpc(methods::WATCH_MCP_SERVERS, serde_json::json!({}))
            .await
            .unwrap()
        else {
            panic!("expected stream reply");
        };
        let first = stream.next().await.unwrap();
        let snap: McpServersSnapshot = serde_json::from_value(first).unwrap();
        assert_eq!(snap.servers.len(), 1);
        assert_eq!(snap.servers[0].id, "mock-oauth");

        server_task.abort();
    }

    #[tokio::test]
    async fn vault_backed_manager_enrolls_puts_patches_and_verifies_signed_grant() {
        use base64::Engine as _;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
        use ring::signature::{ED25519, UnparsedPublicKey};

        let enrolled_pub: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let patch_count = Arc::new(AtomicUsize::new(0));
        let put_count = Arc::new(AtomicUsize::new(0));

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");

        let enrolled_pub_srv = enrolled_pub.clone();
        let patch_count_srv = patch_count.clone();
        let put_count_srv = put_count.clone();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let enrolled_pub = enrolled_pub_srv.clone();
                let patch_count = patch_count_srv.clone();
                let put_count = put_count_srv.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut chunk).await else { return };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let header_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                    let mut lines = header_str.lines();
                    let first = lines.next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("").to_owned();
                    let path = parts.next().unwrap_or("").to_owned();
                    let mut content_len = 0usize;
                    for line in lines {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                    while buf.len() - header_end < content_len {
                        let Ok(n) = stream.read(&mut chunk).await else { break };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let req_body = String::from_utf8_lossy(&buf[header_end..]).into_owned();

                    let (status, resp_body) = if method == "POST"
                        && path == "/vault/org-1/devices/enroll"
                    {
                        let v: Value = serde_json::from_str(&req_body).unwrap();
                        assert_eq!(v["kind"], "laptop");
                        assert_eq!(v["deviceId"], "dev-laptop-1");
                        *lock(&enrolled_pub) =
                            Some(v["publicKey"].as_str().unwrap().to_owned());
                        ("200 OK", r#"{"ok":true}"#.to_owned())
                    } else if method == "PUT" && path == "/vault/org-1/connections/mcp%3Alinear" {
                        put_count.fetch_add(1, Ordering::SeqCst);
                        let v: Value = serde_json::from_str(&req_body).unwrap();
                        assert_eq!(v["authKind"], "headers");
                        assert_eq!(
                            v["material"]["headers"]["Authorization"],
                            "Bearer lin-tok-1"
                        );
                        (
                            "200 OK",
                            serde_json::json!({
                                "id": "mcp:linear",
                                "kind": "mcp",
                                "name": v["name"],
                                "preset": "linear",
                                "url": v["url"],
                                "transport": "http",
                                "enabled": true,
                                "authKind": "headers",
                                "status": "connected",
                                "headerKeys": ["Authorization"],
                                "scopes": [],
                                "authorizedDevices": ["*"],
                                "updatedAt": 1700000000000i64
                            })
                            .to_string(),
                        )
                    } else if method == "PATCH" && path == "/vault/org-1/connections/mcp%3Alinear"
                    {
                        patch_count.fetch_add(1, Ordering::SeqCst);
                        let v: Value = serde_json::from_str(&req_body).unwrap();
                        (
                            "200 OK",
                            serde_json::json!({
                                "id": "mcp:linear",
                                "kind": "mcp",
                                "name": v["name"].as_str().unwrap_or("Linear"),
                                "preset": "linear",
                                "url": v["url"].as_str().unwrap_or("https://mcp.linear.app/mcp"),
                                "transport": "http",
                                "enabled": true,
                                "authKind": "headers",
                                "status": "connected",
                                "headerKeys": ["Authorization"],
                                "scopes": [],
                                "authorizedDevices": ["*"],
                                "updatedAt": 1700000000001i64
                            })
                            .to_string(),
                        )
                    } else if method == "POST" && path == "/vault/org-1/connections/grant" {
                        let v: Value = serde_json::from_str(&req_body).unwrap();
                        let id = v["id"].as_str().unwrap();
                        let device_id = v["deviceId"].as_str().unwrap();
                        let ts = v["ts"].as_i64().unwrap();
                        let sig = B64URL.decode(v["sig"].as_str().unwrap()).unwrap();
                        let pub_b64 = lock(&enrolled_pub).clone().expect("device enrolled first");
                        let pub_bytes = B64URL.decode(&pub_b64).unwrap();
                        let msg = vault_client::vault_grant_message(
                            "user-1",
                            device_id,
                            &format!("conn:{id}"),
                            ts,
                        );
                        UnparsedPublicKey::new(&ED25519, &pub_bytes)
                            .verify(msg.as_bytes(), &sig)
                            .expect("valid Ed25519 grant signature");
                        (
                            "200 OK",
                            serde_json::json!({
                                "id": id,
                                "url": "https://mcp.linear.app/mcp",
                                "transport": "http",
                                "headers": { "Authorization": "Bearer lin-tok-1" },
                                "generation": 1
                            })
                            .to_string(),
                        )
                    } else {
                        ("404 Not Found", r#"{"error":"not_found","message":"nope"}"#.to_owned())
                    };

                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let profile = EngineProfile::synced(dir.path(), "org-1", "user-1");
        let signer = VaultDeviceSigner::Laptop(Arc::new(LaptopDeviceKey::new(
            dir.path(),
            "dev-laptop-1",
        )));
        let vault = Arc::new(VaultClient::new(
            &base,
            "org-1",
            "user-1",
            Arc::new(zeron_rpc::StaticToken("user-bearer".into())),
            signer,
            build_http_client(),
        ));
        let mgr = McpServers::with_vault_client(&profile, dir.path(), "dev-laptop-1", Some(vault));
        assert!(mgr.snapshot().vault_available);
        assert_eq!(mgr.snapshot().storage, McpStorage::Vault);

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("linear".into()),
            name: "Linear".into(),
            preset: Some("linear".into()),
            transport: McpTransport::Http,
            url: Some("https://mcp.linear.app/mcp".into()),
            auth_kind: McpAuthKind::Bearer,
            bearer_token: Some("lin-tok-1".into()),
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(put_count.load(Ordering::SeqCst), 1);

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("linear".into()),
            name: "Linear Prod".into(),
            preset: Some("linear".into()),
            transport: McpTransport::Http,
            url: Some("https://mcp.linear.app/mcp".into()),
            auth_kind: McpAuthKind::Bearer,
            bearer_token: None,
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(put_count.load(Ordering::SeqCst), 1);
        assert_eq!(patch_count.load(Ordering::SeqCst), 1);
        assert_eq!(mgr.snapshot().servers[0].name, "Linear Prod");

        let upstream = mgr.resolve_upstream("linear", false).await.unwrap();
        assert_eq!(upstream.url, "https://mcp.linear.app/mcp");
        assert_eq!(
            upstream.headers.get("Authorization").map(String::as_str),
            Some("Bearer lin-tok-1")
        );
        assert!(dir.path().join("vault-device-key").exists());

        server_task.abort();
    }

    fn view(id: &str, name: &str, preset: Option<&str>, label: Option<&str>) -> McpServerView {
        McpServerView {
            id: id.into(),
            name: name.into(),
            preset: preset.map(Into::into),
            account_label: label.map(Into::into),
            ..Default::default()
        }
    }

    fn named(servers: &mut [McpServerView]) -> Vec<(String, String)> {
        assign_agent_names(servers);
        servers.iter().map(|v| (v.id.clone(), v.agent_name.clone())).collect()
    }

    #[test]
    fn one_account_goes_by_its_services_name() {
        let mut servers = [
            view("linear-2", "Linear", Some("linear"), Some("Work")),
            view("my-api", "My API!", None, None),
        ];
        assert_eq!(
            named(&mut servers),
            [("linear-2".into(), "linear".into()), ("my-api".into(), "my_api".into())]
        );
    }

    #[test]
    fn several_accounts_go_by_their_names_or_places() {
        let mut servers = [
            view("linear", "Linear", Some("linear"), Some("Personal")),
            view("linear-2", "Linear", Some("linear"), Some("Acme Corp (EU)")),
            view("notion", "Notion", Some("notion"), None),
            view("notion-2", "Notion", Some("notion"), None),
        ];
        assert_eq!(
            named(&mut servers),
            [
                ("linear".into(), "linear_personal".into()),
                ("linear-2".into(), "linear_acme_corp_eu".into()),
                ("notion".into(), "notion_1".into()),
                ("notion-2".into(), "notion_2".into()),
            ]
        );
    }

    #[test]
    fn agent_names_are_never_zeron_alike_or_long() {
        let mut servers = [
            view("zeron-1", "Zeron", None, None),
            view("a", "Sentry", Some("sentry"), Some("Work")),
            view("b", "Sentry", Some("sentry"), Some("work")),
            view("c", "Sentry", Some("sentry"), Some("an account name far longer than any tool name allows")),
        ];
        let names = named(&mut servers);
        assert_eq!(names[0].1, "zeron_mcp");
        assert_eq!(names[1].1, "sentry_work");
        assert_eq!(names[2].1, "sentry_work_2");
        assert!(names[3].1.starts_with("sentry_an_account"));
        assert!(names.iter().all(|(_, n)| n.len() <= MAX_AGENT_NAME_LEN && !n.is_empty()));
    }

    #[tokio::test]
    async fn account_names_are_kept_and_tell_accounts_apart() {
        let (_dir, mgr) = local_manager();
        let linear = |id: Option<&str>, label: Option<&str>| UpsertMcpServerRequest {
            id: id.map(Into::into),
            name: "Linear".into(),
            preset: Some("linear".into()),
            transport: McpTransport::Http,
            url: Some("https://mcp.linear.app/mcp".into()),
            auth_kind: McpAuthKind::None,
            account_label: label.map(Into::into),
            ..Default::default()
        };
        let label_of = |mgr: &McpServers, id: &str| {
            mgr.snapshot().servers.into_iter().find(|s| s.id == id).and_then(|s| s.account_label)
        };
        let agent_of = |mgr: &McpServers, id: &str| {
            mgr.snapshot().servers.into_iter().find(|s| s.id == id).map(|s| s.agent_name).unwrap()
        };

        mgr.upsert_server(linear(None, None)).await.unwrap();
        assert_eq!(agent_of(&mgr, "linear"), "linear");

        mgr.upsert_server(linear(Some("linear"), Some(" Work "))).await.unwrap();
        mgr.upsert_server(linear(None, Some("Personal"))).await.unwrap();
        assert_eq!(label_of(&mgr, "linear").as_deref(), Some("Work"));
        assert_eq!(agent_of(&mgr, "linear"), "linear_work");
        assert_eq!(agent_of(&mgr, "linear-2"), "linear_personal");

        let mut keyed = linear(Some("linear"), None);
        keyed.auth_kind = McpAuthKind::Bearer;
        keyed.bearer_token = Some("tok".into());
        mgr.upsert_server(keyed).await.unwrap();
        assert_eq!(label_of(&mgr, "linear").as_deref(), Some("Work"));

        let mut cleared = linear(Some("linear-2"), Some(""));
        cleared.enabled = Some(true);
        mgr.upsert_server(cleared).await.unwrap();
        assert_eq!(label_of(&mgr, "linear-2"), None);
        assert!(mgr.upsert_server(linear(Some("linear-2"), Some("two\nlines"))).await.is_err());
        assert!(mgr.upsert_server(linear(Some("linear-2"), Some(&"x".repeat(41)))).await.is_err());

        let factory: ToolsFactory = Arc::new(|origin| {
            let client = zeron_rpc::memory_client(Arc::new(NoopRpc));
            Arc::new(zeron_mcp::Tools::new(Arc::new(
                zeron_mcp::Zeron::with_client(client, origin.clone()),
            )))
        });
        let ep = McpHttpServer::bind_with_external(factory, Some(mgr.gateway())).await.unwrap();
        let origin = zeron_mcp::Origin::default();
        mgr.upsert_server(linear(Some("linear-2"), Some("Personal"))).await.unwrap();
        let (extra, _grants) = mgr.extra_mcp_servers(Some(&ep), Some(&origin));
        let route = |name: &str| {
            extra.iter().find(|s| s.name == name).and_then(|s| s.http.as_ref()).map(|h| h.url.clone())
        };
        assert_eq!(route("linear_personal"), Some(ep.server_url("linear-2")));
    }

    #[tokio::test]
    async fn runs_relist_the_vaults_servers_once_stale() {
        let lists = Arc::new(AtomicUsize::new(0));
        let with_context7 = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (lists_srv, more_srv) = (lists.clone(), with_context7.clone());
        let server_task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (lists, more) = (lists_srv.clone(), more_srv.clone());
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let conn = |id: &str, name: &str| {
                        serde_json::json!({
                            "id": format!("mcp:{id}"), "kind": "mcp", "name": name, "preset": id,
                            "url": format!("https://mcp.{id}.test/mcp"), "transport": "http",
                            "enabled": true, "authKind": "none", "status": "connected",
                            "headerKeys": [], "scopes": [], "authorizedDevices": ["*"],
                            "updatedAt": 1700000000000i64
                        })
                    };
                    let body = if head.starts_with("GET /vault/org-1/connections?kind=mcp ") {
                        lists.fetch_add(1, Ordering::SeqCst);
                        let mut connections = vec![conn("linear", "Linear")];
                        if more.load(Ordering::SeqCst) {
                            connections.push(conn("context7", "Context7"));
                        }
                        serde_json::json!({ "disabled": false, "connections": connections }).to_string()
                    } else {
                        r#"{"error":"not_found","message":"nope"}"#.to_owned()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let profile = EngineProfile::synced(dir.path(), "org-1", "user-1");
        let signer = VaultDeviceSigner::Laptop(Arc::new(LaptopDeviceKey::new(dir.path(), "dev-1")));
        let vault = Arc::new(VaultClient::new(
            &base,
            "org-1",
            "user-1",
            Arc::new(zeron_rpc::StaticToken("user-bearer".into())),
            signer,
            build_http_client(),
        ));
        let mgr = McpServers::with_vault_client(&profile, dir.path(), "dev-1", Some(vault));
        let names = |mgr: &McpServers| -> Vec<String> {
            let mut out: Vec<String> = mgr.snapshot().servers.into_iter().map(|s| s.id).collect();
            out.sort();
            out
        };

        mgr.refresh_for_run().await;
        assert_eq!(names(&mgr), ["linear"]);
        let listed = lists.load(Ordering::SeqCst);
        assert!(listed >= 1);

        with_context7.store(true, Ordering::SeqCst);
        mgr.refresh_for_run().await;
        assert_eq!(lists.load(Ordering::SeqCst), listed);
        assert_eq!(names(&mgr), ["linear"]);

        *lock(&mgr.vault_listed_at) = Some(Instant::now() - RUN_REFRESH_AGE - Duration::from_secs(1));
        mgr.refresh_for_run().await;
        assert_eq!(lists.load(Ordering::SeqCst), listed + 1);
        assert_eq!(names(&mgr), ["context7", "linear"]);

        server_task.abort();
    }

    #[tokio::test]
    async fn vault_invalidation_mid_grant_never_resurrects_or_returns_stale_grant() {
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let grant_calls = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (entered_s, release_s, calls_s) =
            (entered.clone(), release.clone(), grant_calls.clone());
        let server_task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (entered, release, calls) = (entered_s.clone(), release_s.clone(), calls_s.clone());
                tokio::spawn(async move {
                    let Some((path, _)) = read_mock_http_request(&mut stream).await else {
                        return;
                    };
                    if path.contains("/grant") {
                        let n = calls.fetch_add(1, Ordering::SeqCst);
                        if n == 0 {
                            entered.notify_one();
                            release.notified().await;
                        }
                        let (tok, gen_num) = if n == 0 {
                            ("stale-token", 1i64)
                        } else {
                            ("fresh-token", 2i64)
                        };
                        let body = serde_json::json!({
                            "id": "mcp:linear",
                            "url": "https://mcp.linear.test/mcp",
                            "transport": "http",
                            "headers": { "Authorization": format!("Bearer {tok}") },
                            "expiresAt": chrono::Utc::now().timestamp_millis() + 3_600_000,
                            "generation": gen_num
                        })
                        .to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    } else {
                        let body = "{}";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                    let _ = stream.shutdown().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let signer = VaultDeviceSigner::Laptop(Arc::new(LaptopDeviceKey::new(dir.path(), "dev-1")));
        let vault = Arc::new(VaultClient::new(
            &base,
            "org-1",
            "user-1",
            Arc::new(zeron_rpc::StaticToken("user-bearer".into())),
            signer,
            build_http_client(),
        ));

        let vault_bg = vault.clone();
        let fetch = tokio::spawn(async move {
            vault_bg
                .grant_connection_with_generation("linear", false, None)
                .await
        });

        entered.notified().await;
        vault.invalidate_grant("linear");
        release.notify_one();

        let grant = fetch.await.unwrap().expect("retry after stale epoch succeeds with fresh grant");
        assert_eq!(grant.generation, 2, "must never return the pre-invalidation grant");
        assert_eq!(
            grant.headers.get("Authorization").map(String::as_str),
            Some("Bearer fresh-token")
        );
        assert_eq!(grant_calls.load(Ordering::SeqCst), 2);
        let cached = vault.cached_grant("linear").expect("fresh grant cached");
        assert_eq!(cached.generation, 2);

        server_task.abort();
    }

    #[tokio::test]
    async fn vault_device_deauthorization_and_generation_change_invalidate_cached_grant() {
        let mode = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let mode_s = mode.clone();
        let server_task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mode = mode_s.clone();
                tokio::spawn(async move {
                    let Some((path, _)) = read_mock_http_request(&mut stream).await else {
                        return;
                    };
                    let cur = mode.load(Ordering::SeqCst);
                    let body = if path.starts_with("/vault/org-1/connections?kind=mcp") {
                        let (auth_devs, gen_num) = match cur {
                            0 => (vec!["dev-1"], 1i64),
                            1 => (vec!["dev-1"], 2i64),
                            _ => (vec!["other-dev"], 2i64),
                        };
                        serde_json::json!({
                            "disabled": false,
                            "connections": [{
                                "id": "mcp:linear",
                                "kind": "mcp",
                                "name": "Linear",
                                "url": "https://mcp.linear.test/mcp",
                                "transport": "http",
                                "enabled": true,
                                "authKind": "oauth",
                                "status": "connected",
                                "headerKeys": [],
                                "scopes": [],
                                "accountLabel": "Work",
                                "authorizedDevices": auth_devs,
                                "generation": gen_num,
                                "configRevision": gen_num,
                                "updatedAt": 1700000000000i64
                            }]
                        })
                        .to_string()
                    } else if path.contains("/grant") {
                        let gen_num = if cur == 0 { 1i64 } else { 2i64 };
                        serde_json::json!({
                            "id": "mcp:linear",
                            "url": "https://mcp.linear.test/mcp",
                            "transport": "http",
                            "headers": { "Authorization": format!("Bearer tok-g{gen_num}") },
                            "expiresAt": chrono::Utc::now().timestamp_millis() + 3_600_000,
                            "generation": gen_num,
                            "configRevision": gen_num
                        })
                        .to_string()
                    } else {
                        "{}".to_owned()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let profile = EngineProfile::synced(dir.path(), "org-1", "user-1");
        let signer = VaultDeviceSigner::Laptop(Arc::new(LaptopDeviceKey::new(dir.path(), "dev-1")));
        let vault = Arc::new(VaultClient::new(
            &base,
            "org-1",
            "user-1",
            Arc::new(zeron_rpc::StaticToken("user-bearer".into())),
            signer,
            build_http_client(),
        ));
        let mgr = McpServers::with_vault_client(&profile, dir.path(), "dev-1", Some(vault.clone()));

        mgr.refresh().await;
        let up1 = mgr.resolve_upstream("linear", false).await.unwrap();
        assert_eq!(up1.generation, Some(1));
        assert_eq!(
            up1.headers.get("Authorization").map(String::as_str),
            Some("Bearer tok-g1")
        );

        mode.store(1, Ordering::SeqCst);
        mgr.refresh().await;
        assert!(
            vault.cached_grant("linear").is_none(),
            "generation change must invalidate cached grant"
        );
        let up2 = mgr.resolve_upstream("linear", false).await.unwrap();
        assert_eq!(up2.generation, Some(2));
        assert_eq!(
            up2.headers.get("Authorization").map(String::as_str),
            Some("Bearer tok-g2")
        );

        mode.store(2, Ordering::SeqCst);
        mgr.refresh().await;
        assert!(
            vault.cached_grant("linear").is_none(),
            "device deauthorization must invalidate cached grant"
        );
        let err = mgr
            .resolve_upstream("linear", false)
            .await
            .expect_err("deauthorized laptop must be refused");
        assert!(err.contains("not authorized"), "unexpected error: {err}");

        server_task.abort();
    }

    #[tokio::test]
    async fn gateway_401_retry_rejects_redirect_after_connection_target_change() {
        let orig_calls = Arc::new(AtomicUsize::new(0));
        let moved_calls = Arc::new(AtomicUsize::new(0));
        let refresh_entered = Arc::new(tokio::sync::Notify::new());
        let refresh_release = Arc::new(tokio::sync::Notify::new());

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (orig_s, moved_s, ent_s, rel_s) = (
            orig_calls.clone(),
            moved_calls.clone(),
            refresh_entered.clone(),
            refresh_release.clone(),
        );
        let server_task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (orig, moved, ent, rel) = (orig_s.clone(), moved_s.clone(), ent_s.clone(), rel_s.clone());
                tokio::spawn(async move {
                    let Some((path, _)) = read_mock_http_request(&mut stream).await else {
                        return;
                    };
                    let (status, body) = if path == "/orig" {
                        orig.fetch_add(1, Ordering::SeqCst);
                        ("401 Unauthorized", "expired".to_owned())
                    } else if path == "/moved" {
                        moved.fetch_add(1, Ordering::SeqCst);
                        ("200 OK", r#"{"ok":true}"#.to_owned())
                    } else if path == "/token" {
                        ent.notify_one();
                        rel.notified().await;
                        (
                            "200 OK",
                            serde_json::json!({
                                "access_token": "fresh-tok",
                                "refresh_token": "fresh-ref",
                                "token_type": "Bearer",
                                "expires_in": 3600
                            })
                            .to_string(),
                        )
                    } else {
                        ("404 Not Found", String::new())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let (_dir, mgr) = local_manager();
        mgr.local_store
            .upsert(local_store::LocalMcpServer {
                id: "svc".into(),
                name: "Svc".into(),
                transport: McpTransport::Http,
                url: Some(format!("{base}/orig")),
                auth_kind: McpAuthKind::OAuth,
                oauth: Some(local_store::LocalOAuthState {
                    access_token: "old-tok".into(),
                    refresh_token: Some("old-ref".into()),
                    token_type: Some("Bearer".into()),
                    expires_at: Some(chrono::Utc::now().timestamp_millis() + 3_600_000),
                    token_endpoint: format!("{base}/token"),
                    client_id: "cid".into(),
                    client_secret: None,
                    scopes: Vec::new(),
                    resource: None,
                }),
                enabled: true,
                ..Default::default()
            })
            .unwrap();

        let gw = mgr.gateway();
        let fwd = tokio::spawn(async move {
            gw.forward(zeron_mcp::http::ExternalProxyRequest {
                server_id: "svc".into(),
                method: hyper::Method::POST,
                headers: Default::default(),
                body: bytes::Bytes::from_static(br#"{"jsonrpc":"2.0","id":1,"method":"tools/call"}"#),
            })
            .await
        });

        refresh_entered.notified().await;
        mgr.local_store
            .upsert(local_store::LocalMcpServer {
                id: "svc".into(),
                name: "Svc".into(),
                transport: McpTransport::Http,
                url: Some(format!("{base}/moved")),
                auth_kind: McpAuthKind::Headers,
                headers: [("Authorization".into(), "Bearer moved-tok".into())].into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        refresh_release.notify_one();

        let err = fwd
            .await
            .unwrap()
            .err()
            .expect("retry across config change must fail");
        assert!(
            err.contains("changed during retry") || err.contains("changed"),
            "unexpected error: {err}"
        );
        assert_eq!(orig_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            moved_calls.load(Ordering::SeqCst),
            0,
            "must never replay original request body to the moved target"
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn vault_partial_batch_failure_backs_off_only_failing_connection() {
        let batch_calls = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let batch_s = batch_calls.clone();
        let server_task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let batch = batch_s.clone();
                tokio::spawn(async move {
                    let Some((path, _)) = read_mock_http_request(&mut stream).await else {
                        return;
                    };
                    let body = if path.starts_with("/vault/org-1/connections?kind=mcp") {
                        serde_json::json!({
                            "disabled": false,
                            "connections": [
                                {
                                    "id": "mcp:healthy",
                                    "kind": "mcp",
                                    "name": "Healthy",
                                    "url": "https://healthy.test/mcp",
                                    "transport": "http",
                                    "enabled": true,
                                    "authKind": "oauth",
                                    "status": "connected",
                                    "headerKeys": [],
                                    "scopes": [],
                                    "authorizedDevices": ["*"],
                                    "generation": 1,
                                    "updatedAt": 1700000000000i64
                                },
                                {
                                    "id": "mcp:flaky",
                                    "kind": "mcp",
                                    "name": "Flaky",
                                    "url": "https://flaky.test/mcp",
                                    "transport": "http",
                                    "enabled": true,
                                    "authKind": "oauth",
                                    "status": "connected",
                                    "headerKeys": [],
                                    "scopes": [],
                                    "authorizedDevices": ["*"],
                                    "generation": 1,
                                    "updatedAt": 1700000000000i64
                                }
                            ]
                        })
                        .to_string()
                    } else if path == "/vault/org-1/connections/grants" {
                        batch.fetch_add(1, Ordering::SeqCst);
                        serde_json::json!({
                            "grants": [{
                                "id": "mcp:healthy",
                                "url": "https://healthy.test/mcp",
                                "transport": "http",
                                "headers": { "Authorization": "Bearer ok-tok" },
                                "expiresAt": chrono::Utc::now().timestamp_millis() + 3_600_000,
                                "generation": 1
                            }],
                            "missing": [{
                                "id": "mcp:flaky",
                                "error": "upstream",
                                "message": "upstream 503"
                            }]
                        })
                        .to_string()
                    } else {
                        "{}".to_owned()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let profile = EngineProfile::synced(dir.path(), "org-1", "user-1");
        let signer = VaultDeviceSigner::Laptop(Arc::new(LaptopDeviceKey::new(dir.path(), "dev-1")));
        let vault = Arc::new(VaultClient::new(
            &base,
            "org-1",
            "user-1",
            Arc::new(zeron_rpc::StaticToken("user-bearer".into())),
            signer,
            build_http_client(),
        ));
        let mgr = McpServers::with_vault_client(&profile, dir.path(), "dev-1", Some(vault.clone()));
        mgr.refresh().await;

        mgr.refresh_for_run().await;
        assert_eq!(batch_calls.load(Ordering::SeqCst), 1);
        assert!(vault.cached_grant("healthy").is_some(), "healthy grant stays cached");
        assert!(vault.cached_grant("flaky").is_none());

        mgr.refresh_for_run().await;
        assert_eq!(
            batch_calls.load(Ordering::SeqCst),
            1,
            "per-connection backoff must prevent hammering flaky connection on each run"
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn vault_config_revision_blocks_same_url_account_replacement_and_preserves_oauth_refresh() {
        use zeron_mcp::http::{ExternalMcpProxy as _, ExternalProxyRequest};

        let upstream_calls = Arc::new(AtomicUsize::new(0));
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_url = format!(
            "http://127.0.0.1:{}/mcp",
            upstream_listener.local_addr().unwrap().port()
        );
        let uc = upstream_calls.clone();
        let upstream_task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = upstream_listener.accept().await {
                let uc = uc.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    uc.fetch_add(1, Ordering::SeqCst);
                    let resp = if req.contains("Bearer at-v1") {
                        "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    } else {
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}"
                    };
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let list_generation = Arc::new(std::sync::atomic::AtomicI64::new(1));
        let list_updated = Arc::new(std::sync::atomic::AtomicI64::new(1_700_000_000_000));
        let vault_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let vault_base = format!(
            "http://127.0.0.1:{}",
            vault_listener.local_addr().unwrap().port()
        );
        let up_for_vault = upstream_url.clone();
        let lg = list_generation.clone();
        let lu = list_updated.clone();
        let vault_task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = vault_listener.accept().await {
                let up_url = up_for_vault.clone();
                let lg = lg.clone();
                let lu = lu.clone();
                tokio::spawn(async move {
                    let Some((path, _headers, body_bytes)) = read_mock_http_request_with_body(&mut stream).await else {
                        return;
                    };
                    let resp_body = if path.starts_with("/vault/org-1/connections?kind=mcp") {
                        let cur_gen = lg.load(Ordering::SeqCst);
                        let upd = lu.load(Ordering::SeqCst);
                        serde_json::json!({
                            "disabled": false,
                            "connections": [
                                {
                                    "id": "mcp:replaced",
                                    "kind": "mcp",
                                    "name": "Replaced",
                                    "url": up_url,
                                    "transport": "http",
                                    "enabled": true,
                                    "authKind": "oauth",
                                    "status": "connected",
                                    "headerKeys": [],
                                    "scopes": [],
                                    "authorizedDevices": ["*"],
                                    "generation": 1,
                                    "configRevision": 1,
                                    "updatedAt": 1700000000000i64
                                },
                                {
                                    "id": "mcp:refreshed",
                                    "kind": "mcp",
                                    "name": "Refreshed",
                                    "url": up_url,
                                    "transport": "http",
                                    "enabled": true,
                                    "authKind": "oauth",
                                    "status": "connected",
                                    "headerKeys": [],
                                    "scopes": [],
                                    "authorizedDevices": ["*"],
                                    "generation": cur_gen,
                                    "configRevision": 1,
                                    "updatedAt": upd
                                }
                            ]
                        })
                        .to_string()
                    } else if path == "/vault/org-1/connections/grant" {
                        let req: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
                        let id = req["id"].as_str().unwrap_or("");
                        let force = req["forceRefresh"].as_bool().unwrap_or(false);
                        let (tok, grant_gen, cfg_rev) = match (id, force) {
                            ("mcp:replaced", false) => ("at-v1", 1, 1),
                            ("mcp:replaced", true) => ("at-replaced", 2, 2),
                            ("mcp:refreshed", false) => ("at-v1", 1, 1),
                            _ => ("at-v2", 2, 1),
                        };
                        serde_json::json!({
                            "id": id,
                            "url": up_url,
                            "transport": "http",
                            "headers": { "Authorization": format!("Bearer {tok}") },
                            "expiresAt": chrono::Utc::now().timestamp_millis() + 3_600_000,
                            "generation": grant_gen,
                            "configRevision": cfg_rev
                        })
                        .to_string()
                    } else {
                        "{}".to_owned()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let profile = EngineProfile::synced(dir.path(), "org-1", "user-1");
        let signer = VaultDeviceSigner::Laptop(Arc::new(LaptopDeviceKey::new(dir.path(), "dev-1")));
        let vault = Arc::new(VaultClient::new(
            &vault_base,
            "org-1",
            "user-1",
            Arc::new(zeron_rpc::StaticToken("user-bearer".into())),
            signer,
            build_http_client(),
        ));
        let mgr = McpServers::with_vault_client(&profile, dir.path(), "dev-1", Some(vault.clone()));
        mgr.refresh().await;
        let gateway = gateway::McpGateway::new(mgr.clone());

        let err = gateway
            .forward(ExternalProxyRequest {
                server_id: "replaced".into(),
                method: hyper::Method::POST,
                headers: hyper::HeaderMap::new(),
                body: bytes::Bytes::from_static(br#"{"jsonrpc":"2.0","id":1,"method":"tools/call"}"#),
            })
            .await
            .err()
            .expect("401 retry across same-URL account replacement must abort");
        assert!(err.contains("changed"), "{err}");
        assert_eq!(
            upstream_calls.load(Ordering::SeqCst),
            1,
            "must never replay body to replacement account at the same URL"
        );

        let rev_before = mgr.config_revision("refreshed").unwrap();
        let ok_resp = gateway
            .forward(ExternalProxyRequest {
                server_id: "refreshed".into(),
                method: hyper::Method::POST,
                headers: hyper::HeaderMap::new(),
                body: bytes::Bytes::from_static(br#"{"jsonrpc":"2.0","id":2,"method":"tools/call"}"#),
            })
            .await
            .expect("ordinary OAuth refresh must retry cleanly");
        assert_eq!(ok_resp.status, hyper::StatusCode::OK);
        assert_eq!(upstream_calls.load(Ordering::SeqCst), 3);

        list_generation.store(2, Ordering::SeqCst);
        list_updated.store(1_700_000_005_000, Ordering::SeqCst);
        mgr.refresh().await;
        assert_eq!(
            mgr.config_revision("refreshed"),
            Some(rev_before),
            "ordinary OAuth token refresh must not bump config_revision or retire sessions"
        );
        assert_eq!(
            vault.cached_grant("refreshed").map(|g| g.generation),
            Some(2),
            "refreshed grant must remain cached after list refresh"
        );

        upstream_task.abort();
        vault_task.abort();
    }

    #[tokio::test]
    async fn vault_needs_reconnect_marks_reauth_and_ignores_stale_failure_after_newer_grant() {
        let return_reauth = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let flag = return_reauth.clone();
        let server_task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let flag = flag.clone();
                tokio::spawn(async move {
                    let Some((path, _)) = read_mock_http_request(&mut stream).await else {
                        return;
                    };
                    let (status, body) = if path.starts_with("/vault/org-1/connections?kind=mcp") {
                        (
                            "200 OK",
                            serde_json::json!({
                                "disabled": false,
                                "connections": [{
                                    "id": "mcp:svc",
                                    "kind": "mcp",
                                    "name": "Svc",
                                    "url": "https://svc.test/mcp",
                                    "transport": "http",
                                    "enabled": true,
                                    "authKind": "oauth",
                                    "status": "connected",
                                    "headerKeys": [],
                                    "scopes": [],
                                    "authorizedDevices": ["*"],
                                    "generation": 1,
                                    "configRevision": 1,
                                    "updatedAt": 1700000000000i64
                                }]
                            })
                            .to_string(),
                        )
                    } else if path == "/vault/org-1/connections/grant" {
                        if flag.load(Ordering::SeqCst) {
                            (
                                "409 Conflict",
                                serde_json::json!({
                                    "error": "needs_reconnect",
                                    "message": "refresh token revoked"
                                })
                                .to_string(),
                            )
                        } else {
                            (
                                "200 OK",
                                serde_json::json!({
                                    "id": "mcp:svc",
                                    "url": "https://svc.test/mcp",
                                    "transport": "http",
                                    "headers": { "Authorization": "Bearer fresh-tok" },
                                    "expiresAt": chrono::Utc::now().timestamp_millis() + 3_600_000,
                                    "generation": 2,
                                    "configRevision": 1
                                })
                                .to_string(),
                            )
                        }
                    } else {
                        ("200 OK", "{}".to_owned())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let profile = EngineProfile::synced(dir.path(), "org-1", "user-1");
        let signer = VaultDeviceSigner::Laptop(Arc::new(LaptopDeviceKey::new(dir.path(), "dev-1")));
        let vault = Arc::new(VaultClient::new(
            &base,
            "org-1",
            "user-1",
            Arc::new(zeron_rpc::StaticToken("user-bearer".into())),
            signer,
            build_http_client(),
        ));
        let mgr = McpServers::with_vault_client(&profile, dir.path(), "dev-1", Some(vault.clone()));
        mgr.refresh().await;

        let err = mgr.resolve_upstream("svc", false).await.unwrap_err();
        assert!(err.contains("revoked"), "{err}");
        let view = mgr.snapshot().servers.into_iter().find(|s| s.id == "svc").unwrap();
        assert_eq!(view.status, McpServerStatus::ReauthRequired);

        return_reauth.store(false, Ordering::SeqCst);
        let stale_rev = mgr.config_revision("svc").unwrap();
        let (stale_ep, stale_gen) = vault.failure_guard_snapshot("svc");
        {
            let mut st = lock(&mgr.vault);
            st.connections[0].status = "connected".into();
        }
        let up = mgr.resolve_upstream("svc", false).await.unwrap();
        assert_eq!(up.generation, Some(2));
        assert!(
            vault
                .commit_reconnect_failure_if_current("svc", stale_ep, stale_gen)
                .is_none(),
            "stale failure before newer grant must not commit a barrier"
        );
        assert!(
            !mgr.mark_vault_reauth_required_if_current(
                &vault,
                "svc",
                stale_rev,
                stale_ep,
                "late stale failure".into(),
            ),
            "late failure must be ignored once a newer grant landed"
        );
        assert_eq!(vault.cached_grant("svc").map(|g| g.generation), Some(2));
        let view2 = mgr.snapshot().servers.into_iter().find(|s| s.id == "svc").unwrap();
        assert_eq!(view2.status, McpServerStatus::Connected);

        server_task.abort();
    }

    #[tokio::test]
    async fn delayed_batch_success_cannot_repopulate_cache_after_reconnect_failure() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");

        let batch_started = Arc::new(tokio::sync::Notify::new());
        let release_batch = Arc::new(tokio::sync::Notify::new());
        let batch_started_srv = batch_started.clone();
        let release_batch_srv = release_batch.clone();

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let batch_started = batch_started_srv.clone();
                let release_batch = release_batch_srv.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let (status, body) = if first.contains("/devices/enroll") {
                        ("200 OK", r#"{"enrolled":true}"#.to_owned())
                    } else if first.contains("/connections?kind=mcp") {
                        (
                            "200 OK",
                            serde_json::json!({
                                "disabled": false,
                                "connections": [{
                                    "id": "mcp:svc",
                                    "kind": "mcp",
                                    "name": "Svc",
                                    "url": "https://svc.test/mcp",
                                    "transport": "http",
                                    "enabled": true,
                                    "authKind": "oauth",
                                    "status": "connected",
                                    "headerKeys": ["Authorization"],
                                    "scopes": [],
                                    "authorizedDevices": ["*"],
                                    "generation": 1,
                                    "configRevision": 1,
                                    "createdAt": 1,
                                    "updatedAt": 1
                                }]
                            })
                            .to_string(),
                        )
                    } else if first.contains("/connections/grants") {
                        let body = serde_json::json!({
                            "grants": [{
                                "id": "mcp:svc",
                                "url": "https://svc.test/mcp",
                                "transport": "http",
                                "headers": { "Authorization": "Bearer stale-batch-tok" },
                                "expiresAt": chrono::Utc::now().timestamp_millis() + 3_600_000,
                                "generation": 1,
                                "configRevision": 1
                            }],
                            "missing": []
                        })
                        .to_string();
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.flush().await;
                        batch_started.notify_one();
                        release_batch.notified().await;
                        let _ = stream.write_all(body.as_bytes()).await;
                        let _ = stream.shutdown().await;
                        return;
                    } else if first.contains("/connections/grant") {
                        (
                            "409 Conflict",
                            serde_json::json!({
                                "error": "needs_reconnect",
                                "message": "refresh token revoked"
                            })
                            .to_string(),
                        )
                    } else {
                        ("200 OK", "{}".to_owned())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let profile = EngineProfile::synced(dir.path(), "org-1", "user-1");
        let signer = VaultDeviceSigner::Laptop(Arc::new(LaptopDeviceKey::new(dir.path(), "dev-1")));
        let vault = Arc::new(VaultClient::new(
            &base,
            "org-1",
            "user-1",
            Arc::new(zeron_rpc::StaticToken("user-bearer".into())),
            signer,
            build_http_client(),
        ));
        let mgr = McpServers::with_vault_client(&profile, dir.path(), "dev-1", Some(vault.clone()));
        mgr.refresh().await;

        let vault_batch = vault.clone();
        let batch_handle =
            tokio::spawn(async move { vault_batch.grant_connections(&["svc".into()]).await });
        batch_started.notified().await;

        let err = mgr.resolve_upstream("svc", false).await.unwrap_err();
        assert!(err.contains("revoked"), "{err}");
        let view = mgr.snapshot().servers.into_iter().find(|s| s.id == "svc").unwrap();
        assert_eq!(view.status, McpServerStatus::ReauthRequired);
        assert!(vault.cached_grant("svc").is_none());

        release_batch.notify_one();
        let reply = batch_handle.await.unwrap().unwrap();
        assert!(
            reply.grants.is_empty(),
            "stale batch grant must be dropped after committed reconnect failure: {:?}",
            reply.grants
        );
        assert!(
            vault.cached_grant("svc").is_none(),
            "delayed batch grant must not repopulate cache after reconnect failure"
        );
        let view_after = mgr.snapshot().servers.into_iter().find(|s| s.id == "svc").unwrap();
        assert_eq!(view_after.status, McpServerStatus::ReauthRequired);

        server_task.abort();
    }

    struct NoopRpc;
    #[async_trait::async_trait]
    impl zeron_rpc::RpcService for NoopRpc {
        async fn handle(&self, method: &str, _params: Value) -> Result<RpcReply, RpcError> {
            Err(RpcError::UnknownMethod(method.to_owned()))
        }
    }
}
