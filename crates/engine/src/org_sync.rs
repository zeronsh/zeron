use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;
use zeron_proto::{OrgNotification, OrgPolicies, ShareRole, ShareSummary, WorkspaceScope};
use zeron_sync::{OrgClient, OrgRoomEvent, OrgTokenRefresher, SyncError, UrlProvider};

use crate::EngineError;
use crate::auth::{Auth, AuthState};
use crate::doc_host::EdgeConfig;
use crate::http_error::describe_http_error;

#[derive(Clone)]
pub struct OrgSync {
    inner: Arc<OrgSyncInner>,
}

struct OrgSyncInner {
    scope: WorkspaceScope,
    edge: Option<EdgeConfig>,
    http: reqwest::Client,
    auth: Mutex<Option<Auth>>,
    org_id: Mutex<Option<String>>,
    client: Mutex<Option<Arc<OrgClient>>>,
    shares_tx: watch::Sender<Vec<ShareSummary>>,
    policies_tx: watch::Sender<OrgPolicies>,
    notifications: broadcast::Sender<OrgNotification>,
    comment_updates: broadcast::Sender<(String, zeron_proto::SessionComment)>,
    children: Mutex<HashMap<String, String>>,
    disconnected: std::sync::atomic::AtomicBool,
    shutdown: CancellationToken,
    supervisor: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn sort_shares(shares: &mut Vec<ShareSummary>) {
    shares.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.chat_id.cmp(&b.chat_id))
    });
}

fn normalize_share(share: &mut ShareSummary, current_user_id: Option<&str>) {
    if share.role == ShareRole::Unknown
        && let Some(uid) = current_user_id
    {
        if share.owner_user_id == uid {
            share.role = ShareRole::Owner;
        } else if let Some(member) = share.members.iter().find(|m| m.user_id == uid) {
            share.role = member.role;
        }
    }
}

impl OrgSync {
    pub fn disabled() -> Self {
        Self::new(WorkspaceScope::Local, None, String::new())
    }

    pub fn new(scope: WorkspaceScope, edge: Option<EdgeConfig>, _device_id: String) -> Self {
        let initial_org = edge.as_ref().and_then(|e| e.org_id.clone());
        let (shares_tx, _) = watch::channel(Vec::new());
        let (policies_tx, _) = watch::channel(OrgPolicies::default());
        let (notifications, _) = broadcast::channel(64);
        let (comment_updates, _) = broadcast::channel(128);
        Self {
            inner: Arc::new(OrgSyncInner {
                scope,
                edge,
                http: reqwest::Client::new(),
                auth: Mutex::new(None),
                org_id: Mutex::new(initial_org),
                client: Mutex::new(None),
                shares_tx,
                policies_tx,
                notifications,
                comment_updates,
                children: Mutex::new(HashMap::new()),
                disconnected: std::sync::atomic::AtomicBool::new(false),
                shutdown: CancellationToken::new(),
                supervisor: Mutex::new(None),
            }),
        }
    }

    pub fn attach_auth(&self, auth: Auth) {
        if let Some(org) = auth.state().org_id().map(ToOwned::to_owned)
            && !org.trim().is_empty()
        {
            *lock(&self.inner.org_id) = Some(org);
        }
        *lock(&self.inner.auth) = Some(auth.clone());

        if self.inner.scope != WorkspaceScope::Synced {
            return;
        }
        let Some(edge) = self.inner.edge.clone() else {
            return;
        };
        if auth.is_runner() {
            return;
        }
        self.spawn_supervisor(edge, Some(auth));
    }

    /// Starts the background `/org/{orgId}/ws` client directly against an
    /// `EdgeConfig` (used in unit tests without full WorkOS `Auth`).
    pub fn start_with_edge(&self, edge: EdgeConfig) {
        if let Some(org) = edge.org_id.clone() {
            *lock(&self.inner.org_id) = Some(org);
        }
        self.spawn_supervisor(edge, None);
    }

