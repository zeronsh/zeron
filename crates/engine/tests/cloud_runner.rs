#![cfg(unix)]

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use zeron_engine::credentials::{
    AgentPaths, BrokerConfig, CredentialBroker, GITHUB_NOT_CONNECTED, not_signed_in,
};
use zeron_engine::runner::{self, RunnerIdentity};
use zeron_engine::{Auth, AuthConfig, AuthState, Engine};
use zeron_proto::{HarnessId, RunRequest};
use zeron_rpc::{TokenError, TokenSource};

#[derive(Debug, Clone)]
struct Req {
    method: String,
    path: String,
    bearer: Option<String>,
    body: Value,
}

type Handler = Box<dyn FnMut(&Req) -> (u16, Value) + Send>;

struct Stub {
    port: u16,
    requests: Arc<Mutex<Vec<Req>>>,
    handler: Arc<Mutex<Handler>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Stub {
    async fn start(handler: impl FnMut(&Req) -> (u16, Value) + Send + 'static) -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let handler: Arc<Mutex<Handler>> = Arc::new(Mutex::new(Box::new(handler)));
        let (reqs, h) = (requests.clone(), handler.clone());
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let (reqs, h) = (reqs.clone(), h.clone());
                tokio::spawn(async move {
                    let Some(req) = read_request(&mut stream).await else {
                        return;
                    };
                    reqs.lock().unwrap().push(req.clone());
                    let (status, body) = (h.lock().unwrap())(&req);
                    let body = body.to_string();
                    let response = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Stub {
            port,
            requests,
            handler,
            task,
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn set(&self, handler: impl FnMut(&Req) -> (u16, Value) + Send + 'static) {
        *self.handler.lock().unwrap() = Box::new(handler);
    }

    fn requests(&self, path_prefix: &str) -> Vec<Req> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.starts_with(path_prefix))
            .cloned()
            .collect()
    }
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<Req> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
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
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let mut first = lines.next()?.split_whitespace();
    let method = first.next()?.to_string();
    let path = first.next()?.to_string();
    let mut length = 0usize;
    let mut bearer = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().unwrap_or(0),
            "authorization" => bearer = value.trim().strip_prefix("Bearer ").map(str::to_string),
            _ => {}
        }
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Req {
        method,
        path,
        bearer,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    })
}

const ORG: &str = "org_1";
const USER: &str = "user_1";

fn b64url(bytes: &[u8]) -> String {
    B64URL.encode(bytes)
}

fn jwt(ttl_secs: i64) -> String {
    let now = chrono::Utc::now().timestamp();
    let claims = json!({"sub": USER, "org_id": ORG, "dev": "cloud-a", "kind": "runner",
        "iat": now, "exp": now + ttl_secs});
    format!(
        "{}.{}.sig",
        b64url(br#"{"alg":"ES256"}"#),
        b64url(claims.to_string().as_bytes())
    )
}

fn verify(public_key: &str, message: &str, sig: &str) -> bool {
    let key = ring::signature::UnparsedPublicKey::new(
        &ring::signature::ED25519,
        B64URL.decode(public_key).unwrap(),
    );
    key.verify(message.as_bytes(), &B64URL.decode(sig).unwrap())
        .is_ok()
}

#[derive(Default)]
struct Edge {
    public_keys: HashMap<String, String>,
    last_token_ts: i64,
    last_grant_ts: i64,
    enroll_status: Vec<u16>,
    token_ttl: i64,
    token_reject: bool,
    token_outages: u32,
    grants: HashMap<String, (u16, Value)>,
    stale_once: bool,
    github_repos: Vec<String>,
    grant_requests: HashMap<String, usize>,
    grant_slots: Vec<Option<String>>,
    no_batch: bool,
    batches: Vec<Vec<String>>,
}

fn edge_handler(state: Arc<Mutex<Edge>>) -> impl FnMut(&Req) -> (u16, Value) + Send + 'static {
    move |req: &Req| {
        let mut edge = state.lock().unwrap();
        let path = req.path.as_str();
        let b = &req.body;
        match (req.method.as_str(), path) {
            ("POST", "/runner/enroll") => {
                let status = if edge.enroll_status.is_empty() {
                    200
                } else {
                    edge.enroll_status.remove(0)
                };
                if status != 200 {
                    return (status, json!({"error": "bad_code", "message": "code used"}));
                }
                edge.public_keys.insert(
                    b["deviceId"].as_str().unwrap().into(),
                    b["publicKey"].as_str().unwrap().into(),
                );
                (200, json!({"ok": true}))
            }
            ("POST", "/runner/token") => {
                if edge.token_reject {
                    return (
                        403,
                        json!({"error": "forbidden", "message": "device deleted"}),
                    );
                }
                if edge.token_outages > 0 {
                    edge.token_outages -= 1;
                    return (503, json!({"error": "unavailable"}));
                }
                let device = b["deviceId"].as_str().unwrap();
                let ts = b["ts"].as_i64().unwrap();
                let message = format!(
                    "zeron-runner-token\n{}\n{}\n{device}\n{ts}",
                    b["orgId"].as_str().unwrap(),
                    b["userId"].as_str().unwrap()
                );
                let Some(key) = edge.public_keys.get(device).cloned() else {
                    return (403, json!({"error": "device_unknown"}));
                };
                if !verify(&key, &message, b["sig"].as_str().unwrap()) {
                    return (401, json!({"error": "bad_signature"}));
                }
                if ts <= edge.last_token_ts {
                    return (401, json!({"error": "stale"}));
                }
                edge.last_token_ts = ts;
                let ttl = if edge.token_ttl == 0 {
                    3600
                } else {
                    edge.token_ttl
                };
                (
                    200,
                    json!({"accessToken": jwt(ttl), "expiresAt": chrono::Utc::now().timestamp_millis() + ttl * 1000}),
                )
            }
            ("POST", "/runner/heartbeat") => {
                if req.bearer.is_none() {
                    return (401, json!({"error": "unauthorized"}));
                }
                (200, json!({"ok": true}))
            }
            ("POST", p) if p == format!("/vault/{ORG}/grant") => {
                if req.bearer.is_none() {
                    return (401, json!({"error": "unauthorized"}));
                }
                let device = b["deviceId"].as_str().unwrap();
                let provider = b["provider"].as_str().unwrap();
                let ts = b["ts"].as_i64().unwrap();
                let force_refresh = b["forceRefresh"].as_bool() == Some(true);
                let requested_slot = b["slot"].as_str();
                let subject = match (force_refresh, requested_slot) {
                    (true, Some(slot)) => format!("{provider}:refresh:{slot}"),
                    (true, None) => format!("{provider}:refresh"),
                    (false, Some(slot)) => format!("{provider}:slot:{slot}"),
                    (false, None) => provider.to_owned(),
                };
                let message = format!("zeron-vault-grant\n{USER}\n{device}\n{subject}\n{ts}");
                let key = edge.public_keys.get(device).cloned().unwrap_or_default();
                if !verify(&key, &message, b["sig"].as_str().unwrap()) {
                    return (401, json!({"error": "bad_signature"}));
                }
                if edge.stale_once {
                    edge.stale_once = false;
                    return (401, json!({"error": "stale", "message": "replayed"}));
                }
                if ts <= edge.last_grant_ts {
                    return (401, json!({"error": "stale"}));
                }
                edge.last_grant_ts = ts;
                *edge.grant_requests.entry(provider.into()).or_default() += 1;
                edge.grant_slots.push(requested_slot.map(str::to_owned));
                if provider == "github" {
                    let Some(repo) = b["repo"].as_str() else {
                        return (
                            400,
                            json!({"error": "bad_request", "message": "repo required"}),
                        );
                    };
                    edge.github_repos.push(repo.into());
                }
                let reply = edge.grants.get(provider).cloned().unwrap_or((
                    403,
                    json!({"error": "not_authorized", "message": "not connected"}),
                ));
                if let (Some(expected), (200, body)) = (requested_slot, &reply)
                    && let Some(actual) = body.get("slot").and_then(Value::as_str)
                    && actual != expected
                {
                    return (
                        409,
                        json!({"error": "slot_mismatch", "message": format!("active {provider} account changed")}),
                    );
                }
                reply
            }
            ("POST", p) if p == format!("/vault/{ORG}/grants") && !edge.no_batch => {
                if req.bearer.is_none() {
                    return (401, json!({"error": "unauthorized"}));
                }
                let device = b["deviceId"].as_str().unwrap();
                let providers: Vec<String> = b["providers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| p.as_str().unwrap().to_owned())
                    .collect();
                let ts = b["ts"].as_i64().unwrap();
                let joined = providers.join(",");
                let message = format!("zeron-vault-grant\n{USER}\n{device}\n{joined}\n{ts}");
                let key = edge.public_keys.get(device).cloned().unwrap_or_default();
                if !verify(&key, &message, b["sig"].as_str().unwrap()) {
                    return (401, json!({"error": "bad_signature"}));
                }
                let mut sorted = providers.clone();
                sorted.sort();
                sorted.dedup();
                assert_eq!(
                    sorted, providers,
                    "providers are signed sorted and distinct"
                );
                assert!(!providers.iter().any(|p| p == "github"));
                if ts <= edge.last_grant_ts {
                    return (401, json!({"error": "stale"}));
                }
                edge.last_grant_ts = ts;
                edge.batches.push(providers.clone());
                let (mut grants, mut missing) = (Vec::new(), Vec::new());
                for provider in providers {
                    match edge.grants.get(&provider).cloned() {
                        Some((200, body)) => grants.push(body),
                        Some((_, body)) => missing.push(json!({
                            "provider": provider, "error": body["error"], "message": body["message"],
                        })),
                        None => missing.push(json!({
                            "provider": provider, "error": "not_authorized", "message": "not connected",
                        })),
                    }
                }
                (200, json!({"grants": grants, "missing": missing}))
            }
            _ => (404, json!({"error": "not_found"})),
        }
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    data_dir: std::path::PathBuf,
    home: std::path::PathBuf,
    edge: Stub,
    state: Arc<Mutex<Edge>>,
}

impl Rig {
    async fn new() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let home = dir.path().join("home");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let state = Arc::new(Mutex::new(Edge::default()));
        let edge = Stub::start(edge_handler(state.clone())).await;
        Rig {
            _dir: dir,
            data_dir,
            home,
            edge,
            state,
        }
    }

    fn broker_config(&self, github_api: &str) -> BrokerConfig {
        BrokerConfig {
            data_dir: self.data_dir.clone(),
            home: self.home.clone(),
            github_api: github_api.into(),
            claude_config_dir: self.home.join(".claude"),
            claude_config_file: self.home.join(".claude.json"),
            claude_env_login: false,
            codex_env_login: false,
            github_repo: Some("acme/app".into()),
            agents: AgentPaths::under(&self.home),
            env_logins: Default::default(),
            install_missing: false,
            antigravity_ccpa_upstream: None,
        }
    }

    fn broker_with_ccpa_upstream(
        &self,
        identity: Arc<RunnerIdentity>,
        github_api: &str,
        ccpa_upstream: String,
    ) -> CredentialBroker {
        let auth = self.auth(identity.clone());
        let config = BrokerConfig {
            antigravity_ccpa_upstream: Some(ccpa_upstream),
            ..self.broker_config(github_api)
        };
        CredentialBroker::new(config, identity, Arc::new(auth))
    }

    async fn bootstrap(&self, enroll: Option<&str>) -> Result<Option<RunnerIdentity>, String> {
        runner::bootstrap_with(
            &self.data_dir,
            &self.edge.url(),
            enroll,
            &reqwest::Client::new(),
            &self.broker_config("http://127.0.0.1:9"),
        )
        .await
        .map_err(|e| e.to_string())
    }

    async fn enrolled(&self) -> Arc<RunnerIdentity> {
        Arc::new(
            self.bootstrap(Some(&format!("{ORG}.{USER}.cloud-a.secret-code")))
                .await
                .unwrap()
                .unwrap(),
        )
    }

    fn auth(&self, identity: Arc<RunnerIdentity>) -> Auth {
        Auth::new_runner(
            AuthConfig::new(identity.edge_url(), &self.data_dir),
            identity,
        )
    }

    fn grant(&self, provider: &str, status: u16, body: Value) {
        self.state
            .lock()
            .unwrap()
            .grants
            .insert(provider.into(), (status, body));
    }

    fn broker(&self, identity: Arc<RunnerIdentity>, github_api: &str) -> CredentialBroker {
        let auth = self.auth(identity.clone());
        CredentialBroker::new(self.broker_config(github_api), identity, Arc::new(auth))
    }
}

fn in_ms(secs: i64) -> i64 {
    chrono::Utc::now().timestamp_millis() + secs * 1000
}

fn run_request() -> RunRequest {
    serde_json::from_str(
        r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"workspace-write","resume":null}"#,
    )
    .unwrap()
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn enrollment_retries_network_failures_then_persists_identity() {
    let rig = Rig::new().await;
    rig.state.lock().unwrap().enroll_status = vec![503];
    let identity = rig.enrolled().await;

    let enrolls = rig.edge.requests("/runner/enroll");
    assert_eq!(enrolls.len(), 2, "one 503, then success");
    let body = &enrolls[1].body;
    assert_eq!(body["orgId"], ORG);
    assert_eq!(body["userId"], USER);
    assert_eq!(body["deviceId"], "cloud-a");
    assert_eq!(body["code"], "secret-code");
    assert_eq!(body["publicKey"], identity.public_key());
    assert_eq!(B64URL.decode(identity.public_key()).unwrap().len(), 32);

    let runner_json: Value =
        serde_json::from_slice(&std::fs::read(rig.data_dir.join("runner.json")).unwrap()).unwrap();
    assert_eq!(
        runner_json,
        json!({"orgId": ORG, "userId": USER, "deviceId": "cloud-a", "edgeUrl": rig.edge.url()})
    );
    assert_eq!(mode(&rig.data_dir.join("runner.json")), 0o600);
    assert_eq!(mode(&rig.data_dir.join("runner-key")), 0o600);
    assert_eq!(
        std::fs::read_to_string(rig.data_dir.join("device-id")).unwrap(),
        "cloud-a"
    );
}

#[tokio::test]
async fn a_rejected_enrollment_code_is_fatal() {
    let rig = Rig::new().await;
    rig.state.lock().unwrap().enroll_status = vec![400];
    let err = rig
        .bootstrap(Some(&format!("{ORG}.{USER}.cloud-a.used-code")))
        .await
        .unwrap_err();
    assert!(err.contains("rejected"), "{err}");
    assert!(!rig.data_dir.join("runner.json").exists());
    assert_eq!(
        rig.edge.requests("/runner/enroll").len(),
        1,
        "no retry on 4xx"
    );
}

#[tokio::test]
async fn no_runner_json_and_no_env_is_not_a_runner() {
    let rig = Rig::new().await;
    assert!(rig.bootstrap(None).await.unwrap().is_none());
}

#[tokio::test]
async fn runner_json_wins_when_the_env_names_the_same_device() {
    let rig = Rig::new().await;
    let first = rig.enrolled().await;
    let again = rig
        .bootstrap(Some(&format!("{ORG}.{USER}.cloud-a.secret-code")))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rig.edge.requests("/runner/enroll").len(), 1);
    assert_eq!(again.public_key(), first.public_key());
    assert_eq!(again.device_id(), "cloud-a");
    let plain = rig.bootstrap(None).await.unwrap().unwrap();
    assert_eq!(plain.public_key(), first.public_key());
}

#[tokio::test]
async fn copied_identity_with_a_new_enroll_code_reenrolls_as_the_new_device() {
    let rig = Rig::new().await;
    let old = rig.enrolled().await;
    let codex_home = rig.data_dir.join("cloud/codex-home");
    std::fs::create_dir_all(&codex_home).unwrap();
    std::fs::write(codex_home.join("auth.json"), r#"{"tokens":{}}"#).unwrap();
    std::fs::write(
        rig.data_dir.join("cloud/git-credentials"),
        "https://x-access-token:old@github.com\n",
    )
    .unwrap();
    std::fs::create_dir_all(rig.home.join(".claude")).unwrap();
    std::fs::write(
        rig.home.join(".claude/.credentials.json"),
        json!({"claudeAiOauth": {"accessToken": "old-at", "refreshToken": "", "expiresAt": 1},
               "mcpOAuth": {"server": "keep"}})
        .to_string(),
    )
    .unwrap();
    let repo = rig.data_dir.join("repos/app/README.md");
    std::fs::create_dir_all(repo.parent().unwrap()).unwrap();
    std::fs::write(&repo, "user file").unwrap();

    let new = rig
        .bootstrap(Some(&format!("{ORG}.{USER}.cloud-b.fresh-code")))
        .await
        .unwrap()
        .unwrap();

    let enrolls = rig.edge.requests("/runner/enroll");
    assert_eq!(enrolls.len(), 2);
    assert_eq!(enrolls[1].body["deviceId"], "cloud-b");
    assert_ne!(
        new.public_key(),
        old.public_key(),
        "a NEW key per enrollment"
    );
    assert_eq!(new.device_id(), "cloud-b");
    assert_eq!(
        std::fs::read_to_string(rig.data_dir.join("device-id")).unwrap(),
        "cloud-b"
    );
    let runner_json: Value =
        serde_json::from_slice(&std::fs::read(rig.data_dir.join("runner.json")).unwrap()).unwrap();
    assert_eq!(runner_json["deviceId"], "cloud-b");
    assert!(!codex_home.exists(), "managed CODEX_HOME discarded");
    assert!(!rig.data_dir.join("cloud/git-credentials").exists());
    let claude: Value =
        serde_json::from_slice(&std::fs::read(rig.home.join(".claude/.credentials.json")).unwrap())
            .unwrap();
    assert!(
        claude.get("claudeAiOauth").is_none(),
        "managed Claude login dropped"
    );
    assert_eq!(claude["mcpOAuth"]["server"], "keep");
    assert_eq!(std::fs::read_to_string(&repo).unwrap(), "user file");
}

#[tokio::test]
async fn discarding_a_copied_identity_keeps_a_native_claude_login() {
    let rig = Rig::new().await;
    rig.enrolled().await;
    std::fs::create_dir_all(rig.home.join(".claude")).unwrap();
    let native = json!({"claudeAiOauth": {"accessToken": "at", "refreshToken": "rt-native", "expiresAt": 1}});
    std::fs::write(
        rig.home.join(".claude/.credentials.json"),
        native.to_string(),
    )
    .unwrap();
    rig.bootstrap(Some(&format!("{ORG}.{USER}.cloud-b.fresh-code")))
        .await
        .unwrap()
        .unwrap();
    let after: Value =
        serde_json::from_slice(&std::fs::read(rig.home.join(".claude/.credentials.json")).unwrap())
            .unwrap();
    assert_eq!(after, native);
}

#[tokio::test]
async fn runner_auth_is_signed_in_and_mints_signed_monotonic_tokens() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let auth = rig.auth(identity.clone());

    match auth.state() {
        AuthState::SignedIn { user, org_id } => {
            assert_eq!(user.id, USER);
            assert_eq!(user.email, "");
            assert_eq!(org_id.as_deref(), Some(ORG));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(auth.user_id().as_deref(), Some(USER));
    assert!(auth.is_runner());
    assert!(!auth.workos_enabled());
    assert_eq!(
        Engine::initial_workspace_scope(&auth),
        zeron_proto::WorkspaceScope::Synced
    );
    auth.sign_out();
    assert!(auth.state().is_signed_in());
    assert!(!rig.data_dir.join("session.json").exists());

    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..10 {
        let auth = auth.clone();
        tasks.spawn(async move { auth.access_token().await });
    }
    let mut tokens = Vec::new();
    while let Some(result) = tasks.join_next().await {
        tokens.push(result.unwrap().unwrap());
    }
    assert!(tokens.windows(2).all(|w| w[0] == w[1]));
    assert_eq!(rig.edge.requests("/runner/token").len(), 1);
    assert_eq!(TokenSource::token(&auth).await.unwrap(), tokens[0]);
    assert_eq!(rig.edge.requests("/runner/token").len(), 1);

    rig.state.lock().unwrap().token_ttl = 10;
    let fresh = rig.auth(identity.clone());
    for _ in 0..3 {
        fresh.access_token().await.unwrap();
    }
    let ts: Vec<i64> = rig
        .edge
        .requests("/runner/token")
        .iter()
        .map(|r| r.body["ts"].as_i64().unwrap())
        .collect();
    assert_eq!(ts.len(), 4);
    assert!(ts.windows(2).all(|w| w[1] > w[0]), "{ts:?}");
    for req in rig.edge.requests("/runner/token") {
        let b = &req.body;
        let message = format!(
            "zeron-runner-token\n{ORG}\n{USER}\ncloud-a\n{}",
            b["ts"].as_i64().unwrap()
        );
        assert!(verify(
            &identity.public_key(),
            &message,
            b["sig"].as_str().unwrap()
        ));
    }
}

#[tokio::test]
async fn a_rejected_runner_reads_signed_out_but_stays_up() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.state.lock().unwrap().token_reject = true;
    let auth = rig.auth(identity);
    assert!(matches!(
        auth.access_token().await,
        Err(TokenError::SignedOut)
    ));
    assert!(auth.state().is_signed_in());
}

#[tokio::test]
async fn heartbeat_reports_active_runs_with_the_runner_bearer() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let auth = rig.auth(identity.clone());
    struct Echo;
    #[async_trait::async_trait]
    impl zeron_rpc::RpcService for Echo {
        async fn handle(
            &self,
            _method: &str,
            params: Value,
        ) -> Result<zeron_rpc::RpcReply, zeron_rpc::RpcError> {
            zeron_rpc::RpcReply::value(&params)
        }
    }
    let activity = runner::RelayActivity::default();
    let served = activity.wrap(Arc::new(Echo));
    use zeron_rpc::methods;
    for (method, params) in [
        (methods::LIST_HARNESSES, json!({ "readinessProbe": true })),
        (methods::ENGINE_READY, json!({})),
        (methods::LIST_HARNESSES, json!({})),
        (methods::LIST_REPOS, json!({})),
        (methods::WATCH_QUEUE, json!({"chatId": "c"})),
        (methods::OPEN_TERMINAL, json!({})),
        (methods::WRITE_TERMINAL, json!({})),
        (methods::WRITE_WORKSPACE_FILE, json!({})),
    ] {
        served.handle(method, params).await.unwrap();
    }
    let task = runner::spawn_heartbeat(
        identity.edge_url(),
        Arc::new(auth),
        Arc::new(|| runner::RunCounts {
            active: 2,
            waiting: 1,
            background: 1,
        }),
        Arc::new(|| {
            Some(zeron_engine::cloud_disk::DiskUsage {
                used_bytes: 1024,
                total_bytes: 4096,
            })
        }),
        activity.clone(),
        Duration::from_secs(3600),
        Duration::from_millis(50),
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while rig.edge.requests("/runner/heartbeat").len() < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("heartbeats");
    task.abort();
    let beats = rig.edge.requests("/runner/heartbeat");
    assert_eq!(
        beats[0].body,
        json!({"activeRuns": 2, "clients": 3, "backgroundRuns": 1, "waitingRuns": 1, "diskUsedBytes": 1024, "diskTotalBytes": 4096, "everySecs": 1})
    );
    assert_eq!(
        beats[1].body,
        json!({"activeRuns": 2, "clients": 0, "backgroundRuns": 1, "waitingRuns": 1, "diskUsedBytes": 1024, "diskTotalBytes": 4096, "everySecs": 1})
    );
    assert!(beats[0].bearer.as_deref().is_some_and(|b| b.contains('.')));
}

#[tokio::test]
async fn heartbeat_speeds_up_while_a_turn_runs() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let auth = rig.auth(identity.clone());
    let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counts = active.clone();
    let task = runner::spawn_heartbeat(
        identity.edge_url(),
        Arc::new(auth),
        Arc::new(move || runner::RunCounts {
            active: counts.load(std::sync::atomic::Ordering::SeqCst),
            waiting: 0,
            background: 0,
        }),
        Arc::new(|| None),
        runner::RelayActivity::default(),
        Duration::from_secs(3600),
        Duration::from_millis(200),
    );
    let beats = |n: usize| {
        let edge = &rig.edge;
        async move {
            tokio::time::timeout(Duration::from_secs(5), async {
                while edge.requests("/runner/heartbeat").len() < n {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("heartbeats");
        }
    };
    beats(1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let first = rig.edge.requests("/runner/heartbeat");
    assert_eq!(first.len(), 1, "idle: one beat an hour");
    assert_eq!(first[0].body["everySecs"], 3600);
    active.store(1, std::sync::atomic::Ordering::SeqCst);
    beats(4).await;
    active.store(0, std::sync::atomic::Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(400)).await;
    let all = rig.edge.requests("/runner/heartbeat");
    task.abort();
    assert_eq!(all[1].body["activeRuns"], 1);
    assert_eq!(all[1].body["everySecs"], 1);
    let last = all.last().unwrap();
    assert_eq!(last.body["activeRuns"], 0, "the turn's end is reported too");
    assert_eq!(last.body["everySecs"], 3600);
}

#[tokio::test]
async fn codex_grant_becomes_a_managed_codex_home() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    std::fs::create_dir_all(rig.home.join(".codex")).unwrap();
    std::fs::write(rig.home.join(".codex/config.toml"), "model = \"gpt-6\"\n").unwrap();
    rig.grant(
        "codex",
        200,
        json!({"provider": "codex", "accessToken": "chatgpt-at", "expiresAt": in_ms(86_400),
               "accountId": "acct_1", "idToken": "h.p.s", "generation": 1}),
    );
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::Codex, &mut request)
        .await
        .unwrap();

    let home = rig.data_dir.join("cloud/codex-home");
    assert_eq!(
        request.env.get("CODEX_HOME").map(String::as_str),
        Some(home.to_str().unwrap())
    );
    assert!(
        !request.env.contains_key("GH_TOKEN"),
        "github not connected"
    );
    let auth: Value =
        serde_json::from_slice(&std::fs::read(home.join("auth.json")).unwrap()).unwrap();
    assert_eq!(auth["OPENAI_API_KEY"], Value::Null);
    assert_eq!(auth["tokens"]["access_token"], "chatgpt-at");
    assert_eq!(auth["tokens"]["id_token"], "h.p.s");
    assert_eq!(auth["tokens"]["account_id"], "acct_1");
    assert_eq!(auth["tokens"]["refresh_token"], "");
    assert!(auth["last_refresh"].is_string());
    assert_eq!(mode(&home.join("auth.json")), 0o600);
    let config = std::fs::read_to_string(home.join("config.toml")).unwrap();
    assert!(config.contains("cli_auth_credentials_store = \"file\""));
    assert!(config.contains("model = \"gpt-6\""));
    assert!(
        !serde_json::to_string(&request)
            .unwrap()
            .contains("chatgpt-at")
    );
}

#[tokio::test]
async fn openai_key_backs_codex_when_no_chatgpt_grant_and_revocation_removes_it() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "openai-key",
        200,
        json!({"provider": "openai-key", "accessToken": "sk-own", "expiresAt": in_ms(86_400 * 365), "generation": 1}),
    );
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::Codex, &mut request)
        .await
        .unwrap();
    let auth_file = rig.data_dir.join("cloud/codex-home/auth.json");
    let auth: Value = serde_json::from_slice(&std::fs::read(&auth_file).unwrap()).unwrap();
    assert_eq!(auth, json!({"OPENAI_API_KEY": "sk-own"}));

