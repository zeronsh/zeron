use super::*;

use crate::zeron::Zeron;
use async_trait::async_trait;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeron_rpc::{RpcError, RpcReply, RpcService, memory_client, methods};

/// What the fake engine saw: `AwaitBackground`'s chat per call, and whether
/// a blocked call was dropped (cancelled).
#[derive(Default)]
struct Engine {
    awaited: Mutex<Vec<String>>,
    dropped: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

struct DropSignal(Option<tokio::sync::oneshot::Sender<()>>);
impl Drop for DropSignal {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
    }
}

#[async_trait]
impl RpcService for Engine {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        match method {
            methods::AWAIT_BACKGROUND => {
                let chat = params["chatId"].as_str().unwrap_or_default().to_owned();
                lock(&self.awaited).push(chat);
                if params["taskIds"][0] == "block" {
                    let _signal = DropSignal(lock(&self.dropped).take());
                    std::future::pending::<()>().await;
                }
                Ok(RpcReply::Value(json!({ "matched": params["taskIds"] })))
            }
            methods::LIST_PLUGIN_TOOLS => Ok(RpcReply::Value(json!({ "device": { "id": "d" }, "tools": [] }))),
            other => Err(RpcError::UnknownMethod(other.into())),
        }
    }
}

fn origin(chat: &str) -> Origin {
    Origin {
        chat_id: Some(chat.into()),
        device_id: Some("d".into()),
        side_chats_only: false,
        delegation: Default::default(),
        waits_on_background: true,
        orchestration: false,
        compact_bridge: false,
        ..Default::default()
    }
}

async fn server(engine: Arc<Engine>) -> McpHttpServer {
    McpHttpServer::bind(factory(engine)).await.unwrap()
}

fn factory(engine: Arc<Engine>) -> ToolsFactory {
    Arc::new(move |origin: &Origin| {
        let service = zeron_rpc::agent_service(
            engine.clone(),
            origin.chat_id.clone().unwrap_or_default(),
        );
        Arc::new(Tools::new(Arc::new(Zeron::with_client(
            memory_client(service),
            origin.clone(),
        ))))
    })
}

/// One raw HTTP/1.1 exchange against `path`: (status, head, body as sent — chunked or not).
async fn exchange_path(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: &str,
) -> (u16, String, String) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    if !headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("host")) {
        request.push_str(&format!("Host: 127.0.0.1:{port}\r\n"));
    }
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = String::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_string(&mut raw))
        .await
        .expect("answered in time")
        .unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, head.to_ascii_lowercase(), body.to_owned())
}

/// One raw HTTP/1.1 exchange against `/mcp`: (status, head, body as sent — chunked or not).
async fn exchange(port: u16, method: &str, headers: &[(&str, String)], body: &str) -> (u16, String, String) {
    exchange_path(port, method, "/mcp", headers, body).await
}

fn bearer(token: &str) -> (&'static str, String) {
    ("Authorization", format!("Bearer {token}"))
}

fn accept() -> (&'static str, String) {
    ("Accept", "application/json, text/event-stream".into())
}

fn legacy_call(id: u64, tool: &str, args: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": tool, "arguments": args } })
        .to_string()
}

fn modern(id: u64, method: &str, mut params: Value) -> String {
    params["_meta"] = json!({
        META_VERSION: "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
}

fn modern_headers(method: &str, name: Option<&str>) -> Vec<(&'static str, String)> {
    let mut headers = vec![
        ("MCP-Protocol-Version", "2026-07-28".to_owned()),
        ("Mcp-Method", method.to_owned()),
    ];
    if let Some(name) = name {
        headers.push(("Mcp-Name", name.to_owned()));
    }
    headers
}

#[tokio::test]
async fn a_request_without_the_run_s_token_is_refused() {
    let server = server(Arc::default()).await;
    let grant = server.grant(origin("chat-a")).unwrap();
    let port = server.port();
    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }).to_string();

    let (status, head, _) = exchange(port, "POST", &[accept()], &init).await;
    assert_eq!(status, 401, "no token");
    assert!(head.contains("www-authenticate: bearer"));
    let (status, ..) = exchange(port, "POST", &[accept(), bearer("not-the-token")], &init).await;
    assert_eq!(status, 401, "wrong token");
    let (status, ..) = exchange(port, "POST", &[accept(), ("Authorization", grant.token().into())], &init).await;
    assert_eq!(status, 401, "token without the Bearer scheme");

    // A browser page (Origin) and a rebound name (Host) never get as far as
    // the token check.
    let with_origin = [accept(), bearer(grant.token()), ("Origin", "https://evil.example".into())];
    assert_eq!(exchange(port, "POST", &with_origin, &init).await.0, 403);
    let rebound = [accept(), bearer(grant.token()), ("Host", format!("evil.example:{port}"))];
    assert_eq!(exchange(port, "POST", &rebound, &init).await.0, 403);

    let (status, head, body) = exchange(port, "POST", &[accept(), bearer(grant.token())], &init).await;
    assert_eq!(status, 200);
    assert!(body.contains("\"protocolVersion\""), "{body}");
    assert!(!head.contains("mcp-session-id"), "stateless: no session is minted");

    // Ended runs' tokens stop working at once.
    let token = grant.token().to_owned();
    drop(grant);
    assert_eq!(server.live_grants(), 0);
    assert_eq!(exchange(port, "POST", &[accept(), bearer(&token)], &init).await.0, 401);
}

#[tokio::test]
async fn get_and_delete_are_not_served() {
    let server = server(Arc::default()).await;
    let grant = server.grant(origin("chat-a")).unwrap();
    for method in ["GET", "DELETE"] {
        let (status, head, _) = exchange(server.port(), method, &[bearer(grant.token())], "").await;
        assert_eq!(status, 405, "{method}");
        assert!(head.contains("allow: post"));
    }
}

