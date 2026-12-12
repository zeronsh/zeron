use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use zeron_engine::{Auth, AuthConfig, AuthState};
use zeron_rpc::{TokenError, TokenSource};

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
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
}

fn fake_jwt(ttl_secs: i64, org_id: Option<&str>) -> String {
    let mut claims = serde_json::json!({ "sub": "user_1", "iat": 1_000, "exp": 1_000 + ttl_secs });
    if let Some(org) = org_id {
        claims["org_id"] = serde_json::json!(org);
    }
    format!("e30.{}.sig", base64url(claims.to_string().as_bytes()))
}

#[derive(Default)]
struct StubState {
    exchanges: AtomicUsize,
    block_exchange: AtomicBool,
    exchange_started: tokio::sync::Notify,
    release_exchange: tokio::sync::Notify,
    refreshes: AtomicUsize,
    drop_refresh: AtomicBool,
    refresh_status: AtomicUsize,
    block_refresh: AtomicBool,
    refresh_started: tokio::sync::Notify,
    release_refresh: tokio::sync::Notify,
    refresh_tokens: Mutex<Vec<String>>,
    token_ttl: AtomicUsize,
    exchange_org: Mutex<String>,
    create_org_conflict: Mutex<String>,
    plugin_keys: Mutex<Vec<serde_json::Value>>,
}

struct StubEdge {
    port: u16,
    state: Arc<StubState>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for StubEdge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl StubEdge {
    async fn start() -> StubEdge {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind stub");
        let port = listener.local_addr().expect("addr").port();
        let state = Arc::new(StubState::default());
        state.token_ttl.store(3600, Ordering::SeqCst);
        let handler_state = state.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(handle(stream, handler_state.clone()));
            }
        });
        StubEdge { port, state, task }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<(String, String, String)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.lines();
    let request_line = lines.next()?.to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    Some((method, target, String::from_utf8_lossy(&body).into_owned()))
}