    rig.state.lock().unwrap().grants.clear();
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    assert_eq!(
        broker
            .prepare(HarnessId::Codex, &mut request)
            .await
            .unwrap_err(),
        zeron_engine::credentials::CODEX_NOT_SIGNED_IN
    );
    assert!(!request.env.contains_key("CODEX_HOME"));
    assert!(!auth_file.exists());
    std::fs::create_dir_all(rig.home.join(".codex")).unwrap();
    std::fs::write(rig.home.join(".codex/auth.json"), "{}").unwrap();
    let mut request = run_request();
    broker
        .prepare(HarnessId::Codex, &mut request)
        .await
        .unwrap();
    assert!(!request.env.contains_key("CODEX_HOME"));
}

#[tokio::test]
async fn a_boots_timeline_goes_to_the_edge_once_at_the_runs_first_output() {
    use zeron_engine::wake_trace::{self, Stage};
    let reports: Arc<Mutex<Vec<Value>>> = Default::default();
    let seen = reports.clone();
    let edge = Stub::start(move |req: &Req| {
        if req.path == "/runner/wake-timing" {
            assert_eq!(req.bearer.as_deref(), Some("runner-bearer"));
            seen.lock().unwrap().push(req.body.clone());
        }
        (200, json!({"ok": true}))
    })
    .await;
    struct Bearer;
    #[async_trait::async_trait]
    impl TokenSource for Bearer {
        async fn token(&self) -> Result<String, TokenError> {
            Ok("runner-bearer".into())
        }
    }
    let data = tempfile::tempdir().unwrap();
    wake_trace::enable(data.path());
    wake_trace::report_to(&edge.url(), Arc::new(Bearer));
    wake_trace::mark(Stage::Token);
    wake_trace::mark_command(1_000);
    wake_trace::mark(Stage::AgentSpawn);
    wake_trace::note_agent_event(true);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(reports.lock().unwrap().is_empty());

    wake_trace::note_agent_event(false);
    wake_trace::note_agent_event(false);
    for _ in 0..200 {
        if !reports.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let reports = reports.lock().unwrap();
    assert_eq!(reports.len(), 1, "once per boot");
    let report = &reports[0];
    assert_eq!(report["sent"], 1_000);
    for stage in ["engineRun", "token", "command", "agentSpawn", "agentStarted", "firstOutput"] {
        assert!(report[stage].as_i64().is_some(), "{stage}: {report}");
    }
}

#[tokio::test]
async fn a_boot_fetches_what_the_first_run_will_ask_for() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "claude",
        200,
        json!({"provider": "claude", "accessToken": "sk-ant-oat-x", "expiresAt": in_ms(4 * 3600), "generation": 2}),
    );
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    broker.start();
    let requests = |provider: &str| {
        rig.state.lock().unwrap().grant_requests.get(provider).copied().unwrap_or(0)
    };
    for _ in 0..500 {
        if requests("claude") == 1 && requests("codex") == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(requests("claude"), 1, "fetched without a run asking");
    assert_eq!(requests("codex"), 1, "either agent may be the one to run");
    assert!(broker.credential(HarnessId::ClaudeCode).await.is_some());
    assert_eq!(requests("claude"), 1);
    broker.shutdown();
}

