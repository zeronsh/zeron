use zeron_engine::{Engine, EngineConfig, EngineInfo, HarnessId, WorkspaceScope};
use zeron_rpc::{connect_ipc, connect_ws, methods};

fn config(data_dir: &std::path::Path, ipc_port: u16) -> EngineConfig {
    EngineConfig {
        data_dir: data_dir.to_path_buf(),
        ipc_port,
        default_harness: HarnessId::Mock,
    }
}

#[tokio::test]
async fn headless_stop_rpc_drains_the_daemon_and_releases_ipc() {
    let dir = tempfile::tempdir().unwrap();
    let port = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let engine_config = config(dir.path(), port);
    let daemon = tokio::spawn(Engine::new(engine_config).run());

    let client = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Ok(client) = connect_ipc(port, Some(dir.path())).await {
                break client;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("headless IPC did not start");

    let token_file = zeron_rpc::ipc_auth::token_path(dir.path());
    assert!(
        token_file.is_file(),
        "headless start must publish its IPC token"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&token_file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "IPC token must be owner-only");
    }
    let url = format!("ws://127.0.0.1:{port}");
    assert!(
        connect_ws(&url, None).await.is_err(),
        "a dial without the token must be refused"
    );
    assert!(
        connect_ws(&url, Some("0000")).await.is_err(),
        "a dial with a wrong token must be refused"
    );

    assert_eq!(
        client
            .call(methods::STOP_ENGINE, serde_json::json!({}))
            .await
            .unwrap(),
        serde_json::json!({ "ok": true })
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), daemon)
        .await
        .expect("headless engine did not stop")
        .expect("headless task panicked")
        .expect("headless shutdown failed");

    tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .expect("headless IPC port remained occupied after shutdown");
}

#[tokio::test]
async fn headless_uses_the_local_profile_and_leaves_saved_accounts_intact() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session.json");
    let saved = r#"{"refreshToken":"legacy-test","user":{"id":"user_1","email":"u@example.com"},"orgId":"org_1"}"#;
    std::fs::write(&session, saved).unwrap();
    let port = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await.unwrap().local_addr().unwrap().port();
    let engine_config = config(dir.path(), port);
    let daemon = tokio::spawn(Engine::new(engine_config).run());
    let client = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Ok(client) = connect_ipc(port, Some(dir.path())).await {
                break client;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("headless IPC did not start");
    let info: EngineInfo = client.call_as(methods::ENGINE_INFO, serde_json::json!({})).await.unwrap();
    assert_eq!(info.workspace_scope, WorkspaceScope::Local);
    assert!(client.call(methods::SIGN_OUT, serde_json::json!({})).await.is_err());
    client.call(methods::STOP_ENGINE, serde_json::json!({})).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), daemon)
        .await.unwrap().unwrap().unwrap();
    assert_eq!(std::fs::read_to_string(&session).unwrap(), saved);
    assert!(dir.path().join("profiles/local").is_dir());
}
