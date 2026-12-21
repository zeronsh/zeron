use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::status::Author;

pub const CACHE_FILE: &str = "plugin-keys.json";
pub const REGISTRATION_FILE: &str = "plugin-signing-key.json";
pub const CACHE_TTL_SECS: i64 = 60 * 60;
pub const REVOKE_FILE: &str = "plugin-keys-revoke.json";
pub const WATERMARK_FILE: &str = "plugin-keys-seen.json";

pub const KEY_NOT_KNOWN: &str = "Its author's key isn't known";
pub const COULD_NOT_CHECK: &str = "Couldn't check who made it";
pub const CHECKING: &str = "Checking who made it";
pub const NO_USERNAME: &str = "Its author hasn't claimed a username";

const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    Found {
        username: Option<String>,
        mine: bool,
        revoked: bool,
        verified: Option<bool>,
    },
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterError {
    Revoked,
    Taken,
    StepUp,
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyRow {
    pub key: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub revoked_at: Option<i64>,
}

#[async_trait]
pub trait KeyDirectory: Send + Sync + 'static {
    async fn lookup(&self, key: &str) -> Result<Lookup, String>;
    async fn register(&self, key: &str, device_id: &str, proof: &str, step_up: Option<&str>) -> Result<(), RegisterError>;
    async fn revoke(&self, key: &str) -> Result<(), String>;
    async fn keys_since(&self, since: i64) -> Result<(Vec<KeyRow>, i64), String>;
}

pub struct EdgeDirectory {
    url: String,
    token: Arc<dyn zeron_rpc::TokenSource>,
    http: reqwest::Client,
}

impl EdgeDirectory {
    pub fn new(url: &str, token: Arc<dyn zeron_rpc::TokenSource>) -> Self {
        Self {
            url: url.trim_end_matches('/').to_owned(),
            token,
            http: reqwest::Client::builder()
                .timeout(HTTP_TIMEOUT)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }
}

#[derive(Deserialize)]
struct LookupReply {
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    mine: bool,
    #[serde(default)]
    revoked: bool,
    #[serde(default)]
    verified: Option<bool>,
}

#[async_trait]
impl KeyDirectory for EdgeDirectory {
    async fn lookup(&self, key: &str) -> Result<Lookup, String> {
        let token = self.token.token().await.map_err(|e| e.to_string())?;
        let response = self
            .http
            .get(format!("{}/plugin-keys/{key}", self.url))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        match response.status().as_u16() {
            404 => Ok(Lookup::Unknown),
            200 => {
                let reply: LookupReply = response.json().await.map_err(|e| e.to_string())?;
                Ok(Lookup::Found {
                    username: reply.username,
                    mine: reply.mine,
                    revoked: reply.revoked,
                    verified: reply.verified,
                })
            }
            status => Err(format!("plugin-keys lookup: HTTP {status}")),
        }
    }

    async fn register(&self, key: &str, device_id: &str, proof: &str, step_up: Option<&str>) -> Result<(), RegisterError> {
        let token = self
            .token
            .token()
            .await
            .map_err(|e| RegisterError::Other(e.to_string()))?;
        let response = self
            .http
            .post(format!("{}/plugin-keys", self.url))
            .bearer_auth(token)
            .json(&match step_up {
                Some(ticket) => serde_json::json!({ "key": key, "deviceId": device_id, "proof": proof, "stepUp": ticket }),
                None => serde_json::json!({ "key": key, "deviceId": device_id, "proof": proof }),
            })
            .send()
            .await
            .map_err(|e| RegisterError::Other(e.to_string()))?;
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(());
        }
        let body: serde_json::Value = response.json().await.unwrap_or_default();
        let code = body
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        Err(match (status, code) {
            (409, "key_revoked") => RegisterError::Revoked,
            (409, _) => RegisterError::Taken,
            (403, "step_up_required") => RegisterError::StepUp,
            _ => RegisterError::Other(format!("plugin-keys register: HTTP {status} {code}")),
        })
    }

    async fn revoke(&self, key: &str) -> Result<(), String> {
        let token = self.token.token().await.map_err(|e| e.to_string())?;
        let response = self
            .http
            .delete(format!("{}/plugin-keys/{key}", self.url))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        match response.status().as_u16() {
            200..=299 | 404 => Ok(()),
            status => Err(format!("plugin-keys revoke: HTTP {status}")),
        }
    }

    async fn keys_since(&self, since: i64) -> Result<(Vec<KeyRow>, i64), String> {
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default)]
            keys: Vec<KeyRow>,
            #[serde(default)]
            now: i64,
        }
        let token = self.token.token().await.map_err(|e| e.to_string())?;
        let response = self
            .http
            .get(format!("{}/plugin-keys?since={since}", self.url))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("plugin-keys list: HTTP {}", response.status().as_u16()));
        }
        let reply: Reply = response.json().await.map_err(|e| e.to_string())?;
        Ok((reply.keys, reply.now))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedKey {
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub mine: bool,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
    pub checked_at: i64,
    pub account: String,
}

impl CachedKey {
    pub fn from_lookup(lookup: &Lookup, account: &str, now: i64) -> Self {
        let (username, mine, revoked, verified) = match lookup {
            Lookup::Found {
                username,
                mine,
                revoked,
                verified,
            } => (username.clone(), *mine, *revoked, *verified),
            Lookup::Unknown => (None, false, true, Some(false)),
        };
        Self {
            username,
            mine,
            revoked,
            verified,
            checked_at: now,
            account: account.to_owned(),
        }
    }