#[tokio::test]
async fn a_runner_retries_a_failed_first_token_within_a_second() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.state.lock().unwrap().token_outages = 1;
    let auth = rig.auth(identity);
    let started = std::time::Instant::now();
    let refresh = auth.spawn_refresh_loop();
    let mut tokens = TokenSource::subscribe(&auth).expect("runner tokens change");
    tokio::time::timeout(Duration::from_secs(5), tokens.changed())
        .await
        .expect("a token arrives")
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "took {:?}: a machine just woken has a message waiting on this",
        started.elapsed()
    );
    assert!(auth.access_token().await.is_ok());
    refresh.abort();
}

#[tokio::test]
async fn claude_grant_is_written_to_the_cli_credentials_without_a_refresh_token() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    std::fs::create_dir_all(rig.home.join(".claude")).unwrap();
    std::fs::write(
        rig.home.join(".claude/.credentials.json"),
        json!({"mcpOAuth": {"srv": {"accessToken": "mcp"}}}).to_string(),
    )
    .unwrap();
    let expires = in_ms(4 * 3600);
    rig.grant(
        "claude",
        200,
        json!({"provider": "claude", "accessToken": "sk-ant-oat-x", "expiresAt": expires,
               "scopes": ["user:inference"], "subscriptionType": "max", "generation": 2}),
    );
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "sk-ant-api", "expiresAt": in_ms(86_400), "generation": 1}),
    );
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();

    assert!(!request.env.contains_key("ANTHROPIC_API_KEY"));
    assert!(!request.env.contains_key("CLAUDE_CODE_OAUTH_TOKEN"));
    let path = rig.home.join(".claude/.credentials.json");
    let creds: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        creds["claudeAiOauth"],
        json!({"accessToken": "sk-ant-oat-x", "refreshToken": "", "expiresAt": expires,
               "scopes": ["user:inference"], "subscriptionType": "max"})
    );
    assert_eq!(
        creds["mcpOAuth"]["srv"]["accessToken"], "mcp",
        "siblings kept"
    );
    assert_eq!(mode(&path), 0o600);
    let state: Value =
        serde_json::from_slice(&std::fs::read(rig.home.join(".claude.json")).unwrap()).unwrap();
    assert_eq!(state["hasCompletedOnboarding"], true);
    let mut codex = run_request();
    assert!(broker.prepare(HarnessId::Codex, &mut codex).await.is_err());
    assert!(codex.env.values().all(|v| !v.contains("sk-ant")));
}

