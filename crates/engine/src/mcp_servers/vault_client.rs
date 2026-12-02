//! Vault Connections HTTP client & Ed25519 device enrollment/grant signing.
//!
//! Matches `edge/src/vault-routes.ts`, `edge/vault/src/api.ts`, and
//! `edge/vault/src/devices.ts` verbatim:
//! - Cloud runners reuse [`RunnerIdentity`]'s Ed25519 key & `deviceId`.
//! - Laptops lazily load or generate an Ed25519 PKCS#8 key at
//!   `{data_dir}/vault-device-key` (`0600`), enroll via
//!   `POST /vault/{orgId}/devices/enroll`, and re-enroll once if a grant
//!   returns `device_unknown` / `not_enrolled`.
//! - Grant message format:
//!   `"zeron-vault-grant\n{userId}\n{deviceId}\n{subject}\n{ts}"`
//!   where `subject` is `"conn:mcp:{id}"` (single) or
//!   `"conns:{sorted_ids.join(',')}"` (batch).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};

use zeron_proto::{
    McpAuthKind, McpServerStatus, McpServerView, McpStorage, McpTransport,
};
use zeron_rpc::TokenSource;

use crate::http_error::describe_http_error;
use crate::now_ms;
use crate::runner::{EdgeErrorBody, RunnerIdentity, write_private_atomic};

const GRANT_DOMAIN: &str = "zeron-vault-grant";
const LAPTOP_KEY_FILE: &str = "vault-device-key";
/// Refresh cached OAuth grants when less than 60s remains before expiry.
const GRANT_EXPIRY_SLACK_MS: i64 = 60_000;
/// Cache static (non-expiring) grants for 5 minutes; mutations invalidate immediately.
const STATIC_GRANT_CACHE_TTL: Duration = Duration::from_secs(300);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Exact Ed25519 message verified by `edge/vault/src/devices.ts:grantMessage`.
pub fn vault_grant_message(user_id: &str, device_id: &str, subject: &str, ts: i64) -> String {
    format!("{GRANT_DOMAIN}\n{user_id}\n{device_id}\n{subject}\n{ts}")
}

/// Canonical Vault connection id for an MCP server (`mcp:{id}`).
pub fn mcp_connection_id(id: &str) -> String {
    if id.starts_with("mcp:") {
        id.to_owned()
    } else {
        format!("mcp:{id}")
    }
}

/// Strip the `mcp:` prefix from a Vault connection id.
pub fn strip_mcp_prefix(id: &str) -> &str {
    id.strip_prefix("mcp:").unwrap_or(id)
}

fn encoded_mcp_connection_id(id: &str) -> String {
    format!("mcp%3A{}", strip_mcp_prefix(id))
}

/// Error returned by Vault Connections HTTP calls.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct VaultClientError {
    pub code: Option<String>,
    pub status: Option<u16>,
    pub message: String,
    /// When a `needs_reconnect` failure was atomically committed as a cache
    /// barrier (evicting any stale grant and advancing the per-ID invalidation
    /// epoch so delayed older batch grants cannot repopulate the cache), holds
    /// the resulting post-barrier epoch `(global_epoch, per_id_epoch)`.
    pub committed_failure_epoch: Option<(u64, u64)>,
}

impl VaultClientError {
    fn other(message: impl Into<String>) -> Self {
        Self {
            code: None,
            status: None,
            message: message.into(),
            committed_failure_epoch: None,
        }
    }

    pub fn is_not_enrolled(&self) -> bool {
        matches!(
            self.code.as_deref(),
            Some("device_unknown") | Some("not_enrolled")
        )
    }

    pub fn is_device_revoked(&self) -> bool {
        self.code.as_deref() == Some("device_revoked")
    }

    pub fn is_needs_reconnect(&self) -> bool {
        self.code.as_deref() == Some("needs_reconnect")
    }

    /// Refused by the device's replay fence (`ts` not newer than its last):
    /// another signer of this device's (a provider grant) got there first.
    /// Signing again, later, goes through.
    pub fn is_stale(&self) -> bool {
        self.code.as_deref() == Some("stale")
    }
}

/// Wire type matching `VaultConnectionsView` in `edge/vault/src/api.ts`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultConnectionsView {
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub connections: Vec<VaultConnectionView>,
}

/// Wire type matching `VaultConnectionView` in `edge/vault/src/api.ts`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultConnectionView {
    pub id: String,
    #[serde(default)]
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub preset: Option<String>,
    pub url: String,
    #[serde(default)]
    pub transport: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub auth_kind: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub header_keys: Vec<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub account_label: Option<String>,
    #[serde(default)]
    pub authorized_devices: Vec<String>,
    #[serde(default)]
    pub generation: i64,
    #[serde(default)]
    pub config_revision: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub last_error: Option<String>,
}

impl VaultConnectionView {
    /// Convert a Vault connection view to a redacted [`McpServerView`].
    pub fn to_mcp_server_view(&self) -> McpServerView {
        let id = strip_mcp_prefix(&self.id).to_owned();
        let transport = match self.transport.as_str() {
            "sse" => McpTransport::Sse,
            _ => McpTransport::Http,
        };
        let auth_kind = match self.auth_kind.as_str() {
            "none" => McpAuthKind::None,
            "oauth" => McpAuthKind::OAuth,
            "headers" => {
                if self.header_keys.len() == 1
                    && self.header_keys[0].eq_ignore_ascii_case("authorization")
                {
                    McpAuthKind::Bearer
                } else {
                    McpAuthKind::Headers
                }
            }
            _ => McpAuthKind::OAuth,
        };
        let status = if !self.enabled {
            McpServerStatus::Disabled
        } else {
            match self.status.as_str() {
                "connected" => McpServerStatus::Connected,
                "needs_auth" => McpServerStatus::NeedsAuth,
                "reauth_required" => McpServerStatus::ReauthRequired,
                "error" => McpServerStatus::Error,
                _ => McpServerStatus::NeedsAuth,
            }
        };
        McpServerView {
            id,
            name: self.name.clone(),
            preset: self.preset.clone(),
            transport,
            url: Some(self.url.clone()),
            command: None,
            args: Vec::new(),
            env_keys: Vec::new(),
            auth_kind,
            header_keys: self.header_keys.clone(),
            enabled: self.enabled,
            storage: McpStorage::Vault,
            status,
            account_label: self.account_label.clone(),
            agent_name: String::new(),
            last_error: self.last_error.clone(),
            scopes: self.scopes.clone(),
            updated_at: self.updated_at,
        }
    }
}