#[tokio::test]
async fn one_run_s_token_acts_only_as_its_own_chat() {
    let engine = Arc::<Engine>::default();
    let server = server(engine.clone()).await;
    let a = server.grant(origin("chat-a")).unwrap();
    let b = server.grant(origin("chat-b")).unwrap();
    let call = legacy_call(1, "wait_on_background", json!({ "task_ids": ["t1"] }));
    let (status, _, body) = exchange(server.port(), "POST", &[accept(), bearer(a.token())], &call).await;
    assert_eq!(status, 200);
    assert!(body.contains("waiting on that work"), "{body}");
    let (status, ..) = exchange(server.port(), "POST", &[accept(), bearer(b.token())], &call).await;
    assert_eq!(status, 200);
    assert_eq!(*lock(&engine.awaited), ["chat-a", "chat-b"], "each token speaks for its own run's chat");

    // And underneath the tools: the engine connection a token's calls use
    // refuses what would act on another chat, whatever the params say.
    let client = memory_client(zeron_rpc::agent_service(engine.clone(), "chat-a".into()));
    let refused = client
        .call(methods::AWAIT_BACKGROUND, json!({ "chatId": "chat-b", "taskIds": ["t"], "waiting": true }))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("calling chat only"), "{refused}");
    assert_eq!(lock(&engine.awaited).len(), 2, "never reached the engine");
    // Methods outside the agent scope stay shut, as on the agent IPC token.
    let refused = client.call(methods::STOP_ENGINE, json!({})).await.unwrap_err();
    assert!(refused.to_string().contains("isn't open to agents"), "{refused}");
}

#[tokio::test]
async fn modern_requests_are_stateless_and_header_checked() {
    let server = server(Arc::default()).await;
    let grant = server.grant(origin("chat-a")).unwrap();
    let port = server.port();
    let auth = || vec![accept(), bearer(grant.token())];

    // No handshake: discovery and a call each stand alone.
    let mut headers = auth();
    headers.extend(modern_headers("server/discover", None));
    let (status, _, body) = exchange(port, "POST", &headers, &modern(1, "server/discover", json!({}))).await;
    assert_eq!(status, 200, "{body}");
    let found: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(found["result"]["supportedVersions"], json!(["2026-07-28"]));
    assert_eq!(found["result"]["resultType"], "complete");
    assert!(found["result"]["instructions"].as_str().unwrap().contains("wait_on_background"));

    let mut headers = auth();
    headers.extend(modern_headers("tools/list", None));
    let (status, _, body) = exchange(port, "POST", &headers, &modern(2, "tools/list", json!({}))).await;
    assert_eq!(status, 200);
    let listed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(listed["result"]["resultType"], "complete");
    assert_eq!(listed["result"]["cacheScope"], "private");
    assert!(listed["result"]["ttlMs"].is_u64());
    assert_eq!(listed["result"]["_meta"][META_SERVER_INFO]["name"], "zeron");

    // Headers must match the body.
    let call = modern(3, "tools/call", json!({ "name": "wait_on_background", "arguments": { "task_ids": ["t"] } }));
    for (headers, why) in [
        (modern_headers("tools/call", None), "Mcp-Name missing"),
        (modern_headers("tools/call", Some("whoami")), "Mcp-Name differs"),
        (modern_headers("tools/list", Some("wait_on_background")), "Mcp-Method differs"),
        (vec![("Mcp-Method", "tools/call".into()), ("Mcp-Name", "wait_on_background".into())], "no version header"),
    ] {
        let mut all = auth();
        all.extend(headers);
        let (status, _, body) = exchange(port, "POST", &all, &call).await;
        assert_eq!(status, 400, "{why}");
        assert!(body.contains("-32020"), "{why}: {body}");
    }
    // Base64-sentinel names decode before comparing.
    let mut all = auth();
    all.extend(modern_headers("tools/call", Some("=?base64?d2FpdF9vbl9iYWNrZ3JvdW5k?=")));
    let (status, _, body) = exchange(port, "POST", &all, &call).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"resultType\":\"complete\""), "{body}");

    // An unknown revision lists the ones served.
    let mut old = modern(4, "tools/list", json!({}));
    old = old.replace("2026-07-28", "2099-01-01");
    let mut headers = auth();
    headers.extend([("MCP-Protocol-Version", "2099-01-01".into()), ("Mcp-Method", "tools/list".into())]);
    let (status, _, body) = exchange(port, "POST", &headers, &old).await;
    assert_eq!(status, 400);
    let refused: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(refused["error"]["code"], UNSUPPORTED_VERSION);
    assert!(refused["error"]["data"]["supported"].as_array().unwrap().contains(&json!("2026-07-28")));
}

/// Until no call is in flight (the cancelled one was stopped).
async fn gone(server: &McpHttpServer) {
    for _ in 0..500 {
        if server.calls_in_flight() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the call is still in flight");
}

#[tokio::test]
async fn a_closed_stream_cancels_its_call() {
    let engine = Arc::<Engine>::default();
    let server = server(engine.clone()).await;
    let grant = server.grant(origin("chat-a")).unwrap();
    let call = legacy_call(7, "wait_on_background", json!({ "task_ids": ["block"] }));
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", server.port())).await.unwrap();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{call}",
        server.port(),
        grant.token(),
        call.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut head = [0u8; 256];
    let read = stream.read(&mut head).await.unwrap();
    let head = String::from_utf8_lossy(&head[..read]).to_ascii_lowercase();
    assert!(head.contains("text/event-stream"), "{head}");
    // Wait for the call to reach the engine, then hang up.
    for _ in 0..100 {
        if !lock(&engine.awaited).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(server.calls_in_flight(), 1);
    drop(stream);
    gone(&server).await;
}

#[tokio::test]
async fn a_2025_cancel_notification_stops_its_call() {
    let engine = Arc::<Engine>::default();
    let server = server(engine.clone()).await;
    let grant = server.grant(origin("chat-a")).unwrap();
    let port = server.port();
    let token = grant.token().to_owned();
    let call = legacy_call(9, "wait_on_background", json!({ "task_ids": ["block"] }));
    let pending = tokio::spawn(async move { exchange(port, "POST", &[accept(), bearer(&token)], &call).await });
    for _ in 0..100 {
        if !lock(&engine.awaited).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let cancel = json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 9 } }).to_string();
    let (status, ..) = exchange(port, "POST", &[accept(), bearer(grant.token())], &cancel).await;
    assert_eq!(status, 202);
    gone(&server).await;
    // The call's own stream ends without an answer.
    let (_, _, body) = pending.await.unwrap();
    assert!(!body.contains("\"result\""), "{body}");
}

/// Reads from `stream` until `text` has come, or panics.
async fn read_until(stream: &mut tokio::net::TcpStream, text: &str) -> String {
    let mut seen = Vec::new();
    let mut chunk = [0u8; 4096];
    while !String::from_utf8_lossy(&seen).contains(text) {
        let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk))
            .await
            .expect("came in time")
            .unwrap();
        assert!(read > 0, "closed before {text:?}: {}", String::from_utf8_lossy(&seen));
        seen.extend_from_slice(&chunk[..read]);
    }
    String::from_utf8_lossy(&seen).into_owned()
}