    fn spawn_supervisor(&self, edge: EdgeConfig, auth: Option<Auth>) {
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let existing = lock(&self.inner.supervisor).take();
            if let Some(task) = existing {
                task.abort();
            }
            let org_sync = self.clone();
            let handle = rt.spawn(async move {
                org_sync.supervise(edge, auth).await;
            });
            *lock(&self.inner.supervisor) = Some(handle);
        }
    }

    async fn supervise(self, edge: EdgeConfig, auth: Option<Auth>) {
        let mut auth_rx = auth.as_ref().map(Auth::watch_state);
        loop {
            if self.inner.shutdown.is_cancelled()
                || self
                    .inner
                    .disconnected
                    .load(std::sync::atomic::Ordering::Acquire)
            {
                return;
            }
            let active_org = match &auth {
                Some(auth) => match auth.state() {
                    AuthState::SignedIn { org_id, .. } => {
                        org_id.filter(|id| !id.trim().is_empty())
                    }
                    _ => None,
                },
                None => lock(&self.inner.org_id)
                    .clone()
                    .filter(|id| !id.trim().is_empty())
                    .or_else(|| edge.org_id.clone()),
            };
            *lock(&self.inner.org_id) = active_org.clone();

            let Some(org_id) = active_org else {
                self.replace_shares(Vec::new());
                *lock(&self.inner.client) = None;
                let Some(rx) = auth_rx.as_mut() else {
                    return;
                };
                tokio::select! {
                    _ = self.inner.shutdown.cancelled() => return,
                    res = rx.changed() => {
                        if res.is_err() {
                            return;
                        }
                    }
                }
                continue;
            };

            let url: Arc<dyn UrlProvider> = edge.room_url(format!("/org/{org_id}/ws"));
            let refresher: Option<OrgTokenRefresher> = auth.as_ref().map(|auth| {
                let auth = auth.clone();
                Arc::new(move || {
                    let auth = auth.clone();
                    Box::pin(async move {
                        auth.force_refresh_access_token()
                            .await
                            .map(|_| ())
                            .map_err(SyncError::from)
                    }) as futures::future::BoxFuture<'static, Result<(), SyncError>>
                }) as OrgTokenRefresher
            });
            let client = Arc::new(OrgClient::spawn(url, edge.token_changes(), refresher));
            let mut events = client.events();
            *lock(&self.inner.client) = Some(client.clone());

            loop {
                let current_org = org_id.as_str();
                tokio::select! {
                    _ = self.inner.shutdown.cancelled() => {
                        *lock(&self.inner.client) = None;
                        return;
                    }
                    changed = wait_auth_state_change(&mut auth_rx) => {
                        if !changed {
                            return;
                        }
                        let next_org = auth_rx.as_ref().and_then(|rx| match &*rx.borrow() {
                            AuthState::SignedIn { org_id, .. } => org_id.clone(),
                            _ => None,
                        });
                        if next_org.as_deref() != Some(current_org) {
                            break;
                        }
                    }
                    ev = events.recv() => match ev {
                        Ok(OrgRoomEvent::Hello { policies, shares, .. }) => {
                            self.inner.policies_tx.send_replace(policies);
                            self.replace_shares(shares);
                        }
                        Ok(OrgRoomEvent::PolicyUpdate(policies)) => {
                            self.inner.policies_tx.send_replace(policies);
                        }
                        Ok(OrgRoomEvent::ShareUpsert(share)) => {
                            self.upsert_share_cache(share);
                        }
                        Ok(OrgRoomEvent::ShareRemove { chat_id }) => {
                            self.remove_share_cache(&chat_id);
                        }
                        Ok(OrgRoomEvent::Notification(notification)) => {
                            let _ = self.inner.notifications.send(notification);
                        }
                        Ok(OrgRoomEvent::MemberRevoked { .. })
                        | Ok(OrgRoomEvent::Connected)
                        | Ok(OrgRoomEvent::Disconnected)
                        | Ok(OrgRoomEvent::AuthRejected) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let mut refreshed = client.shares();
                            sort_shares(&mut refreshed);
                            self.replace_shares(refreshed);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
            *lock(&self.inner.client) = None;
        }
    }

    pub fn disconnect(&self) {
        self.inner
            .disconnected
            .store(true, std::sync::atomic::Ordering::Release);
        let task = lock(&self.inner.supervisor).take();
        if let Some(task) = task {
            task.abort();
        }
        *lock(&self.inner.client) = None;
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
        self.disconnect();
    }

    pub fn watch_shares(&self) -> watch::Receiver<Vec<ShareSummary>> {
        self.inner.shares_tx.subscribe()
    }

    pub fn shares_snapshot(&self) -> Vec<ShareSummary> {
        self.inner.shares_tx.borrow().clone()
    }

    pub fn watch_policies(&self) -> watch::Receiver<OrgPolicies> {
        self.inner.policies_tx.subscribe()
    }

    pub fn policies_snapshot(&self) -> OrgPolicies {
        self.inner.policies_tx.borrow().clone()
    }

    pub fn subscribe_notifications(&self) -> broadcast::Receiver<OrgNotification> {
        self.inner.notifications.subscribe()
    }

    pub fn subscribe_comment_updates(
        &self,
    ) -> broadcast::Receiver<(String, zeron_proto::SessionComment)> {
        self.inner.comment_updates.subscribe()
    }

    pub fn seed_shares_for_test(&self, shares: Vec<ShareSummary>) {
        self.replace_shares(shares);
    }

    pub fn share_for(&self, chat_id: &str) -> Option<ShareSummary> {
        let shares = self.inner.shares_tx.borrow();
        if let Some(direct) = shares.iter().find(|s| s.chat_id == chat_id) {
            return Some(direct.clone());
        }
        if let Some(root) = lock(&self.inner.children).get(chat_id).cloned()
            && let Some(parent_share) = shares
                .iter()
                .find(|s| s.chat_id == root || s.root_chat_id == root)
        {
            return Some(parent_share.clone());
        }
        if let Some((parent, _)) = chat_id.rsplit_once("--sub--") {
            drop(shares);
            return self.share_for(parent);
        }
        None
    }

    pub fn is_read_only(&self, chat_id: &str) -> bool {
        self.share_for(chat_id).is_some_and(|s| s.is_read_only())
    }

    pub fn register_share_child(
        &self,
        child_chat_id: &str,
        parent_chat_id: &str,
        root_chat_id: Option<&str>,
    ) {
        if child_chat_id.is_empty() || parent_chat_id.is_empty() || child_chat_id == parent_chat_id
        {
            return;
        }
        let parent_share = self
            .share_for(parent_chat_id)
            .or_else(|| root_chat_id.and_then(|root| self.share_for(root)));
        let Some(parent_share) = parent_share else {
            return;
        };
        let resolved_root = root_chat_id
            .filter(|id| !id.is_empty())
            .unwrap_or(&parent_share.root_chat_id)
            .to_string();
        let resolved_root = if resolved_root.is_empty() {
            parent_share.chat_id.clone()
        } else {
            resolved_root
        };
        lock(&self.inner.children).insert(child_chat_id.to_string(), resolved_root.clone());

        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self.inner.edge.is_none() || self.active_org_id().is_none() {
            return;
        }
        let org_sync = self.clone();
        let child = child_chat_id.to_string();
        let parent = parent_chat_id.to_string();
        rt.spawn(async move {
            if let Err(err) = org_sync
                .post_share_child(&child, &parent, Some(&resolved_root))
                .await
            {
                tracing::debug!(
                    child = %child,
                    parent = %parent,
                    error = %err,
                    "org share child registration failed"
                );
            }
        });
    }

    pub async fn post_share_child(
        &self,
        child_chat_id: &str,
        parent_chat_id: &str,
        root_chat_id: Option<&str>,
    ) -> Result<(), EngineError> {
        let org_id = self.require_org_id()?;
        let path = format!("/org/{org_id}/shares/children");
        let mut body = serde_json::json!({
            "childChatId": child_chat_id,
            "parentChatId": parent_chat_id,
        });
        if let Some(root) = root_chat_id.filter(|r| !r.is_empty()) {
            body["rootChatId"] = serde_json::Value::String(root.to_string());
        }
        let res = self.http_send(reqwest::Method::POST, &path, Some(body)).await?;
        if !res.status().is_success() {
            return Err(http_status_to_engine_error(res).await);
        }
        Ok(())
    }

    pub async fn list_shares(&self) -> Result<Vec<ShareSummary>, EngineError> {
        #[derive(serde::Deserialize)]
        struct Resp {
            #[serde(default)]
            shares: Vec<ShareSummary>,
        }
        let org_id = self.require_org_id()?;
        let path = format!("/org/{org_id}/shares");
        let res = self.http_send(reqwest::Method::GET, &path, None).await?;
        if !res.status().is_success() {
            return Err(http_status_to_engine_error(res).await);
        }
        let resp: Resp = res.json().await.map_err(|e| {
            EngineError::Other(format!("malformed shares response: {}", describe_http_error(e)))
        })?;
        self.replace_shares(resp.shares.clone());
        Ok(self.shares_snapshot())
    }

    pub async fn get_share(&self, chat_id: &str) -> Result<Option<ShareSummary>, EngineError> {
        #[derive(serde::Deserialize)]
        struct Resp {
            share: Option<ShareSummary>,
        }
        let org_id = self.require_org_id()?;
        let path = format!("/org/{org_id}/shares/{chat_id}");
        let res = self.http_send(reqwest::Method::GET, &path, None).await?;
        if res.status() == reqwest::StatusCode::NOT_FOUND {
            self.remove_share_cache(chat_id);
            return Ok(None);
        }
        if !res.status().is_success() {
            return Err(http_status_to_engine_error(res).await);
        }
        let body: serde_json::Value = res.json().await.map_err(|e| {
            EngineError::Other(format!("malformed share response: {}", describe_http_error(e)))
        })?;
        let share = if body.get("share").is_some() {
            serde_json::from_value::<Resp>(body)
                .map_err(|e| EngineError::Other(format!("malformed share response: {e}")))?
                .share
        } else {
            serde_json::from_value::<ShareSummary>(body).ok()
        };
        if let Some(mut s) = share {
            let uid = self.current_user_id();
            normalize_share(&mut s, uid.as_deref());
            self.upsert_share_cache(s.clone());
            Ok(Some(s))
        } else {
            Ok(None)
        }
    }

    pub async fn update_share(
        &self,
        chat_id: &str,
        body: serde_json::Value,
    ) -> Result<ShareSummary, EngineError> {
        #[derive(serde::Deserialize)]
        struct Resp {
            share: ShareSummary,
        }
        let org_id = self.require_org_id()?;
        let path = format!("/org/{org_id}/shares/{chat_id}");
        let res = self
            .http_send(reqwest::Method::PUT, &path, Some(body))
            .await?;
        if !res.status().is_success() {
            return Err(http_status_to_engine_error(res).await);
        }
        let val: serde_json::Value = res.json().await.map_err(|e| {
            EngineError::Other(format!("malformed share response: {}", describe_http_error(e)))
        })?;
        let mut share = if val.get("share").is_some() {
            serde_json::from_value::<Resp>(val)
                .map_err(|e| EngineError::Other(format!("malformed share response: {e}")))?
                .share
        } else {
            serde_json::from_value::<ShareSummary>(val)
                .map_err(|e| EngineError::Other(format!("malformed share response: {e}")))?
        };
        let uid = self.current_user_id();
        normalize_share(&mut share, uid.as_deref());
        self.upsert_share_cache(share.clone());
        Ok(share)
    }

    pub async fn delete_share(&self, chat_id: &str) -> Result<(), EngineError> {
        let org_id = self.require_org_id()?;
        let path = format!("/org/{org_id}/shares/{chat_id}");
        let res = self.http_send(reqwest::Method::DELETE, &path, None).await?;
        if res.status() != reqwest::StatusCode::NOT_FOUND && !res.status().is_success() {
            return Err(http_status_to_engine_error(res).await);
        }
        self.remove_share_cache(chat_id);
        Ok(())
    }

    pub async fn add_member(
        &self,
        chat_id: &str,
        user_id: &str,
        role: ShareRole,
    ) -> Result<ShareSummary, EngineError> {
        #[derive(serde::Deserialize)]
        struct Resp {
            share: ShareSummary,
        }
        let org_id = self.require_org_id()?;
        let path = format!("/org/{org_id}/shares/{chat_id}/members");
        let res = self
            .http_send(
                reqwest::Method::POST,
                &path,
                Some(serde_json::json!({ "userId": user_id, "role": role })),
            )
            .await?;
        if !res.status().is_success() {
            return Err(http_status_to_engine_error(res).await);
        }
        let val: serde_json::Value = res.json().await.map_err(|e| {
            EngineError::Other(format!("malformed member response: {}", describe_http_error(e)))
        })?;
        let mut share = if val.get("share").is_some() {
            serde_json::from_value::<Resp>(val)
                .map_err(|e| EngineError::Other(format!("malformed member response: {e}")))?
                .share
        } else {
            serde_json::from_value::<ShareSummary>(val)
                .map_err(|e| EngineError::Other(format!("malformed member response: {e}")))?
        };
        let uid = self.current_user_id();
        normalize_share(&mut share, uid.as_deref());
        self.upsert_share_cache(share.clone());
        Ok(share)
    }

    pub async fn remove_member(
        &self,
        chat_id: &str,
        member_user_id: &str,
    ) -> Result<Option<ShareSummary>, EngineError> {
        let org_id = self.require_org_id()?;
        let path = format!("/org/{org_id}/shares/{chat_id}/members/{member_user_id}");
        let res = self.http_send(reqwest::Method::DELETE, &path, None).await?;
        if !res.status().is_success() {
            return Err(http_status_to_engine_error(res).await);
        }
        let val: serde_json::Value = res.json().await.map_err(|e| {
            EngineError::Other(format!("malformed member response: {}", describe_http_error(e)))
        })?;
        if let Some(share_val) = val.get("share") {
            let mut share: ShareSummary = serde_json::from_value(share_val.clone())
                .map_err(|e| EngineError::Other(format!("malformed share response: {e}")))?;
            let uid = self.current_user_id();
            normalize_share(&mut share, uid.as_deref());
            self.upsert_share_cache(share.clone());
            return Ok(Some(share));
        }
        if let Ok(Some(share)) = self.get_share(chat_id).await {
            return Ok(Some(share));
        }
        if let Some(mut cached) = self.share_for(chat_id) {
            cached.members.retain(|m| m.user_id != member_user_id);
            self.upsert_share_cache(cached.clone());
            return Ok(Some(cached));
        }
        Ok(None)
    }

    pub async fn fetch_comments(
        &self,
        chat_id: &str,
        after_seq: u64,
    ) -> Result<(u64, Vec<zeron_proto::SessionComment>), EngineError> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Resp {
            #[serde(default)]
            comments: Vec<zeron_proto::SessionComment>,
            #[serde(default)]
            head_seq: u64,
        }
        let path = format!("/chat2/{chat_id}/comments?afterSeq={after_seq}");
        let res = self.http_send(reqwest::Method::GET, &path, None).await?;
        if !res.status().is_success() {
            return Err(http_status_to_engine_error(res).await);
        }
        let resp: Resp = res.json().await.map_err(|e| {
            EngineError::Other(format!("malformed comments response: {}", describe_http_error(e)))
        })?;
        Ok((resp.head_seq, resp.comments))
    }

    pub async fn post_comment(
        &self,
        chat_id: &str,
        body: &str,
        reply_to_message_id: Option<&str>,
        mentions: &[String],
    ) -> Result<zeron_proto::SessionComment, EngineError> {
        let mut payload = serde_json::json!({
            "body": body,
            "mentions": mentions,
        });
        if let Some(reply) = reply_to_message_id {
            payload["replyToMessageId"] = serde_json::Value::String(reply.to_string());
        }
        let path = format!("/chat2/{chat_id}/comments");
        let res = self
            .http_send(reqwest::Method::POST, &path, Some(payload))
            .await?;
        if !res.status().is_success() {
            return Err(http_status_to_engine_error(res).await);
        }
        let comment = decode_comment_response(res).await?;
        let _ = self
            .inner
            .comment_updates
            .send((chat_id.to_string(), comment.clone()));
        Ok(comment)
    }

    pub async fn edit_comment(
        &self,
        chat_id: &str,
        comment_id: &str,
        body: &str,
    ) -> Result<zeron_proto::SessionComment, EngineError> {
        let path = format!("/chat2/{chat_id}/comments/{comment_id}");
        let res = self
            .http_send(
                reqwest::Method::PATCH,
                &path,
                Some(serde_json::json!({ "body": body })),
            )
            .await?;
        if !res.status().is_success() {
            return Err(http_status_to_engine_error(res).await);
        }
        let comment = decode_comment_response(res).await?;
        let _ = self
            .inner
            .comment_updates
            .send((chat_id.to_string(), comment.clone()));
        Ok(comment)
    }

    pub async fn delete_comment(
        &self,
        chat_id: &str,
        comment_id: &str,
    ) -> Result<zeron_proto::SessionComment, EngineError> {
        let path = format!("/chat2/{chat_id}/comments/{comment_id}");
        let res = self
            .http_send(reqwest::Method::DELETE, &path, None)
            .await?;
        if !res.status().is_success() {
            return Err(http_status_to_engine_error(res).await);
        }
        let comment = decode_comment_response(res).await?;
        let _ = self
            .inner
            .comment_updates
            .send((chat_id.to_string(), comment.clone()));
        Ok(comment)
    }

    fn current_user_id(&self) -> Option<String> {
        lock(&self.inner.auth)
            .as_ref()
            .and_then(|auth| auth.user_id())
    }

    fn active_org_id(&self) -> Option<String> {
        if let Some(auth) = lock(&self.inner.auth).clone()
            && let Some(org) = auth.state().org_id()
            && !org.trim().is_empty()
        {
            return Some(org.to_string());
        }
        lock(&self.inner.org_id)
            .clone()
            .filter(|o| !o.trim().is_empty())
            .or_else(|| {
                self.inner
                    .edge
                    .as_ref()
                    .and_then(|e| e.org_id.clone())
                    .filter(|o| !o.trim().is_empty())
            })
    }

    fn require_org_id(&self) -> Result<String, EngineError> {
        self.active_org_id()
            .ok_or_else(|| EngineError::Other("no active organization".into()))
    }

    fn replace_shares(&self, mut shares: Vec<ShareSummary>) {
        let uid = self.current_user_id();
        for share in &mut shares {
            normalize_share(share, uid.as_deref());
        }
        sort_shares(&mut shares);
        self.inner.shares_tx.send_replace(shares);
    }

    fn upsert_share_cache(&self, mut share: ShareSummary) {
        let uid = self.current_user_id();
        normalize_share(&mut share, uid.as_deref());
        self.inner.shares_tx.send_modify(|shares| {
            if let Some(pos) = shares.iter().position(|s| s.chat_id == share.chat_id) {
                shares[pos] = share;
            } else {
                shares.push(share);
            }
            sort_shares(shares);
        });
    }

    fn remove_share_cache(&self, chat_id: &str) {
        self.inner.shares_tx.send_modify(|shares| {
            shares.retain(|s| s.chat_id != chat_id);
        });
    }

    async fn http_send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<reqwest::Response, EngineError> {
        let edge = self
            .inner
            .edge
            .as_ref()
            .ok_or_else(|| EngineError::Other("edge is not configured".into()))?;
        let url = format!("{}{}", edge.url.trim_end_matches('/'), path);
        let token = edge.bearer().await?;
        let mut req = self
            .inner
            .http
            .request(method.clone(), &url)
            .bearer_auth(token);
        if let Some(payload) = &body {
            req = req.json(payload);
        }
        let res = req.send().await.map_err(|e| {
            EngineError::Other(format!(
                "the edge is unreachable: {}",
                describe_http_error(e)
            ))
        })?;
        let auth = lock(&self.inner.auth).clone();
        if res.status() == reqwest::StatusCode::UNAUTHORIZED
            && let Some(auth) = auth
            && let Ok(fresh) = auth.force_refresh_access_token().await
        {
            let mut retry = self.inner.http.request(method, &url).bearer_auth(fresh);
            if let Some(payload) = &body {
                retry = retry.json(payload);
            }
            return retry.send().await.map_err(|e| {
                EngineError::Other(format!(
                    "the edge is unreachable: {}",
                    describe_http_error(e)
                ))
            });
        }
        Ok(res)
    }
}

async fn decode_comment_response(
    res: reqwest::Response,
) -> Result<zeron_proto::SessionComment, EngineError> {
    #[derive(serde::Deserialize)]
    struct Resp {
        comment: zeron_proto::SessionComment,
    }
    let val: serde_json::Value = res.json().await.map_err(|e| {
        EngineError::Other(format!(
            "malformed comment response: {}",
            describe_http_error(e)
        ))
    })?;
    if val.get("comment").is_some() {
        Ok(serde_json::from_value::<Resp>(val)
            .map_err(|e| EngineError::Other(format!("malformed comment response: {e}")))?
            .comment)
    } else {
        serde_json::from_value::<zeron_proto::SessionComment>(val)
            .map_err(|e| EngineError::Other(format!("malformed comment response: {e}")))
    }
}

async fn http_status_to_engine_error(res: reqwest::Response) -> EngineError {
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    let parsed_err = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("error")
                .or_else(|| v.get("message"))
                .and_then(|m| m.as_str())
                .map(ToOwned::to_owned)
        });
    if status == reqwest::StatusCode::FORBIDDEN {
        return EngineError::PermissionDenied(
            parsed_err.unwrap_or_else(|| "forbidden".to_string()),
        );
    }
    let detail = parsed_err.unwrap_or_else(|| {
        if text.trim().is_empty() {
            format!("HTTP {}", status.as_u16())
        } else {
            text
        }
    });
    EngineError::Other(detail)
}