/// Wire type matching `VaultConnectionMaterial` in `edge/vault/src/api.ts`.
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum VaultConnectionMaterial {
    Headers {
        headers: BTreeMap<String, String>,
    },
    #[serde(rename_all = "camelCase")]
    Oauth {
        access_token: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        refresh_token: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        token_type: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        expires_at: Option<i64>,
        token_endpoint: String,
        client_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        client_secret: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        scopes: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        resource: Option<String>,
    },
}

impl std::fmt::Debug for VaultConnectionMaterial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Headers { headers } => f
                .debug_struct("Headers")
                .field("header_keys", &headers.keys().collect::<Vec<_>>())
                .finish(),
            Self::Oauth {
                token_endpoint,
                client_id,
                expires_at,
                scopes,
                ..
            } => f
                .debug_struct("Oauth")
                .field("token_endpoint", token_endpoint)
                .field("client_id", client_id)
                .field("expires_at", expires_at)
                .field("scopes", scopes)
                .finish_non_exhaustive(),
        }
    }
}

/// Wire type matching `PutConnectionRequest` in `edge/vault/src/api.ts`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultPutConnectionRequest {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    pub auth_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<VaultConnectionMaterial>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorized_devices: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
}

/// Wire type matching `UpdateConnectionRequest` in `edge/vault/src/api.ts`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultUpdateConnectionRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorized_devices: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_label: Option<Option<String>>,
}

/// Wire type matching `ConnectionGrant` in `edge/vault/src/api.ts`.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultConnectionGrant {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub transport: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub generation: i64,
    #[serde(default)]
    pub config_revision: i64,
}

impl std::fmt::Debug for VaultConnectionGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultConnectionGrant")
            .field("id", &self.id)
            .field("url", &self.url)
            .field("transport", &self.transport)
            .field("header_keys", &self.headers.keys().collect::<Vec<_>>())
            .field("expires_at", &self.expires_at)
            .field("generation", &self.generation)
            .field("config_revision", &self.config_revision)
            .finish()
    }
}

/// Wire type matching `ConnectionGrantManyReply` in `edge/vault/src/api.ts`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultConnectionGrantManyReply {
    #[serde(default)]
    pub grants: Vec<VaultConnectionGrant>,
    #[serde(default)]
    pub missing: Vec<VaultConnectionGrantMissing>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultConnectionGrantMissing {
    pub id: String,
    pub error: String,
    pub message: String,
    /// Set when a `needs_reconnect` miss was atomically committed as a cache
    /// barrier (evicting stale cache + advancing the per-ID epoch).
    #[serde(skip)]
    pub committed_failure_epoch: Option<(u64, u64)>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct EnrollDeviceBody<'a> {
    device_id: &'a str,
    kind: &'a str,
    public_key: &'a str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConnectionGrantBody {
    id: String,
    device_id: String,
    ts: i64,
    sig: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    force_refresh: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed_generation: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConnectionGrantManyBody {
    ids: Vec<String>,
    device_id: String,
    ts: i64,
    sig: String,
}

#[derive(Debug, Deserialize)]
struct DeleteReply {
    #[serde(default)]
    deleted: bool,
}

/// Lazily loaded/generated Ed25519 keypair for a laptop/headless device.
pub struct LaptopDeviceKey {
    device_id: String,
    key_path: PathBuf,
    key: Mutex<Option<Arc<Ed25519KeyPair>>>,
    last_ts: Mutex<i64>,
    enrolled: AtomicBool,
}

impl LaptopDeviceKey {
    pub fn new(data_dir: &Path, device_id: impl Into<String>) -> Self {
        Self {
            device_id: device_id.into(),
            key_path: data_dir.join(LAPTOP_KEY_FILE),
            key: Mutex::new(None),
            last_ts: Mutex::new(0),
            enrolled: AtomicBool::new(false),
        }
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// Load `{data_dir}/vault-device-key` if present, otherwise generate a new
    /// Ed25519 PKCS#8 keypair and persist it atomically at `0600`.
    pub fn keypair(&self) -> Result<Arc<Ed25519KeyPair>, VaultClientError> {
        let mut slot = lock(&self.key);
        if let Some(existing) = slot.as_ref() {
            return Ok(existing.clone());
        }
        let pair = match std::fs::read(&self.key_path) {
            Ok(bytes) => Ed25519KeyPair::from_pkcs8(&bytes).map_err(|err| {
                VaultClientError::other(format!(
                    "invalid vault device key {}: {err}",
                    self.key_path.display()
                ))
            })?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                self.generate_and_persist()?
            }
            Err(err) => {
                return Err(VaultClientError::other(format!(
                    "read vault device key {}: {err}",
                    self.key_path.display()
                )));
            }
        };
        let pair = Arc::new(pair);
        *slot = Some(pair.clone());
        Ok(pair)
    }

    /// Generate a fresh Ed25519 keypair (e.g., after a previous key was revoked)
    /// and atomically replace `{data_dir}/vault-device-key` at `0600`.
    pub fn rotate(&self) -> Result<Arc<Ed25519KeyPair>, VaultClientError> {
        let mut slot = lock(&self.key);
        let pair = Arc::new(self.generate_and_persist()?);
        *slot = Some(pair.clone());
        self.enrolled.store(false, Ordering::Release);
        *lock(&self.last_ts) = 0;
        Ok(pair)
    }

    fn generate_and_persist(&self) -> Result<Ed25519KeyPair, VaultClientError> {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| VaultClientError::other("generate Ed25519 vault device key failed"))?;
        write_private_atomic(&self.key_path, pkcs8.as_ref()).map_err(|err| {
            VaultClientError::other(format!(
                "write vault device key {}: {err}",
                self.key_path.display()
            ))
        })?;
        Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|err| VaultClientError::other(format!("decode generated vault key: {err}")))
    }

    pub fn public_key_b64url(&self) -> Result<String, VaultClientError> {
        let pair = self.keypair()?;
        Ok(B64URL.encode(pair.public_key().as_ref()))
    }

    pub fn next_ts(&self) -> i64 {
        let mut last = lock(&self.last_ts);
        let ts = now_ms().max(*last + 1);
        *last = ts;
        ts
    }

    pub fn sign(&self, message: &str) -> Result<String, VaultClientError> {
        let pair = self.keypair()?;
        Ok(B64URL.encode(pair.sign(message.as_bytes()).as_ref()))
    }

    pub fn is_enrolled(&self) -> bool {
        self.enrolled.load(Ordering::Acquire)
    }

    pub fn set_enrolled(&self, enrolled: bool) {
        self.enrolled.store(enrolled, Ordering::Release);
    }
}

