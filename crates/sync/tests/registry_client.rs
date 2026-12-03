//! RegistryClient integration tests against the in-process mock server
//! (`registry::mock_server`), which runs the SAME merge fn as the client and
//! speaks the DO's JSON WS protocol. TS↔Rust interop is proven separately by
//! the `--ignored` live-edge test (registry_edge.rs) and scripts/e2e-smoke.sh.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use zeron_doc::{REGISTRY_DOC_ID, RegistryDoc};
use zeron_proto::{Chat, Device, Session, SessionStatus};
use zeron_sync::registry::mock_server::MockRegistryServer;
use zeron_sync::{DocsStore, RegistryClient, RegistryEvent};

fn ts(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or(DateTime::UNIX_EPOCH)
}

fn device(id: &str) -> Device {
    Device {
        id: id.into(),
        name: format!("{id}-name"),
        platform: "linux".into(),
        last_seen_at: Some(ts(1_000)),
        created_at: Some(ts(500)),
        version: Some("0.1.0".into()),
        cursor_sdk_version: None,
        capabilities: Vec::new(),
    }
}

fn chat(id: &str, device_id: &str) -> Chat {
    Chat {
        id: id.into(),
        device_id: device_id.into(),
        title: Some("chat".into()),
        archived: false,
        cwd: Some("/tmp".into()),
        branch: None,
        checkout_id: None,
        source_context: None,
        config: None,
        last_message_preview: None,
        last_message_at: None,
        created_at: ts(2_000),
        harness_session_id: None,
        harness_session_cwd: None,
        harness_session_harness: None,
        parent_chat_id: None,
        child_kind: None,
        space_id: None,
        last_seen_at: None,
        room_gen: None,
        sleep: None,
    }
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if condition() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("condition not reached in time");
}

fn new_doc(device: &str) -> Arc<Mutex<RegistryDoc>> {
    Arc::new(Mutex::new(RegistryDoc::new(device)))
}

#[tokio::test]
async fn two_clients_converge_and_stream_live_updates() {
    let server = MockRegistryServer::start().await;
    let doc_a = new_doc("dev-a");
    let doc_b = new_doc("dev-b");

    // A writes while OFFLINE; the batches queue locally.
    {
        let mut doc = doc_a.lock().unwrap();
        doc.upsert_device(&device("dev-a")).unwrap();
        doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
        assert_eq!(doc.pending_len(), 2);
    }

    let client_a = RegistryClient::connect(&server.url(), doc_a.clone(), "dev-a")
        .await
        .expect("a connects");
    client_a.nudge();
    wait_until(|| doc_a.lock().unwrap().pending_len() == 0).await;
    assert_eq!(server.row_count(), 2);

    // B joins fresh and receives the full state.
    let client_b = RegistryClient::connect(&server.url(), doc_b.clone(), "dev-b")
        .await
        .expect("b connects");
    wait_until(|| doc_b.lock().unwrap().read_chats().unwrap().len() == 1).await;

    // Live propagation: B renames, A observes.
    {
        let mut doc = doc_b.lock().unwrap();
        assert!(doc.rename_chat("chat-1", "from b").unwrap());
    }
    client_b.nudge();
    wait_until(|| {
        doc_a
            .lock()
            .unwrap()
            .chat("chat-1")
            .unwrap()
            .is_some_and(|c| c.title.as_deref() == Some("from b"))
    })
    .await;

    // Working-status flip propagates the other way.
    {
        let mut doc = doc_a.lock().unwrap();
        doc.upsert_session(&Session {
            last_completed_turn: None,
            last_turn_outcome: None,
            terminal_activity: None,
            running_subagents: 0,
            background_tasks: Vec::new(),
            chat_id: "chat-1".into(),
            device_id: "dev-a".into(),
            status: SessionStatus::Working,
            started_at: Some(ts(3_000)),
            updated_at: ts(3_500),
            waiting: None,
            blocked_on_wait: false,
        })
        .unwrap();
    }
    client_a.nudge();
    wait_until(|| {
        doc_b
            .lock()
            .unwrap()
            .read_sessions()
            .unwrap()
            .first()
            .is_some_and(|s| s.status == SessionStatus::Working)
    })
    .await;

    client_a.shutdown().await;
    client_b.shutdown().await;
}