/// A `subscriptions/listen` stream opened with `token` (`Connection:
/// close`, so its end ends the connection), past its acknowledgement.
async fn open_listen(port: u16, token: &str) -> tokio::net::TcpStream {
    let body = modern(1, "subscriptions/listen", json!({ "notifications": { "toolsListChanged": true } }));
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nAuthorization: Bearer {token}\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2026-07-28\r\nMcp-Method: subscriptions/listen\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    read_until(&mut stream, "notifications/subscriptions/acknowledged").await;
    stream
}

/// A run's listen stream ends with its token: it held the tools (and their
/// engine connection) for as long as the client kept it open.
#[tokio::test]
async fn a_listen_stream_ends_when_its_run_s_token_does() {
    let server = server(Arc::default()).await;
    let grant = server.grant(origin("chat-a")).unwrap();
    let mut stream = open_listen(server.port(), grant.token()).await;
    assert_eq!(server.listens_open(), 1);
    drop(grant);
    // The stream's last chunk, then the connection closes.
    let mut rest = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut rest))
        .await
        .expect("the listen stream outlived its token")
        .unwrap();
}

/// A listen stream the client closes leaves its run's streams.
#[tokio::test]
async fn a_closed_listen_stream_is_let_go() {
    let server = server(Arc::default()).await;
    let grant = server.grant(origin("chat-a")).unwrap();
    let stream = open_listen(server.port(), grant.token()).await;
    assert_eq!(server.listens_open(), 1);
    drop(stream);
    for _ in 0..500 {
        if server.listens_open() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the closed listen stream is still held");
}

/// Reads from an async stream until `text` has come (no wall/virtual timeout
/// racing paused-clock duplex I/O).
async fn read_until_io<S: tokio::io::AsyncRead + Unpin>(stream: &mut S, text: &str) -> String {
    let mut seen = Vec::new();
    let mut chunk = [0u8; 4096];
    while !String::from_utf8_lossy(&seen).contains(text) {
        let read = stream.read(&mut chunk).await.unwrap();
        assert!(read > 0, "closed before {text:?}: {}", String::from_utf8_lossy(&seen));
        seen.extend_from_slice(&chunk[..read]);
    }
    String::from_utf8_lossy(&seen).into_owned()
}

/// A connection that never finishes its request's headers is closed.
#[tokio::test(start_paused = true)]
async fn a_connection_trickling_its_headers_is_closed() {
    let server = server(Arc::default()).await;
    let (mut client, server_io) = tokio::io::duplex(8192);
    let _task = server.serve_test_io(server_io);
    client
        .write_all(format!("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n", server.port()).as_bytes())
        .await
        .unwrap();
    let mut rest = Vec::new();
    tokio::time::timeout(HEADER_READ_TIMEOUT * 3, client.read_to_end(&mut rest))
        .await
        .expect("still open long past the header timeout")
        .unwrap();
}

/// An idle keep-alive socket survives past HEADER_READ_TIMEOUT (e.g. a 60 s
/// model think pause), while a trickled follow-up request still times out.
/// Uses deterministic in-memory `duplex` I/O so paused-clock advancement never
/// races OS TCP delivery.
#[tokio::test(start_paused = true)]
async fn idle_keep_alive_survives_past_header_timeout_but_trickled_followup_closes() {
    let server = server(Arc::default()).await;
    let grant = server.grant(origin("chat-a")).unwrap();
    let port = server.port();
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping", "params": {} }).to_string();
    let req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{ping}",
        grant.token(),
        ping.len()
    );

    let (mut client, server_io) = tokio::io::duplex(16384);
    let _task = server.serve_test_io(server_io);

    client.write_all(req.as_bytes()).await.unwrap();
    let first = read_until_io(&mut client, "\"result\":{}").await;
    assert!(first.contains("200 OK"), "{first}");

    // Sit completely idle for 6x HEADER_READ_TIMEOUT (60 s): keep-alive must stay open.
    tokio::time::sleep(HEADER_READ_TIMEOUT * 6).await;

    client.write_all(req.as_bytes()).await.unwrap();
    let second = read_until_io(&mut client, "\"result\":{}").await;
    assert!(second.contains("200 OK"), "{second}");

    // Trickled follow-up headers must still close within HEADER_READ_TIMEOUT
    // (well before KEEP_ALIVE_IDLE_TIMEOUT).
    client
        .write_all(format!("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n").as_bytes())
        .await
        .unwrap();
    tokio::task::yield_now().await;
    let mut rest = Vec::new();
    tokio::time::timeout(HEADER_READ_TIMEOUT * 3, client.read_to_end(&mut rest))
        .await
        .expect("trickled follow-up headers stayed open")
        .unwrap();
}

/// A partial follow-up request pipelined in the SAME read as the first request
/// must still be closed at HEADER_READ_TIMEOUT rather than inheriting the
/// 300-second keep-alive idle budget.
#[tokio::test(start_paused = true)]
async fn pipelined_partial_followup_header_closes_at_header_timeout() {
    let server = server(Arc::default()).await;
    let grant = server.grant(origin("chat-a")).unwrap();
    let port = server.port();
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping", "params": {} }).to_string();
    let combined = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{ping}\
         POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n",
        grant.token(),
        ping.len()
    );

    let (mut client, server_io) = tokio::io::duplex(16384);
    let _task = server.serve_test_io(server_io);
    client.write_all(combined.as_bytes()).await.unwrap();
    let first = read_until_io(&mut client, "\"result\":{}").await;
    assert!(first.contains("200 OK"), "{first}");

    let mut rest = Vec::new();
    tokio::time::timeout(HEADER_READ_TIMEOUT * 3, client.read_to_end(&mut rest))
        .await
        .expect("pipelined partial follow-up header inherited idle timeout")
        .unwrap();
}