    pub fn fresh(&self, now: i64) -> bool {
        now - self.checked_at < CACHE_TTL_SECS
    }

    pub fn author(&self) -> Author {
        let username = self.username.as_deref().map(str::trim).filter(|u| !u.is_empty());
        if self.revoked {
            Author::unknown(KEY_NOT_KNOWN)
        } else if self.verified == Some(false) || username.is_none() {
            Author::unknown(NO_USERNAME)
        } else {
            Author::Verified {
                username: username.map(str::to_owned),
                mine: self.mine,
            }
        }
    }
}

pub fn same_account(old: &CachedKey, new: &CachedKey) -> bool {
    let Author::Verified { username: Some(name), .. } = new.author() else {
        return false;
    };
    old.username
        .as_deref()
        .map(str::trim)
        .is_some_and(|was| !was.is_empty() && was.eq_ignore_ascii_case(&name))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KeyCache(pub BTreeMap<String, CachedKey>);

impl KeyCache {
    pub fn load(data_dir: &Path) -> Self {
        std::fs::read(data_dir.join(CACHE_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) {
        let bytes = serde_json::to_vec_pretty(self).unwrap_or_default();
        if let Err(err) = crate::runner::write_private_atomic(&data_dir.join(CACHE_FILE), &bytes) {
            tracing::warn!(error = %err, "plugins: couldn't save the key cache");
        }
    }

    pub fn get(&self, key: &str, account: &str) -> Option<&CachedKey> {
        self.0.get(key).filter(|entry| entry.account == account)
    }
}

pub fn resolve_cached(
    cache: &KeyCache,
    key: &str,
    own_key: Option<&str>,
    account: Option<&str>,
    now: i64,
    lookup_failed: bool,
) -> Result<Author, Author> {
    if own_key == Some(key) {
        return Ok(Author::You);
    }
    let Some(account) = account else {
        return Ok(Author::unknown(COULD_NOT_CHECK));
    };
    match cache.get(key, account) {
        Some(entry) if entry.fresh(now) => Ok(entry.author()),
        Some(entry) => Err(entry.author()),
        None if lookup_failed => Err(Author::unknown(COULD_NOT_CHECK)),
        None => Err(Author::unknown(CHECKING)),
    }
}

pub fn for_granting(resolved: Result<Author, Author>, gave_up: bool) -> Author {
    match resolved {
        Ok(author) => author,
        Err(_) if gave_up => Author::unknown(COULD_NOT_CHECK),
        Err(_) => Author::unknown(CHECKING),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Registration {
    #[serde(default)]
    pub registered_for: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
}

impl Registration {
    pub fn load(data_dir: &Path) -> Self {
        std::fs::read(data_dir.join(REGISTRATION_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) {
        let bytes = serde_json::to_vec_pretty(self).unwrap_or_default();
        if let Err(err) =
            crate::runner::write_private_atomic(&data_dir.join(REGISTRATION_FILE), &bytes)
        {
            tracing::warn!(error = %err, "plugins: couldn't save the key registration");
        }
    }

    pub fn covers(&self, key: &str, account: &str) -> bool {
        self.registered_for.as_deref() == Some(account)
            && self.key.as_deref().is_none_or(|k| k == key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwedRevoke {
    pub key: String,
    pub account: String,
}

pub fn owed_revokes(data_dir: &Path) -> Vec<OwedRevoke> {
    std::fs::read(data_dir.join(REVOKE_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_owed(data_dir: &Path, owed: &[OwedRevoke]) {
    let path = data_dir.join(REVOKE_FILE);
    if owed.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let bytes = serde_json::to_vec_pretty(owed).unwrap_or_default();
    if let Err(err) = crate::runner::write_private_atomic(&path, &bytes) {
        tracing::warn!(error = %err, "plugins: couldn't keep a key to revoke");
    }
}

pub fn owe_revoke(data_dir: &Path, key: &str, account: &str) {
    let mut owed = owed_revokes(data_dir);
    if !owed.iter().any(|o| o.key == key && o.account == account) {
        owed.push(OwedRevoke { key: key.to_owned(), account: account.to_owned() });
        save_owed(data_dir, &owed);
    }
}

pub async fn settle_revokes(data_dir: &Path, directory: &dyn KeyDirectory, account: &str) {
    let owed = owed_revokes(data_dir);
    let mut left = Vec::new();
    for o in owed {
        if o.account == account && directory.revoke(&o.key).await.is_ok() {
            tracing::info!("plugins: an old signing key was revoked");
            continue;
        }
        left.push(o);
    }
    save_owed(data_dir, &left);
}

pub async fn retire_key(data_dir: &Path, directory: Option<&dyn KeyDirectory>, account: Option<&str>) {
    let Some(key) = super::signing::load_key(data_dir).map(|k| k.public()) else {
        return;
    };
    let registration = Registration::load(data_dir);
    let account = account.map(str::to_owned).or(registration.registered_for.clone());
    if let Some(account) = &account
        && registration.registered_for.as_deref() == Some(account.as_str())
    {
        let revoked = match directory {
            Some(directory) => tokio::time::timeout(Duration::from_secs(5), directory.revoke(&key))
                .await
                .map_err(|_| "timed out".to_string())
                .and_then(|r| r),
            None => Err("no edge".into()),
        };
        if let Err(error) = revoked {
            tracing::warn!(%error, "plugins: signing key not revoked yet; kept to revoke at the next sign-in");
            owe_revoke(data_dir, &key, account);
        }
    }
    super::signing::delete_key(data_dir);
    let _ = std::fs::remove_file(data_dir.join(REGISTRATION_FILE));
}

#[derive(Debug)]
pub(super) enum RegisterAttemptError {
    /// Registration discovered `RegisterError::Revoked`, and recording the
    /// durable revocation generation in `data_dir` failed before rotating the
    /// key (so the old key was NOT deleted and callers must fail closed).
    RevocationRecordFailed(String),
    Other(String),
}

impl RegisterAttemptError {
    pub(super) fn into_string(self) -> String {
        match self {
            Self::RevocationRecordFailed(s) | Self::Other(s) => s,
        }
    }
}

/// Register this device's key for `account` unless it already is (`step_up`:
/// the ticket of the sign-in just made, which a new key needs). When the
/// edge says it's revoked, or someone else's, a fresh key replaces it: the
/// old one revoked first where it's still live on another account we were
/// signed in as (owed until that account signs in). On `RegisterError::Revoked`,
/// recording the durable revocation generation is a mandatory prerequisite
/// BEFORE rotating the signing key so owned plugins can never be re-signed
/// with revoked outside-sandbox grants intact. Returns whether the key changed.
pub async fn ensure_registered(
    data_dir: &Path,
    directory: &dyn KeyDirectory,
    device_id: &str,
    account: &str,
    step_up: Option<&str>,
) -> Result<bool, String> {
    let mut recorded = std::collections::HashSet::new();
    ensure_registered_checked(
        data_dir,
        directory,
        device_id,
        account,
        step_up,
        None,
        |revoked_key| {
            if recorded.contains(revoked_key) {
                return Ok(false);
            }
            super::record_key_revocation_epoch(data_dir)?;
            recorded.insert(revoked_key.to_owned());
            Ok(true)
        },
        || {},
    )
    .await
    .map_err(RegisterAttemptError::into_string)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn ensure_registered_checked<F, S>(
    data_dir: &Path,
    directory: &dyn KeyDirectory,
    device_id: &str,
    account: &str,
    step_up: Option<&str>,
    rotate_lock: Option<&std::sync::Mutex<()>>,
    mut record_revocation: F,
    mut after_revocation_unlocked: S,
) -> Result<bool, RegisterAttemptError>
where
    F: FnMut(&str) -> Result<bool, String> + Send,
    S: FnMut() + Send,
{
    let (mut key, initial_reg) = {
        let _rotate_guard =
            rotate_lock.map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
        let key = super::signing::load_or_create_key(data_dir)
            .map_err(RegisterAttemptError::Other)?;
        let reg = Registration::load(data_dir);
        (key, reg)
    };
    if initial_reg.covers(&key.public(), account) {
        return Ok(false);
    }
    let mut rotated = false;
    for _ in 0..4 {
        let attempted_public = key.public();
        match directory
            .register(&attempted_public, device_id, &key.proof(), step_up)
            .await
        {
            Ok(()) => {
                let stale = {
                    let _rotate_guard =
                        rotate_lock.map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
                    let current = super::signing::load_or_create_key(data_dir)
                        .map_err(RegisterAttemptError::Other)?;
                    let current_reg = Registration::load(data_dir);
                    if current.public() == attempted_public {
                        Registration {
                            registered_for: Some(account.to_owned()),
                            key: Some(attempted_public),
                        }
                        .save(data_dir);
                        return Ok(rotated);
                    }
                    (current, current_reg)
                };
                key = stale.0;
                if stale.1.covers(&key.public(), account) {
                    return Ok(rotated);
                }
            }
            Err(error @ (RegisterError::Revoked | RegisterError::Taken)) => {
                enum RotationStep {
                    Rotated {
                        new_key: super::signing::SigningKey,
                        revoked_now: bool,
                    },
                    Stale {
                        current: super::signing::SigningKey,
                        current_reg: Registration,
                        revoked_now: bool,
                    },
                    AlreadyRotated {
                        revoked_now: bool,
                    },
                }
                let step = {
                    let _rotate_guard =
                        rotate_lock.map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
                    let current = super::signing::load_or_create_key(data_dir)
                        .map_err(RegisterAttemptError::Other)?;
                    let current_reg = Registration::load(data_dir);
                    if current.public() != attempted_public {
                        let revoked_now = if error == RegisterError::Revoked {
                            record_revocation(&attempted_public)
                                .map_err(RegisterAttemptError::RevocationRecordFailed)?
                        } else {
                            false
                        };
                        RotationStep::Stale {
                            current,
                            current_reg,
                            revoked_now,
                        }
                    } else if rotated {
                        let mut revoked_now = false;
                        if error == RegisterError::Revoked {
                            revoked_now = record_revocation(&attempted_public)
                                .map_err(RegisterAttemptError::RevocationRecordFailed)?;
                            super::signing::delete_key(data_dir);
                            let _ = std::fs::remove_file(data_dir.join(REGISTRATION_FILE));
                        }
                        RotationStep::AlreadyRotated { revoked_now }
                    } else {
                        tracing::info!(
                            "plugins: this device's signing key can't be used for this account; making a new one"
                        );
                        if error == RegisterError::Taken
                            && let Some(other) = current_reg
                                .registered_for
                                .as_deref()
                                .filter(|a| *a != account)
                        {
                            owe_revoke(data_dir, &attempted_public, other);
                        }
                        let revoked_now = if error == RegisterError::Revoked {
                            record_revocation(&attempted_public)
                                .map_err(RegisterAttemptError::RevocationRecordFailed)?
                        } else {
                            false
                        };
                        let new_key = super::signing::rotate_key(data_dir)
                            .map_err(RegisterAttemptError::Other)?;
                        let _ = std::fs::remove_file(data_dir.join(REGISTRATION_FILE));
                        RotationStep::Rotated {
                            new_key,
                            revoked_now,
                        }
                    }
                };
                match step {
                    RotationStep::Rotated {
                        new_key,
                        revoked_now,
                    } => {
                        key = new_key;
                        rotated = true;
                        if revoked_now {
                            after_revocation_unlocked();
                        }
                    }
                    RotationStep::Stale {
                        current,
                        current_reg,
                        revoked_now,
                    } => {
                        if revoked_now {
                            after_revocation_unlocked();
                        }
                        key = current;
                        if current_reg.covers(&key.public(), account) {
                            return Ok(rotated);
                        }
                    }
                    RotationStep::AlreadyRotated { revoked_now } => {
                        if revoked_now {
                            after_revocation_unlocked();
                        }
                        return Err(RegisterAttemptError::Other(format!("{error:?}")));
                    }
                }
            }
            Err(err) => return Err(RegisterAttemptError::Other(format!("{err:?}"))),
        }
    }
    Err(RegisterAttemptError::Other(
        "the new signing key couldn't be registered either".into(),
    ))
}

pub fn watermark(data_dir: &Path, account: &str) -> Option<i64> {
    let map: BTreeMap<String, i64> = std::fs::read(data_dir.join(WATERMARK_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())?;
    map.get(account).copied()
}

pub fn set_watermark(data_dir: &Path, account: &str, at: i64) {
    let mut map: BTreeMap<String, i64> = std::fs::read(data_dir.join(WATERMARK_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    map.insert(account.to_owned(), at);
    let bytes = serde_json::to_vec_pretty(&map).unwrap_or_default();
    let _ = crate::runner::write_private_atomic(&data_dir.join(WATERMARK_FILE), &bytes);
}

pub const FIRST_LOOK_MS: i64 = 24 * 60 * 60 * 1000;

pub async fn new_keys_elsewhere(
    data_dir: &Path,
    directory: &dyn KeyDirectory,
    device_id: &str,
    account: &str,
) -> Result<Vec<KeyRow>, String> {
    let since = watermark(data_dir, account);
    let (rows, now) = directory.keys_since(since.unwrap_or(0)).await?;
    let since = since.unwrap_or_else(|| now.max(chrono::Utc::now().timestamp_millis()) - FIRST_LOOK_MS);
    let fresh = rows
        .into_iter()
        .filter(|r| r.device_id != device_id && r.created_at > since && r.revoked_at.is_none())
        .collect();
    if now > 0 {
        set_watermark(data_dir, account, now);
    }
    Ok(fresh)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct FakeDirectory {
        pub keys: Mutex<BTreeMap<String, Lookup>>,
        pub unreachable: std::sync::atomic::AtomicBool,
        pub register_answers: Mutex<Vec<Result<(), RegisterError>>>,
        pub registered: Mutex<Vec<String>>,
        pub step_ups: Mutex<Vec<Option<String>>>,
        pub revoked: Mutex<Vec<String>>,
        pub rows: Mutex<Vec<KeyRow>>,
        pub now: std::sync::atomic::AtomicI64,
    }

    impl FakeDirectory {
        pub fn found(username: Option<&str>, mine: bool) -> Lookup {
            Lookup::Found { username: username.map(str::to_owned), mine, revoked: false, verified: None }
        }
    }

    #[async_trait]
    impl KeyDirectory for FakeDirectory {
        async fn lookup(&self, key: &str) -> Result<Lookup, String> {
            if self.unreachable.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("offline".into());
            }
            Ok(self
                .keys
                .lock()
                .unwrap()
                .get(key)
                .cloned()
                .unwrap_or(Lookup::Unknown))
        }
        async fn register(
            &self,
            key: &str,
            _device: &str,
            _proof: &str,
            step_up: Option<&str>,
        ) -> Result<(), RegisterError> {
            self.registered.lock().unwrap().push(key.to_owned());
            self.step_ups.lock().unwrap().push(step_up.map(str::to_owned));
            let mut answers = self.register_answers.lock().unwrap();
            if answers.is_empty() {
                Ok(())
            } else {
                answers.remove(0)
            }
        }
        async fn revoke(&self, key: &str) -> Result<(), String> {
            if self.unreachable.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("offline".into());
            }
            self.revoked.lock().unwrap().push(key.to_owned());
            Ok(())
        }
        async fn keys_since(&self, since: i64) -> Result<(Vec<KeyRow>, i64), String> {
            let rows = self.rows.lock().unwrap().iter().filter(|r| r.created_at > since).cloned().collect();
            Ok((rows, self.now.load(std::sync::atomic::Ordering::SeqCst)))
        }
    }

    #[test]
    fn plugins_key_same_account_is_a_live_key_of_the_same_username() {
        let key = |username: Option<&str>, revoked: bool, verified: Option<bool>| {
            CachedKey::from_lookup(&Lookup::Found { username: username.map(str::to_owned), mine: false, revoked, verified }, "u", 0)
        };
        let ada = key(Some("ada"), false, Some(true));
        assert!(same_account(&ada, &key(Some("ada"), false, Some(true))));
        assert!(same_account(&ada, &key(Some("Ada"), false, None)), "an older edge's answer, any case");
        assert!(same_account(&key(Some("ada"), true, Some(false)), &ada), "the old key revoked: a lost machine");
        assert!(!same_account(&ada, &key(Some("ada"), true, Some(false))), "the new key revoked");
        assert!(!same_account(&ada, &key(Some("eve"), false, Some(true))));
        assert!(!same_account(&ada, &key(Some("ada"), false, Some(false))));
        assert!(!same_account(&ada, &key(None, false, None)));
        assert!(!same_account(&key(None, true, None), &ada));
        let unknown = CachedKey::from_lookup(&Lookup::Unknown, "u", 0);
        assert!(!same_account(&unknown, &ada) && !same_account(&ada, &unknown));
    }

    #[test]
    fn plugins_key_cache_resolution() {
        let mut cache = KeyCache::default();
        let now = 1_000_000;
        assert_eq!(
            resolve_cached(&cache, "OWN", Some("OWN"), None, now, false),
            Ok(Author::You)
        );
        assert_eq!(
            resolve_cached(&cache, "K", Some("OWN"), None, now, false),
            Ok(Author::unknown(COULD_NOT_CHECK))
        );
        assert_eq!(
            resolve_cached(&cache, "K", None, Some("u1"), now, false),
            Err(Author::unknown(CHECKING))
        );
        assert_eq!(
            resolve_cached(&cache, "K", None, Some("u1"), now, true),
            Err(Author::unknown(COULD_NOT_CHECK))
        );
        let found = FakeDirectory::found(Some("ada"), false);
        cache
            .0
            .insert("K".into(), CachedKey::from_lookup(&found, "u1", now));
        assert_eq!(
            resolve_cached(&cache, "K", None, Some("u1"), now + 10, false),
            Ok(Author::verified("ada"))
        );
        assert!(resolve_cached(&cache, "K", None, Some("u2"), now, false).is_err());
        let stale = resolve_cached(&cache, "K", None, Some("u1"), now + CACHE_TTL_SECS + 1, false);
        assert_eq!(stale, Err(Author::verified("ada")));
        assert_eq!(for_granting(stale.clone(), false), Author::unknown(CHECKING));
        assert_eq!(for_granting(stale, true), Author::unknown(COULD_NOT_CHECK));
        let revoked = Lookup::Found { username: Some("x".into()), mine: false, revoked: true, verified: None };
        assert_eq!(
            CachedKey::from_lookup(&revoked, "u1", now).author(),
            Author::unknown(KEY_NOT_KNOWN)
        );
        assert_eq!(
            CachedKey::from_lookup(&Lookup::Unknown, "u1", now).author(),
            Author::unknown(KEY_NOT_KNOWN)
        );
    }

    #[test]
    fn plugins_key_mine_on_another_device_is_not_you() {
        let mine = FakeDirectory::found(Some("me"), true);
        assert_eq!(
            CachedKey::from_lookup(&mine, "u1", 0).author(),
            Author::Verified { username: Some("me".into()), mine: true }
        );
    }

    #[test]
    fn plugins_key_without_a_username_is_unknown() {
        for lookup in [
            FakeDirectory::found(None, false),
            FakeDirectory::found(Some(" "), false),
            FakeDirectory::found(None, true),
            Lookup::Found { username: Some("ada".into()), mine: false, revoked: false, verified: Some(false) },
        ] {
            assert_eq!(CachedKey::from_lookup(&lookup, "u1", 0).author(), Author::unknown(NO_USERNAME), "{lookup:?}");
        }
        let edge_says = Lookup::Found { username: Some("ada".into()), mine: false, revoked: false, verified: Some(true) };
        assert_eq!(CachedKey::from_lookup(&edge_says, "u1", 0).author(), Author::verified("ada"));
    }

    #[tokio::test]
    async fn plugins_key_registration_once_per_account_and_rotates_on_revoked() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeDirectory::default();
        assert!(
            !ensure_registered(dir.path(), &fake, "dev1", "u1", Some("ticket"))
                .await
                .unwrap()
        );
        let first = super::super::signing::load_key(dir.path())
            .unwrap()
            .public();
        assert_eq!(fake.registered.lock().unwrap().clone(), vec![first.clone()]);
        assert_eq!(fake.step_ups.lock().unwrap().clone(), vec![Some("ticket".to_string())]);
        ensure_registered(dir.path(), &fake, "dev1", "u1", None)
            .await
            .unwrap();
        assert_eq!(fake.registered.lock().unwrap().len(), 1);
        fake.register_answers
            .lock()
            .unwrap()
            .push(Err(RegisterError::Revoked));
        assert!(
            ensure_registered(dir.path(), &fake, "dev1", "u2", Some("t2"))
                .await
                .unwrap()
        );
        let second = super::super::signing::load_key(dir.path())
            .unwrap()
            .public();
        assert_ne!(first, second);
        assert_eq!(fake.registered.lock().unwrap().last().unwrap(), &second);
        assert!(Registration::load(dir.path()).covers(&second, "u2"));
        let aside = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("plugin-signing-key.revoked-")
            });
        assert!(!aside);
        fake.register_answers
            .lock()
            .unwrap()
            .push(Err(RegisterError::Other("down".into())));
        assert!(
            ensure_registered(dir.path(), &fake, "dev1", "u3", None)
                .await
                .is_err()
        );
        assert!(!Registration::load(dir.path()).covers(&second, "u3"));
        fake.register_answers.lock().unwrap().push(Err(RegisterError::StepUp));
        assert!(ensure_registered(dir.path(), &fake, "dev1", "u3", None).await.is_err());
        assert_eq!(super::super::signing::load_key(dir.path()).unwrap().public(), second);
    }

    #[tokio::test]
    async fn plugins_key_retired_on_rotation_and_sign_out() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeDirectory::default();
        ensure_registered(dir.path(), &fake, "dev1", "u1", Some("t")).await.unwrap();
        let first = super::super::signing::load_key(dir.path()).unwrap().public();
        fake.register_answers.lock().unwrap().push(Err(RegisterError::Taken));
        ensure_registered(dir.path(), &fake, "dev1", "u2", Some("t")).await.unwrap();
        assert_eq!(owed_revokes(dir.path()), vec![OwedRevoke { key: first.clone(), account: "u1".into() }]);
        settle_revokes(dir.path(), &fake, "u2").await;
        assert!(fake.revoked.lock().unwrap().is_empty(), "only u1 can revoke it");
        settle_revokes(dir.path(), &fake, "u1").await;
        assert_eq!(fake.revoked.lock().unwrap().clone(), vec![first]);
        assert!(owed_revokes(dir.path()).is_empty());
        let second = super::super::signing::load_key(dir.path()).unwrap().public();
        retire_key(dir.path(), Some(&fake), Some("u2")).await;
        assert_eq!(fake.revoked.lock().unwrap().last(), Some(&second));
        assert!(super::super::signing::load_key(dir.path()).is_none());
        assert_eq!(Registration::load(dir.path()), Registration::default());
        ensure_registered(dir.path(), &fake, "dev1", "u2", Some("t")).await.unwrap();
        let third = super::super::signing::load_key(dir.path()).unwrap().public();
        fake.unreachable.store(true, std::sync::atomic::Ordering::SeqCst);
        retire_key(dir.path(), Some(&fake), Some("u2")).await;
        assert!(super::super::signing::load_key(dir.path()).is_none());
        assert_eq!(owed_revokes(dir.path()), vec![OwedRevoke { key: third, account: "u2".into() }]);
    }

    #[tokio::test]
    async fn plugins_key_new_keys_on_other_devices_are_noticed_once() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeDirectory::default();
        let row = |key: &str, device: &str, at: i64| KeyRow {
            key: key.into(), fingerprint: "abcd".into(), device_id: device.into(), created_at: at, revoked_at: None,
        };
        fake.rows.lock().unwrap().push(row("OLD", "dev2", 10));
        fake.now.store(100, std::sync::atomic::Ordering::SeqCst);
        assert!(new_keys_elsewhere(dir.path(), &fake, "dev1", "u1").await.unwrap().is_empty());
        fake.rows.lock().unwrap().extend([row("NEW", "dev2", 150), row("MINE", "dev1", 160)]);
        fake.now.store(200, std::sync::atomic::Ordering::SeqCst);
        let seen = new_keys_elsewhere(dir.path(), &fake, "dev1", "u1").await.unwrap();
        assert_eq!(seen.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), vec!["NEW"]);
        assert!(new_keys_elsewhere(dir.path(), &fake, "dev1", "u1").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn concurrent_registration_rechecks_current_key_before_rotating_or_saving() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};

        struct StagedDirectory {
            initial_key: String,
            first_calls: AtomicUsize,
            both_on_k1: tokio::sync::Barrier,
            second_release: Mutex<Option<tokio::sync::oneshot::Receiver<Result<(), RegisterError>>>>,
        }

        #[async_trait]
        impl KeyDirectory for StagedDirectory {
            async fn register(
                &self,
                key: &str,
                _device_id: &str,
                _proof: &str,
                _step_up: Option<&str>,
            ) -> Result<(), RegisterError> {
                if key == self.initial_key {
                    let call_idx = self.first_calls.fetch_add(1, Ordering::SeqCst);
                    self.both_on_k1.wait().await;
                    if call_idx == 0 {
                        Err(RegisterError::Revoked)
                    } else {
                        let rx = self.second_release.lock().unwrap().take().unwrap();
                        rx.await.unwrap()
                    }
                } else {
                    Ok(())
                }
            }

            async fn lookup(&self, _key: &str) -> Result<Lookup, String> {
                Ok(Lookup::Unknown)
            }

            async fn keys_since(&self, _since: i64) -> Result<(Vec<KeyRow>, i64), String> {
                Ok((Vec::new(), 0))
            }

            async fn revoke(&self, _key: &str) -> Result<(), String> {
                Ok(())
            }
        }

        // Case 1 & 2: Two tasks concurrently register K1. Task 1 receives `Revoked`,
        // rotates K1 -> K2, and registers K2. Task 2 then receives a delayed `Revoked`
        // (must NOT advance revocation or rotate K2 away) or a delayed `Ok(())`
        // (must NOT overwrite Registration with discarded K1).
        for delayed_reply in [Err(RegisterError::Revoked), Ok(())] {
            let dir = tempfile::tempdir().unwrap();
            let k1 = super::super::signing::load_or_create_key(dir.path())
                .unwrap()
                .public();
            let rotate_lock = Arc::new(Mutex::new(()));
            let revocations = Arc::new(AtomicUsize::new(0));
            let recorded_keys = Arc::new(Mutex::new(std::collections::HashSet::<String>::new()));
            let (release_tx, release_rx) = tokio::sync::oneshot::channel();
            let directory = Arc::new(StagedDirectory {
                initial_key: k1.clone(),
                first_calls: AtomicUsize::new(0),
                both_on_k1: tokio::sync::Barrier::new(2),
                second_release: Mutex::new(Some(release_rx)),
            });

            let (done_tx, mut done_rx) =
                tokio::sync::mpsc::unbounded_channel::<Result<bool, RegisterAttemptError>>();
            for _ in 0..2 {
                let dir_path = dir.path().to_path_buf();
                let directory = Arc::clone(&directory);
                let rotate_lock = Arc::clone(&rotate_lock);
                let revocations = Arc::clone(&revocations);
                let recorded_keys = Arc::clone(&recorded_keys);
                let done_tx = done_tx.clone();
                tokio::spawn(async move {
                    let res = ensure_registered_checked(
                        &dir_path,
                        directory.as_ref(),
                        "dev1",
                        "u1",
                        None,
                        Some(rotate_lock.as_ref()),
                        |revoked_key| {
                            if !recorded_keys.lock().unwrap().insert(revoked_key.to_owned()) {
                                return Ok(false);
                            }
                            revocations.fetch_add(1, Ordering::SeqCst);
                            Ok(true)
                        },
                        || {},
                    )
                    .await;
                    let _ = done_tx.send(res);
                });
            }

            // Wait until the winning task finishes rotating K1 -> K2 and saving K2's registration.
            let rotated1 = tokio::time::timeout(std::time::Duration::from_secs(5), done_rx.recv())
                .await
                .expect("winning registration task finished")
                .unwrap()
                .unwrap();
            assert!(rotated1);
            let k2 = super::super::signing::load_key(dir.path()).unwrap().public();
            assert_ne!(k2, k1);

            // Release the losing task's delayed reply for discarded K1.
            release_tx.send(delayed_reply).unwrap();
            let rotated2 = tokio::time::timeout(std::time::Duration::from_secs(5), done_rx.recv())
                .await
                .expect("delayed registration task finished")
                .unwrap()
                .unwrap();
            assert!(!rotated2, "stale K1 reply must not trigger a second rotation");

            assert_eq!(
                revocations.load(Ordering::SeqCst),
                1,
                "revocation epoch must advance once"
            );
            assert_eq!(
                super::super::signing::load_key(dir.path()).unwrap().public(),
                k2,
                "stale K1 reply must not rotate replacement key K2 away"
            );
            assert_eq!(
                Registration::load(dir.path()),
                Registration {
                    registered_for: Some("u1".into()),
                    key: Some(k2),
                },
                "delayed reply for discarded K1 must never overwrite K2 registration"
            );
        }
    }

    #[tokio::test]
    async fn revocation_of_still_current_replacement_key_is_persisted_after_rotation_limit() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Mutex;

        let dir = tempfile::tempdir().unwrap();
        let fake = FakeDirectory::default();
        let rotate_lock = Mutex::new(());
        // Attempt 1 on K1 receives Taken -> rotates to K2 (consumes rotation budget).
        // Attempt 2 on still-current K2 receives Revoked -> must persist revocation
        // and invoke the post-revocation callback even though it will not rotate again.
        fake.register_answers.lock().unwrap().extend([
            Err(RegisterError::Taken),
            Err(RegisterError::Revoked),
        ]);
        let revocations = AtomicUsize::new(0);
        let after_callbacks = AtomicUsize::new(0);
        let res = ensure_registered_checked(
            dir.path(),
            &fake,
            "dev1",
            "u1",
            None,
            Some(&rotate_lock),
            |_| {
                revocations.fetch_add(1, Ordering::SeqCst);
                Ok(true)
            },
            || {
                after_callbacks.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await;
        assert!(
            matches!(res, Err(RegisterAttemptError::Other(_))),
            "replacement key revocation after rotation limit should still return error: {res:?}"
        );
        assert_eq!(
            revocations.load(Ordering::SeqCst),
            1,
            "confirmed revocation of still-current replacement key must persist revocation epoch"
        );
        assert_eq!(
            after_callbacks.load(Ordering::SeqCst),
            1,
            "confirmed revocation of still-current replacement key must run post-revocation hook"
        );
        assert!(
            super::super::signing::load_key(dir.path()).is_none(),
            "confirmed revoked replacement key must be deleted once epoch is recorded"
        );

        // If persisting the revocation epoch fails on the still-current replacement key,
        // propagate RevocationRecordFailed and keep the key on disk for retry.
        let dir2 = tempfile::tempdir().unwrap();
        let fake2 = FakeDirectory::default();
        fake2.register_answers.lock().unwrap().extend([
            Err(RegisterError::Taken),
            Err(RegisterError::Revoked),
        ]);
        let res2 = ensure_registered_checked(
            dir2.path(),
            &fake2,
            "dev1",
            "u1",
            None,
            Some(&rotate_lock),
            |_| Err("disk full".into()),
            || {},
        )
        .await;
        assert!(
            matches!(res2, Err(RegisterAttemptError::RevocationRecordFailed(_))),
            "failed epoch persistence on replacement revocation must fail closed: {res2:?}"
        );
        assert!(
            super::super::signing::load_key(dir2.path()).is_some(),
            "replacement key must remain on disk until revocation epoch persists"
        );
    }

    #[tokio::test]
    async fn overlapping_taken_rotation_preserves_delayed_revocation_without_deleting_replacement() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};

        struct TakenThenRevokedDirectory {
            initial_key: String,
            first_calls: AtomicUsize,
            both_on_k1: tokio::sync::Barrier,
            second_release: Mutex<Option<tokio::sync::oneshot::Receiver<Result<(), RegisterError>>>>,
        }

        #[async_trait]
        impl KeyDirectory for TakenThenRevokedDirectory {
            async fn register(
                &self,
                key: &str,
                _device_id: &str,
                _proof: &str,
                _step_up: Option<&str>,
            ) -> Result<(), RegisterError> {
                if key == self.initial_key {
                    let call_idx = self.first_calls.fetch_add(1, Ordering::SeqCst);
                    self.both_on_k1.wait().await;
                    if call_idx == 0 {
                        Err(RegisterError::Taken)
                    } else {
                        let rx = self.second_release.lock().unwrap().take().unwrap();
                        rx.await.unwrap()
                    }
                } else {
                    Ok(())
                }
            }

            async fn lookup(&self, _key: &str) -> Result<Lookup, String> {
                Ok(Lookup::Unknown)
            }

            async fn keys_since(&self, _since: i64) -> Result<(Vec<KeyRow>, i64), String> {
                Ok((Vec::new(), 0))
            }

            async fn revoke(&self, _key: &str) -> Result<(), String> {
                Ok(())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let k1 = super::super::signing::load_or_create_key(dir.path())
            .unwrap()
            .public();
        let rotate_lock = Arc::new(Mutex::new(()));
        let revocations = Arc::new(AtomicUsize::new(0));
        let after_callbacks = Arc::new(AtomicUsize::new(0));
        let recorded_keys = Arc::new(Mutex::new(std::collections::HashSet::<String>::new()));
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let directory = Arc::new(TakenThenRevokedDirectory {
            initial_key: k1.clone(),
            first_calls: AtomicUsize::new(0),
            both_on_k1: tokio::sync::Barrier::new(2),
            second_release: Mutex::new(Some(release_rx)),
        });

        let (done_tx, mut done_rx) =
            tokio::sync::mpsc::unbounded_channel::<Result<bool, RegisterAttemptError>>();
        for _ in 0..2 {
            let dir_path = dir.path().to_path_buf();
            let directory = Arc::clone(&directory);
            let rotate_lock = Arc::clone(&rotate_lock);
            let revocations = Arc::clone(&revocations);
            let after_callbacks = Arc::clone(&after_callbacks);
            let recorded_keys = Arc::clone(&recorded_keys);
            let done_tx = done_tx.clone();
            tokio::spawn(async move {
                let res = ensure_registered_checked(
                    &dir_path,
                    directory.as_ref(),
                    "dev1",
                    "u1",
                    None,
                    Some(rotate_lock.as_ref()),
                    |revoked_key| {
                        if !recorded_keys.lock().unwrap().insert(revoked_key.to_owned()) {
                            return Ok(false);
                        }
                        revocations.fetch_add(1, Ordering::SeqCst);
                        Ok(true)
                    },
                    || {
                        after_callbacks.fetch_add(1, Ordering::SeqCst);
                    },
                )
                .await;
                let _ = done_tx.send(res);
            });
        }

        // Task 1 receives Taken, rotates K1 -> K2 without recording revocation, and registers K2.
        let rotated1 = tokio::time::timeout(std::time::Duration::from_secs(5), done_rx.recv())
            .await
            .expect("winning Taken rotation task finished")
            .unwrap()
            .unwrap();
        assert!(rotated1);
        assert_eq!(revocations.load(Ordering::SeqCst), 0);
        let k2 = super::super::signing::load_key(dir.path()).unwrap().public();
        assert_ne!(k2, k1);

        // Task 2 then receives a delayed Revoked reply for K1: must record K1's revocation
        // and run post-revocation hooks WITHOUT rotating or deleting K2.
        release_tx.send(Err(RegisterError::Revoked)).unwrap();
        let rotated2 = tokio::time::timeout(std::time::Duration::from_secs(5), done_rx.recv())
            .await
            .expect("delayed Revoked task finished")
            .unwrap()
            .unwrap();
        assert!(!rotated2, "stale Revoked reply must not rotate replacement K2");
        assert_eq!(
            revocations.load(Ordering::SeqCst),
            1,
            "delayed Revoked reply for K1 must still record revocation when Taken rotated first"
        );
        assert_eq!(
            after_callbacks.load(Ordering::SeqCst),
            1,
            "delayed Revoked reply for K1 must run post-revocation hook once"
        );
        assert_eq!(
            super::super::signing::load_key(dir.path()).unwrap().public(),
            k2,
            "recording K1's revocation must leave replacement key K2 intact"
        );
        assert_eq!(
            Registration::load(dir.path()),
            Registration {
                registered_for: Some("u1".into()),
                key: Some(k2),
            },
            "recording K1's revocation must preserve K2's registration"
        );
    }
}