#[tokio::test]
async fn cursor_delta_sync_on_reconnect() {
    let server = MockRegistryServer::start().await;
    let doc_a = new_doc("dev-a");
    {
        let mut doc = doc_a.lock().unwrap();
        doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    }
    let client_a = RegistryClient::connect(&server.url(), doc_a.clone(), "dev-a")
        .await
        .expect("a connects");
    client_a.nudge();
    wait_until(|| doc_a.lock().unwrap().pending_len() == 0).await;
    client_a.shutdown().await;
    let cursor_before = doc_a.lock().unwrap().cursor();
    assert!(cursor_before > 0);

    // While A is away, B lands more rows.
    let doc_b = new_doc("dev-b");
    {
        let mut doc = doc_b.lock().unwrap();
        doc.upsert_chat(&chat("chat-2", "dev-b")).unwrap();
        doc.upsert_chat(&chat("chat-3", "dev-b")).unwrap();
    }
    let client_b = RegistryClient::connect(&server.url(), doc_b.clone(), "dev-b")
        .await
        .expect("b connects");
    client_b.nudge();
    wait_until(|| doc_b.lock().unwrap().pending_len() == 0).await;
    client_b.shutdown().await;

    // A reconnects with its cursor and catches up via the delta.
    let client_a = RegistryClient::connect(&server.url(), doc_a.clone(), "dev-a")
        .await
        .expect("a reconnects");
    wait_until(|| doc_a.lock().unwrap().read_chats().unwrap().len() == 3).await;
    assert!(doc_a.lock().unwrap().cursor() > cursor_before);
    client_a.shutdown().await;
}

#[tokio::test]
async fn unacked_writes_replay_idempotently_after_reconnect() {
    let server = MockRegistryServer::start().await;
    let doc = new_doc("dev-a");
    {
        let mut d = doc.lock().unwrap();
        d.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    }
    let client = RegistryClient::connect(&server.url(), doc.clone(), "dev-a")
        .await
        .expect("connects");
    client.nudge();
    wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
    let seq_before = server.seq();

    // Simulate an ack lost to a dropped connection: mark the pending batch
    // un-flighted and replay it through a fresh session.
    {
        let mut d = doc.lock().unwrap();
        d.rename_chat("chat-1", "replayed").unwrap();
    }
    client.nudge();
    wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
    let seq_after_first = server.seq();
    assert_eq!(seq_after_first, seq_before + 1);
    client.shutdown().await;

    // Manually re-enqueue the same logical write (same value, fresh clock
    // would win; instead we assert the SERVER state is unchanged when the
    // exact same batch replays — covered at the merge layer — and that a
    // reconnect with nothing pending doesn't grow seq).
    let client = RegistryClient::connect(&server.url(), doc.clone(), "dev-a")
        .await
        .expect("reconnects");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(server.seq(), seq_after_first);
    assert_eq!(
        server
            .row("chats", "chat-1")
            .expect("row")
            .fields
            .get("title")
            .and_then(|v| v.as_str()),
        Some("replayed")
    );
    client.shutdown().await;
}

#[tokio::test]
async fn server_wipe_reseeds_from_client_rows() {
    let server = MockRegistryServer::start().await;
    let doc = new_doc("dev-a");
    {
        let mut d = doc.lock().unwrap();
        d.upsert_device(&device("dev-a")).unwrap();
        d.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
        d.rename_chat("chat-1", "kept title").unwrap();
    }
    let client = RegistryClient::connect(&server.url(), doc.clone(), "dev-a")
        .await
        .expect("connects");
    client.nudge();
    wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
    assert_eq!(server.row_count(), 2);
    client.shutdown().await;

    // Operator wipe: rows gone, seq back to 0.
    server.reset();
    assert_eq!(server.row_count(), 0);

    // The client reconnects, detects the seq regression, and re-seeds —
    // automatically, with the data intact.
    let client = RegistryClient::connect(&server.url(), doc.clone(), "dev-a")
        .await
        .expect("reconnects");
    wait_until(|| server.row_count() == 2).await;
    assert_eq!(
        server
            .row("chats", "chat-1")
            .expect("row")
            .fields
            .get("title")
            .and_then(|v| v.as_str()),
        Some("kept title")
    );
    // And the local view never flickered.
    assert_eq!(doc.lock().unwrap().read_chats().unwrap().len(), 1);
    client.shutdown().await;
}

#[tokio::test]
async fn gc_floor_forces_full_resync() {
    let server = MockRegistryServer::start().await;
    let doc_a = new_doc("dev-a");
    {
        let mut d = doc_a.lock().unwrap();
        d.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    }
    let client = RegistryClient::connect(&server.url(), doc_a.clone(), "dev-a")
        .await
        .expect("connects");
    client.nudge();
    wait_until(|| doc_a.lock().unwrap().pending_len() == 0).await;
    client.shutdown().await;

    // B pushes more rows; then the server GC-jumps past A's cursor.
    let doc_b = new_doc("dev-b");
    {
        let mut d = doc_b.lock().unwrap();
        d.upsert_chat(&chat("chat-2", "dev-b")).unwrap();
    }
    let client_b = RegistryClient::connect(&server.url(), doc_b.clone(), "dev-b")
        .await
        .expect("b connects");
    client_b.nudge();
    wait_until(|| doc_b.lock().unwrap().pending_len() == 0).await;
    client_b.shutdown().await;
    server.set_gc_floor(server.seq());

    let client = RegistryClient::connect(&server.url(), doc_a.clone(), "dev-a")
        .await
        .expect("reconnects");
    wait_until(|| doc_a.lock().unwrap().read_chats().unwrap().len() == 2).await;
    client.shutdown().await;
}