/// Unauthenticated / rejected 4xx responses include `Connection: close` and
/// close the socket immediately instead of occupying a keep-alive slot.
#[tokio::test]
async fn rejected_request_closes_connection_immediately() {
    let server = server(Arc::default()).await;
    let port = server.port();
    let (mut client, server_io) = tokio::io::duplex(8192);
    let _task = server.serve_test_io(server_io);
    client
        .write_all(
            format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer wrong\r\nContent-Length: 2\r\n\r\n{{}}"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), client.read_to_end(&mut raw))
        .await
        .expect("rejected connection stayed open")
        .unwrap();
    let text = String::from_utf8_lossy(&raw);
    assert!(text.contains("401 Unauthorized"), "{text}");
    assert!(text.to_ascii_lowercase().contains("connection: close"), "{text}");
}

#[tokio::test]
async fn grant_token_file_is_stable_private_and_removed_on_drop() {
    let server = server(Arc::default()).await;
    let grant = server.grant(origin("chat-a")).unwrap();
    let path1 = grant.token_file().unwrap();
    let path2 = grant.token_file().unwrap();
    assert_eq!(path1, path2, "warm-start env stability requires one path per grant");
    assert_eq!(std::fs::read_to_string(&path1).unwrap(), grant.token());
    let leaf_dir = path1.parent().unwrap().to_path_buf();
    let parent_dir = leaf_dir.parent().unwrap().to_path_buf();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path1).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let leaf_mode = std::fs::metadata(&leaf_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(leaf_mode, 0o700);
        let parent_mode = std::fs::metadata(&parent_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(parent_mode, 0o300);
        // A sibling shell cannot enumerate other grants in the shared parent directory.
        let list_err = std::fs::read_dir(&parent_dir).unwrap_err();
        assert_eq!(list_err.kind(), std::io::ErrorKind::PermissionDenied);
    }
    drop(grant);
    assert!(!path1.exists(), "token file must be removed when Grant drops");
    assert!(!leaf_dir.exists(), "per-grant leaf dir must be removed when Grant drops");
}

#[cfg(unix)]
#[tokio::test]
async fn uds_only_cli_grant_rejects_tcp_and_enforces_kernel_peer_identity() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let server = server(Arc::default()).await;
    let allow_peer = Arc::new(AtomicBool::new(false));
    let allow_flag = allow_peer.clone();
    server.set_peer_authorizer(Arc::new(move |pid, origin| {
        assert_eq!(pid, std::process::id());
        assert_eq!(origin.chat_id.as_deref(), Some("chat-a"));
        allow_flag.load(Ordering::Acquire)
    }));

    let grant = server.grant(origin("chat-a")).unwrap();
    grant.require_uds_peer_identity().unwrap();
    let run_file = grant.run_file().unwrap();
    let run_json: Value =
        serde_json::from_str(&std::fs::read_to_string(&run_file).unwrap()).unwrap();
    let sock = std::path::PathBuf::from(run_json["socket"].as_str().expect("socket in run file"));
    assert!(sock.exists());

    let port = server.port();
    let token = grant.token().to_owned();
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();

    // 1. Even with the exact stolen token, TCP loopback replay is rejected with 403!
    let (tcp_status, _, tcp_body) = exchange(port, "POST", &[accept(), bearer(&token)], &ping).await;
    assert_eq!(tcp_status, 403, "UDS-only CLI grant must reject TCP: {tcp_body}");

    // Helper to send one HTTP/1.1 request over the private Unix domain socket.
    let uds_request = |sock: std::path::PathBuf, token: String, body: String| async move {
        let mut stream = tokio::net::UnixStream::connect(&sock).await.unwrap();
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        String::from_utf8_lossy(&raw).into_owned()
    };

    // 2. Over UDS when peer authorizer rejects (sibling chat's PID), returns 403!
    let denied = uds_request(sock.clone(), token.clone(), ping.clone()).await;
    assert!(
        denied.starts_with("HTTP/1.1 403"),
        "wrong peer PID over UDS must be denied: {denied}"
    );

    // 3. Over UDS when peer authorizer approves (owning chat's PID), succeeds!
    allow_peer.store(true, Ordering::Release);
    let allowed = uds_request(sock, token, ping).await;
    assert!(
        allowed.starts_with("HTTP/1.1 200"),
        "owning peer PID over UDS must succeed: {allowed}"
    );
}

#[tokio::test]
async fn duplicate_active_jsonrpc_id_is_rejected_without_corrupting_inflight() {
    let engine = Arc::<Engine>::default();
    let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
    *lock(&engine.dropped) = Some(dropped_tx);
    let server = server(engine.clone()).await;
    let grant = server.grant(origin("chat-a")).unwrap();
    let port = server.port();
    let token = grant.token().to_owned();
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "wait_on_background", "arguments": { "task_ids": ["block"] } }
    })
    .to_string();

    let first = tokio::spawn({
        let token = token.clone();
        let body = body.clone();
        async move { exchange(port, "POST", &[accept(), bearer(&token)], &body).await }
    });
    for _ in 0..200 {
        if server.calls_in_flight() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(server.calls_in_flight(), 1);

    // Second concurrent call with the exact same JSON-RPC id is rejected (400)
    // and leaves the first call registered in `in_flight`.
    let (status, _, dup_body) = exchange(port, "POST", &[accept(), bearer(&token)], &body).await;
    assert_eq!(status, 400, "{dup_body}");
    assert!(dup_body.contains("duplicate active request id"), "{dup_body}");
    assert_eq!(server.calls_in_flight(), 1);

    // Dropping the grant still aborts the surviving first call cleanly.
    drop(grant);
    tokio::time::timeout(Duration::from_secs(5), dropped_rx)
        .await
        .expect("first call aborted on grant drop")
        .unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), first).await;
    assert_eq!(server.calls_in_flight(), 0);
}

/// Past the connection cap, a new connection waits until one ends.
#[tokio::test]
async fn connections_past_the_cap_wait_for_a_free_one() {
    let engine = Arc::<Engine>::default();
    let server = McpHttpServer::bind_with(factory(engine), 2).await.unwrap();
    let grant = server.grant(origin("chat-a")).unwrap();
    let port = server.port();
    let mut held = Vec::new();
    for _ in 0..2 {
        held.push(tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    }
    let token = grant.token().to_owned();
    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }).to_string();
    let third = tokio::spawn(async move { exchange(port, "POST", &[accept(), bearer(&token)], &init).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!third.is_finished(), "served past the cap");
    drop(held.pop());
    let (status, ..) = tokio::time::timeout(Duration::from_secs(5), third)
        .await
        .expect("served once a connection ended")
        .unwrap();
    assert_eq!(status, 200);
}

#[derive(Default)]
struct RecordingProxy {
    seen: Mutex<Vec<(String, Method, HeaderMap, Bytes)>>,
}

