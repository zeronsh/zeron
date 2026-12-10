use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout};
use zeron_proto::AccessMode;
use zeron_rpc::{RpcClient, RpcSubscription, connect_ipc, direct, methods};

const CHAT: &str = "db970821-3480-450f-8761-851613a80f78";
const PROMPT: &str = "/stream 4";

struct Tls {
    cert: PathBuf,
    key: PathBuf,
    pem: String,
    sha256: [u8; 32],
}

impl Tls {
    fn new(dir: &Path) -> Self {
        let cert = dir.join("direct-cert.pem");
        let key = dir.join("direct-key.pem");
        let pair = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into(), "localhost".into()])
            .unwrap();
        let pem = pair.cert.pem();
        std::fs::write(&cert, &pem).unwrap();
        std::fs::write(&key, pair.signing_key.serialize_pem()).unwrap();
        let sha256 = Sha256::digest(pair.cert.der().as_ref()).into();
        Self {
            cert,
            key,
            pem,
            sha256,
        }
    }

    fn trust(&self) -> direct::Trust<'_> {
        direct::Trust::ConfirmedCertificate {
            pem: self.pem.as_bytes(),
            sha256: self.sha256,
        }
    }
}

struct Host {
    data: PathBuf,
    ipc: u16,
    wss: u16,
}