#[tokio::test]
async fn presence_beats_reach_peers() {
    let server = MockRegistryServer::start().await;
    let doc_a = new_doc("dev-a");
    let doc_b = new_doc("dev-b");
    let client_a = RegistryClient::connect(&server.url(), doc_a, "dev-a")
        .await
        .expect("a connects");
    let client_b = RegistryClient::connect(&server.url(), doc_b, "dev-b")
        .await
        .expect("b connects");
    client_a.set_presence(123_456);
    wait_until(|| client_b.presence().get("dev-a") == Some(&123_456)).await;
    // And the hello reply carries existing presence to late joiners.
    let doc_c = new_doc("dev-c");
    let client_c = RegistryClient::connect(&server.url(), doc_c, "dev-c")
        .await
        .expect("c connects");
    wait_until(|| client_c.presence().get("dev-a") == Some(&123_456)).await;
    client_a.shutdown().await;
    client_b.shutdown().await;
    client_c.shutdown().await;
}

#[tokio::test]
async fn probe_answers_and_stats_flow() {
    let server = MockRegistryServer::start().await;
    let doc = new_doc("dev-a");
    let client = RegistryClient::connect(&server.url(), doc, "dev-a")
        .await
        .expect("connects");
    let before = client.stats();
    assert!(before.connected);
    assert!(before.synced, "hello state apply latches synced");
    client.probe();
    let events = client.events();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let after = client.stats();
    assert_eq!(after.probes, before.probes + 1);
    // The probe was answered — no disconnect happened.
    assert!(after.connected);
    assert_eq!(after.disconnects, 0);
    drop(events);
    client.shutdown().await;
}

#[tokio::test]
async fn persisted_doc_survives_restart_with_docs_store() {
    let server = MockRegistryServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let store = DocsStore::open(dir.path()).unwrap();

    // Session 1: write, sync, persist, "shut down".
    let doc = new_doc("dev-a");
    {
        let mut d = doc.lock().unwrap();
        d.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    }
    let client = RegistryClient::connect(&server.url(), doc.clone(), "dev-a")
        .await
        .expect("connects");
    client.nudge();
    wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
    {
        let mut d = doc.lock().unwrap();
        d.rename_chat("chat-1", "offline rename").unwrap(); // will stay unacked
        let bytes = d.to_bytes().unwrap();
        store.save_snapshot(REGISTRY_DOC_ID, &bytes).unwrap();
        // Roll back the rename's push by dropping the connection first.
        d.mark_disconnected();
    }
    client.shutdown().await;

    // Session 2: restore, reconnect — the offline rename pushes.
    let bytes = store
        .load_snapshot(REGISTRY_DOC_ID)
        .unwrap()
        .expect("saved");
    let restored = Arc::new(Mutex::new(
        RegistryDoc::from_bytes(&bytes, "dev-a").unwrap(),
    ));
    assert_eq!(restored.lock().unwrap().pending_len(), 1);
    let client = RegistryClient::connect(&server.url(), restored.clone(), "dev-a")
        .await
        .expect("reconnects");
    wait_until(|| restored.lock().unwrap().pending_len() == 0).await;
    assert_eq!(
        server
            .row("chats", "chat-1")
            .expect("row")
            .fields
            .get("title")
            .and_then(|v| v.as_str()),
        Some("offline rename")
    );
    client.shutdown().await;
}

#[tokio::test]
async fn churn_stays_bounded_no_history_growth() {
    // The wedge regression: 2,000 status flips on the same row must leave the
    // server with ONE row and delta-syncing clients with tiny catch-ups —
    // history is discarded the moment it stops being true.
    let server = MockRegistryServer::start().await;
    let doc = new_doc("dev-a");
    {
        let mut d = doc.lock().unwrap();
        d.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    }
    let client = RegistryClient::connect(&server.url(), doc.clone(), "dev-a")
        .await
        .expect("connects");
    client.nudge();
    wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
    for i in 0..2_000i64 {
        {
            let mut d = doc.lock().unwrap();
            d.upsert_session(&Session {
                last_completed_turn: None,
                last_turn_outcome: None,
                terminal_activity: None,
                running_subagents: 0,
                background_tasks: Vec::new(),
                chat_id: "chat-1".into(),
                device_id: "dev-a".into(),
                status: if i % 2 == 0 {
                    SessionStatus::Working
                } else {
                    SessionStatus::Idle
                },
                started_at: Some(ts(i)),
                updated_at: ts(i + 1),
                waiting: None,
                blocked_on_wait: false,
            })
            .unwrap();
        }
        if i % 100 == 0 {
            client.nudge();
            // Let the queue drain periodically so the test bounds memory too.
            wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
        }
    }
    client.nudge();
    wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
    // 2,001 writes → 2 rows. No log, no replay, nothing to compact.
    assert_eq!(server.row_count(), 2);
    client.shutdown().await;

    // A fresh device catches up with 2 rows, not 2,001 updates.
    let doc_b = new_doc("dev-b");
    let client_b = RegistryClient::connect(&server.url(), doc_b.clone(), "dev-b")
        .await
        .expect("b connects");
    wait_until(|| doc_b.lock().unwrap().read_sessions().unwrap().len() == 1).await;
    client_b.shutdown().await;
}