async fn respond(stream: &mut tokio::net::TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn handle(mut stream: tokio::net::TcpStream, state: Arc<StubState>) {
    let Some((method, target, body)) = read_request(&mut stream).await else {
        return;
    };
    let path = target.split('?').next().unwrap_or("");
    let ttl = state.token_ttl.load(Ordering::SeqCst) as i64;
    match (method.as_str(), path) {
        ("GET", "/health") => {
            respond(&mut stream, "200 OK", r#"{"ok":true,"auth":"workos"}"#).await;
        }
        ("POST", "/auth/exchange") => {
            let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            if parsed.get("code").and_then(|v| v.as_str()).is_none() {
                respond(
                    &mut stream,
                    "400 Bad Request",
                    r#"{"error":"missing code"}"#,
                )
                .await;
                return;
            }
            let n = state.exchanges.fetch_add(1, Ordering::SeqCst) + 1;
            if state.block_exchange.load(Ordering::SeqCst) {
                state.exchange_started.notify_one();
                state.release_exchange.notified().await;
            }
            let org = state.exchange_org.lock().expect("lock").clone();
            let token = fake_jwt(ttl, (!org.is_empty()).then_some(org.as_str()));
            let response = serde_json::json!({
                "user": { "id": "user_1", "email": "w@example.com",
                          "firstName": "Wing", "lastName": "Test" },
                "accessToken": token,
                "refreshToken": format!("refresh-{n}"),
                "stepUp": { "token": format!("ticket-{n}"), "expiresAt": 0 },
            });
            respond(&mut stream, "200 OK", &response.to_string()).await;
        }
        ("POST", "/auth/refresh") => {
            let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let refresh_token = parsed
                .get("refreshToken")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            state
                .refresh_tokens
                .lock()
                .expect("lock")
                .push(refresh_token.to_string());
            if state.block_refresh.load(Ordering::SeqCst) {
                state.refresh_started.notify_one();
                state.release_refresh.notified().await;
            }
            if state.drop_refresh.load(Ordering::SeqCst) {
                state.refreshes.fetch_add(1, Ordering::SeqCst);
                return;
            }
            let status = state.refresh_status.load(Ordering::SeqCst);
            if status != 0 {
                state.refreshes.fetch_add(1, Ordering::SeqCst);
                respond(&mut stream, &format!("{status} Unavailable"), "{}").await;
                return;
            }
            if refresh_token == "dead" {
                respond(&mut stream, "401 Unauthorized", r#"{"error":"revoked"}"#).await;
                return;
            }
            let n = state.refreshes.fetch_add(1, Ordering::SeqCst) + 1;
            let org = parsed
                .get("organizationId")
                .and_then(|v| v.as_str())
                .or(Some("org_1"));
            let response = serde_json::json!({
                "accessToken": fake_jwt(ttl, org),
                "refreshToken": format!("rotated-{n}"),
            });
            respond(&mut stream, "200 OK", &response.to_string()).await;
        }
        ("GET", "/auth/orgs") => {
            respond(
                &mut stream,
                "200 OK",
                r#"{"orgs":[{"id":"om_1","organizationId":"org_1","name":"Acme"}]}"#,
            )
            .await;
        }
        ("POST", "/auth/orgs") => {
            let conflict = state.create_org_conflict.lock().expect("lock").clone();
            if conflict.is_empty() {
                respond(&mut stream, "200 OK", r#"{"organizationId":"org_new"}"#).await;
            } else {
                respond(&mut stream, "409 Conflict", &conflict).await;
            }
        }
        ("POST", "/plugin-keys") => {
            let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            state.plugin_keys.lock().expect("lock").push(parsed);
            respond(&mut stream, "200 OK", r#"{"ok":true}"#).await;
        }
        ("GET", "/plugin-keys") => {
            respond(&mut stream, "200 OK", r#"{"keys":[],"now":1}"#).await;
        }
        _ => respond(&mut stream, "404 Not Found", r#"{"error":"not_found"}"#).await,
    }
}

fn workos_config(edge_url: &str, data_dir: &std::path::Path) -> AuthConfig {
    let mut config = AuthConfig::new(edge_url, data_dir);
    config.workos_client_id = Some("client_test".into());
    config.workos_api_base = "https://authkit.example".into();
    config
}

fn query_param(url: &str, key: &str) -> Option<String> {
    url.split_once('?')?
        .1
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_string())
}

async fn wait_for<T: Clone + PartialEq>(
    rx: &mut tokio::sync::watch::Receiver<T>,
    check: impl Fn(&T) -> bool,
) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if check(&rx.borrow()) {
                return;
            }
            rx.changed().await.expect("state channel open");
        }
    })
    .await
    .expect("state reached in time");
}

#[tokio::test]
async fn dev_mode_is_signed_in_with_configured_bearer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut config = AuthConfig::new("http://127.0.0.1:1", dir.path());
    config.dev_user_id = "wing-dev".into();
    let auth = Auth::new(config);
    assert!(!auth.workos_enabled());
    assert!(!auth.loaded_workos_session());
    assert!(matches!(auth.state(), AuthState::SignedIn { user, .. } if user.id == "wing-dev"));
    assert_eq!(auth.access_token().await.as_deref(), Ok("wing-dev"));
    assert_eq!(auth.start_sign_in().await.expect("dev sign-in"), "");
    auth.complete_sign_in("whatever")
        .await
        .expect("dev complete is a no-op");
}

#[tokio::test]
async fn a_fresh_ticket_is_used_before_the_sign_in_is_announced() {
    let edge = StubEdge::start().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));
    let seen: Arc<Mutex<Vec<(String, AuthState, Option<String>, bool)>>> = Arc::default();
    let (record, probe) = (seen.clone(), auth.clone());
    auth.on_fresh_ticket(Arc::new(move |user: String| {
        let (record, probe) = (record.clone(), probe.clone());
        Box::pin(async move {
            let bearer = probe.access_token().await.is_ok();
            record.lock().unwrap().push((user, probe.state(), probe.step_up(), bearer));
        })
    }));
    let url = auth.start_headless_sign_in();
    let state = query_param(&url, "state").expect("state param");
    auth.complete_sign_in(&format!("{state}.code123")).await.expect("sign-in");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    let (user, state_then, ticket, bearer) = &seen[0];
    assert_eq!(user, "user_1");
    assert_eq!(*state_then, AuthState::SignedOut, "not announced yet");
    assert_eq!(ticket.as_deref(), Some("ticket-1"));
    assert!(bearer);
    assert!(matches!(auth.state(), AuthState::NeedsOrganization { .. }), "announced after");
}