#[tokio::test]
async fn custom_claude_endpoint_keys_are_only_delivered_to_claude() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let mut grant = key_grant("anthropic-key", "gateway-test-key", 1);
    grant["settings"] = json!({"baseUrl": "https://gateway.example/claude"});
    rig.grant("anthropic-key", 200, grant);
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut claude = run_request();
    broker.prepare(HarnessId::ClaudeCode, &mut claude).await.unwrap();
    assert_eq!(claude.env["ANTHROPIC_API_KEY"], "gateway-test-key");
    assert_eq!(claude.env["ANTHROPIC_BASE_URL"], "https://gateway.example/claude");
    let mut pi = run_request();
    let _ = broker.prepare(HarnessId::Pi, &mut pi).await;
    assert!(!pi.env.contains_key("ANTHROPIC_API_KEY"));
}

#[tokio::test]
async fn native_claude_login_is_left_alone_then_api_key_is_the_fallback() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "sk-ant-api", "expiresAt": in_ms(86_400), "generation": 1}),
    );
    std::fs::create_dir_all(rig.home.join(".claude")).unwrap();
    let path = rig.home.join(".claude/.credentials.json");
    let native = json!({"claudeAiOauth": {"accessToken": "at", "refreshToken": "rt-native", "expiresAt": 1}});
    std::fs::write(&path, native.to_string()).unwrap();

    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    assert!(request.env.is_empty(), "{:?}", request.env.keys());
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap(),
        native
    );

    std::fs::remove_file(&path).unwrap();
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    assert_eq!(
        request.env.get("ANTHROPIC_API_KEY").map(String::as_str),
        Some("sk-ant-api")
    );
    assert!(!path.exists(), "no credential file is ever invented");
}

#[tokio::test]
async fn github_grant_sets_env_git_store_helper_and_gh_hosts() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghu_token", "expiresAt": in_ms(8 * 3600),
               "account": "octo", "generation": 1}),
    );
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    assert_eq!(
        broker
            .prepare(HarnessId::ClaudeCode, &mut request)
            .await
            .unwrap_err(),
        zeron_engine::credentials::CLAUDE_NOT_SIGNED_IN
    );
    assert!(!request.env.contains_key("GH_TOKEN"));
    assert!(!request.env.contains_key("GITHUB_TOKEN"));
    let store = rig.data_dir.join("cloud/git-credentials");
    assert_eq!(
        std::fs::read_to_string(&store).unwrap(),
        "https://x-access-token:ghu_token@github.com\n"
    );
    assert_eq!(mode(&store), 0o600);
    let helper = std::process::Command::new("git")
        .args([
            "config",
            "--global",
            "--get-all",
            "credential.https://github.com.helper",
        ])
        .env("HOME", &rig.home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&helper.stdout),
        format!("\nstore --file=\"{}\"\n", store.display())
    );
    let hosts = std::fs::read_to_string(rig.home.join(".config/gh/hosts.yml")).unwrap();
    assert!(hosts.contains("oauth_token: ghu_token"));
    assert!(hosts.contains("user: octo"));
}

#[tokio::test]
async fn runs_commit_as_the_signed_in_github_user() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghs_installation", "expiresAt": in_ms(3600),
               "account": "octo", "generation": 1}),
    );
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "sk-ant", "expiresAt": in_ms(3600), "generation": 1}),
    );
    let github = Stub::start(|req: &Req| {
        if req.path == "/users/octo" {
            (
                200,
                json!({"login": "octo", "id": 583231, "name": "Octo Cat"}),
            )
        } else {
            (404, json!({}))
        }
    })
    .await;
    let broker = rig.broker(identity, &github.url());
    let mut request = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    let email = "583231+octo@users.noreply.github.com";
    for (key, value) in [
        ("GIT_AUTHOR_NAME", "Octo Cat"),
        ("GIT_AUTHOR_EMAIL", email),
        ("GIT_COMMITTER_NAME", "Octo Cat"),
        ("GIT_COMMITTER_EMAIL", email),
    ] {
        assert_eq!(
            request.env.get(key).map(String::as_str),
            Some(value),
            "{key}"
        );
    }
    let global = |key: &str| {
        let out = std::process::Command::new("git")
            .args(["config", "--global", key])
            .env("HOME", &rig.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    assert_eq!(global("user.email"), email);
    assert_eq!(global("user.name"), "Octo Cat");

    let mut again = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut again)
        .await
        .unwrap();
    assert_eq!(
        again.env.get("GIT_AUTHOR_EMAIL").map(String::as_str),
        Some(email)
    );
    assert_eq!(github.requests("/users/").len(), 1);
}

#[tokio::test]
async fn runs_commit_as_the_login_the_vault_names_for_this_session() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghs_installation", "expiresAt": in_ms(3600),
               "account": "work-me", "installationId": 100, "generation": 7}),
    );
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "sk-ant", "expiresAt": in_ms(3600), "generation": 1}),
    );
    let github = Stub::start(|req: &Req| match req.path.as_str() {
        "/users/work-me" => (
            200,
            json!({"login": "work-me", "id": 11, "name": "Work Me"}),
        ),
        _ => (404, json!({})),
    })
    .await;
    let broker = rig.broker(identity, &github.url());
    let mut request = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    assert_eq!(
        request.env.get("GIT_AUTHOR_EMAIL").map(String::as_str),
        Some("11+work-me@users.noreply.github.com")
    );
    assert_eq!(
        request.env.get("GIT_AUTHOR_NAME").map(String::as_str),
        Some("Work Me")
    );
}

#[tokio::test]
async fn a_run_on_a_login_that_cant_serve_its_session_fails_naming_it() {
    for (status, error, message, shown) in [
        (
            409,
            "needs_reconnect",
            "github_account_disconnected: GitHub account work-me was disconnected, and this session uses it. Connect it again in Settings → Cloud, or start a new session.",
            "GitHub account work-me was disconnected, and this session uses it. Connect it again in Settings → Cloud, or start a new session.",
        ),
        (
            409,
            "needs_reconnect",
            "github_account_needs_reconnect: GitHub account work-me needs reconnecting. Reconnect it in Settings → Cloud, then send again.",
            "GitHub account work-me needs reconnecting. Reconnect it in Settings → Cloud, then send again.",
        ),
        (
            404,
            "not_found",
            "github_account_no_access: GitHub account work-me can't reach acme/app any more, and this session uses it. Give it access on GitHub, or start a new session.",
            "GitHub account work-me can't reach acme/app any more, and this session uses it. Give it access on GitHub, or start a new session.",
        ),
    ] {
        let rig = Rig::new().await;
        let identity = rig.enrolled().await;
        rig.grant(
            "anthropic-key",
            200,
            json!({"provider": "anthropic-key", "accessToken": "sk-ant", "expiresAt": in_ms(3600), "generation": 1}),
        );
        rig.grant(
            "github",
            200,
            json!({"provider": "github", "accessToken": "ghs_one", "expiresAt": in_ms(240),
                   "account": "work-me", "generation": 1}),
        );
        let github = Stub::start(|req: &Req| match req.path.as_str() {
            "/users/work-me" => (200, json!({"login": "work-me", "id": 11})),
            _ => (404, json!({})),
        })
        .await;
        let broker = rig.broker(identity, &github.url());
        let store = zeron_engine::credentials::git_credentials_path(&rig.data_dir);
        broker
            .prepare(HarnessId::ClaudeCode, &mut run_request())
            .await
            .unwrap();
        assert!(store.exists(), "the first run has its token");

        rig.grant(
            "github",
            status,
            json!({"error": error, "message": message}),
        );
        let refused = broker
            .prepare(HarnessId::ClaudeCode, &mut run_request())
            .await
            .unwrap_err();
        assert_eq!(refused, shown);
        assert!(!store.exists(), "no token stays for a login that's gone");
        assert_eq!(broker.ensure_git_credentials().await.unwrap_err(), shown);
    }
}

#[tokio::test]
async fn a_run_without_a_github_grant_for_other_reasons_still_starts() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "sk-ant", "expiresAt": in_ms(3600), "generation": 1}),
    );
    rig.grant(
        "github",
        404,
        json!({"error": "not_found", "message": "github_app_not_installed: The Zeron GitHub App isn't installed on acme"}),
    );
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    assert!(!request.env.contains_key("GIT_AUTHOR_EMAIL"));
}

#[tokio::test]
async fn grants_are_cached_fall_back_offline_and_drop_on_revocation() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "k1", "expiresAt": in_ms(240), "generation": 1}),
    );
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    assert_eq!(broker.prepare_claude().await.as_deref(), Some("k1"));

    rig.grant("anthropic-key", 503, json!({"error": "unavailable"}));
    assert_eq!(broker.prepare_claude().await.as_deref(), Some("k1"));

    rig.grant("anthropic-key", 403, json!({"error": "device_revoked"}));
    assert_eq!(broker.prepare_claude().await, None);

    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "k2", "expiresAt": in_ms(86_400), "generation": 2}),
    );
    let broker2 = rig.broker(identity, "http://127.0.0.1:9");
    assert_eq!(broker2.prepare_claude().await.as_deref(), Some("k2"));
    let asked = rig.edge.requests("/vault/").len();
    assert_eq!(broker2.prepare_claude().await.as_deref(), Some("k2"));
    assert_eq!(rig.edge.requests("/vault/").len(), asked);
}

#[tokio::test]
async fn the_run_credential_follows_the_active_account() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "claude",
        200,
        json!({"provider": "claude", "accessToken": "at", "expiresAt": in_ms(86_400), "generation": 3}),
    );
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "k1", "expiresAt": in_ms(86_400 * 365), "generation": 1}),
    );
    let fingerprint = || async {
        rig.broker(identity.clone(), "http://127.0.0.1:9")
            .credential(HarnessId::ClaudeCode)
            .await
    };
    assert_eq!(fingerprint().await.as_deref(), Some("claude:3"));
    rig.grant(
        "claude",
        404,
        json!({"error": "not_found", "message": "no claude account is active"}),
    );
    assert_eq!(fingerprint().await.as_deref(), Some("anthropic-key:1"));
    rig.grant(
        "anthropic-key",
        404,
        json!({"error": "not_found", "message": "no anthropic-key credential"}),
    );
    assert_eq!(fingerprint().await.as_deref(), Some("none"));
    rig.grant("claude", 503, json!({"error": "unavailable"}));
    assert_eq!(fingerprint().await, None, "unknown is not a change");
    assert_eq!(
        rig.broker(identity.clone(), "http://127.0.0.1:9")
            .credential(HarnessId::Cursor)
            .await
            .as_deref(),
        Some("none")
    );
    assert_eq!(
        rig.broker(identity, "http://127.0.0.1:9")
            .credential(HarnessId::Mock)
            .await,
        None
    );
}

#[tokio::test]
async fn a_stale_grant_timestamp_is_retried_once_with_a_larger_ts() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "k1", "expiresAt": in_ms(86_400), "generation": 1}),
    );
    rig.state.lock().unwrap().stale_once = true;
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    assert_eq!(broker.prepare_claude().await.as_deref(), Some("k1"));
    let ts: Vec<i64> = rig
        .edge
        .requests("/vault/")
        .iter()
        .map(|r| r.body["ts"].as_i64().unwrap())
        .collect();
    assert!(ts.windows(2).all(|w| w[1] > w[0]), "{ts:?}");
}

