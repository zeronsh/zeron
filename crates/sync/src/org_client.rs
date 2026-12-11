use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use futures::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use zeron_proto::{OrgNotification, OrgPolicies, ShareSummary};

use crate::types::{StaticUrl, SyncError, UrlProvider};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const PING_INTERVAL: Duration = Duration::from_secs(15);
const SILENCE_LEASE: Duration = Duration::from_secs(45);
const BACKOFF_BASE: Duration = Duration::from_millis(250);
const BACKOFF_CAP: Duration = Duration::from_secs(16);
const STABLE_RESET: Duration = Duration::from_secs(30);
const OFFLINE_PARK_RECHECK: Duration = Duration::from_secs(30);

pub type OrgTokenRefresher =
    Arc<dyn Fn() -> BoxFuture<'static, Result<(), SyncError>> + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub enum OrgRoomEvent {
    Connected,
    Disconnected,
    AuthRejected,
    Hello {
        org_id: String,
        policies: OrgPolicies,
        shares: Vec<ShareSummary>,
        revocation_epoch: u64,
    },
    PolicyUpdate(OrgPolicies),
    ShareUpsert(ShareSummary),
    ShareRemove {
        chat_id: String,
    },
    Notification(OrgNotification),
    MemberRevoked {
        user_id: String,
        epoch: u64,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum OrgServerMsg {
    Hello {
        #[serde(default, rename = "orgId")]
        org_id: String,
        #[serde(default)]
        policies: OrgPolicies,
        #[serde(default)]
        shares: Vec<ShareSummary>,
        #[serde(default, rename = "revocationEpoch")]
        revocation_epoch: u64,
    },
    PolicyUpdate {
        policies: OrgPolicies,
    },
    ShareUpsert {
        share: ShareSummary,
    },
    ShareRemove {
        #[serde(rename = "chatId")]
        chat_id: String,
    },
    Notification {
        notification: OrgNotification,
    },
    MemberRevoked {
        #[serde(rename = "userId")]
        user_id: String,
        #[serde(default)]
        epoch: u64,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Default)]
struct Shared {
    org_id: String,
    shares: HashMap<String, ShareSummary>,
    policies: OrgPolicies,
    revocation_epoch: u64,
    connected: bool,
    revoked: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

enum DialOutcome {
    Connected(crate::dial::WsStream),
    Unauthorized(SyncError),
    Forbidden(SyncError),
    Retryable(SyncError),
}

enum SessionEnd {
    Reconnect,
    RefreshAuth,
    Forbidden,
    Stop,
}

enum Waited {
    Elapsed,
    Woke,
    Shutdown,
}

pub struct OrgClient {
    shared: Arc<Mutex<Shared>>,
    events: broadcast::Sender<OrgRoomEvent>,
    shutdown: watch::Sender<bool>,
    redial: mpsc::Sender<()>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl OrgClient {
    /// Spawns a background `/org/{orgId}/ws` client that connects and reconnects
    /// with exponential backoff without blocking startup.
    pub fn spawn(
        provider: Arc<dyn UrlProvider>,
        token_changes: Option<watch::Receiver<u64>>,
        refresher: Option<OrgTokenRefresher>,
    ) -> Self {
        Self::spawn_internal(provider, token_changes, refresher, None)
    }

    pub async fn connect(url: &str) -> Result<Self, SyncError> {
        Self::connect_via(Arc::new(StaticUrl(url.to_string()))).await
    }

    pub async fn connect_via(provider: Arc<dyn UrlProvider>) -> Result<Self, SyncError> {
        Self::connect_via_with_refresh(provider, None, None).await
    }

    pub async fn connect_via_with_refresh(
        provider: Arc<dyn UrlProvider>,
        token_changes: Option<watch::Receiver<u64>>,
        refresher: Option<OrgTokenRefresher>,
    ) -> Result<Self, SyncError> {
        let (ready_tx, ready_rx) = oneshot::channel();
        let client = Self::spawn_internal(provider, token_changes, refresher, Some(ready_tx));
        match ready_rx.await {
            Ok(Ok(())) => Ok(client),
            Ok(Err(err)) => {
                client.shutdown().await;
                Err(err)
            }
            Err(_) => Err(SyncError::Closed),
        }
    }

    fn spawn_internal(
        provider: Arc<dyn UrlProvider>,
        token_changes: Option<watch::Receiver<u64>>,
        refresher: Option<OrgTokenRefresher>,
        ready: Option<oneshot::Sender<Result<(), SyncError>>>,
    ) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (events, _) = broadcast::channel(256);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (redial_tx, redial_rx) = mpsc::channel(4);

        let actor = Actor {
            provider,
            shared: shared.clone(),
            events: events.clone(),
            shutdown: shutdown_rx,
            redial_rx,
            token_changes,
            refresher,
        };
        let task = tokio::spawn(actor.run(ready));

        Self {
            shared,
            events,
            shutdown: shutdown_tx,
            redial: redial_tx,
            task: Some(task),
        }
    }

    pub fn events(&self) -> broadcast::Receiver<OrgRoomEvent> {
        self.events.subscribe()
    }

    pub fn connected(&self) -> bool {
        lock(&self.shared).connected
    }

    pub fn org_id(&self) -> String {
        lock(&self.shared).org_id.clone()
    }

    pub fn shares(&self) -> Vec<ShareSummary> {
        let mut out: Vec<_> = lock(&self.shared).shares.values().cloned().collect();
        out.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.chat_id.cmp(&b.chat_id))
        });
        out
    }

    pub fn share(&self, chat_id: &str) -> Option<ShareSummary> {
        lock(&self.shared).shares.get(chat_id).cloned()
    }

    pub fn policies(&self) -> OrgPolicies {
        lock(&self.shared).policies.clone()
    }

    pub fn revocation_epoch(&self) -> u64 {
        lock(&self.shared).revocation_epoch
    }

    pub fn revoked(&self) -> bool {
        lock(&self.shared).revoked
    }

    pub fn redial(&self) {
        let _ = self.redial.try_send(());
    }

    pub async fn shutdown(mut self) {
        let _ = self.shutdown.send(true);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for OrgClient {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

struct Actor {
    provider: Arc<dyn UrlProvider>,
    shared: Arc<Mutex<Shared>>,
    events: broadcast::Sender<OrgRoomEvent>,
    shutdown: watch::Receiver<bool>,
    redial_rx: mpsc::Receiver<()>,
    token_changes: Option<watch::Receiver<u64>>,
    refresher: Option<OrgTokenRefresher>,
}

impl Actor {
    async fn run(mut self, mut ready: Option<oneshot::Sender<Result<(), SyncError>>>) {
        let mut wake = crate::wake::subscribe();
        let mut online = crate::wake::subscribe_online();
        let mut backoff = BACKOFF_BASE;
        let mut refreshed_for_401 = false;

        loop {
            if *self.shutdown.borrow() {
                return;
            }
            if crate::wake::is_resting() {
                tokio::select! {
                    _ = crate::wake::until_awake() => {}
                    _ = self.shutdown.changed() => {}
                }
                continue;
            }
            while self.redial_rx.try_recv().is_ok() {}

            let mut shutdown_dial = self.shutdown.clone();
            let dial = tokio::select! {
                res = tokio::time::timeout(CONNECT_TIMEOUT, dial_org(&self.provider)) => match res {
                    Ok(outcome) => outcome,
                    Err(_) => DialOutcome::Retryable(SyncError::WebSocket("org room connect timeout".into())),
                },
                _ = shutdown_dial.changed() => {
                    if *shutdown_dial.borrow() {
                        return;
                    }
                    continue;
                }
            };

            let ws = match dial {
                DialOutcome::Connected(ws) => {
                    refreshed_for_401 = false;
                    ws
                }
                DialOutcome::Unauthorized(err) => {
                    let _ = self.events.send(OrgRoomEvent::AuthRejected);
                    if !refreshed_for_401 && let Some(refresher) = &self.refresher {
                        refreshed_for_401 = true;
                        match refresher().await {
                            Ok(()) => {
                                backoff = BACKOFF_BASE;
                                continue;
                            }
                            Err(refresh_err) => {
                                tracing::warn!(error = %refresh_err, "org room token refresh failed after 401");
                            }
                        }
                    }
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(Err(err));
                        return;
                    }
                    match self.wait_backoff(&mut wake, &mut online, backoff).await {
                        Waited::Shutdown => return,
                        Waited::Woke => {
                            refreshed_for_401 = false;
                            backoff = BACKOFF_BASE;
                        }
                        Waited::Elapsed => backoff = (backoff * 2).min(BACKOFF_CAP),
                    }
                    continue;
                }
                DialOutcome::Forbidden(err) => {
                    lock(&self.shared).revoked = true;
                    let _ = self.events.send(OrgRoomEvent::AuthRejected);
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(Err(err));
                        return;
                    }
                    // Wait for token change/wake or backoff instead of spinning on 403.
                    match self.wait_backoff(&mut wake, &mut online, BACKOFF_CAP).await {
                        Waited::Shutdown => return,
                        Waited::Woke => backoff = BACKOFF_BASE,
                        Waited::Elapsed => {}
                    }
                    continue;
                }
                DialOutcome::Retryable(err) => {
                    tracing::debug!(error = %err, backoff_ms = backoff.as_millis() as u64, "org room dial failed; retrying");
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(Err(err));
                        return;
                    }
                    match self.wait_backoff(&mut wake, &mut online, backoff).await {
                        Waited::Shutdown => return,
                        Waited::Woke => backoff = BACKOFF_BASE,
                        Waited::Elapsed => backoff = (backoff * 2).min(BACKOFF_CAP),
                    }
                    continue;
                }
            };

            let session_started = tokio::time::Instant::now();
            let end = self.run_session(ws, &mut ready).await;
            let was_connected = {
                let mut shared = lock(&self.shared);
                std::mem::replace(&mut shared.connected, false)
            };
            if was_connected {
                let _ = self.events.send(OrgRoomEvent::Disconnected);
            }

            match end {
                SessionEnd::Stop => return,
                SessionEnd::Forbidden => {
                    lock(&self.shared).revoked = true;
                    let _ = self.events.send(OrgRoomEvent::AuthRejected);
                    match self.wait_backoff(&mut wake, &mut online, BACKOFF_CAP).await {
                        Waited::Shutdown => return,
                        Waited::Woke => backoff = BACKOFF_BASE,
                        Waited::Elapsed => {}
                    }
                }
                SessionEnd::RefreshAuth => {
                    let _ = self.events.send(OrgRoomEvent::AuthRejected);
                    if let Some(refresher) = &self.refresher {
                        if let Err(err) = refresher().await {
                            tracing::warn!(error = %err, "org room token refresh failed after close");
                        } else {
                            backoff = BACKOFF_BASE;
                            continue;
                        }
                    }
                    match self.wait_backoff(&mut wake, &mut online, backoff).await {
                        Waited::Shutdown => return,
                        Waited::Woke => backoff = BACKOFF_BASE,
                        Waited::Elapsed => backoff = (backoff * 2).min(BACKOFF_CAP),
                    }
                }
                SessionEnd::Reconnect => {
                    if was_connected && session_started.elapsed() >= STABLE_RESET {
                        backoff = BACKOFF_BASE;
                    }
                    match self.wait_backoff(&mut wake, &mut online, backoff).await {
                        Waited::Shutdown => return,
                        Waited::Woke => backoff = BACKOFF_BASE,
                        Waited::Elapsed => backoff = (backoff * 2).min(BACKOFF_CAP),
                    }
                }
            }
        }
    }

    async fn run_session(
        &mut self,
        ws: crate::dial::WsStream,
        ready: &mut Option<oneshot::Sender<Result<(), SyncError>>>,
    ) -> SessionEnd {
        let progress = ws.progress;
        let (mut sink, mut stream) = ws.socket.split();
        let mut ping = crate::wake::beat_interval(PING_INTERVAL);

        loop {
            let next_msg = tokio::select! {
                biased;
                _ = self.shutdown.changed() => {
                    if *self.shutdown.borrow() {
                        let _ = sink.close().await;
                        return SessionEnd::Stop;
                    }
                    continue;
                }
                _ = crate::wake::until_resting() => {
                    let _ = sink.close().await;
                    return SessionEnd::Reconnect;
                }
                _ = self.redial_rx.recv() => {
                    let _ = sink.close().await;
                    return SessionEnd::Reconnect;
                }
                _ = wait_token_change(&mut self.token_changes) => {
                    let _ = sink.close().await;
                    return SessionEnd::Reconnect;
                }
                _ = ping.tick() => {
                    let _writing = progress.writing();
                    if !matches!(
                        progress
                            .while_progressing(SILENCE_LEASE, true, sink.send(WsMessage::Text("ping".into())))
                            .await,
                        Ok(Ok(()))
                    ) {
                        return SessionEnd::Reconnect;
                    }
                    continue;
                }
                msg = progress.while_progressing(SILENCE_LEASE, false, stream.next()) => msg,
            };

            match next_msg {
                Ok(Some(Ok(WsMessage::Text(text)))) => {
                    if text == "pong" {
                        continue;
                    }
                    self.handle_text(&text, ready);
                }
                Ok(Some(Ok(WsMessage::Ping(payload)))) => {
                    let _writing = progress.writing();
                    let _ = sink.send(WsMessage::Pong(payload)).await;
                }
                Ok(Some(Ok(WsMessage::Close(frame)))) => {
                    if let Some(cf) = frame {
                        let code: u16 = cf.code.into();
                        let reason = cf.reason.as_ref();
                        if code == 4401 || reason.eq_ignore_ascii_case("unauthorized") {
                            return SessionEnd::RefreshAuth;
                        }
                        if code == 4403
                            || reason == "membership_revoked"
                            || reason == "org_deleted"
                        {
                            return SessionEnd::Forbidden;
                        }
                    }
                    return SessionEnd::Reconnect;
                }
                Ok(Some(Ok(_))) => {}
                Ok(None) | Ok(Some(Err(_))) | Err(_) => {
                    return SessionEnd::Reconnect;
                }
            }
        }
    }

    fn handle_text(&self, text: &str, ready: &mut Option<oneshot::Sender<Result<(), SyncError>>>) {
        let msg = match serde_json::from_str::<OrgServerMsg>(text) {
            Ok(msg) => msg,
            Err(err) => {
                tracing::debug!(error = %err, "org room: ignoring unrecognized message");
                return;
            }
        };
        match msg {
            OrgServerMsg::Hello {
                org_id,
                policies,
                shares,
                revocation_epoch,
            } => {
                {
                    let mut shared = lock(&self.shared);
                    shared.org_id = org_id.clone();
                    shared.policies = policies.clone();
                    shared.revocation_epoch = revocation_epoch;
                    shared.revoked = false;
                    shared.shares.clear();
                    for share in &shares {
                        shared.shares.insert(share.chat_id.clone(), share.clone());
                    }
                    shared.connected = true;
                }
                let _ = self.events.send(OrgRoomEvent::Hello {
                    org_id,
                    policies,
                    shares,
                    revocation_epoch,
                });
                let _ = self.events.send(OrgRoomEvent::Connected);
                if let Some(ready) = ready.take() {
                    let _ = ready.send(Ok(()));
                }
            }
            OrgServerMsg::PolicyUpdate { policies } => {
                lock(&self.shared).policies = policies.clone();
                let _ = self.events.send(OrgRoomEvent::PolicyUpdate(policies));
            }
            OrgServerMsg::ShareUpsert { share } => {
                lock(&self.shared)
                    .shares
                    .insert(share.chat_id.clone(), share.clone());
                let _ = self.events.send(OrgRoomEvent::ShareUpsert(share));
            }
            OrgServerMsg::ShareRemove { chat_id } => {
                lock(&self.shared).shares.remove(&chat_id);
                let _ = self.events.send(OrgRoomEvent::ShareRemove { chat_id });
            }
            OrgServerMsg::Notification { notification } => {
                let _ = self.events.send(OrgRoomEvent::Notification(notification));
            }
            OrgServerMsg::MemberRevoked { user_id, epoch } => {
                {
                    let mut shared = lock(&self.shared);
                    shared.revocation_epoch = shared.revocation_epoch.max(epoch);
                }
                let _ = self
                    .events
                    .send(OrgRoomEvent::MemberRevoked { user_id, epoch });
            }
            OrgServerMsg::Unknown => {}
        }
    }

    async fn wait_backoff(
        &mut self,
        wake: &mut broadcast::Receiver<()>,
        online: &mut broadcast::Receiver<()>,
        wait: Duration,
    ) -> Waited {
        while wake.try_recv().is_ok() {}
        while online.try_recv().is_ok() {}
        let wait = if crate::wake::path_is_offline() {
            wait.max(OFFLINE_PARK_RECHECK)
        } else {
            wait
        };
        tokio::select! {
            _ = tokio::time::sleep(wait) => Waited::Elapsed,
            _ = wake.recv() => Waited::Woke,
            _ = online.recv() => Waited::Woke,
            _ = self.redial_rx.recv() => Waited::Woke,
            _ = wait_token_change(&mut self.token_changes) => Waited::Woke,
            _ = self.shutdown.changed() => {
                if *self.shutdown.borrow() {
                    Waited::Shutdown
                } else {
                    Waited::Elapsed
                }
            }
        }
    }
}