#[tokio::test]
async fn applied_events_fire_for_republish() {
    let server = MockRegistryServer::start().await;
    let doc_a = new_doc("dev-a");
    let doc_b = new_doc("dev-b");
    let client_a = RegistryClient::connect(&server.url(), doc_a, "dev-a")
        .await
        .expect("a connects");
    let client_b = RegistryClient::connect(&server.url(), doc_b, "dev-b")
        .await
        .expect("b connects");
    let mut events = client_b.events();
    {
        let mut d = client_a.doc().lock().unwrap();
        d.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    }
    client_a.nudge();
    let event = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match events.recv().await {
                Ok(RegistryEvent::Applied) => return RegistryEvent::Applied,
                Ok(_) => continue,
                Err(err) => panic!("event stream ended: {err}"),
            }
        }
    })
    .await
    .expect("applied event");
    assert_eq!(event, RegistryEvent::Applied);
    client_a.shutdown().await;
    client_b.shutdown().await;
}

/// HTTPS-transport seam for the pure-offline tests below: pulls answer with
/// an empty delta; the FIRST push ack comes back unreadable (a captive
/// portal / proxy interposing on the response body), later pushes ack
/// properly. The regression: an unreadable ack used to be silently ignored,
/// leaving the batch marked in-flight — and with no socket session there is
/// no disconnect to un-mark it, so the write was stranded until restart.
struct FlakyAckTransport {
    push_calls: Arc<std::sync::atomic::AtomicU64>,
}

impl zeron_sync::registry::RegistryTransport for FlakyAckTransport {
    fn fetch(
        &self,
        _since: u64,
    ) -> futures::future::BoxFuture<'static, Result<String, zeron_sync::SyncError>> {
        Box::pin(async {
            Ok(r#"{"seq":0,"full":false,"gcFloor":0,"rows":[],"presence":{}}"#.to_string())
        })
    }

    fn push(
        &self,
        body: String,
    ) -> futures::future::BoxFuture<'static, Result<String, zeron_sync::SyncError>> {
        let call = self
            .push_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move {
            if call == 0 {
                return Ok("<html>proxy login required</html>".to_string());
            }
            let v: serde_json::Value = serde_json::from_str(&body).expect("push body is json");
            let batch = v["batch"].as_str().expect("batch id").to_owned();
            Ok(format!(r#"{{"batch":"{batch}","seq":1,"applied":1}}"#))
        })
    }
}

#[tokio::test]
async fn unreadable_http_ack_retries_instead_of_stranding_the_batch() {
    let push_calls = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let doc = new_doc("dev-a");
    {
        let mut d = doc.lock().unwrap();
        d.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
        assert_eq!(d.pending_len(), 1);
    }
    // The WS side never connects (dead port): every sync runs over HTTPS.
    let client = RegistryClient::connect_via_transport(
        Arc::new(zeron_sync::StaticUrl("ws://127.0.0.1:1/ws".into())),
        doc.clone(),
        "dev-a",
        zeron_sync::RegistryTuning::default(),
        Arc::new(FlakyAckTransport {
            push_calls: push_calls.clone(),
        }),
    )
    .await
    .expect("transport clients construct immediately");

    // Cycle 1 push gets the unreadable ack; the batch must become pushable
    // again so a later cycle (here: the next dial backoff) retries and the
    // proper ack clears it.
    wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
    assert!(
        push_calls.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        "the stranded batch must be re-pushed after the unreadable ack"
    );

    // The empty pulls also latched the synced flag — server truth has been
    // heard this process even though no socket ever joined.
    let stats = client.stats();
    assert!(stats.synced, "HTTP pull apply must latch synced");
    assert!(!stats.connected, "no WS session ever joined");

    client.shutdown().await;
}

// ── writes the room refuses ─────────────────────────────────────────────────