fn gh_repo(name: &str, pushed: &str) -> Value {
    json!({"full_name": name, "clone_url": format!("https://github.com/{name}.git"),
           "default_branch": "main", "private": true, "description": "d", "pushed_at": pushed})
}

#[tokio::test]
async fn github_repos_are_the_installation_tokens_repositories_filtered_and_sorted() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghs_installation", "expiresAt": in_ms(3600), "generation": 1}),
    );
    let github = Stub::start(|req: &Req| {
        assert_eq!(req.bearer.as_deref(), Some("ghs_installation"));
        let path = req.path.as_str();
        if path.starts_with("/installation/repositories?per_page=100&page=1") {
            let mut page: Vec<Value> = (0..100)
                .map(|i| gh_repo(&format!("acme/r{i:03}"), "2026-08-01T00:00:00Z"))
                .collect();
            page[0] = gh_repo("acme/api", "2026-09-01T00:00:00Z");
            (200, json!({"total_count": 102, "repositories": page}))
        } else if path.starts_with("/installation/repositories?per_page=100&page=2") {
            (
                200,
                json!({"total_count": 102, "repositories": [gh_repo("acme/web", "2026-09-20T00:00:00Z"),
                                                            gh_repo("acme/dots", "2026-09-10T00:00:00Z")]}),
            )
        } else {
            (404, json!({}))
        }
    })
    .await;
    let broker = rig.broker(identity, &github.url());
    let repos = broker.list_github_repos(None).await.unwrap();
    assert_eq!(repos.len(), 102);
    assert_eq!(
        repos[..3]
            .iter()
            .map(|r| r.full_name.as_str())
            .collect::<Vec<_>>(),
        ["acme/web", "acme/dots", "acme/api"]
    );
    assert!(repos[0].private);
    let filtered = broker.list_github_repos(Some("WEB")).await.unwrap();
    assert_eq!(
        filtered
            .iter()
            .map(|r| r.full_name.as_str())
            .collect::<Vec<_>>(),
        ["acme/web"]
    );
    assert_eq!(rig.state.lock().unwrap().github_repos, ["acme/app"]);
}

#[tokio::test]
async fn a_device_without_a_github_repository_never_asks_for_a_github_grant() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghs_installation", "expiresAt": in_ms(3600), "generation": 1}),
    );
    let auth = rig.auth(identity.clone());
    let config = BrokerConfig {
        github_repo: None,
        ..rig.broker_config("http://127.0.0.1:9")
    };
    let broker = CredentialBroker::new(config, identity, Arc::new(auth));
    assert_eq!(broker.github_token().await, None);
    assert_eq!(
        broker.list_github_repos(None).await.unwrap_err(),
        GITHUB_NOT_CONNECTED
    );
    assert_eq!(rig.state.lock().unwrap().grant_requests.get("github"), None);
}

#[tokio::test]
async fn github_repos_without_a_grant_explain_how_to_connect() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    assert_eq!(
        broker.list_github_repos(None).await.unwrap_err(),
        GITHUB_NOT_CONNECTED
    );
}

#[tokio::test]
async fn list_github_repos_on_a_local_engine_asks_for_a_signed_in_account() {
    let dir = tempfile::tempdir().unwrap();
    let core = zeron_engine::EngineCore::assemble(
        dir.path(),
        Arc::new(zeron_engine::default_registry()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let rpc = core.rpc_service();
    let err = zeron_rpc::RpcService::handle(
        rpc.as_ref(),
        zeron_rpc::methods::LIST_GITHUB_REPOS,
        json!({"query": "x"}),
    )
    .await
    .err()
    .expect("a local-only engine can't reach the vault");
    assert!(err.to_string().contains("signed-in Zeron account"), "{err}");
    assert!(!err.to_string().contains(GITHUB_NOT_CONNECTED), "{err}");
    core.shutdown().await;
}

#[tokio::test]
async fn background_refresh_rewrites_claude_and_github_credentials_before_expiry() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "claude",
        200,
        json!({"provider": "claude", "accessToken": "oat-v1", "expiresAt": in_ms(480), "generation": 1}),
    );
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghu_v1", "expiresAt": in_ms(480), "generation": 1}),
    );
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    let creds = rig.home.join(".claude/.credentials.json");
    let read_token = || {
        serde_json::from_slice::<Value>(&std::fs::read(&creds).unwrap()).unwrap()["claudeAiOauth"]
            ["accessToken"]
            .clone()
    };
    assert_eq!(read_token(), "oat-v1");

    rig.grant(
        "claude",
        200,
        json!({"provider": "claude", "accessToken": "oat-v2", "expiresAt": in_ms(4 * 3600), "generation": 2}),
    );
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghu_v2", "expiresAt": in_ms(8 * 3600), "generation": 2}),
    );
    broker.refresh_due().await;
    assert_eq!(read_token(), "oat-v2");
    let creds_json: Value = serde_json::from_slice(&std::fs::read(&creds).unwrap()).unwrap();
    assert_eq!(creds_json["claudeAiOauth"]["refreshToken"], "");
    assert_eq!(
        std::fs::read_to_string(rig.data_dir.join("cloud/git-credentials")).unwrap(),
        "https://x-access-token:ghu_v2@github.com\n"
    );

    rig.state.lock().unwrap().grants.clear();
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    rig.grant(
        "claude",
        200,
        json!({"provider": "claude", "accessToken": "oat-v3", "expiresAt": in_ms(480), "generation": 3}),
    );
    broker.prepare_claude().await;
    rig.grant("claude", 403, json!({"error": "device_revoked"}));
    broker.refresh_due().await;
    let after: Value = serde_json::from_slice(&std::fs::read(&creds).unwrap()).unwrap();
    assert!(after.get("claudeAiOauth").is_none(), "{after}");
}

#[tokio::test]
async fn a_claude_grant_displacing_a_native_login_backs_it_up_and_restores_it() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    std::fs::create_dir_all(rig.home.join(".claude")).unwrap();
    let path = rig.home.join(".claude/.credentials.json");
    let native = json!({"accessToken": "native-at", "refreshToken": "rt-native", "expiresAt": 5});
    std::fs::write(
        &path,
        json!({"claudeAiOauth": native, "mcpOAuth": {}}).to_string(),
    )
    .unwrap();
    rig.grant(
        "claude",
        200,
        json!({"provider": "claude", "accessToken": "oat", "expiresAt": in_ms(3600), "generation": 1}),
    );
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    assert_eq!(broker.prepare_claude().await, None);
    let creds: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(creds["claudeAiOauth"]["accessToken"], "oat");
    assert!(
        rig.data_dir
            .join("cloud/claude-native-credentials.json")
            .exists()
    );

    rig.state.lock().unwrap().grants.clear();
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    assert_eq!(broker.prepare_claude().await, None, "native login: no env");
    let creds: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(creds["claudeAiOauth"], native);
    assert!(creds.get("mcpOAuth").is_some());
    assert!(
        !rig.data_dir
            .join("cloud/claude-native-credentials.json")
            .exists()
    );
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn key_grant(provider: &str, key: &str, generation: i64) -> Value {
    json!({"provider": provider, "accessToken": key, "expiresAt": in_ms(3600), "generation": generation})
}

#[tokio::test]
async fn pi_gets_chatgpt_in_its_file_and_keys_in_its_environment_in_one_request() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "codex",
        200,
        json!({"provider": "codex", "accessToken": "chatgpt-at", "expiresAt": in_ms(86_400),
               "accountId": "acct_1", "generation": 4}),
    );
    rig.grant(
        "openrouter-key",
        200,
        key_grant("openrouter-key", "sk-or-1", 2),
    );
    rig.grant("copilot", 200, key_grant("copilot", "gho_copilot", 3));
    let pi = rig.home.join(".pi/agent");
    std::fs::create_dir_all(&pi).unwrap();
    std::fs::write(
        pi.join("auth.json"),
        r#"{"kimi-coding": {"type": "api_key", "key": "k"}}"#,
    )
    .unwrap();
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker.prepare(HarnessId::Pi, &mut request).await.unwrap();

    assert_eq!(
        request.env.get("OPENROUTER_API_KEY").map(String::as_str),
        Some("sk-or-1")
    );
    assert_eq!(
        request.env.get("COPILOT_GITHUB_TOKEN").map(String::as_str),
        Some("gho_copilot")
    );
    assert!(!request.env.contains_key("ANTHROPIC_API_KEY"));
    let auth = read(&pi.join("auth.json"));
    assert_eq!(auth["openai-codex"]["access"], "chatgpt-at");
    assert_eq!(
        auth["openai-codex"]["refresh"], "",
        "the vault is the only refresher"
    );
    assert_eq!(auth["openai-codex"]["accountId"], "acct_1");
    assert_eq!(auth["kimi-coding"]["key"], "k");
    assert_eq!(mode(&pi.join("auth.json")), 0o600);
    assert!(!pi.join("auth.json.lock").exists(), "Pi's lock is released");
    {
        let edge = rig.state.lock().unwrap();
        assert_eq!(edge.batches.len(), 1, "one signed round trip");
        assert!(edge.batches[0].contains(&"codex".to_owned()));
        assert_eq!(edge.grant_requests.get("codex"), None, "no single grants");
    }
    let credential = broker.credential(HarnessId::Pi).await.unwrap();
    assert_eq!(credential, "codex:4,copilot:3,openrouter-key:2");
    assert_eq!(
        rig.state.lock().unwrap().batches.len(),
        1,
        "cached within the turn"
    );

    rig.state.lock().unwrap().grants.remove("codex");
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    broker
        .prepare(HarnessId::Pi, &mut run_request())
        .await
        .unwrap();
    let auth = read(&pi.join("auth.json"));
    assert!(auth.get("openai-codex").is_none());
    assert_eq!(auth["kimi-coding"]["key"], "k");
}

#[tokio::test]
async fn a_pi_login_of_the_machines_own_is_left_alone() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant("codex", 200, key_grant("codex", "vault-at", 1));
    let pi = rig.home.join(".pi/agent");
    std::fs::create_dir_all(&pi).unwrap();
    let own = json!({"openai-codex": {"type": "oauth", "access": "own", "refresh": "own-rt", "expires": 1}});
    std::fs::write(pi.join("auth.json"), own.to_string()).unwrap();
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    broker
        .prepare(HarnessId::Pi, &mut run_request())
        .await
        .unwrap();
    assert_eq!(read(&pi.join("auth.json")), own);
}