async fn dial_org(provider: &Arc<dyn UrlProvider>) -> DialOutcome {
    let url = match provider.url().await {
        Ok(url) => url,
        Err(SyncError::Auth(msg)) => return DialOutcome::Unauthorized(SyncError::Auth(msg)),
        Err(err) => return DialOutcome::Retryable(err),
    };
    match crate::dial::connect_ws(&url).await {
        Ok(ws) => DialOutcome::Connected(ws),
        Err(WsError::Http(resp)) => {
            let status = resp.status().as_u16();
            if status == 401 {
                DialOutcome::Unauthorized(SyncError::Auth("org room http 401".into()))
            } else if status == 403 {
                DialOutcome::Forbidden(SyncError::Auth("org room http 403".into()))
            } else {
                DialOutcome::Retryable(SyncError::WebSocket(format!("org room http {status}")))
            }
        }
        Err(err) => DialOutcome::Retryable(SyncError::WebSocket(err.to_string())),
    }
}

async fn wait_token_change(rx: &mut Option<watch::Receiver<u64>>) {
    match rx {
        Some(rx) => {
            if rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
        None => std::future::pending::<()>().await,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_hdr_async;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
    use tokio_tungstenite::tungstenite::http::StatusCode;
    use tokio_tungstenite::tungstenite::protocol::CloseFrame;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    use zeron_proto::{OrgShareRole, SessionHostKind, ShareRole};

    use super::*;

    fn sample_share(chat_id: &str, updated_at: i64, role: ShareRole) -> ShareSummary {
        ShareSummary {
            chat_id: chat_id.into(),
            root_chat_id: chat_id.into(),
            org_id: "org-1".into(),
            owner_user_id: "owner-1".into(),
            host_device_id: "dev-host".into(),
            host_kind: SessionHostKind::Local,
            space_id: None,
            repo_id: None,
            github_repo: None,
            branch: None,
            title: format!("Session {chat_id}"),
            org_role: OrgShareRole::None,
            local_terminal_opt_in: false,
            local_write_opt_in: false,
            owner_only_approvals: true,
            frozen: false,
            acl_version: 1,
            updated_at,
            role,
            members: Vec::new(),
        }
    }

    #[tokio::test]
    async fn org_client_handles_hello_shares_policies_notifications_and_revocations() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let initial_share = sample_share("chat-1", 100, ShareRole::Viewer);
            ws.send(WsMessage::Text(
                serde_json::to_string(&serde_json::json!({
                    "type": "hello",
                    "orgId": "org-1",
                    "policies": {
                        "allowWholeOrgShare": false,
                        "allowLocalHostDrivers": true,
                        "allowLocalVaultLeases": false,
                        "defaultLocalApprovalOwnerOnly": true,
                        "orgCloudEnabled": true,
                        "orgCloudMemberMonthlyCreditCap": 500
                    },
                    "shares": [initial_share],
                    "revocationEpoch": 2
                }))
                .unwrap(),
            ))
            .await
            .unwrap();

            let mut updated_share = sample_share("chat-1", 200, ShareRole::Driver);
            updated_share.acl_version = 2;
            ws.send(WsMessage::Text(
                serde_json::to_string(&serde_json::json!({
                    "type": "share_upsert",
                    "share": updated_share
                }))
                .unwrap(),
            ))
            .await
            .unwrap();

            let share2 = sample_share("chat-2", 300, ShareRole::Owner);
            ws.send(WsMessage::Text(
                serde_json::to_string(&serde_json::json!({
                    "type": "share_upsert",
                    "share": share2
                }))
                .unwrap(),
            ))
            .await
            .unwrap();

            ws.send(WsMessage::Text(
                serde_json::to_string(&serde_json::json!({
                    "type": "policy_update",
                    "policies": {
                        "allowWholeOrgShare": true,
                        "allowLocalHostDrivers": false,
                        "allowLocalVaultLeases": true,
                        "defaultLocalApprovalOwnerOnly": false,
                        "orgCloudEnabled": true
                    }
                }))
                .unwrap(),
            ))
            .await
            .unwrap();

            ws.send(WsMessage::Text(
                serde_json::to_string(&serde_json::json!({
                    "type": "notification",
                    "notification": {
                        "id": "n1",
                        "recipientUserId": "u1",
                        "kind": "comment_mention",
                        "chatId": "chat-1",
                        "actorUserId": "u2",
                        "payload": { "commentId": "c1" },
                        "createdAt": 400
                    }
                }))
                .unwrap(),
            ))
            .await
            .unwrap();

            ws.send(WsMessage::Text(
                serde_json::to_string(&serde_json::json!({
                    "type": "share_remove",
                    "chatId": "chat-2"
                }))
                .unwrap(),
            ))
            .await
            .unwrap();

            ws.send(WsMessage::Text(
                serde_json::to_string(&serde_json::json!({
                    "type": "member_revoked",
                    "userId": "u3",
                    "epoch": 5
                }))
                .unwrap(),
            ))
            .await
            .unwrap();

            let _ = ws.next().await;
        });

        let client = OrgClient::connect(&format!("ws://{addr}/org/org-1/ws?device=d1"))
            .await
            .unwrap();
        let mut events = client.events();

        // Wait until the last server message (member_revoked) has been processed.
        tokio::time::timeout(Duration::from_secs(2), async {
            while client.revocation_epoch() < 5 {
                let _ = events.recv().await;
            }
        })
        .await
        .expect("org client processed member_revoked");

        assert!(client.connected());
        assert_eq!(client.org_id(), "org-1");
        assert_eq!(client.revocation_epoch(), 5);
        assert!(client.policies().allow_whole_org_share);
        assert!(!client.policies().allow_local_host_drivers);
        assert!(client.policies().allow_local_vault_leases);
        let shares = client.shares();
        assert_eq!(shares.len(), 1);
        assert_eq!(shares[0].chat_id, "chat-1");
        assert_eq!(shares[0].role, ShareRole::Driver);
        assert_eq!(shares[0].acl_version, 2);
        assert!(client.share("chat-2").is_none());

        client.shutdown().await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn org_client_refreshes_token_on_401_and_4401_close() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let token = Arc::new(Mutex::new("stale-token".to_string()));
        let refresh_calls = Arc::new(AtomicUsize::new(0));

        let server = tokio::spawn(async move {
            // Attempt 1: HTTP 401 when stale-token is sent.
            let (stream1, _) = listener.accept().await.unwrap();
            let err = accept_hdr_async(stream1, |req: &Request, resp: Response| {
                let query = req.uri().query().unwrap_or("");
                if query.contains("token=fresh-1") {
                    Ok(resp)
                } else {
                    Err(Response::builder()
                        .status(StatusCode::UNAUTHORIZED)
                        .body(Some("expired".into()))
                        .unwrap())
                }
            })
            .await;
            assert!(err.is_err());

            // Attempt 2: accepts fresh-1, sends hello, then closes with 4401.
            let (stream2, _) = listener.accept().await.unwrap();
            let mut ws2 = accept_hdr_async(stream2, |req: &Request, resp: Response| {
                let query = req.uri().query().unwrap_or("");
                if query.contains("token=fresh-1") {
                    Ok(resp)
                } else {
                    Err(Response::builder()
                        .status(StatusCode::UNAUTHORIZED)
                        .body(Some("bad".into()))
                        .unwrap())
                }
            })
            .await
            .unwrap();
            ws2.send(WsMessage::Text(
                serde_json::json!({
                    "type": "hello",
                    "orgId": "org-1",
                    "shares": [],
                    "revocationEpoch": 1
                })
                .to_string(),
            ))
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(30)).await;
            ws2.close(Some(CloseFrame {
                code: CloseCode::Library(4401),
                reason: "unauthorized".into(),
            }))
            .await
            .unwrap();

            // Attempt 3: after 4401 refresh -> token=fresh-2 -> delivers new share.
            let (stream3, _) = listener.accept().await.unwrap();
            let mut ws3 = accept_hdr_async(stream3, |req: &Request, resp: Response| {
                let query = req.uri().query().unwrap_or("");
                if query.contains("token=fresh-2") {
                    Ok(resp)
                } else {
                    Err(Response::builder()
                        .status(StatusCode::UNAUTHORIZED)
                        .body(Some("expected fresh-2".into()))
                        .unwrap())
                }
            })
            .await
            .unwrap();
            let s = sample_share("chat-reconnected", 999, ShareRole::Driver);
            ws3.send(WsMessage::Text(
                serde_json::json!({
                    "type": "hello",
                    "orgId": "org-1",
                    "shares": [s],
                    "revocationEpoch": 2
                })
                .to_string(),
            ))
            .await
            .unwrap();
            let _ = ws3.next().await;
        });

        struct RotatingUrl {
            addr: std::net::SocketAddr,
            token: Arc<Mutex<String>>,
        }
        impl UrlProvider for RotatingUrl {
            fn url(&self) -> BoxFuture<'static, Result<String, SyncError>> {
                let addr = self.addr;
                let tok = lock(&self.token).clone();
                Box::pin(async move { Ok(format!("ws://{addr}/org/org-1/ws?token={tok}&device=d1")) })
            }
        }

        let token_for_refresh = token.clone();
        let refresh_counter = refresh_calls.clone();
        let refresher: OrgTokenRefresher = Arc::new(move || {
            let token_for_refresh = token_for_refresh.clone();
            let count = refresh_counter.fetch_add(1, Ordering::SeqCst) + 1;
            Box::pin(async move {
                *lock(&token_for_refresh) = format!("fresh-{count}");
                Ok(())
            })
        });

        let client = OrgClient::connect_via_with_refresh(
            Arc::new(RotatingUrl {
                addr,
                token: token.clone(),
            }),
            None,
            Some(refresher),
        )
        .await
        .unwrap();
        let mut events = client.events();

        // Wait for reconnect after 4401 and delivery of `chat-reconnected`.
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if client.share("chat-reconnected").is_some() {
                    break;
                }
                let _ = events.recv().await;
            }
        })
        .await
        .expect("org client refreshed and reconnected after 4401");

        assert_eq!(refresh_calls.load(Ordering::SeqCst), 2);
        assert_eq!(client.revocation_epoch(), 2);

        client.shutdown().await;
        server.await.unwrap();
    }
}