/// Ed25519 signer used to authenticate Vault connection grant requests.
#[derive(Clone)]
pub enum VaultDeviceSigner {
    Runner(Arc<RunnerIdentity>),
    Laptop(Arc<LaptopDeviceKey>),
}

impl VaultDeviceSigner {
    pub fn device_id(&self) -> &str {
        match self {
            Self::Runner(id) => id.device_id(),
            Self::Laptop(key) => key.device_id(),
        }
    }

    pub fn is_laptop(&self) -> bool {
        matches!(self, Self::Laptop(_))
    }

    pub fn next_ts(&self) -> i64 {
        match self {
            Self::Runner(id) => id.next_ts(),
            Self::Laptop(key) => key.next_ts(),
        }
    }

    pub fn sign_grant(
        &self,
        user_id: &str,
        subject: &str,
    ) -> Result<(i64, String), VaultClientError> {
        let ts = self.next_ts();
        let message = vault_grant_message(user_id, self.device_id(), subject, ts);
        let sig = match self {
            Self::Runner(id) => id.sign(&message),
            Self::Laptop(key) => key.sign(&message)?,
        };
        Ok((ts, sig))
    }
}

#[derive(Clone)]
struct CachedGrant {
    grant: VaultConnectionGrant,
    fetched_at: Instant,
}

impl CachedGrant {
    fn is_fresh(&self, now: i64) -> bool {
        match self.grant.expires_at {
            Some(exp) => exp - now > GRANT_EXPIRY_SLACK_MS,
            None => self.fetched_at.elapsed() < STATIC_GRANT_CACHE_TTL,
        }
    }
}

/// Maximum retries when the edge device replay fence answers `stale`.
const MAX_STALE_RETRIES: usize = 3;
/// Maximum connection IDs per `/connections/grants` batch (matches edge validator).
const MAX_VAULT_GRANT_BATCH: usize = 100;

/// Single lock-protected cache + invalidation epoch state so epoch validation
/// and grant publication are strictly atomic (an invalidation can never slip
/// between checking the epoch and inserting into the cache).
#[derive(Default)]
struct GrantCacheState {
    grants: HashMap<String, CachedGrant>,
    per_id_epochs: HashMap<String, u64>,
    global_epoch: u64,
}

impl GrantCacheState {
    fn epoch_for(&self, short_id: &str) -> (u64, u64) {
        (
            self.global_epoch,
            self.per_id_epochs.get(short_id).copied().unwrap_or(0),
        )
    }
}

/// Client for `/vault/{orgId}/connections/*` and laptop device enrollment.
pub struct VaultClient {
    edge_url: String,
    org_id: String,
    user_id: String,
    tokens: Arc<dyn TokenSource>,
    signer: VaultDeviceSigner,
    http: reqwest::Client,
    grant_state: Mutex<GrantCacheState>,
    /// Per-server single-flight mutexes so concurrent callers (e.g. parallel
    /// tool calls hitting 401 together) coalesce onto one Vault grant request.
    inflight_grants: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    enroll_lock: tokio::sync::Mutex<()>,
    /// Held from signing a laptop grant request until its answer: the vault's
    /// replay fence takes only a `ts` newer than the device's last. Cloud
    /// runners share [`RunnerIdentity::lock_grant`] with `CredentialBroker`
    /// instead so both signers stay ordered.
    grant_lock: tokio::sync::Mutex<()>,
}