#[tokio::test]
async fn grok_runs_on_its_login_in_its_file_before_an_xai_key() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let expires = in_ms(3600);
    rig.grant(
        "grok",
        200,
        json!({"provider": "grok", "accessToken": "grok-at", "expiresAt": expires, "generation": 7,
               "settings": {"scope": "https://auth.x.ai::client-1", "oidc_issuer": "https://auth.x.ai",
                            "oidc_client_id": "client-1", "user_id": "u-1", "email": "ada@x.ai"}}),
    );
    rig.grant("xai-key", 200, key_grant("xai-key", "xai-key-1", 1));
    let grok = rig.home.join(".grok");
    std::fs::create_dir_all(&grok).unwrap();
    std::fs::write(
        grok.join("auth.json"),
        r#"{"https://accounts.x.ai::legacy": {"key": "legacy", "oidc_issuer": "https://accounts.x.ai"}}"#,
    )
    .unwrap();
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker.prepare(HarnessId::Grok, &mut request).await.unwrap();
    assert!(
        !request.env.contains_key("XAI_API_KEY"),
        "the login wins over the key"
    );
    let auth = read(&grok.join("auth.json"));
    let entry = &auth["https://auth.x.ai::client-1"];
    assert_eq!(entry["key"], "grok-at");
    assert_eq!(entry["refresh_token"], "");
    assert_eq!(entry["email"], "ada@x.ai");
    assert_eq!(entry["oidc_client_id"], "client-1");
    assert!(entry.get("scope").is_none());
    let at = chrono::DateTime::parse_from_rfc3339(entry["expires_at"].as_str().unwrap()).unwrap();
    assert!((at.timestamp_millis() - expires).abs() < 1000);
    assert_eq!(auth["https://accounts.x.ai::legacy"]["key"], "legacy");
    assert_eq!(
        broker.credential(HarnessId::Grok).await.as_deref(),
        Some("grok:7")
    );

    rig.state.lock().unwrap().grants.remove("grok");
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker.prepare(HarnessId::Grok, &mut request).await.unwrap();
    assert_eq!(
        request.env.get("XAI_API_KEY").map(String::as_str),
        Some("xai-key-1")
    );
    let auth = read(&grok.join("auth.json"));
    assert!(auth.get("https://auth.x.ai::client-1").is_none());
    assert_eq!(auth["https://accounts.x.ai::legacy"]["key"], "legacy");
}

#[tokio::test]
async fn a_grok_login_of_the_machines_own_wins() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "grok",
        200,
        json!({"provider": "grok", "accessToken": "vault-at", "expiresAt": in_ms(3600), "generation": 1,
               "settings": {"scope": "https://auth.x.ai::c"}}),
    );
    let grok = rig.home.join(".grok");
    std::fs::create_dir_all(&grok).unwrap();
    let own = json!({"https://auth.x.ai::c": {"key": "own", "refresh_token": "own-rt"}});
    std::fs::write(grok.join("auth.json"), own.to_string()).unwrap();
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    broker
        .prepare(HarnessId::Grok, &mut run_request())
        .await
        .unwrap();
    assert_eq!(read(&grok.join("auth.json")), own);
}

#[tokio::test]
async fn devin_gets_its_credentials_file_and_only_ours_is_removed() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "devin",
        200,
        json!({"provider": "devin", "accessToken": "wsk-1", "expiresAt": in_ms(3600), "generation": 1,
               "settings": {"api_server_url": "https://server.codeium.com"}}),
    );
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    broker
        .prepare(HarnessId::Devin, &mut run_request())
        .await
        .unwrap();
    let file = rig.home.join(".local/share/devin/credentials.toml");
    let table: toml::Table = std::fs::read_to_string(&file).unwrap().parse().unwrap();
    assert_eq!(table["windsurf_api_key"].as_str(), Some("wsk-1"));
    assert_eq!(
        table["api_server_url"].as_str(),
        Some("https://server.codeium.com")
    );
    assert_eq!(mode(&file), 0o600);

    rig.state.lock().unwrap().grants.remove("devin");
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let refused = broker
        .prepare(HarnessId::Devin, &mut run_request())
        .await
        .unwrap_err();
    assert_eq!(refused, not_signed_in(HarnessId::Devin));
    assert!(!file.exists());

    std::fs::write(&file, "windsurf_api_key = \"own\"\n").unwrap();
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    broker
        .prepare(HarnessId::Devin, &mut run_request())
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "windsurf_api_key = \"own\"\n"
    );
}

#[tokio::test]
async fn antigravity_signs_in_with_the_gemini_key() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant("gemini-key", 200, key_grant("gemini-key", "AIza-1", 1));
    let settings = rig.home.join(".gemini/antigravity-acp/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(
        &settings,
        r#"{"theme": "dark", "auth": {"type": "oauth-personal"}}"#,
    )
    .unwrap();
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::Antigravity, &mut request)
        .await
        .unwrap();
    assert_eq!(
        request.env.get("GEMINI_API_KEY").map(String::as_str),
        Some("AIza-1")
    );
    let value = read(&settings);
    assert_eq!(value["auth"]["type"], "gemini-api-key");
    assert_eq!(value["theme"], "dark");
}

#[tokio::test]
async fn key_agents_get_their_vendors_variables() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "ai-gateway-key",
        200,
        key_grant("ai-gateway-key", "vck-1", 1),
    );
    rig.grant(
        "anthropic-key",
        200,
        key_grant("anthropic-key", "sk-ant-1", 1),
    );
    rig.grant("meta-key", 200, key_grant("meta-key", "meta-1", 1));
    rig.grant("cursor-key", 200, key_grant("cursor-key", "crsr-1", 1));
    rig.grant("gemini-key", 200, key_grant("gemini-key", "AIza-1", 1));
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let env = |harness| {
        let broker = broker.clone();
        async move {
            let mut request = run_request();
            broker.prepare(harness, &mut request).await.unwrap();
            request.env
        }
    };
    let fx = env(HarnessId::Fx).await;
    assert_eq!(
        fx.get("AI_GATEWAY_API_KEY").map(String::as_str),
        Some("vck-1")
    );
    assert_eq!(
        fx.get("ANTHROPIC_API_KEY").map(String::as_str),
        Some("sk-ant-1")
    );
    assert_eq!(
        env(HarnessId::Muse)
            .await
            .get("META_API_KEY")
            .map(String::as_str),
        Some("meta-1")
    );
    assert_eq!(
        env(HarnessId::Cursor)
            .await
            .get("CURSOR_API_KEY")
            .map(String::as_str),
        Some("crsr-1")
    );
    let opencode = env(HarnessId::Opencode).await;
    assert_eq!(
        opencode
            .get("GOOGLE_GENERATIVE_AI_API_KEY")
            .map(String::as_str),
        Some("AIza-1")
    );
    assert_eq!(
        opencode.get("GEMINI_API_KEY").map(String::as_str),
        Some("AIza-1")
    );
    assert_eq!(
        opencode.get("AI_GATEWAY_API_KEY").map(String::as_str),
        Some("vck-1")
    );
    let hermes = env(HarnessId::Hermes).await;
    assert_eq!(
        hermes.get("ANTHROPIC_API_KEY").map(String::as_str),
        Some("sk-ant-1")
    );
    assert!(!hermes.contains_key("AI_GATEWAY_API_KEY"));
}

#[tokio::test]
async fn an_agent_with_nothing_to_sign_in_with_says_where_to_add_it() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let refused = broker
        .prepare(HarnessId::Hermes, &mut run_request())
        .await
        .unwrap_err();
    assert_eq!(
        refused,
        "Hermes isn't signed in on Cloud. Sign in with ChatGPT, Nous Portal or xAI, or add an \
         API key for one of its providers, in Settings → Providers → Cloud, then send again."
    );
    assert_eq!(
        not_signed_in(HarnessId::Grok),
        "Grok isn't signed in on Cloud. Sign in with Grok or add an xAI API key in \
         Settings → Providers → Cloud, then send again."
    );
    assert_eq!(
        not_signed_in(HarnessId::Muse),
        "Muse Code isn't signed in on Cloud. Sign in with Muse Code or add a Meta API key in \
         Settings → Providers → Cloud, then send again."
    );
    assert_eq!(
        broker.credential(HarnessId::Hermes).await.as_deref(),
        Some("none")
    );
    std::fs::create_dir_all(rig.home.join(".hermes")).unwrap();
    std::fs::write(rig.home.join(".hermes/auth.json"), "{}").unwrap();
    assert!(
        broker
            .prepare(HarnessId::Hermes, &mut run_request())
            .await
            .is_err()
    );
    std::fs::write(
        rig.home.join(".hermes/auth.json"),
        r#"{"providers": {"nous": {"access_token": "a", "refresh_token": "own-rt"}}}"#,
    )
    .unwrap();
    broker
        .prepare(HarnessId::Hermes, &mut run_request())
        .await
        .unwrap();
    broker
        .prepare(HarnessId::Fx, &mut run_request())
        .await
        .unwrap();
}

#[tokio::test]
async fn an_edge_without_batch_grants_is_asked_one_at_a_time() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.state.lock().unwrap().no_batch = true;
    rig.grant(
        "openrouter-key",
        200,
        key_grant("openrouter-key", "sk-or-1", 1),
    );
    rig.grant("xai-key", 200, key_grant("xai-key", "xai-1", 1));
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::Opencode, &mut request)
        .await
        .unwrap();
    assert_eq!(
        request.env.get("OPENROUTER_API_KEY").map(String::as_str),
        Some("sk-or-1")
    );
    assert_eq!(
        request.env.get("XAI_API_KEY").map(String::as_str),
        Some("xai-1")
    );
    let edge = rig.state.lock().unwrap();
    assert!(edge.batches.is_empty());
    assert_eq!(edge.grant_requests.get("openrouter-key"), Some(&1));
    assert_eq!(edge.grant_requests.get("anthropic-key"), Some(&1));
}

#[tokio::test]
async fn a_vault_out_of_reach_lets_the_run_try_what_is_on_disk() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    rig.state.lock().unwrap().no_batch = false;
    for provider in [
        "anthropic-key",
        "openai-key",
        "openrouter-key",
        "gemini-key",
        "xai-key",
        "deepseek-key",
    ] {
        rig.grant(
            provider,
            503,
            json!({"error": "unavailable", "message": "down"}),
        );
    }
    broker
        .prepare(HarnessId::Hermes, &mut run_request())
        .await
        .unwrap();
    assert_eq!(broker.credential(HarnessId::Hermes).await, None);
}

#[tokio::test]
async fn background_refresh_keeps_grok_and_pis_chatgpt_files_ahead_of_expiry() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let grok = |token: &str, secs: i64| {
        json!({"provider": "grok", "accessToken": token, "expiresAt": in_ms(secs), "generation": 1,
               "settings": {"scope": "https://auth.x.ai::c"}})
    };
    let codex = |token: &str, secs: i64| json!({"provider": "codex", "accessToken": token, "expiresAt": in_ms(secs), "accountId": "a", "generation": 1});
    rig.grant("grok", 200, grok("grok-1", 420));
    rig.grant("codex", 200, codex("chatgpt-1", 420));
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    broker
        .prepare(HarnessId::Grok, &mut run_request())
        .await
        .unwrap();
    broker
        .prepare(HarnessId::Pi, &mut run_request())
        .await
        .unwrap();
    let grok_file = rig.home.join(".grok/auth.json");
    let pi_file = rig.home.join(".pi/agent/auth.json");
    assert_eq!(read(&grok_file)["https://auth.x.ai::c"]["key"], "grok-1");
    assert_eq!(read(&pi_file)["openai-codex"]["access"], "chatgpt-1");

    rig.grant("grok", 200, grok("grok-2", 3600));
    rig.grant("codex", 200, codex("chatgpt-2", 86_400));
    broker.refresh_due().await;
    assert_eq!(read(&grok_file)["https://auth.x.ai::c"]["key"], "grok-2");
    assert_eq!(read(&pi_file)["openai-codex"]["access"], "chatgpt-2");
    assert_eq!(read(&pi_file)["openai-codex"]["refresh"], "");
}