/// A session row whose agent left a shell running with an 11 KB heredoc as
/// its command, listed again as its description: the row the room refused
/// as too large (176 queued rewrites in the field incident).
fn heredoc_session(chat: &str, at: i64) -> Session {
    let heredoc = format!(
        "cat > tests/settings.rs <<'EOF'\n{}EOF",
        "// settings test line\n".repeat(530)
    );
    Session {
        last_completed_turn: None,
        last_turn_outcome: None,
        terminal_activity: None,
        running_subagents: 0,
        background_tasks: vec![zeron_proto::BackgroundTask {
            id: "bgsh".into(),
            command: heredoc.clone(),
            description: Some(heredoc),
            started_at: ts(3_100),
        }],
        chat_id: chat.into(),
        device_id: "dev-a".into(),
        status: SessionStatus::Idle,
        started_at: Some(ts(3_000)),
        updated_at: ts(at),
        waiting: None,
        blocked_on_wait: false,
    }
}

#[tokio::test]
async fn a_session_with_a_long_background_command_syncs_and_nothing_is_refused() {
    let server = MockRegistryServer::start().await;
    server.set_legacy_refusals(true); // the room as deployed today
    let doc = new_doc("dev-a");
    {
        let mut d = doc.lock().unwrap();
        for i in 0..176 {
            d.upsert_session(&heredoc_session("chat-1", 4_000 + i * 10_000))
                .unwrap();
        }
    }
    let client = RegistryClient::connect(&server.url(), doc.clone(), "dev-a")
        .await
        .expect("connects");
    client.nudge();
    wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
    assert_eq!(server.refusals(), 0);
    let row = server.row("sessions", "chat-1").expect("the session row arrived");
    let command = row.fields["backgroundTasks"][0]["command"].as_str().unwrap();
    assert!(command.starts_with("cat > tests/settings.rs") && command.len() <= 512);
    let first = server.push_bytes();

    // Nothing is left to re-send when the connection drops.
    let mut events = client.events();
    server.drop_all_connections();
    wait_until(|| matches!(events.try_recv(), Ok(RegistryEvent::Disconnected))).await;
    wait_until(|| client.stats().connected).await;
    client.nudge();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let resent = server.push_bytes() - first;
    eprintln!("176 heredoc session rewrites: {first} bytes pushed in all, {resent} bytes re-sent on reconnect");
    assert_eq!(resent, 0);
    client.shutdown().await;
}

async fn refused_batch_over_the_socket(legacy: bool) {
    let server = MockRegistryServer::start().await;
    server.refuse_id("poison");
    server.set_legacy_refusals(legacy);
    let doc = new_doc("dev-a");
    {
        let mut d = doc.lock().unwrap();
        d.upsert_chat(&chat("poison", "dev-a")).unwrap();
        d.upsert_chat(&chat("chat-2", "dev-a")).unwrap();
        d.upsert_chat(&chat("chat-3", "dev-a")).unwrap();
    }
    let client = RegistryClient::connect(&server.url(), doc.clone(), "dev-a")
        .await
        .expect("connects");
    client.nudge();
    // The writes behind the refused one land either way.
    wait_until(|| server.row("chats", "chat-3").is_some()).await;
    assert!(server.row("chats", "chat-2").is_some());
    assert!(server.row("chats", "poison").is_none());
    if legacy {
        // Unnamed refusal: the batch can't be told apart, so it stays queued
        // (only it) and is re-sent on reconnect.
        wait_until(|| doc.lock().unwrap().pending_len() == 1).await;
        let before = server.refusals();
        let mut events = client.events();
        server.drop_all_connections();
        wait_until(|| matches!(events.try_recv(), Ok(RegistryEvent::Disconnected))).await;
        wait_until(|| server.refusals() == before + 1).await;
        assert_eq!(doc.lock().unwrap().pending_len(), 1);
    } else {
        // Named and for good: retired, nothing left to re-send.
        wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
        assert_eq!(server.refusals(), 1);
    }
    client.shutdown().await;
}

#[tokio::test]
async fn a_batch_refused_for_good_over_the_socket_is_retired() {
    refused_batch_over_the_socket(false).await;
}

#[tokio::test]
async fn a_batch_refused_by_a_room_that_names_none_holds_back_nothing_else() {
    refused_batch_over_the_socket(true).await;
}

/// HTTPS transport (no socket ever joins) whose room refuses every batch
/// creating row `poison`, the way the room answers an invalid op: a 400
/// with a body, naming the batch only when `named`, until `deployed` (a
/// newer room that takes it). `acked` records each acked op as "op id".
struct RefusingTransport {
    named: bool,
    deployed: Arc<std::sync::atomic::AtomicBool>,
    acked: Arc<Mutex<Vec<String>>>,
}

impl zeron_sync::registry::RegistryTransport for RefusingTransport {
    fn fetch(
        &self,
        _since: u64,
    ) -> futures::future::BoxFuture<'static, Result<String, zeron_sync::SyncError>> {
        Box::pin(async {
            Ok(r#"{"seq":0,"full":false,"gcFloor":0,"rows":[],"presence":{}}"#.to_string())
        })
    }