impl VaultClient {
    pub fn new(
        edge_url: impl Into<String>,
        org_id: impl Into<String>,
        user_id: impl Into<String>,
        tokens: Arc<dyn TokenSource>,
        signer: VaultDeviceSigner,
        http: reqwest::Client,
    ) -> Self {
        Self {
            edge_url: edge_url.into().trim_end_matches('/').to_owned(),
            org_id: org_id.into(),
            user_id: user_id.into(),
            tokens,
            signer,
            http,
            grant_state: Mutex::new(GrantCacheState::default()),
            inflight_grants: Mutex::new(HashMap::new()),
            enroll_lock: tokio::sync::Mutex::new(()),
            grant_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn epoch_for(&self, id: &str) -> (u64, u64) {
        let short = strip_mcp_prefix(id);
        lock(&self.grant_state).epoch_for(short)
    }

    /// Snapshot both `(epoch, cached_generation)` atomically under `grant_state`
    /// so conditional `needs_reconnect` publication can detect both invalidations
    /// and newer grants cached while a failing request was in flight.
    pub fn failure_guard_snapshot(&self, id: &str) -> ((u64, u64), Option<i64>) {
        let short = strip_mcp_prefix(id);
        let st = lock(&self.grant_state);
        (
            st.epoch_for(short),
            st.grants.get(short).map(|c| c.grant.generation),
        )
    }

    /// Atomically commit a `needs_reconnect` failure barrier ONLY IF the cache
    /// invalidation epoch still equals `expected_epoch` AND no newer grant has
    /// been cached (`generation > max_generation`, or any grant when
    /// `max_generation` is `None`).
    ///
    /// Evicts any stale cached grant AND advances the per-ID invalidation epoch
    /// so any delayed older single or batch success started before this barrier
    /// cannot repopulate the cache. Returns the post-barrier epoch so the caller
    /// can atomically check [`Self::is_failure_barrier_current`] when publishing
    /// `reauth_required`.
    pub fn commit_reconnect_failure_if_current(
        &self,
        id: &str,
        expected_epoch: (u64, u64),
        max_generation: Option<i64>,
    ) -> Option<(u64, u64)> {
        let short = strip_mcp_prefix(id);
        let mut st = lock(&self.grant_state);
        if st.epoch_for(short) != expected_epoch {
            return None;
        }
        if let Some(existing) = st.grants.get(short) {
            match max_generation {
                Some(max_gen) if existing.grant.generation > max_gen => return None,
                None => return None,
                Some(_) => {}
            }
        }
        st.grants.remove(short);
        let next_id_epoch = {
            let entry = st.per_id_epochs.entry(short.to_owned()).or_insert(0);
            *entry = entry.saturating_add(1);
            *entry
        };
        Some((st.global_epoch, next_id_epoch))
    }

    /// True iff `committed_epoch` (returned by [`Self::commit_reconnect_failure_if_current`])
    /// is still the current invalidation epoch for `id` AND no subsequent
    /// grant has populated the cache since the barrier was committed.
    pub fn is_failure_barrier_current(&self, id: &str, committed_epoch: (u64, u64)) -> bool {
        let short = strip_mcp_prefix(id);
        let st = lock(&self.grant_state);
        st.epoch_for(short) == committed_epoch && !st.grants.contains_key(short)
    }

    #[cfg(test)]
    pub(crate) fn cached_grant(&self, id: &str) -> Option<VaultConnectionGrant> {
        let short = strip_mcp_prefix(id);
        lock(&self.grant_state)
            .grants
            .get(short)
            .map(|c| c.grant.clone())
    }

    fn prune_idle_inflight_locks(&self) {
        let mut map = lock(&self.inflight_grants);
        map.retain(|_, mutex| Arc::strong_count(mutex) > 1 || mutex.try_lock().is_err());
    }

    async fn lock_signing_order(&self) -> tokio::sync::MutexGuard<'_, ()> {
        match &self.signer {
            VaultDeviceSigner::Runner(identity) => identity.lock_grant().await,
            VaultDeviceSigner::Laptop(_) => self.grant_lock.lock().await,
        }
    }

    fn inflight_lock_for(&self, short_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = lock(&self.inflight_grants);
        map.entry(short_id.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// Return the subset of `ids` whose cached grant is missing or expiring.
    pub fn uncached_ids<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let now = now_ms();
        let st = lock(&self.grant_state);
        ids.into_iter()
            .filter_map(|id| {
                let short = strip_mcp_prefix(id);
                let fresh = st.grants.get(short).is_some_and(|c| c.is_fresh(now));
                (!fresh).then(|| short.to_owned())
            })
            .collect()
    }

    pub fn org_id(&self) -> &str {
        &self.org_id
    }

    pub fn user_id(&self) -> &str {
        &self.user_id
    }

    pub fn device_id(&self) -> &str {
        self.signer.device_id()
    }

    pub fn is_runner(&self) -> bool {
        !self.signer.is_laptop()
    }

    fn base_url(&self) -> String {
        format!("{}/vault/{}", self.edge_url, self.org_id)
    }

    async fn bearer(&self) -> Result<String, VaultClientError> {
        self.tokens
            .token()
            .await
            .map_err(|err| VaultClientError::other(format!("vault bearer unavailable: {err}")))
    }

    /// Atomically invalidate any cached grant for `id` and advance its epoch
    /// under the same state lock used for publication so older in-flight
    /// responses cannot resurrect or return stale credentials.
    pub fn invalidate_grant(&self, id: &str) {
        let short = strip_mcp_prefix(id);
        {
            let mut st = lock(&self.grant_state);
            let entry = st.per_id_epochs.entry(short.to_owned()).or_insert(0);
            *entry = entry.saturating_add(1);
            st.grants.remove(short);
        }
        self.prune_idle_inflight_locks();
    }

    /// Atomically clear all cached grants and advance the global invalidation epoch.
    pub fn clear_grants(&self) {
        {
            let mut st = lock(&self.grant_state);
            st.global_epoch = st.global_epoch.saturating_add(1);
            st.grants.clear();
        }
        self.prune_idle_inflight_locks();
    }

    /// Ensure this laptop device's Ed25519 key is enrolled with Vault.
    /// No-op for Cloud runners (enrolled during machine provisioning).
    pub async fn ensure_enrolled(&self) -> Result<(), VaultClientError> {
        let VaultDeviceSigner::Laptop(laptop) = &self.signer else {
            return Ok(());
        };
        if laptop.is_enrolled() {
            return Ok(());
        }
        let _guard = self.enroll_lock.lock().await;
        if laptop.is_enrolled() {
            return Ok(());
        }
        self.enroll_laptop(laptop).await
    }

    async fn enroll_laptop(&self, laptop: &LaptopDeviceKey) -> Result<(), VaultClientError> {
        let public_key = laptop.public_key_b64url()?;
        self.send_enroll(laptop.device_id(), &public_key).await?;
        laptop.set_enrolled(true);
        Ok(())
    }

    async fn send_enroll(&self, device_id: &str, public_key: &str) -> Result<(), VaultClientError> {
        let bearer = self.bearer().await?;
        let url = format!("{}/devices/enroll", self.base_url());
        let body = EnrollDeviceBody {
            device_id,
            kind: "laptop",
            public_key,
        };
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&bearer)
            .json(&body)
            .send()
            .await
            .map_err(|e| VaultClientError::other(describe_http_error(e)))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(parse_error_response(resp).await)
        }
    }

