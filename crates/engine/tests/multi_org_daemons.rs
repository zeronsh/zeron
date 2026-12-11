use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{
    Request as WsRequest, Response as WsResponse,
};
use zeron_engine::{Engine, EngineConfig, EngineInfo, HarnessId, WorkspaceScope};
use zeron_proto::capabilities;
use zeron_rpc::methods;

fn test_jwt(org_id: Option<&str>) -> String {
    let now = chrono::Utc::now().timestamp();
    let header = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
    let payload = serde_json::json!({
        "exp": now + 600,
        "iat": now,
        "org_id": org_id,
    });
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&payload).unwrap());
    format!("{header}.{claims}.sig")
}

struct MultiOrgMockEdge {
    url: String,
    ws_uris: Arc<Mutex<Vec<(String, Option<String>)>>>,
    refreshes: Arc<Mutex<Vec<(String, Option<String>)>>>,
    task: tokio::task::JoinHandle<()>,
}

impl MultiOrgMockEdge {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let ws_uris = Arc::new(Mutex::new(Vec::new()));
        let refreshes = Arc::new(Mutex::new(Vec::new()));
        let expected_rt = Arc::new(Mutex::new("rt-0".to_string()));

        let ws_uris_task = Arc::clone(&ws_uris);
        let refreshes_task = Arc::clone(&refreshes);
        let expected_task = Arc::clone(&expected_rt);

        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let ws_uris = Arc::clone(&ws_uris_task);
                let refreshes = Arc::clone(&refreshes_task);
                let expected_rt = Arc::clone(&expected_task);
                tokio::spawn(async move {
                    serve_connection(stream, ws_uris, refreshes, expected_rt).await;
                });
            }
        });

        Self {
            url,
            ws_uris,
            refreshes,
            task,
        }
    }
}

impl Drop for MultiOrgMockEdge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve_connection(
    mut stream: tokio::net::TcpStream,
    ws_uris: Arc<Mutex<Vec<(String, Option<String>)>>>,
    refreshes: Arc<Mutex<Vec<(String, Option<String>)>>>,
    expected_rt: Arc<Mutex<String>>,
) {
    let mut peeked = [0u8; 8192];
    let head_len = loop {
        let Ok(read) = stream.peek(&mut peeked).await else {
            return;
        };
        if read == 0 {
            return;
        }
        if peeked[..read].windows(4).any(|b| b == b"\r\n\r\n") {
            break read;
        }
        tokio::task::yield_now().await;
    };

    let header_text = String::from_utf8_lossy(&peeked[..head_len]);
    if !header_text
        .lines()
        .any(|line| line.to_ascii_lowercase().starts_with("upgrade: websocket"))
    {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let Ok(read) = stream.read(&mut chunk).await else {
                return;
            };
            if read == 0 {
                return;
            }
            buf.extend_from_slice(&chunk[..read]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let header_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let content_len = header_str
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())?
            })
            .unwrap_or(0);
        while buf.len() < header_end + content_len {
            let Ok(read) = stream.read(&mut chunk).await else {
                return;
            };
            if read == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..read]);
        }
        let target = header_str
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .unwrap_or("");
        let (status, body) = if target.starts_with("/auth/refresh") {
            let raw_body = std::str::from_utf8(&buf[header_end..]).unwrap_or("{}");
            let parsed: serde_json::Value = serde_json::from_str(raw_body).unwrap_or_default();
            let rt = parsed["refreshToken"].as_str().unwrap_or_default().to_string();
            let org = parsed["organizationId"].as_str().map(str::to_string);

            tokio::time::sleep(Duration::from_millis(25)).await;

            let mut expected = expected_rt.lock().unwrap();
            if rt != *expected {
                (
                    "401 Unauthorized",
                    serde_json::json!({ "error": "invalid_grant" }).to_string(),
                )
            } else {
                let mut log = refreshes.lock().unwrap();
                log.push((rt, org.clone()));
                let next_rt = format!("rt-{}", log.len());
                *expected = next_rt.clone();
                (
                    "200 OK",
                    serde_json::json!({
                        "accessToken": test_jwt(org.as_deref()),
                        "refreshToken": next_rt,
                    })
                    .to_string(),
                )
            }
        } else if target.starts_with("/releases") {
            ("200 OK", r#"{"releases":[]}"#.to_string())
        } else {
            ("200 OK", "{}".to_string())
        };
        let reply = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(reply.as_bytes()).await;
        return;
    }

    let captured = Arc::new(Mutex::new((String::new(), None)));
    let captured_cb = Arc::clone(&captured);
    let Ok(ws) = tokio_tungstenite::accept_hdr_async(
        stream,
        move |req: &WsRequest, response: WsResponse| {
            let v3 = req
                .headers()
                .get("x-zeron-device-v3")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            *captured_cb.lock().unwrap() = (req.uri().to_string(), v3);
            Ok(response)
        },
    )
    .await
    else {
        return;
    };

    let (uri, v3) = captured.lock().unwrap().clone();
    ws_uris.lock().unwrap().push((uri.clone(), v3));

    let (mut sink, mut source) = ws.split();
    while let Some(Ok(frame)) = source.next().await {
        if uri.starts_with("/registry/")
            && let WsMessage::Text(text) = frame
        {
            if text == "ping" {
                if sink.send(WsMessage::Text("pong".into())).await.is_err() {
                    return;
                }
            } else if serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v.get("t").and_then(|t| t.as_str()).map(str::to_string))
                .as_deref()
                == Some("hello")
            {
                let state = serde_json::json!({
                    "t": "state",
                    "seq": 0,
                    "full": true,
                    "gcFloor": 0,
                    "rows": [],
                    "presence": {}
                });
                if sink.send(WsMessage::Text(state.to_string().into())).await.is_err() {
                    return;
                }
            }
        }
    }
}