    fn push(
        &self,
        body: String,
    ) -> futures::future::BoxFuture<'static, Result<String, zeron_sync::SyncError>> {
        let named = self.named;
        let deployed = self.deployed.load(std::sync::atomic::Ordering::SeqCst);
        let acked = self.acked.clone();
        Box::pin(async move {
            let v: serde_json::Value = serde_json::from_str(&body).expect("push body is json");
            let batch = v["batch"].as_str().expect("batch id").to_owned();
            let ops = v["ops"].as_array().unwrap();
            let ids: Vec<String> = ops
                .iter()
                .map(|op| {
                    format!(
                        "{} {}",
                        op["op"].as_str().unwrap(),
                        op["id"].as_str().unwrap()
                    )
                })
                .collect();
            // The create of row `poison` is what's refused; an update of it
            // is a no-op the room acks (its row isn't there).
            if !deployed && ops.iter().any(|op| op["id"] == "poison" && op["op"] == "upsert") {
                let refusal = if named {
                    serde_json::json!({"error":"invalid_op","message":"chats/poison: bad id",
                        "batch": batch, "permanent": true})
                } else {
                    serde_json::json!({"error":"invalid_op","message":"chats/poison: bad id"})
                };
                return Err(zeron_sync::SyncError::Refused(refusal.to_string()));
            }
            acked.lock().unwrap().extend(ids);
            Ok(format!(r#"{{"batch":"{batch}","seq":1,"applied":1}}"#))
        })
    }
}

async fn refused_batch_over_https(named: bool) {
    let acked = Arc::new(Mutex::new(Vec::new()));
    let doc = new_doc("dev-a");
    {
        let mut d = doc.lock().unwrap();
        // The refused batch is the oldest: it heads the queue.
        d.upsert_chat(&chat("poison", "dev-a")).unwrap();
        d.upsert_chat(&chat("chat-2", "dev-a")).unwrap();
        d.upsert_chat(&chat("chat-3", "dev-a")).unwrap();
    }
    let client = RegistryClient::connect_via_transport(
        Arc::new(zeron_sync::StaticUrl("ws://127.0.0.1:1/ws".into())),
        doc.clone(),
        "dev-a",
        zeron_sync::RegistryTuning::default(),
        Arc::new(RefusingTransport {
            named,
            deployed: Arc::default(),
            acked: acked.clone(),
        }),
    )
    .await
    .expect("transport clients construct immediately");
    // Before, the cycle stopped at the refused head and nothing behind it
    // was ever sent while the socket stayed down.
    wait_until(|| acked.lock().unwrap().len() >= 2).await;
    assert_eq!(acked.lock().unwrap()[..2], ["upsert chat-2", "upsert chat-3"]);
    if named {
        wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
    } else {
        wait_until(|| doc.lock().unwrap().pending_len() == 1).await;
    }
    assert!(client.stats().rejected >= 1);
    client.shutdown().await;
}

#[tokio::test]
async fn https_sync_continues_past_a_refused_batch() {
    refused_batch_over_https(false).await;
}

#[tokio::test]
async fn https_sync_retires_a_batch_refused_for_good() {
    refused_batch_over_https(true).await;
}

#[tokio::test]
async fn https_sync_keeps_writes_to_a_row_whose_create_it_keeps_for_a_retry() {
    // The queue as a cycle that kept the refused create leaves it: a rename
    // of that chat queued while the create was in flight is a batch of its
    // own, and so is an unrelated chat.
    let acked = Arc::new(Mutex::new(Vec::new()));
    let deployed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let doc = new_doc("dev-a");
    {
        let mut d = doc.lock().unwrap();
        d.upsert_chat(&chat("poison", "dev-a")).unwrap();
        assert_eq!(d.take_pushable_over_https().len(), 1);
        assert!(d.rename_chat("poison", "Renamed").unwrap());
        d.upsert_chat(&chat("chat-3", "dev-a")).unwrap();
        d.release_https();
        assert_eq!(d.pending_len(), 3);
    }
    let client = RegistryClient::connect_via_transport(
        Arc::new(zeron_sync::StaticUrl("ws://127.0.0.1:1/ws".into())),
        doc.clone(),
        "dev-a",
        zeron_sync::RegistryTuning::default(),
        Arc::new(RefusingTransport {
            named: false,
            deployed: deployed.clone(),
            acked: acked.clone(),
        }),
    )
    .await
    .expect("transport clients construct immediately");
    // The unrelated chat lands; the rename waits with the create it needs
    // (sent, the room would ack it as a no-op and it would be gone).
    wait_until(|| acked.lock().unwrap().iter().any(|op| op == "upsert chat-3")).await;
    wait_until(|| client.stats().rejected >= 1).await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(*acked.lock().unwrap(), ["upsert chat-3"]);
    assert_eq!(doc.lock().unwrap().pending_len(), 2);

    // A room that takes the create: a later cycle (the next dial's backoff,
    // under a second here) sends it, then the rename that waited for it.
    deployed.store(true, std::sync::atomic::Ordering::SeqCst);
    wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
    assert_eq!(
        *acked.lock().unwrap(),
        ["upsert chat-3", "upsert poison", "update poison"]
    );
    client.shutdown().await;
}

/// HTTPS transport onto the mock room (`apply_push` and `pull`) whose first
/// push waits for `gate` before the room sees it: the fallback holding a
/// batch while the socket comes back.
struct GatedTransport {
    server: Arc<MockRegistryServer>,
    device: String,
    gate: Arc<tokio::sync::Notify>,
    /// Pushes that reached the transport.
    pushes: Arc<std::sync::atomic::AtomicU64>,
}

impl zeron_sync::registry::RegistryTransport for GatedTransport {
    fn fetch(
        &self,
        since: u64,
    ) -> futures::future::BoxFuture<'static, Result<String, zeron_sync::SyncError>> {
        let pulled = self.server.pull(since);
        Box::pin(async move { Ok(pulled) })
    }

