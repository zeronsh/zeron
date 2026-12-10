pub mod gateway;
pub mod local_store;
pub mod oauth;
pub mod pool;
pub mod presets;
mod requests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::stream::BoxStream;
use serde_json::Value;
use tokio::sync::watch;

use zeron_proto::{
    CancelMcpAuthRequest, DeleteMcpServerRequest, DisconnectMcpAuthRequest, McpAuthKind, McpHttp,
    McpPreset, McpServer, McpServerStatus, McpServerView, McpServersSnapshot, McpStorage,
    McpTransport, PollMcpAuthRequest, SetMcpServerEnabledRequest, StartMcpAuthRequest,
    UpsertMcpServerRequest,
};
use zeron_rpc::{RpcError, RpcReply, methods, parse_params};

use crate::doc_host::EdgeConfig;
use crate::profile::EngineProfile;

use self::gateway::McpGateway;
use self::local_store::{LocalMcpServer, LocalOAuthState, LocalStore};
use self::oauth::{OAuthCompletedTokens, OAuthFlowManager, StartFlowOptions};

pub(super) fn strip_mcp_prefix(id: &str) -> &str {
    id.strip_prefix("mcp:").unwrap_or(id)
}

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
            .finish()
    }
}

pub struct McpServers {
    local_store: LocalStore,
    presets: Vec<McpPreset>,
    oauth_flows: OAuthFlowManager,
    http: reqwest::Client,
    snapshot_tx: watch::Sender<McpServersSnapshot>,
    requests: Mutex<Vec<zeron_proto::McpRequestView>>,
    answering: Mutex<std::collections::HashSet<String>>,
    windows: Arc<std::sync::atomic::AtomicUsize>,
    pool: std::sync::OnceLock<Arc<pool::McpClientPool>>,
}

impl McpServers {
    pub fn new(
        profile: &EngineProfile,
        data_dir: &Path,
        _device_id: impl Into<String>,
        _edge: Option<&EdgeConfig>,
    ) -> Arc<Self> {
        let http = build_http_client();
        let local_store = LocalStore::open(local_store::store_path_for(profile, data_dir));
        let presets = presets::default_presets();
        let (snapshot_tx, _) = watch::channel(McpServersSnapshot::default());
        let manager = Arc::new(Self {
            local_store,
            presets,
            oauth_flows: OAuthFlowManager::new(),
            http,
            snapshot_tx,
            requests: Mutex::new(Vec::new()),
            answering: Mutex::default(),
            windows: Arc::default(),
            pool: std::sync::OnceLock::new(),
        });

        manager.publish_snapshot();
        manager
    }

    pub fn gateway(self: &Arc<Self>) -> Arc<dyn zeron_mcp::http::ExternalMcpProxy> {
        Arc::new(McpGateway::new(self.clone()))
    }

    pub fn pool(self: &Arc<Self>) -> Arc<pool::McpClientPool> {
        self.pool
            .get_or_init(|| pool::McpClientPool::new(self))
            .clone()
    }

    pub fn external_pool(self: &Arc<Self>) -> Arc<dyn zeron_mcp::ExternalMcpPool> {
        self.pool()
    }

    pub(super) fn local_server(&self, id: &str) -> Option<LocalMcpServer> {
        self.local_store.get(id)
    }

    pub(super) fn config_revision(&self, id: &str) -> Option<u64> {
        self.local_store.get(id).map(|local| local.config_revision)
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

    pub async fn refresh_for_run(&self) {}

    pub async fn refresh(&self) -> McpServersSnapshot {
        self.publish_snapshot()
    }

    fn build_snapshot(&self) -> McpServersSnapshot {
        let mut seen = HashSet::new();
        let mut servers = Vec::new();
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
            storage: McpStorage::Local,
            vault_available: false,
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
            });
        }

        Err(format!("MCP server '{server_id}' not found"))
    }

    pub fn extra_mcp_servers(
        &self,
        endpoint: Option<&zeron_mcp::http::McpHttpServer>,
        origin: Option<&zeron_mcp::Origin>,
    ) -> (Vec<McpServer>, Vec<zeron_mcp::http::Grant>) {
        self.build_extra_mcp_servers(endpoint, origin, true)
    }

    pub fn extra_mcp_server_descriptors(
        &self,
        endpoint: Option<&zeron_mcp::http::McpHttpServer>,
    ) -> Vec<McpServer> {
        self.build_extra_mcp_servers(endpoint, None, false).0
    }

    fn build_extra_mcp_servers(
        &self,
        endpoint: Option<&zeron_mcp::http::McpHttpServer>,
        origin: Option<&zeron_mcp::Origin>,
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

                let was = self.local_store.get(&id).and_then(|s| s.url);
                if was.is_some_and(|was| gateway::url_origin(&was) != gateway::url_origin(&raw_url)) {
                    self.oauth_flows.cancel_for_server(&id);
                }

                self.upsert_local_remote_server(&id, name, &raw_url, req)?;
                self.invalidate_pool_server(&id);
                Ok(self.publish_snapshot())
            }
        }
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
        Err(format!("MCP server '{id}' not found"))
    }

    pub async fn delete_server(&self, id: &str) -> Result<McpServersSnapshot, String> {
        let id = strip_mcp_prefix(id.trim());
        self.oauth_flows.cancel_for_server(id);

        if !self.local_store.delete(id)? {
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
        Err(format!("MCP server '{id}' not found"))
    }

    pub async fn start_auth(
        self: &Arc<Self>,
        req: StartMcpAuthRequest,
    ) -> Result<zeron_proto::StartMcpAuthResponse, String> {
        let id = strip_mcp_prefix(req.id.trim()).to_owned();
        let Some(local) = self.local_store.get(&id) else {
            return Err(format!("MCP server '{id}' not found"));
        };
        if local.transport == McpTransport::Stdio {
            return Err(format!("MCP server '{id}' uses stdio and does not support OAuth"));
        }
        let server_url = local
            .url
            .filter(|u| !u.trim().is_empty())
            .ok_or_else(|| format!("MCP server '{id}' has no URL"))?;
        let server_name = local.name;

        let client_id = req
            .client_id
            .filter(|s| !s.trim().is_empty())
            .or(local.oauth_client_id);
        let client_secret = req
            .client_secret
            .filter(|s| !s.is_empty())
            .or(local.oauth_client_secret);
        let scopes = if !req.scopes.is_empty() {
            req.scopes
        } else {
            local.oauth_scopes
        };

        let me_complete = self.clone();
        let complete_id = id.clone();
        let on_complete: oauth::OnOAuthComplete = Arc::new(move |tokens: OAuthCompletedTokens| {
            let me = me_complete.clone();
            let server_id = complete_id.clone();
            Box::pin(async move { me.persist_oauth_completion(&server_id, tokens).await })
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
        tokens: OAuthCompletedTokens,
    ) -> Result<(), String> {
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

    struct NoopRpc;
    #[async_trait::async_trait]
    impl zeron_rpc::RpcService for NoopRpc {
        async fn handle(&self, method: &str, _params: Value) -> Result<RpcReply, RpcError> {
            Err(RpcError::UnknownMethod(method.to_owned()))
        }
    }
}