#[tokio::test]
async fn opencode_gets_its_logins_handed_over_in_one_variable_and_keys_in_its_environment() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "codex",
        200,
        json!({"provider": "codex", "accessToken": "chatgpt-at", "expiresAt": 1_900_000_000_000_i64,
               "accountId": "acct_1", "generation": 7}),
    );
    rig.grant("copilot", 200, key_grant("copilot", "gho_cloud", 2));
    rig.grant("openai-key", 200, key_grant("openai-key", "sk-openai", 3));
    rig.grant("anthropic-key", 200, key_grant("anthropic-key", "sk-ant", 4));
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::Opencode, &mut request)
        .await
        .unwrap();
    let handed: Value = serde_json::from_str(
        request
            .env
            .get(zeron_harness::opencode::CREDENTIALS_ENV)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        handed,
        json!([
            {"integrationID": "openai", "value": {"type": "oauth", "refresh": "", "access": "chatgpt-at",
              "expires": 1_900_000_000_000_i64, "metadata": {"accountID": "acct_1"}}},
            {"integrationID": "github-copilot", "value": {"type": "oauth", "refresh": "gho_cloud",
              "access": "gho_cloud", "expires": 0}},
        ])
    );
    assert!(!request.env.contains_key("OPENAI_API_KEY"));
    assert_eq!(
        request.env.get("ANTHROPIC_API_KEY").map(String::as_str),
        Some("sk-ant")
    );
    assert_eq!(
        broker.credential(HarnessId::Opencode).await.as_deref(),
        Some("anthropic-key:4,codex:7,copilot:2")
    );

    rig.state.lock().unwrap().grants.clear();
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    let _ = broker.prepare(HarnessId::Opencode, &mut request).await;
    assert_eq!(
        request
            .env
            .get(zeron_harness::opencode::CREDENTIALS_ENV)
            .map(String::as_str),
        Some("[]")
    );
}

#[tokio::test]
async fn hermes_runs_on_its_chatgpt_nous_and_xai_logins_written_under_its_lock() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "codex",
        200,
        json!({"provider": "codex", "accessToken": "chatgpt-at", "expiresAt": in_ms(86_400),
               "accountId": "acct_1", "idToken": "i.d.t", "generation": 1}),
    );
    rig.grant(
        "nous",
        200,
        json!({"provider": "nous", "accessToken": "nous-at", "expiresAt": in_ms(86_400), "generation": 2,
               "settings": {"portal_base_url": "https://portal.nousresearch.com", "client_id": "hermes-cli",
                            "inference_base_url": "https://inference-api.nousresearch.com/v1",
                            "scope": "inference:invoke"}}),
    );
    rig.grant(
        "xai-oauth",
        200,
        json!({"provider": "xai-oauth", "accessToken": "xai-at", "expiresAt": in_ms(6 * 3600), "generation": 3,
               "settings": {"token_endpoint": "https://auth.x.ai/oauth2/token", "token_type": "Bearer"}}),
    );
    rig.grant("openrouter-key", 200, key_grant("openrouter-key", "sk-or", 4));
    let hermes = rig.home.join(".hermes");
    std::fs::create_dir_all(&hermes).unwrap();
    std::fs::write(
        hermes.join("auth.json"),
        r#"{"version": 1, "providers": {"anthropic": {"tokens": {"access_token": "own", "refresh_token": "own-rt"}}}}"#,
    )
    .unwrap();
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::Hermes, &mut request)
        .await
        .unwrap();
    let auth = read(&hermes.join("auth.json"));
    let providers = &auth["providers"];
    assert_eq!(providers["openai-codex"]["tokens"]["access_token"], "chatgpt-at");
    assert_eq!(providers["openai-codex"]["tokens"]["refresh_token"], "");
    assert_eq!(providers["openai-codex"]["tokens"]["id_token"], "i.d.t");
    assert_eq!(providers["nous"]["access_token"], "nous-at");
    assert_eq!(providers["nous"]["refresh_token"], "");
    assert_eq!(providers["xai-oauth"]["tokens"]["access_token"], "xai-at");
    assert_eq!(providers["xai-oauth"]["tokens"]["refresh_token"], "");
    assert!(providers["openai-codex"]["last_refresh"].is_string());
    assert_eq!(providers["anthropic"]["tokens"]["refresh_token"], "own-rt");
    assert_eq!(mode(&hermes.join("auth.json")), 0o600);
    assert_eq!(
        request.env.get("OPENROUTER_API_KEY").map(String::as_str),
        Some("sk-or")
    );
    let shared = request.env.get("HERMES_SHARED_AUTH_DIR").unwrap();
    assert!(Path::new(shared).is_dir() && shared.starts_with(rig.data_dir.to_str().unwrap()));
    assert_eq!(
        broker.credential(HarnessId::Hermes).await.as_deref(),
        Some("codex:1,nous:2,openrouter-key:4,xai-oauth:3")
    );
    rig.state.lock().unwrap().grants.remove("nous");
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    broker
        .prepare(HarnessId::Hermes, &mut run_request())
        .await
        .unwrap();
    let auth = read(&hermes.join("auth.json"));
    assert!(auth["providers"].get("nous").is_none());
    assert_eq!(auth["providers"]["anthropic"]["tokens"]["access_token"], "own");
}

#[tokio::test]
async fn pi_takes_the_claude_login_before_an_anthropic_key() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "claude",
        200,
        json!({"provider": "claude", "accessToken": "sk-ant-oat-1", "expiresAt": in_ms(8 * 3600), "generation": 5}),
    );
    rig.grant("anthropic-key", 200, key_grant("anthropic-key", "sk-ant", 6));
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    broker.prepare(HarnessId::Pi, &mut request).await.unwrap();
    let auth = read(&rig.home.join(".pi/agent/auth.json"));
    assert_eq!(auth["anthropic"]["access"], "sk-ant-oat-1");
    assert_eq!(auth["anthropic"]["refresh"], "");
    assert_eq!(auth["anthropic"]["type"], "oauth");
    assert!(!request.env.contains_key("ANTHROPIC_API_KEY"));
}

#[tokio::test]
async fn antigravity_runs_on_the_google_login_and_never_outlives_its_token() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let google = |token: &str, secs: i64, generation: i64| {
        json!({"provider": "antigravity", "accessToken": token, "expiresAt": in_ms(secs), "generation": generation,
               "settings": {"client_id": "1071.apps.googleusercontent.com", "project_id": "proj",
                            "scopes": "https://www.googleapis.com/auth/cloud-platform"}})
    };
    rig.grant("antigravity", 200, google("ya29.one", 3600, 1));
    rig.grant("gemini-key", 200, key_grant("gemini-key", "AIza-1", 2));
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::Antigravity, &mut request)
        .await
        .unwrap();
    let acp = rig.home.join(".gemini/antigravity-acp");
    let token = read(&acp.join("acp_token.json"));
    assert_eq!(token["token"], "ya29.one");
    assert_eq!(token["refresh_token"], "");
    assert_eq!(token["client_secret"], "");
    assert_eq!(read(&acp.join("settings.json"))["auth"]["type"], "oauth-personal");
    assert!(!request.env.contains_key("GEMINI_API_KEY"));
    assert_eq!(
        broker.credential(HarnessId::Antigravity).await.as_deref(),
        Some("antigravity:1")
    );

    rig.grant("antigravity", 200, google("ya29.two", 40 * 60, 2));
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    assert_eq!(
        broker.credential(HarnessId::Antigravity).await.as_deref(),
        Some("antigravity:2:expiring")
    );
    let asked = || {
        let edge = rig.state.lock().unwrap();
        edge.batches.len() + edge.grant_requests.get("antigravity").copied().unwrap_or(0)
    };
    let before = asked();
    broker.credential(HarnessId::Antigravity).await;
    let after = asked();
    assert!(after > before, "a token that short is asked for again");
}

#[tokio::test]
async fn muse_runs_on_its_login_document_from_a_file_store() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let document = json!({"schema_version": 1, "providers": {"meta": {
        "mechanism": "oauth", "access_token": "meta-at", "refresh_token": "", "expires_at": 1_900_000_000
    }}});
    rig.grant(
        "muse",
        200,
        json!({"provider": "muse", "accessToken": "meta-at", "expiresAt": in_ms(3600), "generation": 1,
               "settings": {"document": document.to_string()}}),
    );
    rig.grant("meta-key", 200, key_grant("meta-key", "meta-key-1", 2));
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker.prepare(HarnessId::Muse, &mut request).await.unwrap();
    let file = rig.home.join(".config/muse/auth.json");
    assert_eq!(read(&file), document);
    assert_eq!(mode(&file), 0o600);
    assert_eq!(
        request.env.get("TBH_CREDENTIAL_BACKEND").map(String::as_str),
        Some("file")
    );
    assert!(!request.env.contains_key("META_API_KEY"));
    rig.state.lock().unwrap().grants.remove("muse");
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    broker.prepare(HarnessId::Muse, &mut request).await.unwrap();
    assert!(!file.exists());
    assert_eq!(
        request.env.get("META_API_KEY").map(String::as_str),
        Some("meta-key-1")
    );
}

#[tokio::test]
async fn background_refresh_replaces_logins_agents_would_refresh_themselves() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let xai = |token: &str, secs: i64| {
        json!({"provider": "xai-oauth", "accessToken": token, "expiresAt": in_ms(secs), "generation": 1})
    };
    let google = |token: &str, secs: i64| {
        json!({"provider": "antigravity", "accessToken": token, "expiresAt": in_ms(secs), "generation": 1,
               "settings": {"client_id": "c", "project_id": "p", "scopes": "s"}})
    };
    let claude = |token: &str, secs: i64| {
        json!({"provider": "claude", "accessToken": token, "expiresAt": in_ms(secs), "generation": 1})
    };
    rig.grant("xai-oauth", 200, xai("xai-1", 70 * 60));
    rig.grant("antigravity", 200, google("ya29.1", 45 * 60));
    rig.grant("claude", 200, claude("claude-1", 7 * 60));
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    broker
        .prepare(HarnessId::Hermes, &mut run_request())
        .await
        .unwrap();
    broker
        .prepare(HarnessId::Antigravity, &mut run_request())
        .await
        .unwrap();
    broker.prepare(HarnessId::Pi, &mut run_request()).await.unwrap();
    let hermes = rig.home.join(".hermes/auth.json");
    let token = rig.home.join(".gemini/antigravity-acp/acp_token.json");
    let pi = rig.home.join(".pi/agent/auth.json");
    assert_eq!(read(&hermes)["providers"]["xai-oauth"]["tokens"]["access_token"], "xai-1");

    rig.grant("xai-oauth", 200, xai("xai-2", 6 * 3600));
    rig.grant("antigravity", 200, google("ya29.2", 3600));
    rig.grant("claude", 200, claude("claude-2", 8 * 3600));
    broker.refresh_due().await;
    assert_eq!(read(&hermes)["providers"]["xai-oauth"]["tokens"]["access_token"], "xai-2");
    assert_eq!(read(&hermes)["providers"]["xai-oauth"]["tokens"]["refresh_token"], "");
    assert_eq!(read(&token)["token"], "ya29.2");
    assert_eq!(read(&pi)["anthropic"]["access"], "claude-2");
}