#[tokio::test]
async fn a_local_engine_registers_its_signing_key_with_the_sign_ins_ticket() {
    let edge = StubEdge::start().await;
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("device-id"), "device-local").unwrap();
    let core = zeron_engine::EngineCore::assemble(
        dir.path(),
        Arc::new(zeron_engine::HarnessRegistry::new()),
        zeron_engine::HarnessId::Mock,
        None,
    )
    .expect("a local engine");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));
    core.set_auth(auth.clone());
    let url = auth.start_headless_sign_in();
    let state = query_param(&url, "state").expect("state param");
    auth.complete_sign_in(&format!("{state}.code123")).await.expect("sign-in");
    let registered = edge.state.plugin_keys.lock().unwrap().clone();
    assert_eq!(registered.len(), 1, "{registered:?}");
    assert_eq!(registered[0]["stepUp"], "ticket-1");
    assert_eq!(registered[0]["deviceId"], "device-local");
    let registration: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("plugin-signing-key.json")).unwrap()).unwrap();
    assert_eq!((registration["registered_for"].as_str(), registration["key"].clone()), (Some("user_1"), registered[0]["key"].clone()));
}

#[tokio::test]
async fn headless_flow_exchanges_pasted_code_and_gates_on_org() {
    let edge = StubEdge::start().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));
    assert!(auth.workos_enabled());
    assert!(!auth.loaded_workos_session());
    assert_eq!(auth.state(), AuthState::SignedOut);
    assert_eq!(
        auth.access_token().await,
        Err(TokenError::SignedOut),
        "signed out: no token"
    );

    let url = auth.start_headless_sign_in();
    assert!(url.starts_with("https://authkit.example/user_management/authorize?"));
    assert_eq!(
        query_param(&url, "client_id").as_deref(),
        Some("client_test")
    );
    let redirect = query_param(&url, "redirect_uri").expect("redirect");
    assert!(
        redirect.contains("auth%2Fcli%2Fcallback"),
        "hosted paste-code page: {redirect}"
    );
    let state = query_param(&url, "state").expect("state param");

    assert!(auth.complete_sign_in("bogus-state.code123").await.is_err());

    auth.complete_sign_in(&format!("{state}.code123"))
        .await
        .expect("paste-code sign-in");
    assert!(
        !auth.loaded_workos_session(),
        "sign-in does not rewrite the startup fact"
    );
    assert_eq!(edge.state.exchanges.load(Ordering::SeqCst), 1);
    assert!(
        matches!(auth.state(), AuthState::NeedsOrganization { user } if user.email == "w@example.com")
    );

    let session_file = dir.path().join("session.json");
    let raw = std::fs::read_to_string(&session_file).expect("session persisted");
    assert!(raw.contains("refresh-1"));
    assert!(
        raw.contains(r#""workosClientId":"client_test""#),
        "a session keeps the client it was signed in through: {raw}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&session_file)
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "session file must be private");
    }

    let orgs = auth.list_orgs().await.expect("list orgs");
    assert_eq!(orgs.len(), 1);
    assert_eq!(orgs[0].organization_id, "org_1");
    let mut token_changes = auth.subscribe().expect("auth token signal");
    auth.select_org("org_1").await.expect("select org");
    token_changes
        .changed()
        .await
        .expect("org-scoped token should wake transport supervisors");
    assert!(
        matches!(auth.state(), AuthState::SignedIn { org_id: Some(org), .. } if org == "org_1")
    );
    assert!(auth.token().await.is_ok());
    assert_eq!(
        edge.state
            .refresh_tokens
            .lock()
            .expect("lock")
            .first()
            .map(String::as_str),
        Some("refresh-1"),
        "org refresh presents the stored refresh token"
    );
    let raw = std::fs::read_to_string(&session_file).expect("session persisted");
    assert!(
        raw.contains("rotated-1"),
        "rotated refresh token stored: {raw}"
    );

    auth.sign_out();
    assert_eq!(auth.state(), AuthState::SignedOut);
    assert!(!session_file.exists());
}