    /// `GET /vault/{orgId}/connections?kind=mcp`
    pub async fn list_connections(&self) -> Result<VaultConnectionsView, VaultClientError> {
        let bearer = self.bearer().await?;
        let url = format!("{}/connections?kind=mcp", self.base_url());
        let resp = self
            .http
            .get(&url)
            .bearer_auth(&bearer)
            .send()
            .await
            .map_err(|e| VaultClientError::other(describe_http_error(e)))?;
        parse_json_response(resp).await
    }

    /// `PUT /vault/{orgId}/connections/mcp%3A{id}`
    pub async fn put_connection(
        &self,
        id: &str,
        req: &VaultPutConnectionRequest,
    ) -> Result<VaultConnectionView, VaultClientError> {
        let bearer = self.bearer().await?;
        let url = format!("{}/connections/{}", self.base_url(), encoded_mcp_connection_id(id));
        let resp = self
            .http
            .put(&url)
            .bearer_auth(&bearer)
            .json(req)
            .send()
            .await
            .map_err(|e| VaultClientError::other(describe_http_error(e)))?;
        let view: VaultConnectionView = parse_json_response(resp).await?;
        self.invalidate_grant(id);
        Ok(view)
    }

    /// `PATCH /vault/{orgId}/connections/mcp%3A{id}`
    pub async fn update_connection(
        &self,
        id: &str,
        patch: &VaultUpdateConnectionRequest,
    ) -> Result<VaultConnectionView, VaultClientError> {
        let bearer = self.bearer().await?;
        let url = format!("{}/connections/{}", self.base_url(), encoded_mcp_connection_id(id));
        let resp = self
            .http
            .patch(&url)
            .bearer_auth(&bearer)
            .json(patch)
            .send()
            .await
            .map_err(|e| VaultClientError::other(describe_http_error(e)))?;
        let view: VaultConnectionView = parse_json_response(resp).await?;
        self.invalidate_grant(id);
        Ok(view)
    }

    /// `DELETE /vault/{orgId}/connections/mcp%3A{id}`
    pub async fn delete_connection(&self, id: &str) -> Result<bool, VaultClientError> {
        let bearer = self.bearer().await?;
        let url = format!("{}/connections/{}", self.base_url(), encoded_mcp_connection_id(id));
        let resp = self
            .http
            .delete(&url)
            .bearer_auth(&bearer)
            .send()
            .await
            .map_err(|e| VaultClientError::other(describe_http_error(e)))?;
        let reply: DeleteReply = parse_json_response(resp).await?;
        self.invalidate_grant(id);
        lock(&self.inflight_grants).remove(strip_mcp_prefix(id));
        Ok(reply.deleted)
    }