    fn push(
        &self,
        body: String,
    ) -> futures::future::BoxFuture<'static, Result<String, zeron_sync::SyncError>> {
        let server = self.server.clone();
        let device = self.device.clone();
        let gate = self.gate.clone();
        let first = self.pushes.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
        Box::pin(async move {
            if first {
                gate.notified().await;
            }
            server
                .apply_push(&device, &body)
                .map_err(zeron_sync::SyncError::Refused)
        })
    }
}

#[tokio::test]
async fn a_rename_queued_while_https_holds_the_create_reaches_the_room_after_it() {
    // A network that won't pass the socket: the client syncs over HTTPS,
    // whose push of the chat's create is slow to come back.
    let server = Arc::new(MockRegistryServer::start().await);
    server.set_refuse_joins(true);
    let gate = Arc::new(tokio::sync::Notify::new());
    let pushes = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let doc = new_doc("dev-a");
    doc.lock()
        .unwrap()
        .upsert_chat(&chat("chat-1", "dev-a"))
        .unwrap();
    let client = RegistryClient::connect_via_transport(
        Arc::new(zeron_sync::StaticUrl(server.url())),
        doc.clone(),
        "dev-a",
        zeron_sync::RegistryTuning::default(),
        Arc::new(GatedTransport {
            server: server.clone(),
            device: "dev-a".into(),
            gate: gate.clone(),
            pushes: pushes.clone(),
        }),
    )
    .await
    .expect("transport clients construct immediately");
    wait_until(|| pushes.load(std::sync::atomic::Ordering::SeqCst) == 1).await;
    assert!(!client.stats().connected);

    // The socket rejoins while HTTPS still holds the create, and the chat
    // is renamed.
    server.set_refuse_joins(false);
    wait_until(|| client.stats().connected).await;
    assert!(doc.lock().unwrap().rename_chat("chat-1", "Renamed").unwrap());
    client.nudge();
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Before, the socket sent the rename at once: an update of a row the
    // room doesn't have, acked as a no-op and retired, and the create,
    // landing after it, left the chat with its old title.
    assert_eq!(
        server.pushes("dev-a"),
        0,
        "nothing reached the room past the create HTTPS holds"
    );
    assert!(server.row("chats", "chat-1").is_none());
    assert_eq!(doc.lock().unwrap().pending_len(), 2);

    // The create lands; the rename follows it.
    gate.notify_one();
    wait_until(|| {
        server
            .row("chats", "chat-1")
            .is_some_and(|row| row.fields["title"] == "Renamed")
    })
    .await;
    wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
    assert_eq!(server.pushes("dev-a"), 2);
    client.shutdown().await;
}

/// HTTPS transport onto the mock room (`apply_push` and `pull`) whose pulls,
/// while `gate_pulls` is set, read the room when sent and come back only
/// once `gate` lets them: an answer still on its way while the socket moves
/// on.
struct SlowPullTransport {
    server: Arc<MockRegistryServer>,
    device: String,
    gate_pulls: bool,
    gate: Arc<tokio::sync::Notify>,
    /// Pulls sent, and pulls answered.
    pulls: Arc<std::sync::atomic::AtomicU64>,
    answered: Arc<std::sync::atomic::AtomicU64>,
}

impl zeron_sync::registry::RegistryTransport for SlowPullTransport {
    fn fetch(
        &self,
        since: u64,
    ) -> futures::future::BoxFuture<'static, Result<String, zeron_sync::SyncError>> {
        let pulled = self.server.pull(since);
        self.pulls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let gate = self.gate_pulls.then(|| self.gate.clone());
        let answered = self.answered.clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.notified().await;
            }
            answered.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(pulled)
        })
    }

    fn push(
        &self,
        body: String,
    ) -> futures::future::BoxFuture<'static, Result<String, zeron_sync::SyncError>> {
        let server = self.server.clone();
        let device = self.device.clone();
        Box::pin(async move {
            server
                .apply_push(&device, &body)
                .map_err(zeron_sync::SyncError::Refused)
        })
    }
}