async fn wait_auth_state_change(rx: &mut Option<watch::Receiver<AuthState>>) -> bool {
    match rx {
        Some(rx) => rx.changed().await.is_ok(),
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use futures::{SinkExt, StreamExt};
    use http_body_util::{BodyExt, Full};
    use hyper::body::Incoming;
    use hyper::server::conn::http1;
    use hyper::service::service_fn;
    use hyper::{Method, Request, Response, StatusCode};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message as WsMessage;
    use zeron_proto::{OrgShareRole, SessionHostKind};

    fn test_share(chat_id: &str, role: ShareRole, frozen: bool) -> ShareSummary {
        ShareSummary {
            chat_id: chat_id.into(),
            root_chat_id: chat_id.into(),
            org_id: "org-1".into(),
            owner_user_id: "u-owner".into(),
            host_device_id: "dev-host".into(),
            host_kind: SessionHostKind::Local,
            space_id: None,
            repo_id: None,
            github_repo: None,
            branch: None,
            title: format!("Chat {chat_id}"),
            org_role: OrgShareRole::None,
            local_terminal_opt_in: false,
            local_write_opt_in: false,
            owner_only_approvals: true,
            frozen,
            acl_version: 1,
            updated_at: 1000,
            role,
            members: Vec::new(),
        }
    }

    #[tokio::test]
    async fn org_sync_ws_and_http_crud_and_child_registration() {
        let recorded_children: Arc<Mutex<Vec<serde_json::Value>>> =
            Arc::new(Mutex::new(Vec::new()));
        let share_state: Arc<Mutex<HashMap<String, ShareSummary>>> = Arc::new(Mutex::new({
            let mut map = HashMap::new();
            map.insert(
                "chat-seed".into(),
                test_share("chat-seed", ShareRole::Viewer, false),
            );
            map
        }));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let children_srv = recorded_children.clone();
        let shares_srv = share_state.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let children = children_srv.clone();
                let shares = shares_srv.clone();
                tokio::spawn(async move {
                    // Peek to see if this is a WebSocket upgrade.
                    let mut peek = [0u8; 1024];
                    let n = stream.peek(&mut peek).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&peek[..n]);
                    if head.contains("Upgrade: websocket") || head.contains("upgrade: websocket") {
                        let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                            return;
                        };
                        let seed: Vec<_> = lock(&shares).values().cloned().collect();
                        let _ = ws
                            .send(WsMessage::Text(
                                serde_json::json!({
                                    "type": "hello",
                                    "orgId": "org-1",
                                    "policies": OrgPolicies {
                                        org_cloud_enabled: true,
                                        ..OrgPolicies::default()
                                    },
                                    "shares": seed,
                                    "revocationEpoch": 1
                                })
                                .to_string(),
                            ))
                            .await;
                        while ws.next().await.is_some() {}
                        return;
                    }

                    let io = hyper_util_compat_io(stream);
                    let _ = http1::Builder::new()
                        .serve_connection(
                            io,
                            service_fn(move |req: Request<Incoming>| {
                                let children = children.clone();
                                let shares = shares.clone();
                                async move {
                                    let path = req.uri().path().to_string();
                                    let method = req.method().clone();
                                    let body_bytes = req
                                        .into_body()
                                        .collect()
                                        .await
                                        .map(|c| c.to_bytes())
                                        .unwrap_or_default();
                                    let body_json: serde_json::Value =
                                        serde_json::from_slice(&body_bytes).unwrap_or_default();

                                    if method == Method::GET && path == "/org/org-1/shares" {
                                        let list: Vec<_> = lock(&shares).values().cloned().collect();
                                        return Ok::<_, std::convert::Infallible>(json_resp(
                                            StatusCode::OK,
                                            serde_json::json!({ "shares": list }),
                                        ));
                                    }
                                    if path == "/org/org-1/shares/children"
                                        && method == Method::POST
                                    {
                                        lock(&children).push(body_json.clone());
                                        return Ok(json_resp(StatusCode::OK, body_json));
                                    }
                                    if let Some(rest) = path.strip_prefix("/org/org-1/shares/") {
                                        if let Some((chat_id, suffix)) = rest.split_once("/members")
                                        {
                                            if method == Method::POST && suffix.is_empty() {
                                                let mut map = lock(&shares);
                                                if let Some(share) = map.get_mut(chat_id) {
                                                    share.members.push(zeron_proto::ShareMember {
                                                        user_id: body_json["userId"]
                                                            .as_str()
                                                            .unwrap_or_default()
                                                            .into(),
                                                        role: serde_json::from_value(
                                                            body_json["role"].clone(),
                                                        )
                                                        .unwrap_or(ShareRole::Viewer),
                                                        invited_by: "u-owner".into(),
                                                        created_at: 2000,
                                                    });
                                                    let cloned = share.clone();
                                                    return Ok(json_resp(
                                                        StatusCode::OK,
                                                        serde_json::json!({ "share": cloned }),
                                                    ));
                                                }
                                            }
                                            if method == Method::DELETE
                                                && let Some(uid) = suffix.strip_prefix('/')
                                            {
                                                let mut map = lock(&shares);
                                                if let Some(share) = map.get_mut(chat_id) {
                                                    share.members.retain(|m| m.user_id != uid);
                                                    let cloned = share.clone();
                                                    return Ok(json_resp(
                                                        StatusCode::OK,
                                                        serde_json::json!({ "share": cloned }),
                                                    ));
                                                }
                                            }
                                        } else if method == Method::GET {
                                            if let Some(share) = lock(&shares).get(rest).cloned() {
                                                return Ok(json_resp(
                                                    StatusCode::OK,
                                                    serde_json::json!({ "share": share }),
                                                ));
                                            }
                                            return Ok(json_resp(
                                                StatusCode::NOT_FOUND,
                                                serde_json::json!({ "error": "not_found" }),
                                            ));
                                        } else if method == Method::PUT {
                                            if rest == "chat-forbidden" {
                                                return Ok(json_resp(
                                                    StatusCode::FORBIDDEN,
                                                    serde_json::json!({ "error": "read_only" }),
                                                ));
                                            }
                                            let mut share =
                                                test_share(rest, ShareRole::Owner, false);
                                            if let Some(t) = body_json["title"].as_str() {
                                                share.title = t.to_string();
                                            }
                                            lock(&shares).insert(rest.to_string(), share.clone());
                                            return Ok(json_resp(
                                                StatusCode::OK,
                                                serde_json::json!({ "share": share }),
                                            ));
                                        } else if method == Method::DELETE {
                                            lock(&shares).remove(rest);
                                            return Ok(json_resp(
                                                StatusCode::OK,
                                                serde_json::json!({ "ok": true }),
                                            ));
                                        }
                                    }
                                    Ok(json_resp(
                                        StatusCode::NOT_FOUND,
                                        serde_json::json!({ "error": "not_found" }),
                                    ))
                                }
                            }),
                        )
                        .await;
                });
            }
        });

        let edge = EdgeConfig::with_static_token(format!("http://{addr}"), "tok-1")
            .with_device("dev-1")
            .with_org(Some("org-1".into()));
        let org_sync = OrgSync::new(WorkspaceScope::Synced, Some(edge.clone()), "dev-1".into());
        org_sync.start_with_edge(edge);

        let mut shares_rx = org_sync.watch_shares();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if org_sync.share_for("chat-seed").is_some() {
                    break;
                }
                shares_rx.changed().await.unwrap();
            }
        })
        .await
        .expect("WS hello populates shares");

        assert!(org_sync.policies_snapshot().org_cloud_enabled);
        assert!(org_sync.is_read_only("chat-seed"));
        // --sub-- child inherits viewer read-only from parent
        assert!(org_sync.is_read_only("chat-seed--sub--tool-1"));

        // register_share_child propagates child registration non-blockingly
        org_sync.register_share_child("child-1", "chat-seed", None);
        assert!(org_sync.is_read_only("child-1"));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if !lock(&recorded_children).is_empty() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("register_share_child posts POST /org/org-1/shares/children");
        assert_eq!(lock(&recorded_children)[0]["childChatId"], "child-1");
        assert_eq!(lock(&recorded_children)[0]["parentChatId"], "chat-seed");

        // CRUD mutations
        let created = org_sync
            .update_share("chat-new", serde_json::json!({ "title": "Shared One" }))
            .await
            .unwrap();
        assert_eq!(created.title, "Shared One");
        assert_eq!(
            org_sync.get_share("chat-new").await.unwrap().unwrap().title,
            "Shared One"
        );
        let with_member = org_sync
            .add_member("chat-new", "u-driver", ShareRole::Driver)
            .await
            .unwrap();
        assert_eq!(with_member.members.len(), 1);
        let after_remove = org_sync
            .remove_member("chat-new", "u-driver")
            .await
            .unwrap()
            .unwrap();
        assert!(after_remove.members.is_empty());
        org_sync.delete_share("chat-new").await.unwrap();
        assert!(org_sync.share_for("chat-new").is_none());

        // 403 maps cleanly to EngineError::PermissionDenied
        let err = org_sync
            .update_share("chat-forbidden", serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(matches!(err, EngineError::PermissionDenied(ref m) if m == "read_only"));

        org_sync.shutdown();
        server.abort();
    }

    fn json_resp(status: StatusCode, body: serde_json::Value) -> Response<Full<Bytes>> {
        Response::builder()
            .status(status)
            .header("content-type", "application/json")
            .body(Full::new(Bytes::from(body.to_string())))
            .unwrap()
    }

    struct TokioIo<T>(T);

    fn hyper_util_compat_io(
        stream: tokio::net::TcpStream,
    ) -> TokioIo<tokio::net::TcpStream> {
        TokioIo(stream)
    }

    impl hyper::rt::Read for TokioIo<tokio::net::TcpStream> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            mut buf: hyper::rt::ReadBufCursor<'_>,
        ) -> std::task::Poll<Result<(), std::io::Error>> {
            let n = unsafe {
                let mut tbuf = tokio::io::ReadBuf::uninit(buf.as_mut());
                match tokio::io::AsyncRead::poll_read(std::pin::Pin::new(&mut self.0), cx, &mut tbuf)
                {
                    std::task::Poll::Ready(Ok(())) => tbuf.filled().len(),
                    std::task::Poll::Ready(Err(e)) => return std::task::Poll::Ready(Err(e)),
                    std::task::Poll::Pending => return std::task::Poll::Pending,
                }
            };
            unsafe {
                buf.advance(n);
            }
            std::task::Poll::Ready(Ok(()))
        }
    }

    impl hyper::rt::Write for TokioIo<tokio::net::TcpStream> {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<Result<usize, std::io::Error>> {
            tokio::io::AsyncWrite::poll_write(std::pin::Pin::new(&mut self.0), cx, buf)
        }
        fn poll_flush(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), std::io::Error>> {
            tokio::io::AsyncWrite::poll_flush(std::pin::Pin::new(&mut self.0), cx)
        }
        fn poll_shutdown(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), std::io::Error>> {
            tokio::io::AsyncWrite::poll_shutdown(std::pin::Pin::new(&mut self.0), cx)
        }
    }
}