#[tokio::test]
async fn creating_a_second_org_continues_in_the_first() {
    let edge = StubEdge::start().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));
    let url = auth.start_headless_sign_in();
    let state = query_param(&url, "state").expect("state");
    auth.complete_sign_in(&format!("{state}.codeX"))
        .await
        .expect("sign in");
    assert!(matches!(auth.state(), AuthState::NeedsOrganization { .. }));

    *edge.state.create_org_conflict.lock().expect("lock") =
        r#"{"error":"org_exists","organizationId":null}"#.into();
    let pending = auth.create_org("Acme").await.expect_err("in flight");
    assert!(
        pending.to_string().contains("still being created"),
        "{pending}"
    );
    assert!(matches!(auth.state(), AuthState::NeedsOrganization { .. }));

    *edge.state.create_org_conflict.lock().expect("lock") =
        r#"{"error":"org_exists","organizationId":"org_mine"}"#.into();
    auth.create_org("Acme again")
        .await
        .expect("lands in the existing org");
    assert!(
        matches!(auth.state(), AuthState::SignedIn { org_id: Some(org), .. } if org == "org_mine")
    );
}

#[tokio::test]
async fn short_lived_tokens_refresh_on_demand() {
    let edge = StubEdge::start().await;
    edge.state.token_ttl.store(20, Ordering::SeqCst);
    *edge.state.exchange_org.lock().expect("lock") = "org_1".into();
    let dir = tempfile::tempdir().expect("tempdir");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));

    let url = auth.start_headless_sign_in();
    let state = query_param(&url, "state").expect("state");
    auth.complete_sign_in(&format!("{state}.codeX"))
        .await
        .expect("sign in");
    assert!(auth.state().is_signed_in());

    let first = auth.access_token().await.expect("token after refresh");
    assert_eq!(
        edge.state.refreshes.load(Ordering::SeqCst),
        1,
        "stale exchange token refreshed"
    );
    let second = auth.access_token().await.expect("token again");
    assert_eq!(
        edge.state.refreshes.load(Ordering::SeqCst),
        2,
        "still under slack → refreshed"
    );
    assert_eq!(first, second, "same claims → same fake token bytes");
    let seen = edge.state.refresh_tokens.lock().expect("lock").clone();
    assert_eq!(seen, vec!["refresh-1".to_string(), "rotated-1".to_string()]);
}

#[tokio::test]
async fn revoked_refresh_token_signs_out() {
    let edge = StubEdge::start().await;
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("session.json"),
        r#"{"refreshToken":"dead","user":{"id":"user_1","email":"w@example.com"},"orgId":"org_1"}"#,
    )
    .expect("seed session");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));
    assert!(
        auth.state().is_signed_in(),
        "boots from the persisted session"
    );
    assert!(auth.loaded_workos_session());

    assert_eq!(auth.access_token().await, Err(TokenError::SignedOut));
    assert_eq!(auth.state(), AuthState::SignedOut);
    assert!(
        auth.loaded_workos_session(),
        "revocation must not rewrite the captured startup fact"
    );
    assert!(!dir.path().join("session.json").exists());
}

#[tokio::test]
async fn a_session_signed_in_through_another_client_is_refused_and_kept() {
    let edge = StubEdge::start().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let session_file = dir.path().join("session.json");
    let seeded = r#"{"refreshToken":"dead","user":{"id":"user_1","email":"w@example.com"},"orgId":"org_1","workosClientId":"client_self_hosted"}"#;
    std::fs::write(&session_file, seeded).expect("seed session");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));

    let refusal = auth
        .refuse_foreign_session()
        .expect_err("another client's session is refused")
        .to_string();
    assert!(
        refusal.contains("client_self_hosted") && refusal.contains("client_test"),
        "the refusal names both clients: {refusal}"
    );
    assert_eq!(auth.foreign_session(), Some(refusal));
    assert_eq!(edge.state.refreshes.load(Ordering::SeqCst), 0);
    assert_eq!(
        std::fs::read_to_string(&session_file).expect("session kept"),
        seeded
    );

    std::fs::write(
        &session_file,
        seeded.replace("client_self_hosted", "client_test"),
    )
    .expect("seed own session");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));
    assert!(auth.refuse_foreign_session().is_ok());
    assert_eq!(auth.foreign_session(), None);
}

