mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use loro::{ExportMode, LoroDoc};
use support::mock_edge::MockEdge;
use zeron_client::events::NullListener;
use zeron_client::{
    ChatIndicator, Client, ClientConfig, ConnectivityState, Credentials, MessageRole, SendOutcome,
    SendRequest,
};
use zeron_doc::{
    MessagePart, RegistryDoc, SessionCommandPayload, SessionCommandStatus, SessionDoc,
    SessionMessageEntry,
};
use zeron_proto::{Chat, ChatConfig, Device, HarnessId, SandboxLevel, Space};
use zeron_sync::RegistryClient;

const HOST: &str = "dev-mac";
const CHAT: &str = "chat-live";
const SPACE: &str = "space-live";

fn wait_for(what: &str, timeout: Duration, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < timeout, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn host_rows(now: chrono::DateTime<Utc>) -> (Device, Space, Chat) {
    let device = Device {
        id: HOST.into(),
        name: "MacBook Pro".into(),
        platform: "macos".into(),
        last_seen_at: Some(now),
        created_at: Some(now),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        cursor_sdk_version: None,
        capabilities: zeron_client::rpc::capability::ALL_QUEUE
            .iter()
            .map(|c| (*c).to_owned())
            .collect(),
    };
    let space = Space {
        id: SPACE.into(),
        device_id: HOST.into(),
        path: "/Users/dev/live".into(),
        name: Some("Live".into()),
        git_detected: true,
        git_checked_at: None,
        checkout_id: None,
        repository_id: None,
        github_repo: None,
        icon: None,
        created_at: now,
    };
    let chat = Chat {
        id: CHAT.into(),
        device_id: HOST.into(),
        title: Some("Live chat".into()),
        archived: false,
        cwd: Some("/Users/dev/live".into()),
        branch: Some("main".into()),
        checkout_id: None,
        source_context: Some(zeron_proto::ConversationSourceContext {
            checkout_id: "co-live".into(),
            repo_root: "/Users/dev/live".into(),
            cwd: "/Users/dev/live".into(),
            branch: "feature/live".into(),
            head_sha: None,
            observed_at: now,
        }),
        config: Some(ChatConfig {
            harness: HarnessId::ClaudeCode,
            model: Some("claude-opus-5".into()),
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
            access: Default::default(),
            plan: false,
        }),
        last_message_preview: None,
        last_message_at: Some(now),
        created_at: now,
        harness_session_id: None,
        harness_session_cwd: None,
        harness_session_harness: None,
        space_id: Some(SPACE.into()),
        last_seen_at: Some(now),
        room_gen: Some(2),
        parent_chat_id: None,
        child_kind: None,
        sleep: None,
    };
    (device, space, chat)
}

struct HostRegistry {
    doc: Arc<Mutex<RegistryDoc>>,
    client: RegistryClient,
}

impl HostRegistry {
    async fn start(edge: &MockEdge) -> Self {
        let doc = Arc::new(Mutex::new(RegistryDoc::new(HOST)));
        {
            let (device, space, chat) = host_rows(Utc::now());
            let mut doc = doc.lock().unwrap();
            doc.upsert_device(&device).unwrap();
            doc.upsert_space(&space).unwrap();
            doc.upsert_chat(&chat).unwrap();
        }
        let client = RegistryClient::connect(&edge.registry.url(), doc.clone(), HOST)
            .await
            .unwrap();
        client.nudge();
        client.set_presence(zeron_client_now());
        Self { doc, client }
    }
}

fn zeron_client_now() -> i64 {
    Utc::now().timestamp_millis()
}

fn phone(edge: &MockEdge, dir: &std::path::Path) -> Client {
    let mut config = ClientConfig::new(edge.edge_url(), dir);
    config.device_id = "ios-live".into();
    config.device_name = "Live iPhone".into();
    Client::new(
        config,
        Credentials::Dev {
            user_id: "user-1".into(),
            org_id: "org-1".into(),
        },
        Arc::new(NullListener),
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registry_mirrors_writes_both_ways_and_persists() {
    let edge = MockEdge::start().await;
    let host = HostRegistry::start(&edge).await;
    let dir = tempfile::tempdir().unwrap();
    let client = phone(&edge, dir.path());

    tokio::task::spawn_blocking({
        let client = client.clone();
        move || {
            wait_for("registry sync", Duration::from_secs(10), || {
                let ws = client.workspace();
                ws.synced && ws.pins_ready && ws.session(CHAT).is_some()
            })
        }
    })
    .await
    .unwrap();
    let ws = client.workspace();
    let row = ws.session(CHAT).unwrap();
    assert_eq!(row.project.as_ref().unwrap().name, "Live");
    assert_eq!(row.room_gen, 2);
    assert_eq!(ws.front.recent[0].id, CHAT);
    assert!(ws.device(HOST).unwrap().is_execution_host);
    tokio::task::spawn_blocking({
        let client = client.clone();
        move || {
            wait_for("host online", Duration::from_secs(10), || {
                client.workspace().device(HOST).is_some_and(|d| d.online)
            })
        }
    })
    .await
    .unwrap();
    assert_eq!(client.connectivity().state, ConnectivityState::Connected);

    client.pin_session(CHAT).unwrap();
    client.rename_session(CHAT, "Renamed on phone").unwrap();
    let doc = host.doc.clone();
    tokio::task::spawn_blocking(move || {
        wait_for(
            "host sees the phone's writes",
            Duration::from_secs(10),
            || {
                let doc = doc.lock().unwrap();
                doc.chat(CHAT).unwrap().and_then(|c| c.title).as_deref() == Some("Renamed on phone")
                    && doc
                        .sidebar_preferences()
                        .is_some_and(|p| p.pinned_session_ids == vec![CHAT.to_owned()])
            },
        )
    })
    .await
    .unwrap();

    {
        let mut doc = host.doc.lock().unwrap();
        doc.set_chat_archived(CHAT, true).unwrap();
    }
    host.client.nudge();
    tokio::task::spawn_blocking({
        let client = client.clone();
        move || {
            wait_for(
                "phone sees the host's archive",
                Duration::from_secs(10),
                || client.workspace().archived.iter().any(|r| r.id == CHAT),
            )
        }
    })
    .await
    .unwrap();

    client.on_background();
    client.shutdown();
    drop(client);
    let mut config = ClientConfig::new("http://127.0.0.1:9", dir.path());
    config.device_id = "ios-live".into();
    let offline = Client::new(
        config,
        Credentials::Dev {
            user_id: "user-1".into(),
            org_id: "org-1".into(),
        },
        Arc::new(NullListener),
    )
    .unwrap();
    let ws = offline.workspace();
    let row = ws.session(CHAT).expect("restored from disk");
    assert!(row.archived && row.title == "Renamed on phone");
    assert!(ws.pins_ready, "sidebar prefs persisted");
    offline.shutdown();
}

fn host_answers(edge: &MockEdge, host_doc: &LoroDoc) -> Option<String> {
    for row in edge.rows(CHAT) {
        let _ = host_doc.import(&row.bytes);
    }
    let session = SessionDoc::from_doc(host_doc.clone());
    let commands = session.read_commands().ok()?;
    let (command_id, message_id, prompt) = commands.iter().find_map(|c| match &c.payload {
        SessionCommandPayload::Run {
            request,
            message_id,
        } if c.status == SessionCommandStatus::Pending => {
            Some((c.id.clone(), message_id.clone(), request.prompt.clone()))
        }
        _ => None,
    })?;
    let before = host_doc.oplog_vv();
    session
        .set_command_status(&command_id, SessionCommandStatus::Applied, None)
        .unwrap();
    let now = zeron_client_now();
    let entry = |id: &str, role, device: &str, text: &str| SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: "t0".into(),
            text: text.into(),
        }],
        created_at: now,
        device_id: device.into(),
        status: Some(zeron_doc::MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    };
    session
        .push_message(&entry(&message_id, MessageRole::User, "ios-live", &prompt))
        .unwrap();
    session
        .push_message(&entry(
            "reply-1",
            MessageRole::Assistant,
            HOST,
            "Hello from the host.",
        ))
        .unwrap();
    host_doc.commit();
    let update = host_doc.export(ExportMode::updates(&before)).unwrap();
    edge.inject(CHAT, HOST, update);
    Some(message_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_send_round_trips_through_the_chat_room() {
    let edge = MockEdge::start().await;
    let _host = HostRegistry::start(&edge).await;
    let dir = tempfile::tempdir().unwrap();
    let client = phone(&edge, dir.path());
    tokio::task::spawn_blocking({
        let client = client.clone();
        move || {
            wait_for("chat row", Duration::from_secs(10), || {
                client.workspace().device(HOST).is_some_and(|d| d.online)
                    && client.workspace().session(CHAT).is_some()
            })
        }
    })
    .await
    .unwrap();

    let session = client.open_session(CHAT).unwrap();
    session.set_view_attached(true);
    tokio::task::spawn_blocking({
        let session = session.clone();
        move || {
            wait_for("hydrated from the room", Duration::from_secs(10), || {
                session.snapshot().hydrated
            })
        }
    })
    .await
    .unwrap();

    let SendOutcome::Started { message_id } = session.send(SendRequest::text("hi host")).unwrap()
    else {
        panic!("idle chat starts a turn");
    };
    assert_eq!(session.snapshot().pending.len(), 1);
    assert!(
        !session.snapshot().working,
        "sending is not confirmed host activity"
    );
    assert_eq!(
        session.composer().send_state,
        Some(zeron_client::SendState::Sending)
    );
    assert_ne!(
        client.workspace().session(CHAT).unwrap().indicator,
        ChatIndicator::Working
    );

    let host_doc = LoroDoc::new();
    let start = Instant::now();
    let answered = loop {
        if let Some(id) = host_answers(&edge, &host_doc) {
            break id;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "command never reached the room"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(answered, message_id);

    tokio::task::spawn_blocking({
        let session = session.clone();
        let message_id = message_id.clone();
        move || {
            wait_for("echo adopted + reply", Duration::from_secs(10), || {
                let snap = session.snapshot();
                snap.pending.is_empty()
                    && snap.entry(&message_id).is_some_and(|e| e.echo.is_none())
                    && snap.entry("reply-1").is_some()
            })
        }
    })
    .await
    .unwrap();
    assert_eq!(session.composer().send_state, None);
    let composer = session.composer();
    assert!(composer.room.connected);
    assert_eq!(composer.live.indicator, ChatIndicator::Idle);

    client.on_background();
    client.shutdown();
    drop(session);
    drop(client);
    let mut config = ClientConfig::new("http://127.0.0.1:9", dir.path());
    config.device_id = "ios-live".into();
    let offline = Client::new(
        config,
        Credentials::Dev {
            user_id: "user-1".into(),
            org_id: "org-1".into(),
        },
        Arc::new(NullListener),
    )
    .unwrap();
    let reopened = offline.open_session(CHAT).unwrap();
    let snap = reopened.snapshot();
    assert!(snap.hydrated);
    assert!(
        snap.entry("reply-1").is_some(),
        "transcript restored from disk"
    );
    assert!(snap.entry(&message_id).is_some_and(|e| e.echo.is_none()));
    offline.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sends_survive_a_room_outage_and_deliver_on_rejoin() {
    let edge = MockEdge::start().await;
    let _host = HostRegistry::start(&edge).await;
    edge.refuse_chat_joins(true);
    let dir = tempfile::tempdir().unwrap();
    let client = phone(&edge, dir.path());
    tokio::task::spawn_blocking({
        let client = client.clone();
        move || {
            wait_for("chat row", Duration::from_secs(10), || {
                client.workspace().session(CHAT).is_some()
            })
        }
    })
    .await
    .unwrap();
    let session = client.open_session(CHAT).unwrap();
    session
        .send(SendRequest::text("while the room is down"))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(edge.rows(CHAT).is_empty(), "room refused");
    assert_eq!(session.snapshot().pending.len(), 1, "durable echo stays");
    let store = zeron_sync::DocsStore::open(dir.path()).unwrap();
    assert!(
        store
            .sync_job_version(CHAT, "viewer-delivery")
            .unwrap()
            .is_some(),
        "an early successful wake cannot retire unpushed rows"
    );
    assert_eq!(edge.last_nudge_row_count(CHAT), Some(0));

    edge.refuse_chat_joins(false);
    let start = Instant::now();
    while edge.rows(CHAT).is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "outbox never delivered"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let start = Instant::now();
    while store
        .sync_job_version(CHAT, "viewer-delivery")
        .unwrap()
        .is_some()
    {
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        edge.last_nudge_row_count(CHAT).unwrap() > 0,
        "the final host wake follows command publication"
    );
    let host_doc = LoroDoc::new();
    let start = Instant::now();
    while host_answers(&edge, &host_doc).is_none() {
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::task::spawn_blocking({
        let session = session.clone();
        move || {
            wait_for("adopted after rejoin", Duration::from_secs(10), || {
                session.snapshot().pending.is_empty()
            })
        }
    })
    .await
    .unwrap();
    client.shutdown();
}

fn b64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            A[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            A[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn unb64(input: &str) -> Vec<u8> {
    let value = |c: u8| -> u32 {
        match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' => 62,
            _ => 63,
        }
    };
    let (mut out, mut buf, mut bits) = (Vec::new(), 0u32, 0u32);
    for &c in input.as_bytes() {
        if c == b'=' {
            break;
        }
        buf = (buf << 6) | value(c);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    out
}

#[derive(Default)]
struct HostService {
    chunks: Mutex<std::collections::BTreeMap<(String, u64), String>>,
    committed: Mutex<Vec<(String, String, Vec<u8>)>>,
    spaces: Mutex<Vec<String>>,
    /// Every file RPC this host answered: method and params, in order.
    file_calls: Mutex<Vec<(String, serde_json::Value)>>,
    /// `ReadHostFileChunk` calls on `/Users/dev/live/changing.bin`.
    changing_calls: std::sync::atomic::AtomicUsize,
}

/// The bytes `ReadHostFileChunk` serves for the live host's pictures: two
/// chunks long.
fn host_picture() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend((0..zeron_proto::HOST_FILE_CHUNK_BYTES as u32 + 1_000).map(|i| (i * 13 % 251) as u8));
    bytes
}

const HOST_IMAGE: &str = "/Users/dev/.zeron/uploads/host.png";

fn host_image() -> Vec<u8> {
    (0..100_000u32).map(|i| (i * 7 % 251) as u8).collect()
}

#[async_trait::async_trait]
impl zeron_rpc::RpcService for HostService {
    async fn handle(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<zeron_rpc::RpcReply, zeron_rpc::RpcError> {
        use serde_json::json;
        use zeron_rpc::{RpcReply, methods as m};
        let value = match method {
            m::LIST_HARNESSES => json!([
                {"id": "claude-code", "name": "Claude Code", "supportsSteering": true,
                 "steeringMode": "step-boundary", "reasoningLevels": ["high"], "installed": true,
                 "canInstall": false, "enabled": true},
                {"id": "mock", "name": "Mock", "supportsSteering": false,
                 "steeringMode": "turn-boundary", "reasoningLevels": [], "installed": true, "canInstall": false},
            ]),
            m::LIST_MODELS => json!([
                {"id": "claude-opus-5", "label": "claude-opus-5", "reasoningLevels": ["high"], "options": []},
                {"id": "claude-opus-5[1m]", "label": "Opus 5 (1M)", "reasoningLevels": ["high"], "options": []},
            ]),
            m::LIST_REFS => {
                json!([{ "name": "main", "current": true }, { "name": "feature/live", "current": false, "worktreePath": "/wt/live" }])
            }
            m::LIST_FOLDERS => {
                json!({ "path": params["path"].as_str().unwrap_or("/Users/dev"), "entries": [{ "name": "live", "isDir": true, "isRepo": true }], "truncated": false })
            }
            m::UPLOAD_CHUNK => {
                let id = params["uploadId"].as_str().unwrap_or_default().to_owned();
                let seq = params["seq"].as_u64().unwrap_or(0);
                let data = params["data"].as_str().unwrap_or_default().to_owned();
                self.chunks.lock().unwrap().insert((id, seq), data);
                json!({ "ok": true })
            }
            m::UPLOAD_COMMIT => {
                let id = params["uploadId"].as_str().unwrap_or_default().to_owned();
                let name = params["fileName"].as_str().unwrap_or_default().to_owned();
                let data: String = self
                    .chunks
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|((u, _), _)| *u == id)
                    .map(|(_, d)| d.clone())
                    .collect();
                self.committed
                    .lock()
                    .unwrap()
                    .push((id.clone(), name.clone(), unb64(&data)));
                json!({ "path": format!("/Users/dev/.zeron/uploads/{}-{name}", &id[..8]) })
            }
            m::READ_ATTACHMENT_CHUNK => {
                let offset = params["offset"].as_u64().unwrap_or(0) as usize;
                let bytes = host_image();
                let end = (offset + 45_000).min(bytes.len());
                json!({ "name": "host.png", "mimeType": "image/png", "data": b64(&bytes[offset..end]),
                        "nextOffset": end, "done": end == bytes.len() })
            }
            m::MUTATE => {
                self.spaces
                    .lock()
                    .unwrap()
                    .push(params["spaceId"].as_str().unwrap_or_default().to_owned());
                json!({ "ok": true })
            }
            m::WATCH_CHECKOUT_CHANGE_REQUEST => {
                let item = json!({
                    "checkoutId": "co-live", "deviceId": HOST, "cwd": params["cwd"], "branch": "feature/live",
                    "changeRequest": { "provider": "github", "number": 7, "title": "Live PR",
                        "url": "https://github.com/x/y/pull/7", "state": "open",
                        "baseRef": "main", "headRef": "feature/live" },
                    "updatedAt": Utc::now(),
                });
                let stream = futures::StreamExt::chain(
                    futures::stream::once(async move { item }),
                    futures::stream::pending(),
                );
                return Ok(RpcReply::Stream(Box::pin(stream)));
            }
            // A host with the file RPCs but not GetPathsMetadata (shapes: crates/proto
            // entities.rs, refusals: crates/engine workspace_files.rs / host_paths.rs).
            m::READ_WORKSPACE_FILE | m::READ_HOST_FILE => {
                use zeron_rpc::{RpcError, capability_errors as codes};
                self.file_calls.lock().unwrap().push((method.to_owned(), params.clone()));
                let path = params["path"].as_str().unwrap_or_default();
                let text = |text: &str| {
                    json!({ "checkoutId": "", "path": path, "text": text, "size": text.len(),
                        "encoding": "utf8", "lineEnding": "lf", "truncated": false,
                        "readOnlyReason": (method == m::READ_HOST_FILE).then_some("outsideWorkspace") })
                };
                match (method, path) {
                    (m::READ_WORKSPACE_FILE, "src/main.rs") => text("fn main() {}\n"),
                    (m::READ_WORKSPACE_FILE, "big.bin") => json!({
                        "checkoutId": "", "path": path, "size": 20_000_000, "encoding": "unsupported",
                        "readOnlyReason": "tooLarge", "truncated": true }),
                    (m::READ_WORKSPACE_FILE, "src") => json!({
                        "checkoutId": "", "path": path, "size": 0, "encoding": "unsupported",
                        "readOnlyReason": "notRegularFile", "truncated": false }),
                    (m::READ_WORKSPACE_FILE, "link.md") => json!({
                        "checkoutId": "", "path": path, "size": 0, "encoding": "unsupported",
                        "readOnlyReason": "symlink", "truncated": false }),
                    (m::READ_WORKSPACE_FILE, "linked/x.md") => {
                        return Err(RpcError::Failed("path traverses a symlink".into()));
                    }
                    (m::READ_WORKSPACE_FILE, _) => return Err(RpcError::Failed("file not found".into())),
                    (_, "/Users/dev/live/link.md" | "/Users/dev/live/linked/x.md") => text("target\n"),
                    (_, "/etc/hosts") => text("127.0.0.1 localhost\n"),
                    (_, "/huge") => return Err(RpcError::Capability(codes::HOST_FILE_TOO_LARGE.into())),
                    (_, "/secret") => return Err(RpcError::Capability(codes::HOST_FILE_BLOCKED.into())),
                    (_, "//share/x") => return Err(RpcError::Capability(codes::HOST_FILE_NETWORK_PATH.into())),
                    (_, _) => return Err(RpcError::Capability(codes::HOST_FILE_NOT_FOUND.into())),
                }
            }
            // A host with the bytes call (shapes: crates/proto entities.rs).
            m::READ_HOST_FILE_CHUNK => {
                use zeron_rpc::{RpcError, capability_errors as codes};
                self.file_calls.lock().unwrap().push((method.to_owned(), params.clone()));
                let path = params["path"].as_str().unwrap_or_default();
                let offset = params["offset"].as_u64().unwrap_or(0) as usize;
                let changing = path == "/Users/dev/live/changing.bin";
                let bytes = match path {
                    "/Users/dev/live/src/pic.png" | "/Users/dev/live/changing.bin" => host_picture(),
                    "/etc/hosts" => b"127.0.0.1 localhost\n".to_vec(),
                    "/huge" => return Err(RpcError::Capability(codes::HOST_FILE_TOO_LARGE.into())),
                    "/secret" => return Err(RpcError::Capability(codes::HOST_FILE_BLOCKED.into())),
                    "//share/x" => return Err(RpcError::Capability(codes::HOST_FILE_NETWORK_PATH.into())),
                    "/Users/dev/live/src" => {
                        return Err(RpcError::Capability(codes::HOST_FILE_NOT_A_FILE.into()));
                    }
                    "/old" => return Err(RpcError::UnknownMethod(method.to_owned())),
                    _ => return Err(RpcError::Capability(codes::HOST_FILE_NOT_FOUND.into())),
                };
                // The first read of `changing.bin` changes under the reader.
                let revision = if changing {
                    let call = self.changing_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if call < 2 { format!("r{call}") } else { "stable".into() }
                } else {
                    "r".into()
                };
                let start = offset.min(bytes.len());
                let end = (start + zeron_proto::HOST_FILE_CHUNK_BYTES).min(bytes.len());
                let name = path.rsplit('/').next().unwrap_or_default();
                json!({ "name": name, "mimeType": if name.ends_with(".png") { "image/png" } else { "text/plain" },
                        "data": b64(&bytes[start..end]), "size": bytes.len(), "revision": revision,
                        "nextOffset": end, "done": end == bytes.len() })
            }
            other => return Err(zeron_rpc::RpcError::UnknownMethod(other.to_owned())),
        };
        Ok(RpcReply::Value(value))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_rpcs_ride_the_device_relay() {
    let edge = MockEdge::start().await;
    let _host = HostRegistry::start(&edge).await;
    let service = Arc::new(HostService::default());
    let _relay = zeron_rpc::HostRelay::spawn(
        zeron_rpc::HostRelayConfig::new(
            edge.edge_url(),
            HOST,
            Arc::new(zeron_rpc::StaticToken("t".into())),
        ),
        service.clone(),
        Arc::new(|_| true),
    );
    let dir = tempfile::tempdir().unwrap();
    let client = phone(&edge, dir.path());
    let start = Instant::now();
    while !(edge.relay_host_connected(HOST)
        && client.workspace().device(HOST).is_some_and(|d| d.online))
    {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "host never reachable"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let harnesses = zeron_client::runtime::run({
        let client = client.clone();
        async move { Ok(client.list_harnesses(HOST).await) }
    })
    .await
    .unwrap();
    assert_eq!(
        harnesses.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
        ["claude-code"]
    );
    assert_eq!(harnesses[0].mid_turn_steering(), Some(true));

    let c = client.clone();
    let models =
        zeron_client::runtime::run(async move { Ok(c.list_models(HOST, "claude-code").await) })
            .await
            .unwrap();
    assert_eq!(models.len(), 1, "[1m] variant folded: {models:?}");
    assert_eq!(models[0].label, "Opus 5");

    let c = client.clone();
    let refs =
        zeron_client::runtime::run(async move { c.list_refs(HOST, "/Users/dev/live").await })
            .await
            .unwrap();
    assert_eq!(refs[1].worktree_path.as_deref(), Some("/wt/live"));

    let c = client.clone();
    let folders = zeron_client::runtime::run(async move { c.list_folders(HOST, None).await })
        .await
        .unwrap();
    assert!(folders.entries[0].is_repo);

    let data: Vec<u8> = (0..1_200_000u32).map(|i| (i % 253) as u8).collect();
    let progress = Arc::new(Mutex::new(Vec::new()));
    let seen = progress.clone();
    let c = client.clone();
    let upload = data.clone();
    let path = zeron_client::runtime::run(async move {
        c.upload_attachment(
            HOST,
            "photo 1.png",
            upload,
            Some(Arc::new(move |f| seen.lock().unwrap().push(f))),
        )
        .await
    })
    .await
    .unwrap();
    assert!(path.ends_with("-photo_1.png"), "{path}");
    let committed = service.committed.lock().unwrap().last().cloned().unwrap();
    assert_eq!(committed.1, "photo_1.png");
    assert_eq!(committed.2, data);
    assert_eq!(progress.lock().unwrap().last().copied(), Some(1.0));

    let c = client.clone();
    let image =
        zeron_client::runtime::run(async move { c.read_attachment(HOST, HOST_IMAGE).await })
            .await
            .unwrap();
    assert_eq!(*image, host_image());

    let start = Instant::now();
    loop {
        let pr = client
            .workspace()
            .session(CHAT)
            .and_then(|r| r.pull_request.clone());
        if let Some(pr) = pr {
            assert_eq!(pr.number, 7);
            assert_eq!(client.workspace().pull_requests.open[0].id, CHAT);
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "PR status never arrived"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let session = client.open_session(CHAT).unwrap();
    let start = Instant::now();
    while !session.composer().host.capabilities.queued_attachments {
        assert!(start.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    session
        .send(SendRequest {
            text: "look at this".into(),
            attachments: vec![zeron_client::OutgoingAttachment {
                name: "shot.png".into(),
                mime_type: "image/png".into(),
                data: vec![1, 2, 3, 4, 5],
            }],
            worktree: None,
            busy: Default::default(),
        })
        .unwrap();
    let pending = session.snapshot().pending[0].clone();
    assert_eq!(pending.visible_text, "look at this");
    let reference = pending.images[0].clone();
    let (upload_id, name) = zeron_client::attachments::parse_pending_ref(&reference).unwrap();
    let (upload_id, name) = (upload_id.to_owned(), name.to_owned());
    let start = Instant::now();
    loop {
        let found = service
            .committed
            .lock()
            .unwrap()
            .iter()
            .any(|(id, n, bytes)| *id == upload_id && *n == name && bytes == &vec![1, 2, 3, 4, 5]);
        if found {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "escort never delivered"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let c = client.clone();
    let space_id =
        zeron_client::runtime::run(
            async move { c.create_project(HOST, "/Users/dev/new", true).await },
        )
        .await
        .unwrap();
    assert!(service.spaces.lock().unwrap().contains(&space_id));
    client.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pr_watch_waits_for_its_hosts_presence_instead_of_dialing() {
    async fn until(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(secs), "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    let pr = |client: &Client| {
        client
            .workspace()
            .session(CHAT)
            .and_then(|r| r.pull_request.clone())
            .map(|pr| pr.number)
    };

    let edge = MockEdge::start().await;
    let doc = Arc::new(Mutex::new(RegistryDoc::new(HOST)));
    {
        let (device, space, chat) = host_rows(Utc::now());
        let mut doc = doc.lock().unwrap();
        doc.upsert_device(&device).unwrap();
        doc.upsert_space(&space).unwrap();
        doc.upsert_chat(&chat).unwrap();
    }
    let host = RegistryClient::connect(&edge.registry.url(), doc.clone(), HOST)
        .await
        .unwrap();
    host.nudge();
    let dir = tempfile::tempdir().unwrap();
    let client = phone(&edge, dir.path());
    until("the chat to list", 10, || client.workspace().session(CHAT).is_some()).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(edge.relay_client_dials(HOST), 0, "dialed a host with no presence");

    let relay = zeron_rpc::HostRelay::spawn(
        zeron_rpc::HostRelayConfig::new(
            edge.edge_url(),
            HOST,
            Arc::new(zeron_rpc::StaticToken("t".into())),
        ),
        Arc::new(HostService::default()),
        Arc::new(|_| true),
    );
    until("the host's relay", 10, || edge.relay_host_connected(HOST)).await;
    let beat = Instant::now();
    host.set_presence(zeron_client_now());
    until("the PR status", 10, || pr(&client) == Some(7)).await;
    assert!(
        beat.elapsed() < Duration::from_secs(3),
        "the watch waited {:?} after the host's beat",
        beat.elapsed()
    );

    drop(relay);
    host.set_presence(zeron_client_now() - 60_000);
    until("the host to read offline", 10, || {
        client.workspace().device(HOST).is_some_and(|d| !d.online)
    })
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let settled = edge.relay_client_dials(HOST);
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(
        edge.relay_client_dials(HOST),
        settled,
        "kept dialing a host that went offline"
    );
    assert_eq!(pr(&client), Some(7), "the PR left the chat with its host");
    client.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_launch_with_no_network_dials_nothing_until_the_network_comes_back() {
    let edge = MockEdge::start().await;
    let dir = tempfile::tempdir().unwrap();
    let client = phone(&edge, dir.path());
    tokio::time::sleep(Duration::from_millis(50)).await;
    client.set_network_online(false);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(edge.connections(), 0, "dialed with no network");

    let back = Instant::now();
    client.set_network_online(true);
    while edge.connections() == 0 {
        assert!(back.elapsed() < Duration::from_secs(2), "didn't dial once the network was back");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    client.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_online_launch_dials_as_soon_as_the_network_is_reported() {
    let edge = MockEdge::start().await;
    let dir = tempfile::tempdir().unwrap();
    let start = Instant::now();
    let client = phone(&edge, dir.path());
    client.set_network_online(true);
    while edge.connections() == 0 {
        assert!(start.elapsed() < Duration::from_secs(2), "never dialed");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let reported = start.elapsed();
    assert!(reported < Duration::from_millis(150), "an online launch waited {reported:?}");
    client.shutdown();

    let edge = MockEdge::start().await;
    let dir = tempfile::tempdir().unwrap();
    let start = Instant::now();
    let client = phone(&edge, dir.path());
    while edge.connections() == 0 {
        assert!(start.elapsed() < Duration::from_secs(2), "never dialed without a report");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let unreported = start.elapsed();
    assert!(
        unreported < Duration::from_millis(1400),
        "a platform that never reports waited {unreported:?}"
    );
    eprintln!("first dial: reported online {reported:?}, never reported {unreported:?}");
    client.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn phone_born_sessions_reach_the_host_before_their_first_command() {
    let edge = MockEdge::start().await;
    let host = HostRegistry::start(&edge).await;
    let dir = tempfile::tempdir().unwrap();
    let client = phone(&edge, dir.path());
    let start = Instant::now();
    while !client.workspace().synced || client.workspace().project(SPACE).is_none() {
        assert!(start.elapsed() < Duration::from_secs(10), "sync");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let chat_id = client
        .create_session(zeron_client::NewSession {
            target: zeron_client::SessionTarget::Project {
                space_id: SPACE.into(),
            },
            config: None,
            branch: None,
            cwd: None,
            title: None,
        })
        .unwrap();
    let session = client.open_session(&chat_id).unwrap();
    session.send(SendRequest::text("first words")).unwrap();
    let start = Instant::now();
    loop {
        let row = host.doc.lock().unwrap().chat(&chat_id).unwrap();
        if let Some(row) = row {
            assert_eq!(row.room_gen, Some(2));
            assert_eq!(row.device_id, HOST);
            assert_eq!(row.cwd.as_deref(), Some("/Users/dev/live"));
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "chat row never reached the host"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let start = Instant::now();
    while edge.rows(&chat_id).is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "command never reached the room"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(edge.host_hint(&chat_id).as_deref(), Some(HOST));
    client.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acked_command_recovers_failed_host_wake_without_opening_the_chat() {
    let edge = MockEdge::start().await;
    let _host = HostRegistry::start(&edge).await;
    edge.nudge_status(500);
    let dir = tempfile::tempdir().unwrap();
    let client = phone(&edge, dir.path());
    await_chat(&client, CHAT).await;
    let session = client.open_session(CHAT).unwrap();
    session
        .send(SendRequest::text("wake the cold host"))
        .unwrap();
    let store = zeron_sync::DocsStore::open(dir.path()).unwrap();
    let start = Instant::now();
    while edge.rows(CHAT).is_empty() || store.has_pending_chat_updates(CHAT).unwrap() {
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let start = Instant::now();
    while edge.nudges(CHAT) < 2 {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "host wake was not retried"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        store
            .sync_job_version(CHAT, "viewer-delivery")
            .unwrap()
            .is_some()
    );
    client.shutdown();
    drop(session);
    drop(client);
    let before = edge.nudges(CHAT);
    edge.nudge_status(200);
    let restarted = phone(&edge, dir.path());
    let start = Instant::now();
    while edge.nudges(CHAT) <= before
        || store
            .sync_job_version(CHAT, "viewer-delivery")
            .unwrap()
            .is_some()
    {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "ACKed command lost its host wake on restart"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    restarted.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_host_wake_settles_instead_of_retrying_forever() {
    let edge = MockEdge::start().await;
    let _host = HostRegistry::start(&edge).await;
    edge.nudge_status(403);
    let dir = tempfile::tempdir().unwrap();
    let client = phone(&edge, dir.path());
    await_chat(&client, CHAT).await;
    let session = client.open_session(CHAT).unwrap();
    session
        .send(SendRequest::text("to a foreign host"))
        .unwrap();
    let store = zeron_sync::DocsStore::open(dir.path()).unwrap();
    let start = Instant::now();
    while edge.rows(CHAT).is_empty()
        || store.has_pending_chat_updates(CHAT).unwrap()
        || store
            .sync_job_version(CHAT, "viewer-delivery")
            .unwrap()
            .is_some()
    {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "a refused wake kept its receipt"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let settled = edge.nudges(CHAT);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(edge.nudges(CHAT), settled, "a refused wake was retried");
    client.shutdown();
}

async fn await_chat(client: &Client, chat: &str) {
    let start = Instant::now();
    while client.workspace().session(chat).is_none() {
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn immediate_exit_after_first_send_recovers_new_chat_on_each_host_platform() {
    for (platform, harness) in [
        ("windows", HarnessId::Codex),
        ("macos", HarnessId::Cursor),
        ("linux", HarnessId::ClaudeCode),
    ] {
        let edge = MockEdge::start().await;
        let host = HostRegistry::start(&edge).await;
        let (mut device, _, _) = host_rows(Utc::now());
        device.platform = platform.into();
        host.doc.lock().unwrap().upsert_device(&device).unwrap();
        host.client.nudge();
        edge.refuse_chat_joins(true);
        edge.nudge_status(500);
        let dir = tempfile::tempdir().unwrap();
        let client = phone(&edge, dir.path());
        await_chat(&client, CHAT).await;
        let chat = client
            .create_session(zeron_client::NewSession {
                target: zeron_client::SessionTarget::Project {
                    space_id: SPACE.into(),
                },
                config: Some(ChatConfig {
                    harness,
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                    access: Default::default(),
                    plan: false,
                }),
                branch: None,
                cwd: None,
                title: None,
            })
            .unwrap();
        let session = client.open_session(&chat).unwrap();
        let SendOutcome::Started { message_id } = session
            .send(SendRequest::text("first message before closing"))
            .unwrap()
        else {
            panic!()
        };
        let store = zeron_sync::DocsStore::open(dir.path()).unwrap();
        let bytes = store
            .load_snapshot(zeron_doc::REGISTRY_DOC_ID)
            .unwrap()
            .unwrap();
        let saved = RegistryDoc::from_bytes(&bytes, "ios-live").unwrap();
        assert!(
            saved.chat(&chat).unwrap().is_some(),
            "{platform}: first send returned before its registry row was saved"
        );
        assert!(!session.snapshot().working);
        client.shutdown();
        drop(session);
        drop(client);
        edge.refuse_chat_joins(false);
        edge.nudge_status(200);
        let restarted = phone(&edge, dir.path());
        assert!(
            restarted.workspace().session(&chat).is_some(),
            "{platform}: new registry row was not durable"
        );
        let store = zeron_sync::DocsStore::open(dir.path()).unwrap();
        let start = Instant::now();
        while edge.rows(&chat).is_empty()
            || edge.nudges(&chat) == 0
            || store.has_pending_chat_updates(&chat).unwrap()
            || store
                .sync_job_version(&chat, "viewer-delivery")
                .unwrap()
                .is_some()
        {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "{platform}: first send was stranded without a UI open"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let doc = SessionDoc::from_doc(LoroDoc::new());
        for row in edge.rows(&chat) {
            doc.doc().import(&row.bytes).unwrap();
        }
        let commands = doc.read_commands().unwrap();
        assert_eq!(
            commands.len(),
            1,
            "{platform}: recovery duplicated the command"
        );
        assert!(
            matches!(&commands[0].payload, SessionCommandPayload::Run { request, message_id: id } if id.as_str() == message_id.as_str() && request.harness == Some(harness))
        );
        restarted.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_wakes_yield_delivery_capacity_to_later_chats() {
    let edge = MockEdge::start().await;
    let host = HostRegistry::start(&edge).await;
    edge.nudge_status(500);
    edge.nudge_status_for("z-healthy", 200);
    for n in 0..9 {
        let (_, _, mut row) = host_rows(Utc::now());
        row.id = if n == 8 {
            "z-healthy".into()
        } else {
            format!("a-stalled-{n}")
        };
        host.doc.lock().unwrap().upsert_chat(&row).unwrap();
    }
    host.client.nudge();
    let dir = tempfile::tempdir().unwrap();
    let client = phone(&edge, dir.path());
    await_chat(&client, "z-healthy").await;
    for n in 0..8 {
        client
            .open_session(&format!("a-stalled-{n}"))
            .unwrap()
            .send(SendRequest::text("stalled wake"))
            .unwrap();
    }
    let start = Instant::now();
    while edge.nudges("a-stalled-7") == 0 {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "delivery slots did not fill"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    client
        .open_session("z-healthy")
        .unwrap()
        .send(SendRequest::text("healthy destination"))
        .unwrap();
    let store = zeron_sync::DocsStore::open(dir.path()).unwrap();
    let start = Instant::now();
    while edge.nudges("z-healthy") == 0
        || store
            .sync_job_version("z-healthy", "viewer-delivery")
            .unwrap()
            .is_some()
    {
        assert!(
            start.elapsed() < Duration::from_secs(16),
            "stalled wakes starved the next delivery"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        store
            .sync_job_version("a-stalled-0", "viewer-delivery")
            .unwrap()
            .is_some(),
        "yielding must preserve the stalled obligation"
    );
    client.shutdown();
}

/// File reads over the real relay: which RPC each path takes, and the host's
/// refusals — capability codes, the missing-file failure, an unknown method —
/// reaching the phone as the file errors a viewer shows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_rpcs_ride_the_device_relay() {
    use zeron_client::FileError;
    let edge = MockEdge::start().await;
    let _host = HostRegistry::start(&edge).await;
    let service = Arc::new(HostService::default());
    let _relay = zeron_rpc::HostRelay::spawn(
        zeron_rpc::HostRelayConfig::new(
            edge.edge_url(),
            HOST,
            Arc::new(zeron_rpc::StaticToken("t".into())),
        ),
        service.clone(),
        Arc::new(|_| true),
    );
    let dir = tempfile::tempdir().unwrap();
    let client = phone(&edge, dir.path());
    let start = Instant::now();
    while !(edge.relay_host_connected(HOST)
        && client.workspace().device(HOST).is_some_and(|d| d.online))
    {
        assert!(start.elapsed() < Duration::from_secs(10), "host never reachable");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let read = |path: &'static str, outside: bool| {
        let client = client.clone();
        zeron_client::runtime::run(async move {
            Ok(client.read_file(CHAT, path, outside).await)
        })
    };

    // In the root: relative, or absolute inside the chat's folder (/Users/dev/live).
    let main = read("src/main.rs", false).await.unwrap().unwrap();
    assert_eq!(main.text.as_deref(), Some("fn main() {}\n"));
    let same = read("/Users/dev/live/src/main.rs", true).await.unwrap().unwrap();
    assert_eq!(same, main);
    // Beyond it: ReadHostFile, with the path as the host should expand it.
    let hosts = read("/etc/hosts", true).await.unwrap().unwrap();
    assert_eq!(hosts.text.as_deref(), Some("127.0.0.1 localhost\n"));

    let calls = service.file_calls.lock().unwrap().clone();
    let routed: Vec<(&str, &str)> = calls
        .iter()
        .map(|(method, params)| (method.as_str(), params["path"].as_str().unwrap()))
        .collect();
    assert_eq!(
        routed,
        [
            ("ReadWorkspaceFile", "src/main.rs"),
            ("ReadWorkspaceFile", "src/main.rs"),
            ("ReadHostFile", "/etc/hosts"),
        ]
    );
    assert_eq!(calls[0].1["chatId"], CHAT, "a workspace read names the chat, not a root");
    assert!(calls[0].1.get("spaceId").is_none_or(|v| v.is_null()));

    // The host's refusals.
    assert_eq!(read("/huge", true).await.unwrap(), Err(FileError::TooLarge));
    assert_eq!(read("/secret", true).await.unwrap(), Err(FileError::Blocked));
    assert_eq!(read("//share/x", true).await.unwrap(), Err(FileError::NetworkPath));
    assert_eq!(read("/nope", true).await.unwrap(), Err(FileError::NotFound));
    assert_eq!(read("missing.rs", false).await.unwrap(), Err(FileError::NotFound));
    assert_eq!(read("big.bin", false).await.unwrap(), Err(FileError::TooLarge));
    assert_eq!(read("src", false).await.unwrap(), Err(FileError::NotAFile));

    // A live symlink: the workspace read refuses it, and the phone asks again
    // for the absolute path, which the host resolves.
    service.file_calls.lock().unwrap().clear();
    for path in ["link.md", "linked/x.md"] {
        let linked = read(path, false).await.unwrap().unwrap();
        assert_eq!(linked.text.as_deref(), Some("target\n"), "{path}");
    }
    let calls = service.file_calls.lock().unwrap().clone();
    let routed: Vec<(&str, &str)> = calls
        .iter()
        .map(|(method, params)| (method.as_str(), params["path"].as_str().unwrap()))
        .collect();
    assert_eq!(
        routed,
        [
            ("ReadWorkspaceFile", "link.md"),
            ("ReadHostFile", "/Users/dev/live/link.md"),
            ("ReadWorkspaceFile", "linked/x.md"),
            ("ReadHostFile", "/Users/dev/live/linked/x.md"),
        ]
    );

    // Bytes: a file of two chunks comes whole, a relative path from the chat's folder.
    service.file_calls.lock().unwrap().clear();
    let bytes = |path: &'static str, outside: bool| {
        let client = client.clone();
        zeron_client::runtime::run(async move {
            Ok(client.read_file_bytes(CHAT, path, outside).await)
        })
    };
    let picture = bytes("src/pic.png", false).await.unwrap().unwrap();
    assert_eq!(picture.bytes, host_picture());
    assert_eq!(picture.size, host_picture().len() as u64);
    assert_eq!((picture.name.as_str(), picture.mime.as_str()), ("pic.png", "image/png"));
    assert!(picture.is_image());
    let routed: Vec<(String, u64)> = service
        .file_calls
        .lock()
        .unwrap()
        .iter()
        .map(|(method, params)| {
            assert_eq!(method, "ReadHostFileChunk");
            (params["path"].as_str().unwrap().to_owned(), params["offset"].as_u64().unwrap())
        })
        .collect();
    assert_eq!(
        routed,
        [
            ("/Users/dev/live/src/pic.png".to_owned(), 0),
            ("/Users/dev/live/src/pic.png".to_owned(), zeron_proto::HOST_FILE_CHUNK_BYTES as u64),
        ]
    );
    let hosts = bytes("/etc/hosts", true).await.unwrap().unwrap();
    assert_eq!(hosts.bytes, b"127.0.0.1 localhost\n");
    assert!(!hosts.is_image());
    // A file that changes between chunks is read again from the start.
    let changing = bytes("/Users/dev/live/changing.bin", true).await.unwrap().unwrap();
    assert_eq!(changing.bytes, host_picture());
    assert_eq!(service.changing_calls.load(std::sync::atomic::Ordering::SeqCst), 4);
    // The host's refusals are the file errors; an older host is `Unsupported`.
    assert_eq!(bytes("/huge", true).await.unwrap(), Err(FileError::TooLarge));
    assert_eq!(bytes("/secret", true).await.unwrap(), Err(FileError::Blocked));
    assert_eq!(bytes("//share/x", true).await.unwrap(), Err(FileError::NetworkPath));
    assert_eq!(bytes("/nope", true).await.unwrap(), Err(FileError::NotFound));
    assert_eq!(bytes("src", false).await.unwrap(), Err(FileError::NotAFile));
    assert_eq!(bytes("/old", true).await.unwrap(), Err(FileError::Unsupported));
    // `..` out of the chat's folder is a host read of the parent.
    assert!(matches!(bytes("../x", false).await.unwrap(), Err(FileError::NotFound)));

    // A host without GetPathsMetadata says so (the phone's links stay plain text).
    let c = client.clone();
    let paths = vec!["src/main.rs".to_owned()];
    let listed = zeron_client::runtime::run(async move { Ok(c.paths_metadata(CHAT, &paths).await) })
        .await
        .unwrap();
    assert_eq!(listed, Err(FileError::Unsupported));
}