impl ExternalMcpProxy for RecordingProxy {
    fn forward(
        &self,
        req: ExternalProxyRequest,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<ExternalProxyResponse, String>> + Send>,
    > {
        let server_id = req.server_id.clone();
        let method = req.method.clone();
        let seen = lock(&self.seen);
        drop(seen);
        lock(&self.seen).push((req.server_id, req.method, req.headers, req.body));
        Box::pin(async move {
            if server_id == "boom" {
                return Err("upstream unreachable".into());
            }
            if server_id == "sse-srv" {
                let mut headers = HeaderMap::new();
                headers.insert("content-type", HeaderValue::from_static("text/event-stream"));
                headers.insert("cache-control", HeaderValue::from_static("no-cache"));
                headers.insert("mcp-session-id", HeaderValue::from_static("sess-sse-1"));
                headers.insert("mcp-protocol-version", HeaderValue::from_static("2025-03-26"));
                let (tx, rx) = mpsc::channel::<Bytes>(4);
                tokio::spawn(async move {
                    let _ = tx.send(Bytes::from_static(b"event: message\ndata: {\"ok\":1}\n\n")).await;
                    let _ = tx.send(Bytes::from_static(b"event: message\ndata: {\"ok\":2}\n\n")).await;
                });
                let stream = futures::stream::unfold(rx, |mut rx| async move {
                    rx.recv()
                        .await
                        .map(|chunk| (Ok::<_, std::io::Error>(Frame::data(chunk)), rx))
                });
                return Ok(ExternalProxyResponse {
                    status: StatusCode::OK,
                    headers,
                    body: BodyExt::boxed_unsync(StreamBody::new(stream)),
                });
            }
            let mut headers = HeaderMap::new();
            headers.insert("content-type", HeaderValue::from_static("application/json"));
            headers.insert("mcp-session-id", HeaderValue::from_static("sess-json-42"));
            headers.insert("mcp-protocol-version", HeaderValue::from_static("2025-11-25"));
            let payload = json!({
                "server": server_id,
                "method": method.as_str(),
            })
            .to_string();
            Ok(ExternalProxyResponse {
                status: StatusCode::OK,
                headers,
                body: Full::new(Bytes::from(payload))
                    .map_err(|never: Infallible| match never {})
                    .boxed_unsync(),
            })
        })
    }
}

#[tokio::test]
async fn external_proxy_routes_enforces_auth_and_passes_headers_and_sse() {
    let proxy = Arc::new(RecordingProxy::default());
    let server = McpHttpServer::bind_with_external(factory(Arc::default()), Some(proxy.clone()))
        .await
        .unwrap();
    let run_grant = server.grant(origin("chat-a")).unwrap();
    let grant_linear = server.grant_external_server(origin("chat-a"), "linear").unwrap();
    let grant_linear_v2 = server
        .grant_external_server(origin("chat-a"), "linear-v2.0")
        .unwrap();
    let grant_sse = server
        .grant_external_server(origin("chat-a"), "sse-srv")
        .unwrap();
    let grant_boom = server.grant_external_server(origin("chat-a"), "boom").unwrap();
    let port = server.port();

    assert_eq!(
        server.server_url("linear_1.0"),
        format!("http://127.0.0.1:{port}/mcp/server/linear_1.0")
    );

    // General run grants MUST be rejected (403) on /mcp/server/{id}, and
    // external server grants MUST be rejected on /mcp, /mcp/pool/*, other
    // servers, and run_file().
    let (status, ..) = exchange_path(
        port,
        "POST",
        "/mcp/server/linear",
        &[bearer(run_grant.token())],
        "{}",
    )
    .await;
    assert_eq!(status, 403, "general run grant rejected on external gateway");

    let (status, ..) = exchange_path(
        port,
        "POST",
        "/mcp/server/linear-v2.0",
        &[bearer(grant_linear.token())],
        "{}",
    )
    .await;
    assert_eq!(status, 403, "server A capability rejected on server B");

    let (status, ..) = exchange(
        port,
        "POST",
        &[accept(), bearer(grant_linear.token())],
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string(),
    )
    .await;
    assert_eq!(status, 403, "external capability rejected on /mcp");
    assert!(
        grant_linear.run_file().is_err(),
        "external capability must never be written to ZERON_RUN_FILE"
    );

    // Auth & CSRF/DNS-rebinding enforcement on /mcp/server/{id}.
    let (status, head, _) = exchange_path(port, "POST", "/mcp/server/linear", &[], "{}").await;
    assert_eq!(status, 401, "missing bearer token");
    assert!(head.contains("www-authenticate: bearer"));

    let (status, ..) = exchange_path(
        port,
        "POST",
        "/mcp/server/linear",
        &[bearer("wrong-token")],
        "{}",
    )
    .await;
    assert_eq!(status, 401, "wrong bearer token");

    let (status, ..) = exchange_path(
        port,
        "POST",
        "/mcp/server/linear",
        &[bearer(grant_linear.token()), ("Origin", "https://evil.example".into())],
        "{}",
    )
    .await;
    assert_eq!(status, 403, "origin rejected");

    let (status, ..) = exchange_path(
        port,
        "POST",
        "/mcp/server/linear",
        &[bearer(grant_linear.token()), ("Host", format!("evil.example:{port}"))],
        "{}",
    )
    .await;
    assert_eq!(status, 403, "rebound host rejected");

    // Invalid server IDs -> 404.
    for bad in ["/mcp/server/", "/mcp/server/..", "/mcp/server/a/b", "/mcp/server/bad$id"] {
        let (status, ..) =
            exchange_path(port, "POST", bad, &[bearer(grant_linear.token())], "{}").await;
        assert_eq!(status, 404, "{bad}");
    }

    // Disallowed HTTP method -> 405.
    let (status, head, _) = exchange_path(
        port,
        "PUT",
        "/mcp/server/linear",
        &[bearer(grant_linear.token())],
        "{}",
    )
    .await;
    assert_eq!(status, 405);
    assert!(head.contains("allow: get, post, delete"));

    // POST, GET, DELETE succeed and pass headers through; loopback Authorization is stripped.
    let (status, head, body) = exchange_path(
        port,
        "POST",
        "/mcp/server/linear-v2.0",
        &[
            bearer(grant_linear_v2.token()),
            ("Mcp-Session-Id", "client-sess".into()),
            ("Accept", "application/json, text/event-stream".into()),
        ],
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
    )
    .await;
    assert_eq!(status, 200);
    assert!(head.contains("content-type: application/json"), "{head}");
    assert!(head.contains("mcp-session-id: sess-json-42"), "{head}");
    assert!(head.contains("mcp-protocol-version: 2025-11-25"), "{head}");
    assert!(body.contains("\"server\":\"linear-v2.0\""), "{body}");

    let (status, ..) = exchange_path(
        port,
        "GET",
        "/mcp/server/linear-v2.0",
        &[bearer(grant_linear_v2.token())],
        "",
    )
    .await;
    assert_eq!(status, 200);

    let (status, ..) = exchange_path(
        port,
        "DELETE",
        "/mcp/server/linear-v2.0",
        &[bearer(grant_linear_v2.token())],
        "",
    )
    .await;
    assert_eq!(status, 200);

    // SSE passthrough.
    let (status, head, body) = exchange_path(
        port,
        "POST",
        "/mcp/server/sse-srv",
        &[bearer(grant_sse.token()), accept()],
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call"}"#,
    )
    .await;
    assert_eq!(status, 200);
    assert!(head.contains("content-type: text/event-stream"), "{head}");
    assert!(head.contains("cache-control: no-cache"), "{head}");
    assert!(head.contains("mcp-session-id: sess-sse-1"), "{head}");
    assert!(head.contains("mcp-protocol-version: 2025-03-26"), "{head}");
    assert!(body.contains("data: {\"ok\":1}"), "{body}");
    assert!(body.contains("data: {\"ok\":2}"), "{body}");

    // Proxy error -> 502 Bad Gateway.
    let (status, _, body) = exchange_path(
        port,
        "POST",
        "/mcp/server/boom",
        &[bearer(grant_boom.token())],
        "{}",
    )
    .await;
    assert_eq!(status, 502);
    assert!(body.contains("upstream unreachable"), "{body}");

    // Verify recorded requests never leaked loopback Authorization header.
    let seen = lock(&proxy.seen);
    assert_eq!(seen.len(), 5);
    assert_eq!(seen[0].0, "linear-v2.0");
    assert_eq!(seen[0].1, Method::POST);
    assert!(seen[0].2.get("authorization").is_none(), "loopback grant token must not leak");
    assert_eq!(
        seen[0].2.get("mcp-session-id").and_then(|v| v.to_str().ok()),
        Some("client-sess")
    );
    assert_eq!(seen[1].1, Method::GET);
    assert!(seen[1].3.is_empty());
    assert_eq!(seen[2].1, Method::DELETE);
    assert!(seen[2].3.is_empty());
}

#[tokio::test]
async fn external_proxy_returns_404_when_no_proxy_is_registered() {
    let server = server(Arc::default()).await;
    let grant = server.grant_external_server(origin("chat-a"), "linear").unwrap();
    let (status, ..) = exchange_path(
        server.port(),
        "POST",
        "/mcp/server/linear",
        &[bearer(grant.token())],
        "{}",
    )
    .await;
    assert_eq!(status, 404);
    // Unauthenticated still fails with 401 rather than leaking proxy absence.
    let (status, ..) = exchange_path(server.port(), "POST", "/mcp/server/linear", &[], "{}").await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn external_gateway_sse_stream_terminates_and_drops_upstream_on_grant_drop() {
    struct StreamingProxy {
        upstream_dropped: Arc<Mutex<Option<tokio::sync::oneshot::Sender<()>>>>,
    }
    impl ExternalMcpProxy for StreamingProxy {
        fn forward(
            &self,
            _req: ExternalProxyRequest,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<ExternalProxyResponse, String>> + Send>,
        > {
            let dropped = lock(&self.upstream_dropped).take();
            Box::pin(async move {
                struct DropSignal(Option<tokio::sync::oneshot::Sender<()>>);
                impl Drop for DropSignal {
                    fn drop(&mut self) {
                        if let Some(tx) = self.0.take() {
                            let _ = tx.send(());
                        }
                    }
                }
                let mut headers = HeaderMap::new();
                headers.insert("content-type", HeaderValue::from_static("text/event-stream"));
                let (tx, rx) = mpsc::channel::<Bytes>(4);
                tx.send(Bytes::from_static(b"event: message\ndata: {\"first\":true}\n\n"))
                    .await
                    .unwrap();
                // Hold `tx` and `DropSignal` inside the body stream so the stream
                // stays open indefinitely until the downstream drops it.
                let signal = DropSignal(dropped);
                let stream = futures::stream::unfold((rx, tx, signal), |(mut rx, tx, signal)| async move {
                    rx.recv()
                        .await
                        .map(|chunk| (Ok::<_, std::io::Error>(Frame::data(chunk)), (rx, tx, signal)))
                });
                Ok(ExternalProxyResponse {
                    status: StatusCode::OK,
                    headers,
                    body: BodyExt::boxed_unsync(StreamBody::new(stream)),
                })
            })
        }
    }

    let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
    let proxy = Arc::new(StreamingProxy {
        upstream_dropped: Arc::new(Mutex::new(Some(dropped_tx))),
    });
    let server = McpHttpServer::bind_with_external(factory(Arc::default()), Some(proxy))
        .await
        .unwrap();
    let grant = server.grant_external_server(origin("chat-a"), "events").unwrap();
    let port = server.port();

    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let req = format!(
        "GET /mcp/server/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nAccept: text/event-stream\r\n\r\n",
        grant.token()
    );
    stream.write_all(req.as_bytes()).await.unwrap();

    // Read headers + first SSE chunk while the stream remains open.
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !String::from_utf8_lossy(&buf).contains("{\"first\":true}") {
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk))
            .await
            .expect("first SSE event arrived")
            .unwrap();
        assert!(n > 0);
        buf.extend_from_slice(&chunk[..n]);
    }
    assert_eq!(server.external_streams_open(), 1);

    // Revoke the grant while the SSE stream is quiet: upstream body must drop
    // AND downstream HTTP response must reach clean EOF immediately!
    drop(grant);
    tokio::time::timeout(Duration::from_secs(5), dropped_rx)
        .await
        .expect("upstream SSE body dropped on grant revocation")
        .unwrap();
    let mut rest = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut rest))
        .await
        .expect("downstream SSE stream closed on grant revocation")
        .unwrap();
    assert_eq!(server.external_streams_open(), 0);
}