#[tokio::test]
async fn a_session_from_before_clients_were_kept_takes_its_engine_s_on_refresh() {
    let edge = StubEdge::start().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let auth = persisted_auth(&edge, dir.path());
    assert!(auth.refuse_foreign_session().is_ok());

    auth.access_token().await.expect("refreshed");
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("session.json")).unwrap()).unwrap();
    assert_eq!(stored["refreshToken"], "rotated-1");
    assert_eq!(stored["workosClientId"], "client_test");
}

#[tokio::test]
async fn offline_refresh_loop_backs_off_without_revoking_session() {
    let edge = StubEdge::start().await;
    edge.state.drop_refresh.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().expect("tempdir");
    let session_file = dir.path().join("session.json");
    std::fs::write(
        &session_file,
        r#"{"refreshToken":"offline","user":{"id":"user_1","email":"w@example.com"},"orgId":"org_1"}"#,
    )
    .expect("seed session");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));

    let refresh_loop = auth.spawn_refresh_loop();
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert_eq!(
        edge.state.refreshes.load(Ordering::SeqCst),
        1,
        "a transport failure must enter the background retry delay"
    );
    assert!(auth.state().is_signed_in());
    assert!(session_file.exists(), "offline must not revoke the session");
    refresh_loop.abort();
}

fn persisted_auth(edge: &StubEdge, dir: &std::path::Path) -> Auth {
    std::fs::write(
        dir.join("session.json"),
        r#"{"refreshToken":"offline","user":{"id":"user_1","email":"w@example.com"},"orgId":"org_1"}"#,
    ).expect("seed session");
    Auth::new(workos_config(&edge.url(), dir))
}

async fn twenty_consumers(auth: &Auth) -> Vec<Result<String, TokenError>> {
    let barrier = Arc::new(tokio::sync::Barrier::new(20));
    let mut consumers = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let auth = auth.clone();
        let barrier = barrier.clone();
        consumers.spawn(async move {
            barrier.wait().await;
            auth.access_token().await
        });
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut results = Vec::new();
        while let Some(result) = consumers.join_next().await {
            results.push(result.expect("consumer task"));
        }
        results
    })
    .await
    .expect("consumers finish")
}

#[tokio::test]
async fn twenty_consumers_and_background_loop_share_a_failed_refresh() {
    let edge = StubEdge::start().await;
    edge.state.drop_refresh.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let auth = persisted_auth(&edge, dir.path());
    let refresh_loop = auth.spawn_refresh_loop();

    assert!(
        twenty_consumers(&auth)
            .await
            .iter()
            .all(|result| matches!(result, Err(TokenError::TemporarilyUnavailable(_))))
    );
    assert_eq!(edge.state.refreshes.load(Ordering::SeqCst), 1);
    assert!(
        twenty_consumers(&auth)
            .await
            .iter()
            .all(|result| matches!(result, Err(TokenError::TemporarilyUnavailable(_))))
    );
    assert_eq!(
        edge.state.refreshes.load(Ordering::SeqCst),
        1,
        "new consumers must also respect the shared cooldown"
    );
    assert!(auth.state().is_signed_in());
    assert!(dir.path().join("session.json").exists());
    refresh_loop.abort();
}

#[tokio::test]
async fn temporary_token_errors_reach_http_and_websocket_consumers() {
    use zeron_sync::chat_client::ChatTransport;
    let edge = StubEdge::start().await;
    edge.state.drop_refresh.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let auth = persisted_auth(&edge, dir.path());
    let edge_config = zeron_engine::EdgeConfig::new(edge.url(), Arc::new(auth.clone()));

    let websocket = edge_config.room_url("/registry/org_1/ws").url().await;
    assert!(matches!(
        websocket,
        Err(zeron_sync::SyncError::TemporarilyUnavailable(_))
    ));
    let transport = zeron_engine::chat2_host::EdgeChatTransport::new(
        reqwest::Client::new(),
        edge_config,
        "chat",
        "device",
    );
    assert!(matches!(
        transport.fetch_rows(0).await,
        Err(zeron_sync::SyncError::TemporarilyUnavailable(_))
    ));
    assert!(matches!(
        auth.list_orgs().await,
        Err(zeron_engine::EngineError::Token(
            TokenError::TemporarilyUnavailable(_)
        ))
    ));
    assert_eq!(edge.state.refreshes.load(Ordering::SeqCst), 1);
    assert!(auth.state().is_signed_in());
}