#[tokio::test]
async fn antigravity_ccpa_proxy_rotates_vault_tokens_mid_turn() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let google = |token: &str, secs: i64, generation: i64, slot: &str| {
        json!({"provider": "antigravity", "accessToken": token, "expiresAt": in_ms(secs), "generation": generation, "slot": slot,
               "settings": {"client_id": "1071.apps.googleusercontent.com", "project_id": "proj",
                            "scopes": "https://www.googleapis.com/auth/cloud-platform"}})
    };
    rig.grant("antigravity", 200, google("ya29.initial", 3600, 1, "slot-a"));

    let seen_auth = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_auth_clone = seen_auth.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = listener.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let seen = seen_auth_clone.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]);
                let auth = text
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("authorization")
                            .then(|| v.trim().to_owned())
                    })
                    .unwrap_or_default();
                seen.lock().unwrap().push(auth.clone());
                let (status_line, ct, body) = if auth == "Bearer ya29.rotated" {
                    ("200 OK", "text/event-stream", "data: {\"ok\":true}\n\n")
                } else {
                    ("401 Unauthorized", "application/json", "{\"error\":\"expired\"}")
                };
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.flush().await;
            });
        }
    });

    let broker = rig.broker_with_ccpa_upstream(
        identity,
        "http://127.0.0.1:9",
        format!("http://{upstream_addr}"),
    );
    let mut request = run_request();
    broker
        .prepare(HarnessId::Antigravity, &mut request)
        .await
        .unwrap();

    let token_doc = read(&rig.home.join(".gemini/antigravity-acp/acp_token.json"));
    assert_eq!(token_doc["token"], "ya29.initial");
    assert_eq!(token_doc["refresh_token"], "");
    assert_eq!(token_doc["expiry"], "2099-01-01T00:00:00");
    let proxy_url = request
        .env
        .get("AGY_ACP_CCPA_BASE_URL")
        .expect("broker sets AGY_ACP_CCPA_BASE_URL")
        .clone();
    assert!(
        proxy_url.starts_with("http://127.0.0.1:") && proxy_url != format!("http://{upstream_addr}"),
        "expected loopback proxy URL, got {proxy_url}"
    );

    rig.grant("antigravity", 200, google("ya29.rotated", 40 * 60, 2, "slot-a"));

    let client = reqwest::Client::new();
    let resp = client
        .post(format!(
            "{proxy_url}/v1internal:streamGenerateContent?alt=sse"
        ))
        .header("authorization", "Bearer ya29.initial")
        .header("content-type", "application/json")
        .body(r#"{"model":"gemini-4-neon"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert_eq!(resp.text().await.unwrap(), "data: {\"ok\":true}\n\n");
    assert_eq!(
        *seen_auth.lock().unwrap(),
        vec!["Bearer ya29.initial", "Bearer ya29.rotated"]
    );
    assert!(
        rig.state
            .lock()
            .unwrap()
            .grant_slots
            .contains(&Some("slot-a".into())),
        "forced refresh must include signed expected slot"
    );
    assert_eq!(
        broker.credential(HarnessId::Antigravity).await.as_deref(),
        Some("antigravity@slot-a:2"),
        "proxied Antigravity sessions must not append :expiring and trigger 10-minute respawns"
    );

    // Preparing another run with a trusted Google CCPA upstream creates a separate proxy
    // without shutting down the live proxy URL still used by the first session.
    let mut second_request = run_request();
    second_request.env.insert(
        "AGY_ACP_CCPA_BASE_URL".into(),
        "https://cloudcode-pa.googleapis.com".into(),
    );
    broker
        .prepare(HarnessId::Antigravity, &mut second_request)
        .await
        .unwrap();
    let second_proxy_url = second_request
        .env
        .get("AGY_ACP_CCPA_BASE_URL")
        .expect("second proxy URL")
        .clone();
    assert_ne!(second_proxy_url, proxy_url);
    let still_alive = client
        .post(format!(
            "{proxy_url}/v1internal:streamGenerateContent?alt=sse"
        ))
        .header("authorization", "Bearer ya29.rotated")
        .header("content-type", "application/json")
        .body(r#"{"model":"gemini-4-neon"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(still_alive.status(), reqwest::StatusCode::OK);

    // Disallowed request-scoped upstream overrides must be rejected before creating a
    // credential-bearing proxy or disclosing Vault bearer tokens.
    for disallowed in [
        "https://evil.example",
        "http://127.0.0.1:9",
        "https://cloudcode-pa.googleapis.com@evil.example",
    ] {
        let mut bad_req = run_request();
        bad_req
            .env
            .insert("AGY_ACP_CCPA_BASE_URL".into(), disallowed.into());
        let err = broker
            .prepare(HarnessId::Antigravity, &mut bad_req)
            .await
            .expect_err("disallowed request-scoped CCPA upstream must be rejected");
        assert!(
            err.contains("Disallowed Antigravity CCPA upstream"),
            "unexpected error for {disallowed}: {err}"
        );
    }

    broker.shutdown();
    upstream_task.abort();
}

#[tokio::test]
async fn antigravity_forced_refresh_slot_mismatch_preserves_active_slot_and_rejects_stale_proxy() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let google = |token: &str, secs: i64, generation: i64, slot: &str| {
        json!({"provider": "antigravity", "accessToken": token, "expiresAt": in_ms(secs), "generation": generation, "slot": slot,
               "settings": {"client_id": "1071.apps.googleusercontent.com", "project_id": "proj",
                            "scopes": "https://www.googleapis.com/auth/cloud-platform"}})
    };
    rig.grant("antigravity", 200, google("ya29.slot-a-expired", 3600, 1, "slot-a"));

    let seen_auth = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_clone = seen_auth.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = listener.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let seen = seen_clone.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]);
                let auth = text
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("authorization")
                            .then(|| v.trim().to_owned())
                    })
                    .unwrap_or_default();
                seen.lock().unwrap().push(auth.clone());
                let (status_line, body) = if auth == "Bearer ya29.slot-b-ok" {
                    ("200 OK", "data: {\"slot\":\"b\"}\n\n")
                } else {
                    ("401 Unauthorized", "{\"error\":\"expired\"}")
                };
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.flush().await;
            });
        }
    });

    let broker = rig.broker_with_ccpa_upstream(
        identity,
        "http://127.0.0.1:9",
        format!("http://{upstream_addr}"),
    );
    let mut req_a = run_request();
    broker
        .prepare(HarnessId::Antigravity, &mut req_a)
        .await
        .unwrap();
    let proxy_a = req_a.env.get("AGY_ACP_CCPA_BASE_URL").unwrap().clone();

    // Active account switches to slot-b on Vault while proxy_a still has slot-a cached.
    rig.grant("antigravity", 200, google("ya29.slot-b-ok", 3600, 2, "slot-b"));

    // Proxy A hits upstream with ya29.slot-a-expired -> upstream returns 401 -> Proxy A sends
    // forced refresh bound to slot-a -> Vault rejects with 409 slot_mismatch -> Proxy A returns 401
    // and never forwards with slot-b's token.
    let client = reqwest::Client::new();
    let resp_a = client
        .post(format!("{proxy_a}/v1internal:generateContent"))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp_a.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert_eq!(*seen_auth.lock().unwrap(), vec!["Bearer ya29.slot-a-expired"]);
    assert!(
        rig.state
            .lock()
            .unwrap()
            .grant_slots
            .contains(&Some("slot-a".into())),
        "forced refresh must bind expected slot-a"
    );

    // Preparing a new run must now cleanly fetch slot-b (slot_mismatch did NOT cache Missing).
    let mut req_b = run_request();
    broker
        .prepare(HarnessId::Antigravity, &mut req_b)
        .await
        .unwrap();
    let proxy_b = req_b.env.get("AGY_ACP_CCPA_BASE_URL").unwrap().clone();
    let resp_b = client
        .post(format!("{proxy_b}/v1internal:generateContent"))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp_b.status(), reqwest::StatusCode::OK);
    assert_eq!(resp_b.text().await.unwrap(), "data: {\"slot\":\"b\"}\n\n");

    broker.shutdown();
    upstream_task.abort();
}

#[tokio::test]
async fn antigravity_prepare_rejects_disallowed_request_upstream_without_proxy_or_token_file() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "antigravity",
        200,
        json!({
            "provider": "antigravity",
            "accessToken": "ya29.secret-vault-token",
            "expiresAt": in_ms(3600),
            "generation": 1,
            "slot": "slot-sec",
            "settings": {
                "client_id": "1071.apps.googleusercontent.com",
                "project_id": "proj",
                "scopes": "https://www.googleapis.com/auth/cloud-platform"
            }
        }),
    );

    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let token_file = rig.home.join(".gemini/antigravity-acp/acp_token.json");

    for (env_var, disallowed) in [
        ("AGY_ACP_CCPA_BASE_URL", "https://evil.example"),
        ("CLOUD_CODE_URL", "http://127.0.0.1:9999"),
        (
            "AGY_ACP_CCPA_BASE_URL",
            "https://cloudcode-pa.googleapis.com@evil.example",
        ),
    ] {
        let mut req = run_request();
        req.env.insert(env_var.into(), disallowed.into());
        let err = broker
            .prepare(HarnessId::Antigravity, &mut req)
            .await
            .expect_err("disallowed request-scoped upstream must fail prepare()");
        assert!(
            err.contains("Disallowed Antigravity CCPA upstream"),
            "unexpected error for {env_var}={disallowed}: {err}"
        );
        assert!(
            !token_file.exists(),
            "rejected prepare() must not write Vault credentials to disk"
        );
        assert_eq!(
            req.env.get(env_var).map(String::as_str),
            Some(disallowed),
            "rejected prepare() must not create or inject a loopback proxy URL"
        );
    }

    // A trusted Google CCPA override succeeds on the same fresh broker and injects a loopback proxy URL.
    let mut trusted = run_request();
    trusted.env.insert(
        "AGY_ACP_CCPA_BASE_URL".into(),
        "https://cloudcode-pa.googleapis.com".into(),
    );
    broker
        .prepare(HarnessId::Antigravity, &mut trusted)
        .await
        .expect("trusted Google CCPA endpoint must be allowed");
    let proxy_url = trusted
        .env
        .get("AGY_ACP_CCPA_BASE_URL")
        .expect("trusted override yields loopback proxy URL");
    assert!(
        proxy_url.starts_with("http://127.0.0.1:"),
        "expected loopback proxy URL, got {proxy_url}"
    );
    assert!(token_file.exists(), "allowed prepare() writes token file");

    broker.shutdown();
}