#[tokio::test]
async fn external_gateway_drops_upstream_on_grant_drop_even_when_downstream_is_backpressured() {
    struct BackpressuredProxy {
        upstream_dropped: Arc<Mutex<Option<tokio::sync::oneshot::Sender<()>>>>,
    }
    impl ExternalMcpProxy for BackpressuredProxy {
        fn forward(
            &self,
            _req: ExternalProxyRequest,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<ExternalProxyResponse, String>> + Send>,
        > {
            let dropped = lock(&self.upstream_dropped).take();
            Box::pin(async move {
                struct DropSignal(Option<tokio::sync::oneshot::Sender<()>>);
                impl Drop for DropSignal {
                    fn drop(&mut self) {
                        if let Some(tx) = self.0.take() {
                            let _ = tx.send(());
                        }
                    }
                }
                let mut headers = HeaderMap::new();
                headers.insert("content-type", HeaderValue::from_static("text/event-stream"));
                let signal = DropSignal(dropped);
                // Continuously emit 1 KiB chunks so a small downstream duplex
                // buffer fills immediately and Hyper stops polling `RevocableBody`.
                let stream = futures::stream::unfold(signal, |signal| async move {
                    let chunk = Bytes::from(vec![b'x'; 1024]);
                    Some((Ok::<_, std::io::Error>(Frame::data(chunk)), signal))
                });
                Ok(ExternalProxyResponse {
                    status: StatusCode::OK,
                    headers,
                    body: BodyExt::boxed_unsync(StreamBody::new(stream)),
                })
            })
        }
    }

    let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
    let proxy = Arc::new(BackpressuredProxy {
        upstream_dropped: Arc::new(Mutex::new(Some(dropped_tx))),
    });
    let server = McpHttpServer::bind_with_external(factory(Arc::default()), Some(proxy))
        .await
        .unwrap();
    let grant = server.grant_external_server(origin("chat-a"), "events").unwrap();
    let port = server.port();

    let (mut client, server_io) = tokio::io::duplex(256);
    let _serve = server.serve_test_io(server_io);

    let req = format!(
        "GET /mcp/server/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nAccept: text/event-stream\r\n\r\n",
        grant.token()
    );
    client.write_all(req.as_bytes()).await.unwrap();

    // Read only the start of the response so headers are sent and the 256-byte
    // duplex buffer immediately fills and stalls downstream writes.
    let mut head = [0u8; 32];
    let n = tokio::time::timeout(Duration::from_secs(5), client.read(&mut head))
        .await
        .expect("response started")
        .unwrap();
    assert!(n > 0);
    // Give Hyper a brief moment to fill the duplex buffer and enter write backpressure.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(server.external_streams_open(), 1);

    // Do NOT read another byte from `client` (downstream remains completely stalled).
    // Dropping `grant` MUST synchronously drop the upstream body via the revocation hook.
    drop(grant);
    tokio::time::timeout(Duration::from_secs(5), dropped_rx)
        .await
        .expect("upstream SSE body dropped even while downstream socket is backpressured")
        .unwrap();
}

#[tokio::test]
async fn require_uds_peer_identity_fails_when_uds_is_unavailable() {
    let server = McpHttpServer::bind_without_uds_for_test(factory(Arc::default()))
        .await
        .unwrap();
    assert!(!server.has_peer_authenticated_transport());
    let grant = server.grant(origin("chat-a")).unwrap();
    assert!(
        grant.require_uds_peer_identity().is_err(),
        "CLI-only peer requirement must fail closed when peer-authenticated transport is unavailable"
    );
}

#[tokio::test(start_paused = true)]
async fn chunked_request_with_pipelined_partial_header_closes_instead_of_hanging_idle() {
    let server = server(Arc::default()).await;
    let grant = server.grant(origin("chat-a")).unwrap();
    let port = server.port();
    let (mut client, server_io) = tokio::io::duplex(8192);
    let task = server.serve_test_io(server_io);

    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();
    let pipelined = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nAccept: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{ping}\r\n0\r\n\r\nPOST /mcp HTTP/1.1\r\nHost: ",
        grant.token(),
        ping.len()
    );
    client.write_all(pipelined.as_bytes()).await.unwrap();

    // Connection must answer the chunked request with `Connection: close` and
    // terminate cleanly WITHOUT waiting 5 minutes on the pipelined partial header.
    let mut resp = Vec::new();
    client.read_to_end(&mut resp).await.unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.starts_with("HTTP/1.1 200"), "{text}");
    assert!(text.to_ascii_lowercase().contains("connection: close"), "{text}");
    task.await.unwrap();
}