#[tokio::test]
async fn transient_http_statuses_do_not_revoke_the_session() {
    for status in [408, 429, 503] {
        let edge = StubEdge::start().await;
        edge.state.refresh_status.store(status, Ordering::SeqCst);
        let dir = tempfile::tempdir().unwrap();
        let auth = persisted_auth(&edge, dir.path());
        assert!(
            matches!(
                auth.access_token().await,
                Err(TokenError::TemporarilyUnavailable(_))
            ),
            "HTTP {status} must remain retryable"
        );
        assert!(auth.state().is_signed_in());
        assert!(dir.path().join("session.json").exists());
    }
}

#[tokio::test]
async fn refresh_recovers_after_cooldown_without_a_network_event() {
    let edge = StubEdge::start().await;
    edge.state.drop_refresh.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let auth = persisted_auth(&edge, dir.path());
    assert!(auth.access_token().await.is_err());
    edge.state.drop_refresh.store(false, Ordering::SeqCst);
    let mut tokens = auth.subscribe().unwrap();
    let refresh_loop = auth.spawn_refresh_loop();

    tokio::time::timeout(Duration::from_secs(3), tokens.changed())
        .await
        .expect("automatic recovery must remain prompt")
        .unwrap();
    assert!(auth.access_token().await.is_ok());
    assert!(auth.state().is_signed_in());
    assert_eq!(edge.state.refreshes.load(Ordering::SeqCst), 2);
    refresh_loop.abort();
}

#[tokio::test]
async fn explicit_retry_allows_one_shared_attempt_before_cooldown_expires() {
    let edge = StubEdge::start().await;
    edge.state.drop_refresh.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let auth = persisted_auth(&edge, dir.path());
    assert!(auth.access_token().await.is_err());
    edge.state.drop_refresh.store(false, Ordering::SeqCst);

    auth.retry_refresh();
    assert!(twenty_consumers(&auth).await.iter().all(Result::is_ok));
    assert_eq!(edge.state.refreshes.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn cancelling_a_consumer_does_not_cancel_the_shared_refresh() {
    let edge = StubEdge::start().await;
    edge.state.block_refresh.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let auth = persisted_auth(&edge, dir.path());
    let first = tokio::spawn({
        let auth = auth.clone();
        async move { auth.access_token().await }
    });
    tokio::time::timeout(
        Duration::from_secs(3),
        edge.state.refresh_started.notified(),
    )
    .await
    .unwrap();
    first.abort();
    edge.state.block_refresh.store(false, Ordering::SeqCst);
    edge.state.release_refresh.notify_one();

    assert!(auth.access_token().await.is_ok());
    assert_eq!(edge.state.refreshes.load(Ordering::SeqCst), 1);
    assert_eq!(
        edge.state.refresh_tokens.lock().unwrap().as_slice(),
        ["offline"]
    );
}

#[tokio::test]
async fn sign_out_during_shared_refresh_does_not_restore_credentials() {
    let edge = StubEdge::start().await;
    edge.state.block_refresh.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let auth = persisted_auth(&edge, dir.path());
    let pending = tokio::spawn({
        let auth = auth.clone();
        async move { auth.access_token().await }
    });
    tokio::time::timeout(
        Duration::from_secs(3),
        edge.state.refresh_started.notified(),
    )
    .await
    .unwrap();
    auth.sign_out();
    edge.state.release_refresh.notify_one();

    assert!(pending.await.unwrap() == Err(TokenError::SignedOut));
    assert!(auth.access_token().await.is_err());
    assert_eq!(auth.state(), AuthState::SignedOut);
    assert!(!dir.path().join("session.json").exists());
}

#[tokio::test]
async fn an_old_refresh_cannot_report_signed_out_after_a_new_sign_in() {
    for status in [200, 401, 503] {
        let edge = StubEdge::start().await;
        edge.state.block_refresh.store(true, Ordering::SeqCst);
        if status != 200 {
            edge.state.refresh_status.store(status, Ordering::SeqCst);
        }
        *edge.state.exchange_org.lock().unwrap() = "org_new".into();
        let dir = tempfile::tempdir().unwrap();
        let auth = persisted_auth(&edge, dir.path());
        let pending = tokio::spawn({
            let auth = auth.clone();
            async move { auth.access_token().await }
        });
        tokio::time::timeout(
            Duration::from_secs(3),
            edge.state.refresh_started.notified(),
        )
        .await
        .unwrap();

        auth.sign_out();
        let url = auth.start_headless_sign_in();
        let state = query_param(&url, "state").unwrap();
        auth.complete_sign_in(&format!("{state}.new-code"))
            .await
            .unwrap();
        let fresh = auth.access_token().await.unwrap();
        edge.state.release_refresh.notify_one();

        assert_eq!(
            pending.await.unwrap(),
            Ok(fresh),
            "old HTTP {status} response must not hide the new session"
        );
        assert!(
            matches!(auth.state(), AuthState::SignedIn { org_id: Some(org), .. } if org == "org_new")
        );
        let stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("session.json")).unwrap())
                .unwrap();
        assert_eq!(stored["refreshToken"], "refresh-1");
    }
}