impl Host {
    fn new(root: &Path, name: &str) -> Self {
        let ipc = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let wss = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        Self {
            data: root.join(name),
            ipc: ipc.local_addr().unwrap().port(),
            wss: wss.local_addr().unwrap().port(),
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_zeron-engine"));
        command
            .env("ZERON_DATA_DIR", &self.data)
            .env("ZERON_IPC_PORT", self.ipc.to_string())
            .env("ZERON_EDGE_URL", "http://127.0.0.1:1")
            .env("ZERON_WORKOS_CLIENT_ID", "client_direct_test")
            .env("ZERON_HARNESS", "mock")
            .env("ZERON_AUTO_UPDATE", "0")
            .env("ZERON_DISABLE_NOTIFICATIONS", "1")
            .env_remove("ZERON_EDGE_TOKEN")
            .env_remove("ZERON_IPC_TOKEN")
            .env_remove("ZERON_IPC_TOKEN_FILE")
            .env_remove("ZERON_MOCK_QUESTION")
            .env_remove("ZERON_DIRECT_LISTEN")
            .env_remove("ZERON_DIRECT_TLS_CERT")
            .env_remove("ZERON_DIRECT_TLS_KEY")
            .kill_on_drop(true);
        command
    }

    async fn start(&self, tls: Option<&Tls>) -> (Child, RpcClient) {
        let mut command = self.command();
        command.arg("headless").stdout(Stdio::null());
        if let Some(tls) = tls {
            command
                .env("ZERON_DIRECT_LISTEN", format!("127.0.0.1:{}", self.wss))
                .env("ZERON_DIRECT_TLS_CERT", &tls.cert)
                .env("ZERON_DIRECT_TLS_KEY", &tls.key);
        }
        let mut child = command.spawn().expect("start headless Engine");
        let ipc = timeout(Duration::from_secs(10), async {
            loop {
                assert!(
                    child.try_wait().unwrap().is_none(),
                    "Headless Engine exited before IPC was ready"
                );
                if let Ok(ipc) = connect_ipc(self.ipc, Some(&self.data)).await {
                    break ipc;
                }
                sleep(Duration::from_millis(40)).await;
            }
        })
        .await
        .expect("Engine IPC readiness");
        (child, ipc)
    }

    async fn token_command(&self, action: &str) -> String {
        let output = self
            .command()
            .args(["direct-token", action])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "direct-token {action} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn endpoint(&self) -> String {
        format!("wss://127.0.0.1:{}", self.wss)
    }

    async fn stop(ipc: &RpcClient, child: &mut Child) {
        ipc.call(methods::STOP_ENGINE, json!({})).await.unwrap();
        let exit = timeout(Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(exit.success(), "Headless Engine failed to stop: {exit}");
    }
}

async fn next_matching(stream: &mut RpcSubscription, matches: impl Fn(&Value) -> bool) -> Value {
    timeout(Duration::from_secs(12), async {
        loop {
            let item = stream.recv().await.expect("remote subscription ended");
            if matches(&item) {
                return item;
            }
        }
    })
    .await
    .expect("expected subscription event")
}

async fn own_chat(client: &RpcClient, cwd: &Path, access: AccessMode) -> Value {
    std::fs::create_dir(cwd).unwrap();
    client.call(methods::MUTATE, json!({
        "op": "createChat", "chatId": CHAT, "cwd": cwd,
        "config": { "harness": "mock", "model": "mock-1", "sandbox": "workspace-write", "access": access },
    })).await.unwrap()["deviceId"].clone()
}

fn approval(frame: &Value) -> Option<&Value> {
    frame["upsert"]
        .as_array()?
        .iter()
        .flat_map(|item| item["entry"]["parts"].as_array().into_iter().flatten())
        .find(|part| {
            part["kind"] == "input" && part["questions"][0]["options"] == json!(["Yes", "No"])
        })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mobile_client_reads_the_host_and_sends_over_direct_rpc() {
    use zeron_client::events::NullListener;
    use zeron_client::session::SendRequest;
    use zeron_client::{Client, ClientConfig, Credentials, DirectHost};

    let dir = tempfile::tempdir().unwrap();
    let tls = Tls::new(dir.path());
    let host = Host::new(dir.path(), "mobile-host");
    let (mut child, ipc) = host.start(Some(&tls)).await;
    let access = host.token_command("issue").await;
    let host_connection = DirectHost::new(
        host.endpoint(), access.clone(), Some(tls.pem.clone()),
        Some(tls.sha256.iter().map(|byte| format!("{byte:02x}")).collect()),
    ).unwrap();
    host_connection.verify().await.unwrap();
    let direct = direct::connect(&host.endpoint(), &access, tls.trust()).await.unwrap();
    own_chat(&direct, &dir.path().join("work"), AccessMode::FullAccess).await;

    let client = Client::new(
        ClientConfig::new("", dir.path().join("mobile-data")),
        Credentials::Direct(host_connection), Arc::new(NullListener),
    ).unwrap();
    timeout(Duration::from_secs(12), async {
        while client.workspace().session(CHAT).is_none() {
            sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("mobile workspace did not arrive");

    let session = client.open_session(CHAT).unwrap();
    session.set_view_attached(true);
    let mut transcript = session.subscribe();
    session.send(SendRequest::text(PROMPT)).unwrap();
    timeout(Duration::from_secs(12), async {
        loop {
            let snapshot = transcript.borrow_and_update().clone();
            if snapshot.entries.iter().any(|entry| json!(entry.message.role) == "assistant")
                && !snapshot.streaming {
                break;
            }
            transcript.changed().await.unwrap();
        }
    }).await.expect("mobile transcript did not receive the completed reply");

    client.shutdown();
    Host::stop(&ipc, &mut child).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_agent_run_survives_client_disconnect_and_stays_on_its_host() {
    let dir = tempfile::tempdir().unwrap();
    let tls = Tls::new(dir.path());
    let a = Host::new(dir.path(), "engine-a");
    let (mut a_child, a_ipc) = a.start(Some(&tls)).await;
    let b = Host::new(dir.path(), "engine-b");
    let (mut b_child, b_ipc) = b.start(Some(&tls)).await;
    let a_token = a.token_command("issue").await;
    let b_token = b.token_command("issue").await;
    assert_eq!(a_token.len(), 64);
    assert!(a_token != b_token);
    let verifier_path = a.data.join("direct-token.sha256");
    let verifier = std::fs::read_to_string(&verifier_path).unwrap();
    assert!(verifier.trim().len() == 64 && verifier.trim() != a_token);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&verifier_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    assert!(matches!(
        direct::connect(&a.endpoint(), &b_token, tls.trust()).await,
        Err(direct::ConnectError::Unauthorized)
    ));
    let ipc_token = zeron_rpc::ipc_auth::read_token(&zeron_rpc::ipc_auth::token_path(&a.data))
        .unwrap()
        .unwrap();
    assert!(matches!(
        direct::connect(&a.endpoint(), &ipc_token, tls.trust()).await,
        Err(direct::ConnectError::Unauthorized)
    ));

    let a_client = direct::connect(&a.endpoint(), &a_token, tls.trust())
        .await
        .unwrap();
    let b_client = direct::connect(&format!("wss://localhost:{}", b.wss), &b_token, tls.trust())
        .await
        .unwrap();
    for method in [
        methods::STOP_ENGINE,
        direct::ISSUE_TOKEN,
        direct::REVOKE_TOKEN,
    ] {
        assert!(a_client.call(method, json!({})).await.is_err());
    }
    assert!(
        a_client
            .call(
                methods::MUTATE,
                json!({ "op": "createChat", "chatId": CHAT, "cloud": true })
            )
            .await
            .is_err()
    );

    let a_cwd = dir.path().join("workspace-a");
    let b_cwd = dir.path().join("workspace-b");
    let a_device = own_chat(&a_client, &a_cwd, AccessMode::FullAccess).await;
    let b_device = own_chat(&b_client, &b_cwd, AccessMode::Supervised).await;
    assert!(a_device.is_string() && b_device.is_string());
    assert_ne!(a_device, b_device);
    let mut a_chats = a_client
        .subscribe_checked(methods::WATCH_CHATS, json!({}))
        .await
        .unwrap();
    let chats = next_matching(&mut a_chats, |item| item[0]["id"] == CHAT).await;
    assert_eq!(chats[0]["cwd"], json!(a_cwd));
    assert_eq!(chats[0]["deviceId"], a_device);
    let mut transcript = a_client
        .subscribe_checked(methods::WATCH_DOC_MESSAGES, json!({ "chatId": CHAT }))
        .await
        .unwrap();
    let mut local_sessions = a_ipc
        .subscribe_checked(methods::WATCH_SESSIONS, json!({}))
        .await
        .unwrap();
    let queued = a_client
        .call(
            methods::QUEUE_MESSAGE,
            json!({ "chatId": CHAT, "text": PROMPT }),
        )
        .await
        .unwrap();
    assert!(queued["id"].is_string());
    next_matching(&mut local_sessions, |item| {
        item[0]["chatId"] == CHAT && item[0]["status"] == "working"
    })
    .await;
    next_matching(&mut transcript, |item| {
        item.to_string().contains("Section 1.")
    })
    .await;
    drop(a_chats);
    drop(transcript);
    drop(a_client);
    next_matching(&mut local_sessions, |item| {
        item[0]["lastTurnOutcome"]["status"] == "completed"
    })
    .await;

    let a_client = direct::connect(&a.endpoint(), &a_token, tls.trust())
        .await
        .unwrap();
    let mut transcript = a_client
        .subscribe_checked(methods::WATCH_DOC_MESSAGES, json!({ "chatId": CHAT }))
        .await
        .unwrap();
    let snapshot = next_matching(&mut transcript, |item| item["reset"].is_array()).await;
    let entries = snapshot["reset"].as_array().unwrap();
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry["role"] == "user")
            .count(),
        1
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry["role"] == "assistant" && entry.to_string().contains("Section 1."))
    );
    let mut b_transcript = b_client
        .subscribe_checked(methods::WATCH_DOC_MESSAGES, json!({ "chatId": CHAT }))
        .await
        .unwrap();
    assert_eq!(
        next_matching(&mut b_transcript, |item| item["reset"].is_array()).await["reset"],
        json!([])
    );
    b_client
        .call(
            methods::QUEUE_MESSAGE,
            json!({ "chatId": CHAT, "text": "Check the tests" }),
        )
        .await
        .unwrap();
    let ask = next_matching(&mut b_transcript, |frame| approval(frame).is_some()).await;
    let part = approval(&ask).unwrap();
    b_client
        .call(
            methods::QUEUE_COMMAND,
            json!({ "chatId": CHAT, "command": {
                "kind": "respondInput", "requestId": part["requestId"],
                "answers": [{ "questionId": part["questions"][0]["id"], "labels": ["No"] }]
            }}),
        )
        .await
        .unwrap();
    next_matching(&mut b_transcript, |item| {
        item.to_string().contains("Understood, I won't run it.")
    })
    .await;

    let rotated = a.token_command("issue").await;
    timeout(Duration::from_secs(5), a_client.closed())
        .await
        .expect("old connection closed after rotation");
    assert!(matches!(
        direct::connect(&a.endpoint(), &a_token, tls.trust()).await,
        Err(direct::ConnectError::Unauthorized)
    ));
    Host::stop(&a_ipc, &mut a_child).await;
    let (mut a_child, a_ipc) = a.start(Some(&tls)).await;
    let rotated_client = direct::connect(&a.endpoint(), &rotated, tls.trust())
        .await
        .unwrap();
    a.token_command("revoke").await;
    assert!(
        rotated_client
            .call(methods::ENGINE_INFO, json!({}))
            .await
            .is_err()
    );
    timeout(Duration::from_secs(5), rotated_client.closed())
        .await
        .expect("revoked connection closed");
    assert!(!verifier_path.exists());
    assert!(matches!(
        direct::connect(&a.endpoint(), &rotated, tls.trust()).await,
        Err(direct::ConnectError::Unauthorized)
    ));
    Host::stop(&a_ipc, &mut a_child).await;
    Host::stop(&b_ipc, &mut b_child).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_full_remote_workspace_terminal_files_git_and_attachments() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as B64;

    let dir = tempfile::tempdir().unwrap();
    let tls = Tls::new(dir.path());
    let host_a = Host::new(dir.path(), "full-a");
    let host_b = Host::new(dir.path(), "full-b");
    let (mut a_child, a_ipc) = host_a.start(Some(&tls)).await;
    let (mut b_child, b_ipc) = host_b.start(Some(&tls)).await;
    let a_token = host_a.token_command("issue").await;
    let b_token = host_b.token_command("issue").await;

    let a_client = direct::connect(&host_a.endpoint(), &a_token, tls.trust())
        .await
        .unwrap();
    let b_client = direct::connect(&host_b.endpoint(), &b_token, tls.trust())
        .await
        .unwrap();

    // Prepare a real Git repository on Host A's filesystem.
    let repo = dir.path().join("remote-repo-a");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("hello.txt"), "initial line\n").unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Zeron Test"],
        &["add", "hello.txt"],
        &["commit", "-q", "-m", "initial"],
    ] {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }

    let a_info = a_client.call(methods::ENGINE_INFO, json!({})).await.unwrap();
    let b_info = b_client.call(methods::ENGINE_INFO, json!({})).await.unwrap();
    let a_dev = a_info["deviceId"].as_str().unwrap().to_owned();
    let b_dev = b_info["deviceId"].as_str().unwrap().to_owned();
    assert_ne!(a_dev, b_dev);

    // Foreign targetDeviceId and privileged daemon/token/update/plugin-write methods must be refused.
    assert!(
        a_client
            .call(methods::LIST_BRANCHES, json!({ "repoPath": repo, "targetDeviceId": b_dev }))
            .await
            .is_err()
    );
    for forbidden in [
        methods::STOP_ENGINE,
        zeron_rpc::direct::ISSUE_TOKEN,
        zeron_rpc::direct::REVOKE_TOKEN,
        methods::APPLY_UPDATE,
        methods::UPDATE_STATUS,
        methods::INSTALL_PLUGIN,
    ] {
        assert!(
            a_client.call(forbidden, json!({})).await.is_err(),
            "{forbidden} must be refused over direct WSS"
        );
    }

    // Create a Space and Chat on Host A over WSS.
    let space_id = "space-direct-a";
    let chat_id = "chat-direct-full-1";
    a_client
        .call(
            methods::MUTATE,
            json!({
                "op": "createSpace",
                "spaceId": space_id,
                "deviceId": a_dev,
                "path": repo,
                "name": "Remote Repo A",
                "gitDetected": true,
            }),
        )
        .await
        .unwrap();
    a_client
        .call(
            methods::MUTATE,
            json!({
                "op": "createChat",
                "chatId": chat_id,
                "spaceId": space_id,
                "cwd": repo,
                "config": { "harness": "mock", "model": "mock-1", "sandbox": "workspace-write", "access": AccessMode::FullAccess },
            }),
        )
        .await
        .unwrap();

    // Remote file list, write, and read on Host A (passing own targetDeviceId also works).
    let listing = a_client
        .call(
            methods::LIST_WORKSPACE_DIRECTORY,
            json!({ "chatId": chat_id, "targetDeviceId": a_dev }),
        )
        .await
        .unwrap();
    assert!(listing.to_string().contains("hello.txt"), "listing: {listing}");

    let initial = a_client
        .call(
            methods::READ_WORKSPACE_FILE,
            json!({ "chatId": chat_id, "path": "hello.txt" }),
        )
        .await
        .unwrap();
    let checkout_id = initial["checkoutId"].as_str().unwrap().to_owned();
    let content_hash = initial["contentHash"].as_str().unwrap().to_owned();

    a_client
        .call(
            methods::WRITE_WORKSPACE_FILE,
            json!({
                "expectedCheckoutId": checkout_id,
                "chatId": chat_id,
                "path": "hello.txt",
                "text": "updated over direct wss\n",
                "expectedContentHash": content_hash,
                "encoding": "utf8",
                "lineEnding": "lf",
            }),
        )
        .await
        .unwrap();
    let read = a_client
        .call(
            methods::READ_WORKSPACE_FILE,
            json!({ "chatId": chat_id, "path": "hello.txt" }),
        )
        .await
        .unwrap();
    assert!(read.to_string().contains("updated over direct wss"), "read: {read}");
    assert_eq!(
        std::fs::read_to_string(repo.join("hello.txt")).unwrap(),
        "updated over direct wss\n"
    );

    // Remote Git branch listing and working-tree diff on Host A.
    let branches = a_client
        .call(methods::LIST_BRANCHES, json!({ "repoPath": repo }))
        .await
        .unwrap();
    assert!(branches.to_string().contains("main"), "branches: {branches}");

    let diff = a_client
        .call(methods::GET_CHECKOUT_DIFF, json!({ "cwd": repo }))
        .await
        .unwrap();
    assert!(diff.to_string().contains("hello.txt"), "diff: {diff}");

    // Remote terminal open, subscribe, resize, write, read output, and close over WSS.
    let opened = a_client
        .call(
            methods::OPEN_TERMINAL,
            json!({ "chatId": chat_id, "cwd": repo, "cols": 80, "rows": 24 }),
        )
        .await
        .unwrap();
    let term_id = opened["id"].as_str().unwrap().to_owned();
    let mut term_stream = a_client
        .subscribe_checked(
            methods::SUBSCRIBE_TERMINAL,
            json!({ "terminalId": term_id, "hostReplies": false }),
        )
        .await
        .unwrap();
    a_client
        .call(
            methods::RESIZE_TERMINAL,
            json!({ "terminalId": term_id, "cols": 100, "rows": 30 }),
        )
        .await
        .unwrap();
    a_client
        .call(
            methods::WRITE_TERMINAL,
            json!({
                "terminalId": term_id,
                "data": B64.encode(b"printf 'DIRECT_TERM_READY\\n'\n"),
            }),
        )
        .await
        .unwrap();
    let mut collected = String::new();
    timeout(Duration::from_secs(12), async {
        while !collected.contains("DIRECT_TERM_READY") {
            let item = term_stream.recv().await.expect("terminal stream closed");
            if item["type"] == "data"
                && let Some(data) = item["data"].as_str()
                && let Ok(bytes) = B64.decode(data)
            {
                collected.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
    })
    .await
    .expect("remote terminal output did not arrive");
    a_client
        .call(methods::CLOSE_TERMINAL, json!({ "terminalId": term_id }))
        .await
        .unwrap();

    // Remote attachment upload + commit + readback over WSS, and verify Host B doesn't see it.
    let payload = b"direct-attachment-bytes-phase3-0123456789";
    let upload_id = "upload-direct-phase3";
    a_client
        .call(
            methods::UPLOAD_CHUNK,
            json!({
                "uploadId": upload_id,
                "seq": 0,
                "data": B64.encode(payload),
            }),
        )
        .await
        .unwrap();
    let committed = a_client
        .call(
            methods::UPLOAD_COMMIT,
            json!({
                "uploadId": upload_id,
                "fileName": "sample.txt",
            }),
        )
        .await
        .unwrap();
    let att_path = committed["path"].as_str().unwrap().to_owned();
    let fetched = a_client
        .call(
            methods::READ_ATTACHMENT_CHUNK,
            json!({ "path": att_path, "offset": 0 }),
        )
        .await
        .unwrap();
    let decoded = B64.decode(fetched["data"].as_str().unwrap()).unwrap();
    assert_eq!(decoded, payload);
    assert!(
        b_client
            .call(
                methods::READ_ATTACHMENT_CHUNK,
                json!({ "path": att_path, "offset": 0 }),
            )
            .await
            .is_err(),
        "Host B must never serve Host A's attachments"
    );

    Host::stop(&a_ipc, &mut a_child).await;
    Host::stop(&b_ipc, &mut b_child).await;
}

#[tokio::test]
async fn direct_listener_requires_explicit_valid_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path(), "default-engine");
    let rejected = host
        .command()
        .arg("headless")
        .env("ZERON_DIRECT_LISTEN", format!("127.0.0.1:{}", host.wss))
        .output()
        .await
        .unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("ZERON_DIRECT_TLS_CERT"));

    let (mut child, ipc) = host.start(None).await;
    assert!(
        tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, host.wss))
            .await
            .is_err()
    );
    assert!(ipc.call(direct::ISSUE_TOKEN, json!({})).await.is_err());
    assert!(ipc.call(methods::ENGINE_READY, json!({})).await.is_ok());
    Host::stop(&ipc, &mut child).await;
}