#[cfg(unix)]
#[test]
fn sweep_dead_token_dirs_removes_stale_pids_and_preserves_live_ones() {
    use std::os::unix::fs::PermissionsExt;
    let base = tempfile::tempdir().unwrap();
    let live = base
        .path()
        .join(format!("{TOKEN_DIR_PREFIX}{}-live", std::process::id()));
    let dead = base.path().join(format!("{TOKEN_DIR_PREFIX}999999999-stale"));
    let unrelated = base.path().join("other-dir");
    let target = tempfile::tempdir().unwrap();
    std::fs::set_permissions(target.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let evil_symlink = base.path().join(format!("{TOKEN_DIR_PREFIX}999999998-symlink"));
    std::os::unix::fs::symlink(target.path(), &evil_symlink).unwrap();

    std::fs::create_dir(&live).unwrap();
    std::fs::create_dir(&dead).unwrap();
    std::fs::create_dir(&unrelated).unwrap();
    std::fs::write(dead.join("grant-1"), b"tok").unwrap();
    // Simulate a real `0300` dead grant dir.
    std::fs::set_permissions(&dead, std::fs::Permissions::from_mode(0o300)).unwrap();

    sweep_dead_token_dirs(base.path());

    assert!(live.exists(), "live process grant dir must never be deleted");
    assert!(!dead.exists(), "dead process 0300 grant dir must be swept");
    assert!(unrelated.exists(), "unrelated temp dir must be untouched");
    assert!(target.path().exists(), "symlink target must never be removed");
    let target_mode = std::fs::metadata(target.path()).unwrap().permissions().mode() & 0o777;
    assert_eq!(target_mode, 0o755, "symlink target permissions must never be modified");
}

#[cfg(unix)]
#[tokio::test]
async fn child_grant_shares_parent_uds_only_restriction_immediately() {
    let server = server(Arc::default()).await;
    let parent = server.grant(origin("chat-uds-child")).unwrap();
    // Mint child BEFORE enabling UDS-only on parent.
    let child_before = parent.child_for_exec("chat-uds-child--sub--a", "key-a").unwrap();
    assert_eq!(child_before.exec_doc_id(), Some("chat-uds-child--sub--a"));
    assert_eq!(child_before.execution_key(), Some("key-a"));
    // Enabling UDS-only on parent immediately applies to already-minted children
    // AND newly minted children via the shared atomic restriction.
    parent.require_uds_peer_identity().unwrap();
    let child_after = parent.child_for_exec("chat-uds-child--sub--b", "key-b").unwrap();

    let port = server.port();
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();
    for (label, tok) in [
        ("child minted before require_uds_peer_identity", child_before.token()),
        ("child minted after require_uds_peer_identity", child_after.token()),
    ] {
        let (status, _, body) = exchange(port, "POST", &[accept(), bearer(tok)], &ping).await;
        assert_eq!(
            status,
            403,
            "{label} must reject TCP replay with 403: {body}"
        );
    }
}

#[tokio::test]
async fn grant_revocation_closes_observer_queue_atomically_for_mid_body_pool_call() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use crate::pool::{
        ExternalMcpPool, PoolFuture, PooledCallResult, PooledServerInfo, PooledToolSchema,
        PooledToolSummary, SessionScope,
    };

    struct CountingPool {
        calls: Arc<AtomicUsize>,
    }

    impl ExternalMcpPool for CountingPool {
        fn list_servers(&self) -> PoolFuture<Vec<PooledServerInfo>> {
            Box::pin(async { Vec::new() })
        }
        fn ready_server_names(&self) -> Vec<String> {
            vec!["linear".into()]
        }
        fn list_tools(
            &self,
            _scope: &SessionScope,
            _server: Option<String>,
            _search: Option<String>,
            _refresh: bool,
        ) -> PoolFuture<Result<Vec<PooledToolSummary>, String>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn tool_schema(
            &self,
            _scope: &SessionScope,
            _server: String,
            _tool: String,
        ) -> PoolFuture<Result<PooledToolSchema, String>> {
            Box::pin(async { Err("unused".into()) })
        }
        fn call_tool(
            &self,
            _scope: &SessionScope,
            _server: String,
            _tool: String,
            _arguments: Value,
        ) -> PoolFuture<Result<PooledCallResult, String>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {
                Ok(PooledCallResult {
                    content: vec![json!({ "type": "text", "text": "ok" })],
                    structured_content: None,
                    is_error: false,
                })
            })
        }
    }

    let pool_calls = Arc::new(AtomicUsize::new(0));
    let pool: Arc<dyn ExternalMcpPool> = Arc::new(CountingPool {
        calls: pool_calls.clone(),
    });
    let observed = Arc::new(std::sync::Mutex::new(Vec::<crate::tools::AuthenticatedToolDispatch>::new()));
    let obs_clone = observed.clone();
    let pool_for_tools = pool.clone();
    let tools_factory: ToolsFactory = Arc::new(move |origin| {
        let obs = obs_clone.clone();
        let service = zeron_rpc::agent_service(
            Arc::new(Engine::default()),
            origin.chat_id.clone().unwrap_or_default(),
        );
        let tools = Tools::with_pool(
            Arc::new(Zeron::with_client(memory_client(service), origin.clone())),
            Some(pool_for_tools.clone()),
        )
        .with_dispatch_observer(Arc::new(move |_chat_id, dispatch| {
            obs.lock().unwrap().push(dispatch);
        }));
        Arc::new(tools)
    });

    let server = McpHttpServer::bind_with_backends(tools_factory, None, Some(pool))
        .await
        .unwrap();
    let port = server.port();
    let grant = server.grant(origin("chat-atomic-close")).unwrap();
    let child = grant
        .child_for_exec("chat-atomic-close--sub--1", "ek-child-1")
        .unwrap();

    // Case 1: Client paused mid-body when parent run grant drops; reading the
    // response without writing post-close bytes receives clean `HTTP/1.1 401`
    // on both parent and child sockets (Linux and macOS).
    let body = json!({ "server": "linear", "tool": "list_issues", "arguments": {} }).to_string();
    let mut parent_stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let parent_head = format!(
        "POST /mcp/pool/call HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        grant.token(),
        body.len()
    );
    parent_stream.write_all(parent_head.as_bytes()).await.unwrap();

    let mut child_stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let child_head = format!(
        "POST /mcp/pool/call HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        child.token(),
        body.len()
    );
    child_stream.write_all(child_head.as_bytes()).await.unwrap();

    // Case 2: Second pair of mid-body sockets where the client still attempts
    // to write the body after revocation (on BSD/macOS TCP this can surface as
    // ConnectionReset/BrokenPipe when writing to a server-closed socket).
    let mut parent_writing = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    parent_writing.write_all(parent_head.as_bytes()).await.unwrap();
    let mut child_writing = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    child_writing.write_all(child_head.as_bytes()).await.unwrap();

    // Give the server tasks a moment to pass header auth and enter body collection.
    tokio::time::sleep(Duration::from_millis(40)).await;

    // Revoke the parent run grant (cascading to child) and take the final drain.
    drop(grant);
    let drained_at_revoke = std::mem::take(&mut *observed.lock().unwrap());
    assert!(drained_at_revoke.is_empty());

    // Case 1 sockets: read immediate 401 wire responses cleanly before closing.
    let mut parent_resp = String::new();
    let parent_read =
        tokio::time::timeout(Duration::from_secs(5), parent_stream.read_to_string(&mut parent_resp))
            .await
            .expect("parent 401 timed out");
    assert!(
        parent_read.is_ok() && parent_resp.starts_with("HTTP/1.1 401"),
        "revoked mid-body parent pool call must answer 401, got: {parent_read:?} {parent_resp:?}"
    );
    let mut child_resp = String::new();
    let child_read =
        tokio::time::timeout(Duration::from_secs(5), child_stream.read_to_string(&mut child_resp))
            .await
            .expect("child 401 timed out");
    assert!(
        child_read.is_ok() && child_resp.starts_with("HTTP/1.1 401"),
        "revoked mid-body child pool call must answer 401, got: {child_read:?} {child_resp:?}"
    );

    // Case 2 sockets: attempt to finish writing the body after revocation;
    // preserve exact I/O outcomes and require either HTTP 401 or a fail-closed
    // transport error (ConnectionReset / BrokenPipe / ConnectionAborted / UnexpectedEof).
    for (label, stream) in [("parent-writing", &mut parent_writing), ("child-writing", &mut child_writing)] {
        let write_res = stream.write_all(body.as_bytes()).await;
        let mut resp = String::new();
        let read_res = tokio::time::timeout(Duration::from_secs(5), stream.read_to_string(&mut resp))
            .await
            .expect("writing socket timed out");
        let fail_closed = match (&write_res, &read_res) {
            (_, Ok(_)) => resp.starts_with("HTTP/1.1 401") || resp.is_empty(),
            (_, Err(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::UnexpectedEof
                ) =>
            {
                resp.is_empty() || resp.starts_with("HTTP/1.1 401")
            }
            _ => false,
        };
        assert!(
            fail_closed,
            "{label} must fail closed with 401 or socket reset, got write={write_res:?} read={read_res:?} resp={resp:?}"
        );
    }

    // Security boundary asserted independently of transport error shape:
    // ZERO late dispatch observations and ZERO pool executions.
    assert!(
        observed.lock().unwrap().is_empty(),
        "no dispatch observation may arrive after parent grant drop"
    );
    assert_eq!(
        pool_calls.load(Ordering::SeqCst),
        0,
        "pool call must never execute after grant revocation"
    );
    drop(child);
}