#[tokio::test]
async fn loopback_callback_completes_headed_sign_in() {
    let edge = StubEdge::start().await;
    *edge.state.exchange_org.lock().expect("lock") = "org_1".into();
    let dir = tempfile::tempdir().expect("tempdir");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));

    let url = auth.start_sign_in().await.expect("authorize url");
    let redirect = query_param(&url, "redirect_uri").expect("redirect");
    assert!(
        redirect.starts_with("http%3A%2F%2F127.0.0.1%3A"),
        "loopback redirect: {redirect}"
    );
    let state = query_param(&url, "state").expect("state");
    let callback: String = redirect.replace("%3A", ":").replace("%2F", "/");

    let bad = reqwest::get(format!("{callback}?code=abc&state=wrong"))
        .await
        .expect("bad cb");
    assert_eq!(bad.status().as_u16(), 400);
    assert_eq!(edge.state.exchanges.load(Ordering::SeqCst), 0);

    let ok = reqwest::get(format!("{callback}?code=abc&state={state}"))
        .await
        .expect("cb");
    assert_eq!(ok.status().as_u16(), 200);
    let mut state_rx = auth.watch_state();
    wait_for(&mut state_rx, |s| s.is_signed_in()).await;
    assert_eq!(edge.state.exchanges.load(Ordering::SeqCst), 1);
    assert!(
        matches!(auth.state(), AuthState::SignedIn { org_id: Some(org), user } if org == "org_1" && user.name.as_deref() == Some("Wing Test"))
    );
}

#[tokio::test]
async fn sign_in_options_shape_the_authorize_url() {
    use zeron_engine::{ScreenHint, SignInOptions};
    let edge = StubEdge::start().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));

    let plain = auth.start_sign_in().await.expect("authorize url");
    assert_eq!(query_param(&plain, "screen_hint"), None);
    assert_eq!(query_param(&plain, "max_age"), None);

    let create = auth
        .start_sign_in_with(SignInOptions {
            screen_hint: Some(ScreenHint::SignUp),
            fresh: true,
        })
        .await
        .expect("sign-up url");
    assert_eq!(
        query_param(&create, "screen_hint").as_deref(),
        Some("sign-up")
    );
    assert_eq!(query_param(&create, "max_age").as_deref(), Some("0"));
    assert!(query_param(&create, "state").is_some());

    let existing = auth
        .start_sign_in_with(SignInOptions {
            screen_hint: Some(ScreenHint::SignIn),
            fresh: false,
        })
        .await
        .expect("sign-in url");
    assert_eq!(
        query_param(&existing, "screen_hint").as_deref(),
        Some("sign-in")
    );
    assert_eq!(query_param(&existing, "max_age"), None);

    let parsed: SignInOptions =
        serde_json::from_value(serde_json::json!({ "screenHint": "sign-up", "fresh": true }))
            .expect("params");
    assert_eq!(
        parsed,
        SignInOptions {
            screen_hint: Some(ScreenHint::SignUp),
            fresh: true
        }
    );
    let empty: SignInOptions = serde_json::from_value(serde_json::json!({})).expect("empty");
    assert_eq!(empty, SignInOptions::default());
}