    /// `POST /vault/{orgId}/connections/mcp%3A{id}/disconnect`
    pub async fn disconnect_auth(&self, id: &str) -> Result<VaultConnectionView, VaultClientError> {
        let bearer = self.bearer().await?;
        let url = format!(
            "{}/connections/{}/disconnect",
            self.base_url(),
            encoded_mcp_connection_id(id)
        );
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&bearer)
            .send()
            .await
            .map_err(|e| VaultClientError::other(describe_http_error(e)))?;
        let view: VaultConnectionView = parse_json_response(resp).await?;
        self.invalidate_grant(id);
        Ok(view)
    }

    /// `POST /vault/{orgId}/connections/grant` with in-memory expiry cache,
    /// per-server single-flight coalescing, and automatic re-enrollment retry
    /// on laptops.
    pub async fn grant_connection(
        &self,
        id: &str,
        force_refresh: bool,
    ) -> Result<VaultConnectionGrant, VaultClientError> {
        self.grant_connection_with_generation(id, force_refresh, None)
            .await
    }

    /// Like [`Self::grant_connection`], carrying `failed_generation` when
    /// forcing a refresh after an upstream 401 so concurrent or cross-device
    /// callers never double-refresh a connection that already advanced.
    pub async fn grant_connection_with_generation(
        &self,
        id: &str,
        force_refresh: bool,
        failed_generation: Option<i64>,
    ) -> Result<VaultConnectionGrant, VaultClientError> {
        let short_id = strip_mcp_prefix(id);
        let cache_hit = || {
            let now = now_ms();
            let st = lock(&self.grant_state);
            let cached = st.grants.get(short_id)?;
            if !cached.is_fresh(now) {
                return None;
            }
            if !force_refresh {
                return Some(cached.grant.clone());
            }
            if failed_generation.is_some_and(|fg| cached.grant.generation > fg) {
                return Some(cached.grant.clone());
            }
            None
        };

        if let Some(hit) = cache_hit() {
            return Ok(hit);
        }

        // Single-flight per server id: concurrent misses or 401 retries wait
        // here, then reuse the grant fetched by the first caller.
        let gate = self.inflight_lock_for(short_id);
        let _inflight = gate.lock().await;
        if let Some(hit) = cache_hit() {
            return Ok(hit);
        }

        self.ensure_enrolled().await?;
        let full_id = mcp_connection_id(short_id);

        for attempt in 0..2 {
            let (start_epoch, start_cached_gen) = self.failure_guard_snapshot(short_id);
            let start_max_gen = match (failed_generation, start_cached_gen) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            };
            let mut result = self
                .send_grant_connection(&full_id, force_refresh, failed_generation)
                .await;
            for _ in 0..MAX_STALE_RETRIES {
                if !result.as_ref().is_err_and(VaultClientError::is_stale) {
                    break;
                }
                result = self
                    .send_grant_connection(&full_id, force_refresh, failed_generation)
                    .await;
            }
            if result
                .as_ref()
                .is_err_and(VaultClientError::is_not_enrolled)
                && self.signer.is_laptop()
            {
                if let VaultDeviceSigner::Laptop(laptop) = &self.signer {
                    laptop.set_enrolled(false);
                }
                self.ensure_enrolled().await?;
                result = self
                    .send_grant_connection(&full_id, force_refresh, failed_generation)
                    .await;
            }
            let grant = match result {
                Ok(grant) => grant,
                Err(mut err) => {
                    if err.is_needs_reconnect() {
                        // Commit the negative failure barrier ONCE: evict any
                        // stale grant and advance the per-ID epoch so delayed
                        // older batch successes cannot repopulate the cache.
                        err.committed_failure_epoch = self.commit_reconnect_failure_if_current(
                            short_id,
                            start_epoch,
                            start_max_gen,
                        );
                    }
                    return Err(err);
                }
            };

            // Atomically check epoch + generation under the exact same state
            // lock used by `invalidate_grant` / `clear_grants`. Never insert
            // AND never return a grant invalidated while in flight; return only
            // the winning grant or retry / fail stale.
            let mut st = lock(&self.grant_state);
            if st.epoch_for(short_id) != start_epoch {
                drop(st);
                if attempt == 0 {
                    continue;
                }
                return Err(VaultClientError {
                    code: Some("stale".into()),
                    status: Some(409),
                    message: format!(
                        "Vault connection '{short_id}' changed while fetching credentials; retry"
                    ),
                    committed_failure_epoch: None,
                });
            }
            if let Some(existing) = st.grants.get(short_id)
                && existing.grant.generation > grant.generation
            {
                return Ok(existing.grant.clone());
            }
            st.grants.insert(
                short_id.to_owned(),
                CachedGrant {
                    grant: grant.clone(),
                    fetched_at: Instant::now(),
                },
            );
            return Ok(grant);
        }
        unreachable!("loop returns on publish or retry exhaustion")
    }

    async fn send_grant_connection(
        &self,
        full_id: &str,
        force_refresh: bool,
        failed_generation: Option<i64>,
    ) -> Result<VaultConnectionGrant, VaultClientError> {
        let bearer = self.bearer().await?;
        let resp = {
            let _in_order = self.lock_signing_order().await;
            let subject = format!("conn:{full_id}");
            let (ts, sig) = self.signer.sign_grant(&self.user_id, &subject)?;
            let body = ConnectionGrantBody {
                id: full_id.to_owned(),
                device_id: self.signer.device_id().to_owned(),
                ts,
                sig,
                force_refresh: force_refresh.then_some(true),
                failed_generation: if force_refresh { failed_generation } else { None },
            };
            let url = format!("{}/connections/grant", self.base_url());
            self.http
                .post(&url)
                .bearer_auth(&bearer)
                .json(&body)
                .send()
                .await
                .map_err(|e| VaultClientError::other(describe_http_error(e)))?
        };
        parse_json_response(resp).await
    }

    /// `POST /vault/{orgId}/connections/grants` for a batch of server IDs,
    /// chunked to the edge's [`MAX_VAULT_GRANT_BATCH`] (100) limit with
    /// epoch-checked cache insertion so late batch responses cannot undo an
    /// intervening invalidation.
    pub async fn grant_connections(
        &self,
        ids: &[String],
    ) -> Result<VaultConnectionGrantManyReply, VaultClientError> {
        let mut sorted: Vec<String> = ids.iter().map(|id| mcp_connection_id(id)).collect();
        sorted.sort();
        sorted.dedup();
        if sorted.is_empty() {
            return Ok(VaultConnectionGrantManyReply {
                grants: Vec::new(),
                missing: Vec::new(),
            });
        }

        self.ensure_enrolled().await?;
        let mut all_grants = Vec::new();
        let mut all_missing = Vec::new();
        for chunk in sorted.chunks(MAX_VAULT_GRANT_BATCH) {
            let start_snapshots: HashMap<String, ((u64, u64), Option<i64>)> = {
                let st = lock(&self.grant_state);
                chunk
                    .iter()
                    .map(|full| {
                        let short = strip_mcp_prefix(full).to_owned();
                        let ep = st.epoch_for(&short);
                        let cached_gen = st.grants.get(&short).map(|c| c.grant.generation);
                        (short, (ep, cached_gen))
                    })
                    .collect()
            };

            let mut result = self.send_grant_connections(chunk).await;
            for _ in 0..MAX_STALE_RETRIES {
                if !result.as_ref().is_err_and(VaultClientError::is_stale) {
                    break;
                }
                result = self.send_grant_connections(chunk).await;
            }
            let reply = match result {
                Ok(reply) => reply,
                Err(err) if err.is_not_enrolled() && self.signer.is_laptop() => {
                    if let VaultDeviceSigner::Laptop(laptop) = &self.signer {
                        laptop.set_enrolled(false);
                    }
                    self.ensure_enrolled().await?;
                    self.send_grant_connections(chunk).await?
                }
                Err(err) => return Err(err),
            };

            let fetched_at = Instant::now();
            {
                let mut st = lock(&self.grant_state);
                for grant in reply.grants {
                    let short = strip_mcp_prefix(&grant.id);
                    if start_snapshots
                        .get(short)
                        .is_some_and(|&(ep, _)| st.epoch_for(short) == ep)
                    {
                        if let Some(existing) = st.grants.get(short)
                            && existing.grant.generation > grant.generation
                        {
                            all_grants.push(existing.grant.clone());
                        } else {
                            st.grants.insert(
                                short.to_owned(),
                                CachedGrant {
                                    grant: grant.clone(),
                                    fetched_at,
                                },
                            );
                            all_grants.push(grant);
                        }
                    }
                }
                // Drop batch misses whose epoch changed or where a newer grant
                // landed while in flight so a stale `needs_reconnect` cannot
                // evict a newer grant or mark a reconnected server `reauth_required`.
                for mut miss in reply.missing {
                    let short = strip_mcp_prefix(&miss.id);
                    if let Some(&(ep, start_gen)) = start_snapshots.get(short)
                        && st.epoch_for(short) == ep
                    {
                        let superseded_by_newer = st.grants.get(short).is_some_and(|c| match start_gen {
                            Some(max_g) => c.grant.generation > max_g,
                            None => true,
                        });
                        if !superseded_by_newer {
                            if miss.error == "needs_reconnect" {
                                st.grants.remove(short);
                                let next_id_epoch = {
                                    let entry = st.per_id_epochs.entry(short.to_owned()).or_insert(0);
                                    *entry = entry.saturating_add(1);
                                    *entry
                                };
                                miss.committed_failure_epoch =
                                    Some((st.global_epoch, next_id_epoch));
                            }
                            all_missing.push(miss);
                        }
                    }
                }
            }
        }
        Ok(VaultConnectionGrantManyReply {
            grants: all_grants,
            missing: all_missing,
        })
    }

    async fn send_grant_connections(
        &self,
        sorted_full_ids: &[String],
    ) -> Result<VaultConnectionGrantManyReply, VaultClientError> {
        let bearer = self.bearer().await?;
        let resp = {
            let _in_order = self.lock_signing_order().await;
            let subject = format!("conns:{}", sorted_full_ids.join(","));
            let (ts, sig) = self.signer.sign_grant(&self.user_id, &subject)?;
            let body = ConnectionGrantManyBody {
                ids: sorted_full_ids.to_vec(),
                device_id: self.signer.device_id().to_owned(),
                ts,
                sig,
            };
            let url = format!("{}/connections/grants", self.base_url());
            self.http
                .post(&url)
                .bearer_auth(&bearer)
                .json(&body)
                .send()
                .await
                .map_err(|e| VaultClientError::other(describe_http_error(e)))?
        };
        parse_json_response(resp).await
    }
}