async fn wait_until(mut check: impl FnMut() -> bool, msg: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out: {msg}");
}

#[cfg(unix)]
#[tokio::test]
async fn two_concurrent_org_daemons_isolate_locks_ports_tokens_and_device_room() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("session.json"),
        r#"{"refreshToken":"rt-0","user":{"id":"user_1","email":"u@example.com"},"orgId":"org_a"}"#,
    )
    .unwrap();

    let edge = MultiOrgMockEdge::start().await;

    let cfg_a = EngineConfig {
        data_dir: dir.path().to_path_buf(),
        edge_url: edge.url.clone(),
        edge_token: None,
        ipc_port: 0,
        default_harness: HarnessId::Mock,
        org_id: Some("org_a".into()),
        workos_client_id: Some("client_test".into()),
        idle_exit_secs: None,
    };
    let cfg_b = EngineConfig {
        org_id: Some("org_b".into()),
        ..cfg_a.clone()
    };

    let task_a = tokio::spawn(async move { Engine::new(cfg_a).run().await });
    let task_b = tokio::spawn(async move { Engine::new(cfg_b).run().await });

    wait_until(
        || zeron_launch::list_active_descriptors(dir.path()).len() == 2,
        "both org daemons publish held descriptors",
    )
    .await;

    let active = zeron_launch::list_active_descriptors(dir.path());
    let desc_a = active
        .iter()
        .find(|d| d.org_id.as_deref() == Some("org_a"))
        .expect("org_a descriptor")
        .clone();
    let desc_b = active
        .iter()
        .find(|d| d.org_id.as_deref() == Some("org_b"))
        .expect("org_b descriptor")
        .clone();

    assert_ne!(desc_a.port, 0);
    assert_ne!(desc_b.port, 0);
    assert_ne!(desc_a.port, desc_b.port);
    assert_eq!(desc_a.scope, "synced");
    assert_eq!(desc_b.scope, "synced");
    assert_eq!(desc_a.user_id.as_deref(), Some("user_1"));
    assert_eq!(desc_b.user_id.as_deref(), Some("user_1"));
    assert_ne!(desc_a.ipc_token_file, desc_b.ipc_token_file);
    assert!(desc_a.ipc_token_file.is_file());
    assert!(desc_b.ipc_token_file.is_file());
    assert!(
        !dir.path().join("ipc-token").exists(),
        "port=0 daemons must not write root data_dir/ipc-token"
    );

    let root_a = zeron_launch::synced_profile_root(dir.path(), "org_a", "user_1");
    let root_b = zeron_launch::synced_profile_root(dir.path(), "org_b", "user_1");
    assert!(zeron_launch::profile_held(&root_a));
    assert!(zeron_launch::profile_held(&root_b));
    assert!(!zeron_launch::profile_held(&zeron_launch::local_profile_root(
        dir.path()
    )));

    let client_a =
        zeron_rpc::connect_ipc_with_token_file(desc_a.port, Some(&desc_a.ipc_token_file), None)
            .await
            .unwrap();
    let client_b =
        zeron_rpc::connect_ipc_with_token_file(desc_b.port, Some(&desc_b.ipc_token_file), None)
            .await
            .unwrap();

    let info_a: EngineInfo = client_a
        .call_as(methods::ENGINE_INFO, serde_json::json!({}))
        .await
        .unwrap();
    let info_b: EngineInfo = client_b
        .call_as(methods::ENGINE_INFO, serde_json::json!({}))
        .await
        .unwrap();

    assert_eq!(info_a.workspace_scope, WorkspaceScope::Synced);
    assert_eq!(info_b.workspace_scope, WorkspaceScope::Synced);
    assert!(info_a.capabilities.iter().any(|c| c == capabilities::MULTIPLAYER_V1));
    assert!(info_b.capabilities.iter().any(|c| c == capabilities::MULTIPLAYER_V1));
    assert!(
        zeron_rpc::connect_ipc_with_token_file(desc_a.port, Some(&desc_b.ipc_token_file), None)
            .await
            .is_err(),
        "org_a must reject org_b's IPC token"
    );

    // Wait for both orgs' device rooms or registry rooms to dial edge.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let uris = edge.ws_uris.lock().unwrap().clone();
        let has_reg_a = uris.iter().any(|(u, _)| u.starts_with("/registry/org_a/"));
        let has_reg_b = uris.iter().any(|(u, _)| u.starts_with("/registry/org_b/"));
        let device_v3_count = uris
            .iter()
            .filter(|(u, v3)| {
                u.starts_with("/device/") && (u.contains("scope=org") || v3.as_deref() == Some("1"))
            })
            .count();
        if has_reg_a && has_reg_b && device_v3_count >= 2 {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            let refreshes = edge.refreshes.lock().unwrap().clone();
            panic!(
                "timed out waiting for edge rooms; ws_uris={uris:?} refreshes={refreshes:?}"
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert!(edge.refreshes.lock().unwrap().len() >= 2);
    let persisted: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("session.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(persisted["orgId"], "org_a");
    assert_ne!(persisted["refreshToken"], "rt-0");

    let _: serde_json::Value = client_a
        .call(methods::STOP_ENGINE, serde_json::json!({}))
        .await
        .unwrap();
    let _: serde_json::Value = client_b
        .call(methods::STOP_ENGINE, serde_json::json!({}))
        .await
        .unwrap();
    drop(client_a);
    drop(client_b);

    task_a.await.unwrap().unwrap();
    task_b.await.unwrap().unwrap();

    assert!(zeron_launch::list_active_descriptors(dir.path()).is_empty());
    assert!(zeron_launch::read_descriptor(&root_a).is_none());
    assert!(zeron_launch::read_descriptor(&root_b).is_none());
    assert!(zeron_launch::any_profile_held(dir.path()).is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn idle_exit_waits_for_connected_ipc_clients_and_exits_after_disconnect() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = EngineConfig {
        data_dir: dir.path().to_path_buf(),
        edge_url: "http://127.0.0.1:1".into(),
        edge_token: None,
        ipc_port: 0,
        default_harness: HarnessId::Mock,
        org_id: None,
        workos_client_id: Some("client_test".into()),
        idle_exit_secs: Some(1),
    };

    let task = tokio::spawn(async move { Engine::new(cfg).run().await });

    wait_until(
        || zeron_launch::list_active_descriptors(dir.path()).len() == 1,
        "local daemon publishes descriptor",
    )
    .await;
    let desc = zeron_launch::list_active_descriptors(dir.path())
        .into_iter()
        .next()
        .unwrap();

    let client =
        zeron_rpc::connect_ipc_with_token_file(desc.port, Some(&desc.ipc_token_file), None)
            .await
            .unwrap();

    // Connected IPC client prevents idle exit past idle_exit_secs=1.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        !task.is_finished(),
        "daemon must not idle-exit while an IPC client is connected"
    );
    let info: EngineInfo = client
        .call_as(methods::ENGINE_INFO, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(info.workspace_scope, WorkspaceScope::Local);

    // Dropping the last client starts the idle countdown -> clean shutdown.
    drop(client);
    tokio::time::timeout(Duration::from_secs(5), async {
        task.await.unwrap().unwrap();
    })
    .await
    .expect("daemon should idle-exit after client disconnects");

    assert!(zeron_launch::list_active_descriptors(dir.path()).is_empty());
    assert!(zeron_launch::any_profile_held(dir.path()).is_none());

    // A daemon with idle_exit_secs=1 and no clients ever connecting also exits cleanly.
    let dir2 = tempfile::tempdir().unwrap();
    let cfg2 = EngineConfig {
        data_dir: dir2.path().to_path_buf(),
        edge_url: "http://127.0.0.1:1".into(),
        edge_token: None,
        ipc_port: 0,
        default_harness: HarnessId::Mock,
        org_id: None,
        workos_client_id: Some("client_test".into()),
        idle_exit_secs: Some(1),
    };
    let task2 = tokio::spawn(async move { Engine::new(cfg2).run().await });
    tokio::time::timeout(Duration::from_secs(5), async {
        task2.await.unwrap().unwrap();
    })
    .await
    .expect("unconnected daemon should idle-exit after 1s");
}