#[tokio::test]
async fn access_token_with_expiry_hands_out_the_session_bearer() {
    let edge = StubEdge::start().await;
    *edge.state.exchange_org.lock().expect("lock") = "org_1".into();
    let dir = tempfile::tempdir().expect("tempdir");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));

    assert!(matches!(
        auth.access_token_with_expiry().await,
        Err(TokenError::SignedOut)
    ));

    let url = auth.start_sign_in().await.expect("authorize url");
    let callback = query_param(&url, "redirect_uri")
        .expect("redirect")
        .replace("%3A", ":")
        .replace("%2F", "/");
    let state = query_param(&url, "state").expect("state");
    let ok = reqwest::get(format!("{callback}?code=abc&state={state}"))
        .await
        .expect("cb");
    assert_eq!(ok.status().as_u16(), 200);
    let mut state_rx = auth.watch_state();
    wait_for(&mut state_rx, |s| s.is_signed_in()).await;

    let (token, expires_at) = auth.access_token_with_expiry().await.expect("bearer");
    assert_eq!(token, fake_jwt(3600, Some("org_1")));
    assert_eq!(expires_at, Some(4600));
    assert_eq!(edge.state.refreshes.load(Ordering::SeqCst), 0);

    auth.sign_out();
    assert!(matches!(
        auth.access_token_with_expiry().await,
        Err(TokenError::SignedOut)
    ));
}

#[tokio::test]
async fn sign_out_invalidates_pending_and_in_flight_oauth_callbacks() {
    let edge = StubEdge::start().await;
    *edge.state.exchange_org.lock().expect("lock") = "org_1".into();
    let dir = tempfile::tempdir().expect("tempdir");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));

    let first_url = auth.start_sign_in().await.expect("authorize url");
    let callback = query_param(&first_url, "redirect_uri")
        .expect("redirect")
        .replace("%3A", ":")
        .replace("%2F", "/");
    let first_state = query_param(&first_url, "state").expect("state");
    auth.sign_out();
    let canceled_pending = reqwest::get(format!("{callback}?code=old&state={first_state}"))
        .await
        .expect("pending callback response");
    assert_eq!(canceled_pending.status().as_u16(), 400);
    assert_eq!(edge.state.exchanges.load(Ordering::SeqCst), 0);

    edge.state.block_exchange.store(true, Ordering::SeqCst);
    let second_url = auth.start_sign_in().await.expect("second authorize url");
    let second_state = query_param(&second_url, "state").expect("second state");
    let callback_request = tokio::spawn(reqwest::get(format!(
        "{callback}?code=in-flight&state={second_state}"
    )));
    tokio::time::timeout(
        Duration::from_secs(5),
        edge.state.exchange_started.notified(),
    )
    .await
    .expect("exchange did not start");

    auth.sign_out();
    edge.state.release_exchange.notify_one();
    let canceled_exchange = callback_request
        .await
        .expect("callback task")
        .expect("in-flight callback response");

    assert_eq!(canceled_exchange.status().as_u16(), 409);
    assert_eq!(auth.state(), AuthState::SignedOut);
    assert!(!dir.path().join("session.json").exists());
    assert_eq!(edge.state.exchanges.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn detect_probes_edge_dev_mode() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            if read_request(&mut stream).await.is_some() {
                respond(&mut stream, "200 OK", r#"{"ok":true,"auth":"dev"}"#).await;
            }
        }
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let mut config = workos_config(&format!("http://127.0.0.1:{port}"), dir.path());
    config.dev_user_id = "dev-w".into();
    let auth = Auth::detect(config).await;
    assert!(!auth.workos_enabled(), "edge dev mode wins");
    assert_eq!(auth.access_token().await.as_deref(), Ok("dev-w"));
    task.abort();
}