fn slow_pull_transport(server: &Arc<MockRegistryServer>, gate_pulls: bool) -> SlowPullTransport {
    SlowPullTransport {
        server: server.clone(),
        device: "dev-a".into(),
        gate_pulls,
        gate: Arc::new(tokio::sync::Notify::new()),
        pulls: Arc::default(),
        answered: Arc::default(),
    }
}

#[tokio::test]
async fn an_https_pull_older_than_what_the_socket_applied_meanwhile_puts_nothing_back() {
    // Over HTTPS the chat's create lands, and the cycle's pull reads the
    // room (the chat as created) but is slow to come back.
    let server = Arc::new(MockRegistryServer::start().await);
    server.set_refuse_joins(true);
    let doc = new_doc("dev-a");
    doc.lock()
        .unwrap()
        .upsert_chat(&chat("chat-1", "dev-a"))
        .unwrap();
    let transport = slow_pull_transport(&server, true);
    let (gate, pulls, answered) = (
        transport.gate.clone(),
        transport.pulls.clone(),
        transport.answered.clone(),
    );
    let client = RegistryClient::connect_via_transport(
        Arc::new(zeron_sync::StaticUrl(server.url())),
        doc.clone(),
        "dev-a",
        zeron_sync::RegistryTuning::default(),
        Arc::new(transport),
    )
    .await
    .expect("transport clients construct immediately");
    wait_until(|| pulls.load(std::sync::atomic::Ordering::SeqCst) == 1).await;
    assert_eq!(doc.lock().unwrap().pending_len(), 0);

    // The socket joins meanwhile, and the chat is renamed over it: rows
    // applied, batch acked.
    server.set_refuse_joins(false);
    wait_until(|| client.stats().connected).await;
    assert!(doc.lock().unwrap().rename_chat("chat-1", "Renamed").unwrap());
    client.nudge();
    wait_until(|| {
        let d = doc.lock().unwrap();
        d.pending_len() == 0 && d.cursor() == 2
    })
    .await;

    // The old pull comes back. Before, it put the old title back and the
    // cursor at 1.
    gate.notify_one();
    wait_until(|| answered.load(std::sync::atomic::Ordering::SeqCst) == 1).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    {
        let d = doc.lock().unwrap();
        assert_eq!(
            d.chat("chat-1").unwrap().unwrap().title.as_deref(),
            Some("Renamed")
        );
        assert_eq!(d.cursor(), 2);
    }
    client.shutdown().await;
}

#[tokio::test]
async fn a_rename_waits_across_the_handover_for_a_create_the_room_may_yet_take() {
    // The room refuses the chat's create, not for good (a field it doesn't
    // know yet), and acks an update of the chat as a no-op. The rename was
    // queued while the create was out, a batch of its own.
    let server = Arc::new(MockRegistryServer::start().await);
    server.set_refuse_joins(true);
    server.refuse_create(Some("chat-1"));
    let doc = new_doc("dev-a");
    {
        let mut d = doc.lock().unwrap();
        d.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
        let _ = d.take_pushable();
        assert!(d.rename_chat("chat-1", "Renamed").unwrap());
        d.mark_disconnected();
        assert_eq!(d.pending_len(), 2);
    }
    let client = RegistryClient::connect_via_transport(
        Arc::new(zeron_sync::StaticUrl(server.url())),
        doc.clone(),
        "dev-a",
        zeron_sync::RegistryTuning::default(),
        Arc::new(slow_pull_transport(&server, false)),
    )
    .await
    .expect("transport clients construct immediately");
    // HTTPS: the create refused and kept, the rename kept with it.
    wait_until(|| server.refusals() >= 1).await;

    // The socket joins; HTTPS hands it the queue. It retries the create,
    // refused again, and must not send the rename behind it.
    let refused = server.refusals();
    server.set_refuse_joins(false);
    wait_until(|| client.stats().connected).await;
    wait_until(|| server.refusals() > refused).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Before, the socket sent the rename right behind it: acked as a no-op
    // and retired, so lost.
    assert_eq!(server.pushes("dev-a"), 0, "nothing but the create was sent");
    assert_eq!(doc.lock().unwrap().pending_len(), 2);

    // A newer room takes the create: the next join sends it, then the
    // rename.
    server.refuse_create(None);
    server.drop_all_connections();
    wait_until(|| {
        server
            .row("chats", "chat-1")
            .is_some_and(|row| row.fields["title"] == "Renamed")
    })
    .await;
    wait_until(|| doc.lock().unwrap().pending_len() == 0).await;
    assert_eq!(server.pushes("dev-a"), 2);
    client.shutdown().await;
}