async fn parse_json_response<T: serde::de::DeserializeOwned>(
    resp: reqwest::Response,
) -> Result<T, VaultClientError> {
    if !resp.status().is_success() {
        return Err(parse_error_response(resp).await);
    }
    resp.json::<T>()
        .await
        .map_err(|e| VaultClientError::other(format!("decode vault response: {e}")))
}

async fn parse_error_response(resp: reqwest::Response) -> VaultClientError {
    let status = resp.status();
    let bytes = resp.bytes().await.unwrap_or_default();
    if let Ok(parsed) = serde_json::from_slice::<EdgeErrorBody>(&bytes) {
        let code = (!parsed.error.is_empty()).then_some(parsed.error);
        let message = if !parsed.message.is_empty() {
            parsed.message
        } else if let Some(c) = &code {
            format!("vault error: {c} (HTTP {})", status.as_u16())
        } else {
            format!("vault HTTP {}", status.as_u16())
        };
        return VaultClientError {
            code,
            status: Some(status.as_u16()),
            message,
            committed_failure_epoch: None,
        };
    }
    VaultClientError {
        code: None,
        status: Some(status.as_u16()),
        message: format!("vault HTTP {}", status.as_u16()),
        committed_failure_epoch: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{ED25519, UnparsedPublicKey};

    #[test]
    fn grant_message_matches_edge_vault_devices_ts_exactly() {
        let single = vault_grant_message("user_123", "dev_abc", "conn:mcp:linear", 1700000000123);
        assert_eq!(
            single,
            "zeron-vault-grant\nuser_123\ndev_abc\nconn:mcp:linear\n1700000000123"
        );

        let batch = vault_grant_message(
            "user_123",
            "dev_abc",
            "conns:mcp:github,mcp:linear,mcp:slack",
            1700000000456,
        );
        assert_eq!(
            batch,
            "zeron-vault-grant\nuser_123\ndev_abc\nconns:mcp:github,mcp:linear,mcp:slack\n1700000000456"
        );
    }

    #[test]
    fn laptop_device_key_persists_0600_signs_verifiably_and_monotonic_ts() {
        let dir = tempfile::tempdir().unwrap();
        let laptop = LaptopDeviceKey::new(dir.path(), "dev-laptop-1");
        let pub_b64 = laptop.public_key_b64url().unwrap();
        let pub_bytes = B64URL.decode(&pub_b64).unwrap();
        assert_eq!(pub_bytes.len(), 32);

        let key_path = dir.path().join(LAPTOP_KEY_FILE);
        assert!(key_path.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let signer = VaultDeviceSigner::Laptop(Arc::new(laptop));
        let (ts1, sig1) = signer.sign_grant("user-1", "conn:mcp:slack").unwrap();
        let (ts2, _sig2) = signer.sign_grant("user-1", "conn:mcp:slack").unwrap();
        assert!(ts2 > ts1, "timestamps must be strictly monotonic");

        let msg = vault_grant_message("user-1", "dev-laptop-1", "conn:mcp:slack", ts1);
        let sig_bytes = B64URL.decode(&sig1).unwrap();
        UnparsedPublicKey::new(&ED25519, &pub_bytes)
            .verify(msg.as_bytes(), &sig_bytes)
            .expect("Ed25519 signature must verify against raw 32-byte public key");

        // Reloading from disk recovers the exact same public key.
        let reloaded = LaptopDeviceKey::new(dir.path(), "dev-laptop-1");
        assert_eq!(reloaded.public_key_b64url().unwrap(), pub_b64);
    }

    #[tokio::test]
    async fn single_flight_coalesces_401_refresh_and_batch_prefetch_populates_cache() {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        #[derive(Default)]
        struct ServerState {
            enrolls: AtomicUsize,
            single_grants: AtomicUsize,
            batch_grants: AtomicUsize,
            last_failed_gen: Mutex<Option<i64>>,
        }

        let state = Arc::new(ServerState::default());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_state = state.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let s = srv_state.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let header_end = loop {
                        let n = stream.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                    let mut lines = head.lines();
                    let path = lines
                        .next()
                        .unwrap_or("")
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("/")
                        .to_owned();
                    let mut content_len = 0usize;
                    for line in lines {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                    let mut body = raw[header_end + 4..].to_vec();
                    while body.len() < content_len {
                        let n = stream.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        body.extend_from_slice(&buf[..n]);
                    }
                    body.truncate(content_len);
                    let parsed: serde_json::Value =
                        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);

                    let resp_json = match path.as_str() {
                        "/vault/org-1/devices/enroll" => {
                            s.enrolls.fetch_add(1, Ordering::SeqCst);
                            serde_json::json!({ "ok": true })
                        }
                        "/vault/org-1/connections/grant" => {
                            s.single_grants.fetch_add(1, Ordering::SeqCst);
                            *lock(&s.last_failed_gen) =
                                parsed.get("failedGeneration").and_then(serde_json::Value::as_i64);
                            tokio::time::sleep(Duration::from_millis(60)).await;
                            serde_json::json!({
                                "id": parsed["id"],
                                "kind": "mcp",
                                "url": "https://slack.example/mcp",
                                "transport": "http",
                                "authKind": "oauth",
                                "headers": { "Authorization": "Bearer fresh-gen-2" },
                                "expiresAt": now_ms() + 3_600_000,
                                "generation": 2
                            })
                        }
                        "/vault/org-1/connections/grants" => {
                            s.batch_grants.fetch_add(1, Ordering::SeqCst);
                            let ids = parsed["ids"].as_array().unwrap();
                            let grants: Vec<serde_json::Value> = ids
                                .iter()
                                .map(|id| {
                                    serde_json::json!({
                                        "id": id,
                                        "kind": "mcp",
                                        "url": "https://batch.example/mcp",
                                        "transport": "http",
                                        "authKind": "oauth",
                                        "headers": { "Authorization": "Bearer batch-token" },
                                        "expiresAt": now_ms() + 3_600_000,
                                        "generation": 5
                                    })
                                })
                                .collect();
                            serde_json::json!({ "grants": grants, "missing": [] })
                        }
                        _ => serde_json::json!({ "error": "not_found" }),
                    };
                    let payload = resp_json.to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let laptop = Arc::new(LaptopDeviceKey::new(dir.path(), "dev-laptop-sf"));
        let client = Arc::new(VaultClient::new(
            format!("http://{addr}"),
            "org-1",
            "user-1",
            Arc::new(zeron_rpc::StaticToken("tok".into())),
            VaultDeviceSigner::Laptop(laptop),
            reqwest::Client::new(),
        ));

        // Two concurrent 401 refreshes for failedGeneration=1 must coalesce into 1 Vault call.
        let (a, b) = tokio::join!(
            client.grant_connection_with_generation("slack", true, Some(1)),
            client.grant_connection_with_generation("slack", true, Some(1)),
        );
        let a = a.unwrap();
        let b = b.unwrap();
        assert_eq!(a.generation, 2);
        assert_eq!(b.generation, 2);
        assert_eq!(state.single_grants.load(Ordering::SeqCst), 1);
        assert_eq!(*lock(&state.last_failed_gen), Some(1));

        // A late 401 caller still reporting failedGeneration=1 reuses cached generation 2.
        let c = client
            .grant_connection_with_generation("slack", true, Some(1))
            .await
            .unwrap();
        assert_eq!(c.generation, 2);
        assert_eq!(state.single_grants.load(Ordering::SeqCst), 1);

        // Batch prefetch populates both linear and notion in 1 call; uncached_ids drops to empty.
        assert_eq!(
            client.uncached_ids(["slack", "linear", "notion"]),
            vec!["linear".to_owned(), "notion".to_owned()]
        );
        let batch = client
            .grant_connections(&["linear".into(), "notion".into()])
            .await
            .unwrap();
        assert_eq!(batch.grants.len(), 2);
        assert_eq!(state.batch_grants.load(Ordering::SeqCst), 1);
        assert!(client.uncached_ids(["slack", "linear", "notion"]).is_empty());

        let linear = client.grant_connection("linear", false).await.unwrap();
        assert_eq!(linear.generation, 5);
        assert_eq!(state.single_grants.load(Ordering::SeqCst), 1);

        server.abort();
    }
}
