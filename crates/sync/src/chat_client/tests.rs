use std::collections::VecDeque;
use std::sync::Mutex;

use super::*;
use crate::chat_frames::{decode, encode, frame_type};

struct ServerEnd {
    tx: mpsc::Sender<Vec<u8>>,
    rx: mpsc::Receiver<Vec<u8>>,
}

fn pipe_pair() -> (BinPipe, ServerEnd) {
    let (c2s_tx, c2s_rx) = mpsc::channel(64);
    let (s2c_tx, s2c_rx) = mpsc::channel(64);
    (
        BinPipe {
            tx: c2s_tx,
            rx: s2c_rx,
        },
        ServerEnd {
            tx: s2c_tx,
            rx: c2s_rx,
        },
    )
}

struct ChanConnector {
    pipes: Mutex<VecDeque<BinPipe>>,
}

impl BinConnector for ChanConnector {
    fn connect(&self) -> BoxFuture<'static, Result<BinPipe, SyncError>> {
        let pipe = lock(&self.pipes).pop_front();
        Box::pin(async move { pipe.ok_or(SyncError::Closed) })
    }
}

#[derive(Default)]
struct RecordingSink {
    rows: Mutex<Vec<(Vec<u8>, u64)>>,
    replay_rows: Mutex<Vec<u64>>,
    checkpoints: Mutex<Vec<(Vec<u8>, u64)>>,
    cursor_advances: Mutex<Vec<u64>>,
    frontier_contained: std::sync::atomic::AtomicBool,
    verified_cursor: std::sync::atomic::AtomicBool,
    pending_until_checkpoint: std::sync::atomic::AtomicBool,
    ops: Mutex<Vec<String>>,
}

impl ChatDocSink for RecordingSink {
    fn cursor_is_verified(&self) -> bool {
        self.verified_cursor
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn apply_replay_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome {
        lock(&self.replay_rows).push(cursor);
        self.apply_row(bytes, cursor)
    }
    fn apply_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome {
        if self
            .pending_until_checkpoint
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return RowImportOutcome::PendingDependencies;
        }
        lock(&self.rows).push((bytes.to_vec(), cursor));
        lock(&self.ops).push(format!("row@{cursor}"));
        RowImportOutcome::Applied
    }
    fn apply_checkpoint(&self, bytes: &[u8], cursor: u64) -> Result<(), String> {
        self.pending_until_checkpoint
            .store(false, std::sync::atomic::Ordering::Relaxed);
        lock(&self.checkpoints).push((bytes.to_vec(), cursor));
        lock(&self.ops).push(format!("ckpt@{cursor}"));
        Ok(())
    }
    fn contains_frontier(&self, _frontier: &[u8]) -> bool {
        self.frontier_contained
            .load(std::sync::atomic::Ordering::Relaxed)
    }
    fn advance_cursor(&self, cursor: u64) {
        lock(&self.cursor_advances).push(cursor);
    }
}

struct FixedFetcher {
    bytes: Vec<u8>,
    calls: Arc<std::sync::atomic::AtomicU64>,
}

impl CheckpointFetcher for FixedFetcher {
    fn fetch(&self) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let bytes = self.bytes.clone();
        Box::pin(async move { Ok(bytes) })
    }
}

async fn expect_kind(end: &mut ServerEnd, kind: u8) -> wire::WireFrame {
    let bytes = end.rx.recv().await.expect("client hung up");
    let frame = decode(&bytes).expect("client sent undecodable frame");
    assert_eq!(frame.kind, kind, "unexpected protocol frame");
    frame
}

async fn send(end: &ServerEnd, kind: u8, header: serde_json::Value, payload: &[u8]) {
    end.tx.send(encode(kind, &header, payload)).await.unwrap();
}

async fn serve_join(
    end: &mut ServerEnd,
    state: serde_json::Value,
    frontier: &[u8],
    rows: Vec<(u64, &str, Vec<u8>)>,
    expect_exclude: bool,
) -> u64 {
    let hello = expect_kind(end, frame_type::HELLO).await;
    assert!(hello.header["device"].is_string());
    let head_seq = state["headSeq"].as_u64().unwrap();
    send(end, frame_type::STATE, state, frontier).await;
    let req = expect_kind(end, frame_type::ROWS_REQ).await;
    assert_eq!(req.header["excludeOwn"], expect_exclude);
    let after = req.header["after"].as_u64().unwrap();
    for (seq, device, bytes) in rows {
        send(
            end,
            frame_type::ROW,
            serde_json::json!({"seq": seq, "device": device, "batchId": format!("b{seq}")}),
            &bytes,
        )
        .await;
    }
    send(
        end,
        frame_type::ROWS_DONE,
        serde_json::json!({"headSeq": head_seq}),
        &[],
    )
    .await;
    after
}

fn connector(pipes: Vec<BinPipe>) -> Arc<ChanConnector> {
    Arc::new(ChanConnector {
        pipes: Mutex::new(pipes.into_iter().collect()),
    })
}

fn fetcher(bytes: &[u8]) -> (Arc<FixedFetcher>, Arc<std::sync::atomic::AtomicU64>) {
    let calls = Arc::new(std::sync::atomic::AtomicU64::new(0));
    (
        Arc::new(FixedFetcher {
            bytes: bytes.to_vec(),
            calls: calls.clone(),
        }),
        calls,
    )
}

#[test]
fn catch_up_plan_covers_the_decision_table() {
    let state = |head: u64, ckpt: u64| wire::StateHeader {
        head_seq: head,
        seq_floor: ckpt,
        checkpoint_seq: ckpt,
        checkpoint_size: if ckpt > 0 { 1000 } else { 0 },
        row_count: 0,
        row_bytes: 0,
        role: None,
        frozen: None,
    };
    let seeded = wire::StateHeader {
        head_seq: 0,
        seq_floor: 0,
        checkpoint_seq: 0,
        checkpoint_size: 276_000,
        row_count: 0,
        row_bytes: 0,
        role: None,
        frozen: None,
    };
    assert_eq!(
        plan_catch_up(0, &seeded, false),
        CatchUpPlan::CheckpointThenRows { after: 0 }
    );
    assert_eq!(
        plan_catch_up(0, &seeded, true),
        CatchUpPlan::RowsOnly { after: 0 }
    );
    assert_eq!(
        plan_catch_up(0, &state(0, 0), true),
        CatchUpPlan::RowsOnly { after: 0 }
    );
    assert_eq!(
        plan_catch_up(4, &state(9, 0), true),
        CatchUpPlan::RowsOnly { after: 4 }
    );
    assert_eq!(
        plan_catch_up(2, &state(9, 5), true),
        CatchUpPlan::RowsOnly { after: 5 }
    );
    assert_eq!(
        plan_catch_up(7, &state(9, 5), true),
        CatchUpPlan::RowsOnly { after: 7 }
    );
    assert_eq!(
        plan_catch_up(2, &state(9, 5), false),
        CatchUpPlan::CheckpointThenRows { after: 5 }
    );
    assert_eq!(
        plan_catch_up(50, &state(3, 0), true),
        CatchUpPlan::RowsOnly { after: 0 }
    );
}

#[tokio::test(start_paused = true)]
async fn fresh_join_backfills_rows_and_advances_cursor() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, fetch_calls) = fetcher(b"");

    let server = tokio::spawn(async move {
        let after = serve_join(
            &mut end,
            serde_json::json!({"headSeq": 2, "seqFloor": 0, "checkpointSeq": 0,
                "checkpointSize": 0, "rowCount": 2, "rowBytes": 64}),
            &[],
            vec![(1, "dev-b", vec![0xaa]), (2, "dev-b", vec![0xbb])],
            false,
        )
        .await;
        assert_eq!(after, 0);
        end
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");
    let end = server.await.unwrap();

    assert_eq!(
        *lock(&sink.rows),
        vec![(vec![0xaa], 1), (vec![0xbb], 2)],
        "both remote rows imported in seq order"
    );
    assert_eq!(fetch_calls.load(std::sync::atomic::Ordering::Relaxed), 0);
    let stats = client.stats();
    assert!(stats.connected);
    assert_eq!(stats.cursor, 2);
    assert_eq!(*lock(&sink.replay_rows), vec![1, 2]);
    let mut events = client.events();
    send(
        &end,
        frame_type::ROW,
        serde_json::json!({"seq": 3, "device": "dev-b", "batchId": "live"}),
        b"live",
    )
    .await;
    while client.stats().cursor != 3 {
        events.recv().await.unwrap();
    }
    assert_eq!(
        *lock(&sink.replay_rows),
        vec![1, 2],
        "steady-state arrivals must remain live"
    );
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn contained_frontier_skips_the_checkpoint_download() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    sink.frontier_contained
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let (fetch, fetch_calls) = fetcher(b"never");

    let server = tokio::spawn(async move {
        let after = serve_join(
            &mut end,
            serde_json::json!({"headSeq": 8, "seqFloor": 5, "checkpointSeq": 5,
                "checkpointSize": 160_000, "rowCount": 3, "rowBytes": 900}),
            &[1, 2, 3],
            vec![
                (6, "dev-b", vec![6]),
                (7, "dev-b", vec![7]),
                (8, "dev-b", vec![8]),
            ],
            false,
        )
        .await;
        assert_eq!(after, 5);
        end
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");
    server.await.unwrap();

    assert_eq!(fetch_calls.load(std::sync::atomic::Ordering::Relaxed), 0);
    assert!(lock(&sink.checkpoints).is_empty());
    assert_eq!(lock(&sink.rows).len(), 3);
    assert_eq!(client.stats().cursor, 8);
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn missing_frontier_fetches_and_imports_the_checkpoint_first() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, fetch_calls) = fetcher(b"checkpoint-bytes");

    let server = tokio::spawn(async move {
        let after = serve_join(
            &mut end,
            serde_json::json!({"headSeq": 6, "seqFloor": 5, "checkpointSeq": 5,
                "checkpointSize": 16, "rowCount": 1, "rowBytes": 10}),
            &[9, 9, 9],
            vec![(6, "dev-b", vec![6])],
            false,
        )
        .await;
        assert_eq!(after, 5, "rows resume after the checkpoint");
        end
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        2,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");
    server.await.unwrap();

    assert_eq!(fetch_calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_eq!(
        *lock(&sink.checkpoints),
        vec![(b"checkpoint-bytes".to_vec(), 5)]
    );
    assert_eq!(*lock(&sink.rows), vec![(vec![6u8], 6)]);
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn unacked_pushes_survive_reconnect_and_acks_retire_them() {
    let (pipe1, mut end1) = pipe_pair();
    let (pipe2, mut end2) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");

    let empty_state = serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0});

    let s1 = tokio::spawn({
        let state = empty_state.clone();
        async move {
            serve_join(&mut end1, state, &[], vec![], false).await;
            let push = expect_kind(&mut end1, frame_type::PUSH).await;
            let batch_id = push.header["batchId"].as_str().unwrap().to_string();
            assert_eq!(push.payload, vec![0xd1u8]);
            drop(end1);
            batch_id
        }
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe1, pipe2]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");

    client.enqueue_update(vec![0xd1]);
    let first_batch = s1.await.unwrap();
    assert_eq!(
        client.stats().pending_pushes,
        1,
        "unacked batch stays queued"
    );

    let s2 = tokio::spawn({
        let state = empty_state.clone();
        async move {
            serve_join(&mut end2, state, &[], vec![], true).await;
            let push = expect_kind(&mut end2, frame_type::PUSH).await;
            let batch_id = push.header["batchId"].as_str().unwrap().to_string();
            send(
                &end2,
                frame_type::ACK,
                serde_json::json!({"batchId": batch_id, "seq": 1, "dup": false}),
                &[],
            )
            .await;
            (batch_id, end2)
        }
    });
    let (replayed_batch, _keep_alive) = s2.await.unwrap();
    assert_eq!(
        replayed_batch, first_batch,
        "reconnect replays the same batch id"
    );

    let mut events = client.events();
    while client.stats().pending_pushes > 0 {
        let _ = events.recv().await;
    }
    assert_eq!(client.stats().cursor, 1, "ack advanced the cursor");
    assert_eq!(*lock(&sink.cursor_advances), vec![1]);
    client.shutdown().await;
}

struct PendingFetcher;
impl CheckpointFetcher for PendingFetcher {
    fn fetch(&self) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        Box::pin(std::future::pending())
    }
}

#[tokio::test(start_paused = true)]
async fn permanent_rejection_retires_transient_keeps_and_retries() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let empty_state = serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0});

    let server = tokio::spawn(async move {
        serve_join(&mut end, empty_state, &[], vec![], false).await;
        let doomed = expect_kind(&mut end, frame_type::PUSH).await;
        let doomed_id = doomed.header["batchId"].as_str().unwrap().to_string();
        send(
            &end,
            frame_type::ERROR,
            serde_json::json!({"code": "too_large", "message": "push rejected", "batchId": doomed_id}),
            &[],
        )
        .await;
        let quotad = expect_kind(&mut end, frame_type::PUSH).await;
        let quotad_id = quotad.header["batchId"].as_str().unwrap().to_string();
        send(
            &end,
            frame_type::ERROR,
            serde_json::json!({"code": "quota", "message": "later", "batchId": quotad_id}),
            &[],
        )
        .await;
        let replay = expect_kind(&mut end, frame_type::PUSH).await;
        assert_eq!(
            replay.header["batchId"].as_str().unwrap(),
            quotad_id,
            "retry clock replays the SAME quota-limited batch"
        );
        send(
            &end,
            frame_type::ACK,
            serde_json::json!({"batchId": quotad_id, "seq": 1, "dup": false}),
            &[],
        )
        .await;
        end
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");

    let mut events = client.events();
    client.enqueue_update(vec![0xd0]);
    loop {
        if let Ok(ChatEvent::PushRejected) = events.recv().await {
            break;
        }
    }
    assert_eq!(client.stats().pending_pushes, 0, "doomed batch retired");

    client.enqueue_update(vec![0xb0]);
    let _keep = server.await.unwrap();
    while client.stats().pending_pushes > 0 {
        let _ = events.recv().await;
    }
    assert_eq!(client.stats().cursor, 1, "quota batch eventually landed");
    assert!(client.stats().rejected >= 2);
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn oversized_enqueue_is_refused_at_the_door() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let empty_state = serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0});
    let server = tokio::spawn(async move {
        serve_join(&mut end, empty_state, &[], vec![], false).await;
        end
    });
    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink,
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");
    let _keep = server.await.unwrap();

    client.enqueue_update(vec![0u8; 1024 * 1024]);
    let stats = client.stats();
    assert_eq!(stats.pending_pushes, 0, "boundary batch not queued");
    assert_eq!(stats.rejected, 1);
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn shutdown_interrupts_a_hung_checkpoint_fetch() {
    let (pipe1, mut end1) = pipe_pair();
    let (pipe2, mut end2) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let empty_state = serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0});

    let s1 = tokio::spawn(async move {
        serve_join(&mut end1, empty_state, &[], vec![], false).await;
        drop(end1);
    });
    let s2 = tokio::spawn(async move {
        let _hello = expect_kind(&mut end2, frame_type::HELLO).await;
        send(
            &end2,
            frame_type::STATE,
            serde_json::json!({"headSeq": 9, "seqFloor": 5, "checkpointSeq": 5,
                "checkpointSize": 1000, "rowCount": 4, "rowBytes": 40}),
            &[7, 7, 7],
        )
        .await;
        end2
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe1, pipe2]),
        sink,
        Arc::new(PendingFetcher),
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("first join succeeds");
    s1.await.unwrap();
    let _keep = s2.await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    tokio::time::timeout(Duration::from_secs(30), client.shutdown())
        .await
        .expect("shutdown must not hang on a stuck fetch");
}

#[tokio::test(start_paused = true)]
async fn server_reset_is_counted_and_head_seq_stays_honest() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let server = tokio::spawn(async move {
        let after = serve_join(
            &mut end,
            serde_json::json!({"headSeq": 3, "seqFloor": 0, "checkpointSeq": 0,
                "checkpointSize": 0, "rowCount": 3, "rowBytes": 30}),
            &[],
            vec![
                (1, "dev-b", vec![1]),
                (2, "dev-b", vec![2]),
                (3, "dev-b", vec![3]),
            ],
            false,
        )
        .await;
        assert_eq!(after, 0, "meaningless cursor treated as fresh");
        end
    });
    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink,
        fetch,
        "dev-a",
        50,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");
    let _keep = server.await.unwrap();

    let stats = client.stats();
    assert_eq!(stats.server_resets, 1, "reset visible to the host");
    assert_eq!(stats.head_seq, 3, "server view not masked by the cursor");
    assert_eq!(stats.cursor, 3, "cursor re-anchored by the backfill");
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn hung_checkpoint_fetch_fails_the_join_within_deadline() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let server = tokio::spawn(async move {
        let hello = expect_kind(&mut end, frame_type::HELLO).await;
        assert!(hello.header["device"].is_string());
        send(
            &end,
            frame_type::STATE,
            serde_json::json!({"headSeq": 9, "seqFloor": 5, "checkpointSeq": 5,
                "checkpointSize": 1000, "rowCount": 4, "rowBytes": 40}),
            &[7, 7, 7],
        )
        .await;
        end
    });
    let joined = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink,
        Arc::new(PendingFetcher),
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await;
    assert!(joined.is_err(), "hung fetch must not hang the join");
    let _keep = server.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn seeded_at_zero_room_fetches_the_checkpoint() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, fetch_calls) = fetcher(b"seed-checkpoint-bytes");

    let server = tokio::spawn(async move {
        let after = serve_join(
            &mut end,
            serde_json::json!({"headSeq": 0, "seqFloor": 0, "checkpointSeq": 0,
                "checkpointSize": 276_342, "rowCount": 0, "rowBytes": 0}),
            &[7, 7, 7],
            vec![],
            false,
        )
        .await;
        assert_eq!(after, 0);
        end
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");
    let _keep = server.await.unwrap();

    assert_eq!(
        fetch_calls.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "seed checkpoint fetched despite checkpointSeq == 0"
    );
    assert_eq!(
        *lock(&sink.checkpoints),
        vec![(b"seed-checkpoint-bytes".to_vec(), 0)]
    );
    client.shutdown().await;
}

struct GatedFetcher {
    gate: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    bytes: Vec<u8>,
}

impl CheckpointFetcher for GatedFetcher {
    fn fetch(&self) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        let gate = lock(&self.gate).take().expect("single fetch");
        let bytes = self.bytes.clone();
        Box::pin(async move {
            let _ = gate.await;
            Ok(bytes)
        })
    }
}

#[tokio::test]
async fn checkpoint_fetch_overlaps_row_backfill() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (gate_tx, gate_rx) = tokio::sync::oneshot::channel();
    let fetch = Arc::new(GatedFetcher {
        gate: Mutex::new(Some(gate_rx)),
        bytes: b"parallel-checkpoint".to_vec(),
    });

    let server = tokio::spawn(async move {
        let _hello = expect_kind(&mut end, frame_type::HELLO).await;
        send(
            &end,
            frame_type::STATE,
            serde_json::json!({"headSeq": 7, "seqFloor": 0,
                "checkpointSeq": 5, "checkpointSize": 1000,
                "rowCount": 2, "rowBytes": 64}),
            b"frontier",
        )
        .await;
        let req = expect_kind(&mut end, frame_type::ROWS_REQ).await;
        assert_eq!(req.header["after"], 5, "rows resume past the checkpoint");
        send(
            &end,
            frame_type::ROW,
            serde_json::json!({"seq": 6, "device": "dev-b", "batchId": "b6"}),
            b"r6",
        )
        .await;
        send(
            &end,
            frame_type::ROW,
            serde_json::json!({"seq": 7, "device": "dev-b", "batchId": "b7"}),
            b"r7",
        )
        .await;
        send(
            &end,
            frame_type::ROWS_DONE,
            serde_json::json!({"headSeq": 7}),
            &[],
        )
        .await;
        send(
            &end,
            frame_type::ROW,
            serde_json::json!({"seq": 8, "device": "dev-b", "batchId": "live8"}),
            b"live8",
        )
        .await;
        let _ = gate_tx.send(());
        end
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds with rows served before the checkpoint bytes");

    let _end = server.await.unwrap();
    let mut events = client.events();
    while client.stats().cursor != 8 {
        events.recv().await.unwrap();
    }
    assert_eq!(
        *lock(&sink.ops),
        vec!["ckpt@5", "row@6", "row@7", "row@8"],
        "checkpoint imports before any row that buffered during the download"
    );
    assert_eq!(client.stats().cursor, 8);
    assert_eq!(
        *lock(&sink.replay_rows),
        vec![6, 7],
        "buffered backfill keeps its origin after checkpoint download"
    );
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn pending_push_flushes_before_backfill_completes() {
    let (pipe_a, mut end_a) = pipe_pair();
    let (pipe_b, mut end_b) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    sink.frontier_contained
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let (fetch, _) = fetcher(b"");
    let empty_state = serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0});

    let state_b = empty_state.clone();
    let server = tokio::spawn(async move {
        serve_join(&mut end_a, empty_state, &[], vec![], false).await;
        let _push = expect_kind(&mut end_a, frame_type::PUSH).await;
        drop(end_a);

        let _hello = expect_kind(&mut end_b, frame_type::HELLO).await;
        send(&end_b, frame_type::STATE, state_b, &[]).await;
        let _req = expect_kind(&mut end_b, frame_type::ROWS_REQ).await;
        let replay = expect_kind(&mut end_b, frame_type::PUSH).await;
        let batch_id = replay.header["batchId"].as_str().unwrap().to_string();
        send(
            &end_b,
            frame_type::ACK,
            serde_json::json!({"batchId": batch_id, "seq": 1, "dup": false}),
            &[],
        )
        .await;
        send(
            &end_b,
            frame_type::ROWS_DONE,
            serde_json::json!({"headSeq": 1}),
            &[],
        )
        .await;
        end_b
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe_a, pipe_b]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("first join succeeds");

    client.enqueue_update(vec![0xaa]);
    let mut events = client.events();
    while client.stats().pending_pushes > 0 {
        let _ = events.recv().await;
    }
    let _end = server.await.unwrap();
    assert_eq!(
        client.stats().cursor,
        1,
        "early replay acked before ROWS_DONE"
    );
    client.shutdown().await;
}

#[test]
fn empty_frontier_with_real_checkpoint_is_not_contained() {
    let state = wire::StateHeader {
        head_seq: 75,
        seq_floor: 5,
        checkpoint_seq: 5,
        checkpoint_size: 2728,
        row_count: 70,
        row_bytes: 17150,
        role: None,
        frozen: None,
    };
    assert_eq!(
        plan_catch_up(0, &state, false),
        CatchUpPlan::CheckpointThenRows { after: 5 },
        "fresh reader must fetch a present checkpoint when the frontier is unreadable"
    );
}

static PATH_AND_TIMING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct FlakyConnector {
    script: Mutex<VecDeque<Option<BinPipe>>>,
    times: Mutex<Vec<tokio::time::Instant>>,
}

impl FlakyConnector {
    fn new(script: Vec<Option<BinPipe>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into_iter().collect()),
            times: Mutex::new(Vec::new()),
        })
    }
    fn dial_times(&self) -> Vec<tokio::time::Instant> {
        lock(&self.times).clone()
    }
}

impl BinConnector for FlakyConnector {
    fn connect(&self) -> BoxFuture<'static, Result<BinPipe, SyncError>> {
        lock(&self.times).push(tokio::time::Instant::now());
        let slot = lock(&self.script).pop_front().flatten();
        Box::pin(async move { slot.ok_or(SyncError::Closed) })
    }
}

fn empty_state_json() -> serde_json::Value {
    serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0})
}

#[tokio::test(start_paused = true)]
async fn drops_and_refused_dials_deliver_the_push_exactly_once() {
    let _serial = PATH_AND_TIMING.lock().await;
    let (pipe1, mut end1) = pipe_pair();
    let (pipe2, mut end2) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let flaky = FlakyConnector::new(vec![Some(pipe1), None, None, Some(pipe2)]);

    let s1 = tokio::spawn({
        let state = empty_state_json();
        async move {
            serve_join(&mut end1, state, &[], vec![], false).await;
            let push = expect_kind(&mut end1, frame_type::PUSH).await;
            let batch_id = push.header["batchId"].as_str().unwrap().to_string();
            drop(end1);
            batch_id
        }
    });

    let client = ChatClient::connect_with_tuned(
        flaky.clone(),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("first join succeeds");
    let mut events = client.events();

    client.enqueue_update(vec![0xEE]);
    let first_batch = s1.await.unwrap();

    let mut saw_disconnect = false;
    let s2 = tokio::spawn({
        let state = empty_state_json();
        async move {
            serve_join(&mut end2, state, &[], vec![], true).await;
            let push = expect_kind(&mut end2, frame_type::PUSH).await;
            let batch_id = push.header["batchId"].as_str().unwrap().to_string();
            send(
                &end2,
                frame_type::ACK,
                serde_json::json!({"batchId": batch_id, "seq": 1, "dup": false}),
                &[],
            )
            .await;
            (batch_id, end2)
        }
    });
    let (replayed, _keep_alive) = s2.await.unwrap();
    assert_eq!(
        replayed, first_batch,
        "the SAME batch replays — no dupes, no loss"
    );

    while client.stats().pending_pushes > 0 {
        if matches!(events.recv().await, Ok(ChatEvent::Disconnected)) {
            saw_disconnect = true;
        }
    }
    while let Ok(event) = events.try_recv() {
        if matches!(event, ChatEvent::Disconnected) {
            saw_disconnect = true;
        }
    }
    assert!(
        saw_disconnect,
        "the outage must surface as a Disconnected event"
    );
    let stats = client.stats();
    assert_eq!(stats.cursor, 1, "exactly one ack advanced the cursor");
    assert_eq!(*lock(&sink.cursor_advances), vec![1]);
    assert!(
        stats.disconnects >= 1,
        "disconnect counter recorded the drop"
    );
    assert_eq!(
        flaky.dial_times().len(),
        4,
        "exactly the scripted dials: join, two refusals, recovery"
    );
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn connect_and_die_sessions_grow_backoff_until_a_stable_session_resets_it() {
    let _serial = PATH_AND_TIMING.lock().await;
    let mut pipes = Vec::new();
    let mut ends = VecDeque::new();
    for _ in 0..5 {
        let (pipe, end) = pipe_pair();
        pipes.push(Some(pipe));
        ends.push_back(end);
    }
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let flaky = FlakyConnector::new(pipes);

    let server = tokio::spawn(async move {
        for i in 0..4 {
            let mut end = ends.pop_front().unwrap();
            serve_join(&mut end, empty_state_json(), &[], vec![], i > 0).await;
            drop(end);
        }
        let mut end = ends.pop_front().unwrap();
        serve_join(&mut end, empty_state_json(), &[], vec![], true).await;
        tokio::time::sleep(STABLE_RESET + Duration::from_secs(1)).await;
        drop(end);
    });

    let client = ChatClient::connect_with_tuned(
        flaky.clone(),
        sink,
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("first join succeeds");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    while flaky.dial_times().len() < 6 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "dials never happened"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    server.await.unwrap();
    let times = flaky.dial_times();
    let gap = |i: usize| times[i + 1].duration_since(times[i]);
    assert!(
        gap(1) >= Duration::from_millis(400),
        "second redial backed off: {:?}",
        gap(1)
    );
    assert!(
        gap(2) > gap(1),
        "backoff grows across unstable sessions: {:?} vs {:?}",
        gap(2),
        gap(1)
    );
    assert!(
        gap(3) > gap(2),
        "…and keeps growing: {:?} vs {:?}",
        gap(3),
        gap(2)
    );
    let stable_gap = gap(4);
    assert!(
        stable_gap < STABLE_RESET + Duration::from_secs(3),
        "a stable session resets the backoff to base: {stable_gap:?}"
    );
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn os_offline_parks_dials_and_the_online_event_unparks_immediately() {
    let _serial = PATH_AND_TIMING.lock().await;
    let (pipe1, mut end1) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let flaky = FlakyConnector::new(vec![Some(pipe1)]);

    let server = tokio::spawn(async move {
        serve_join(&mut end1, empty_state_json(), &[], vec![], false).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        drop(end1);
    });

    let client = ChatClient::connect_with_tuned(
        flaky.clone(),
        sink,
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");

    crate::wake::set_path_online(false);
    server.await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let dials_before = flaky.dial_times().len();

    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        flaky.dial_times().len(),
        dials_before,
        "no dial attempts while the OS says there is no path"
    );

    let restored_at = tokio::time::Instant::now();
    crate::wake::set_path_online(true);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while flaky.dial_times().len() == dials_before {
        assert!(
            tokio::time::Instant::now() < deadline,
            "online event never un-parked the dialer"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let redial_at = *flaky.dial_times().last().unwrap();
    assert!(
        redial_at.duration_since(restored_at) < Duration::from_secs(2),
        "redial rides the event, not a timer: {:?}",
        redial_at.duration_since(restored_at)
    );
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn live_row_gap_holds_cursor_and_repairs() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");

    let server = tokio::spawn(async move {
        let after = serve_join(
            &mut end,
            serde_json::json!({"headSeq": 1, "seqFloor": 0, "checkpointSeq": 0,
                "checkpointSize": 0, "rowCount": 1, "rowBytes": 32}),
            &[],
            vec![(1, "dev-b", vec![0x01])],
            false,
        )
        .await;
        assert_eq!(after, 0);
        send(
            &end,
            frame_type::ROW,
            serde_json::json!({"seq": 3, "device": "dev-b", "batchId": "b3"}),
            &[0x03],
        )
        .await;
        let req = expect_kind(&mut end, frame_type::ROWS_REQ).await;
        assert_eq!(
            req.header["after"].as_u64().unwrap(),
            1,
            "repair starts at the honest cursor"
        );
        for (seq, bytes) in [(2u64, vec![0x02u8]), (3, vec![0x03])] {
            send(
                &end,
                frame_type::ROW,
                serde_json::json!({"seq": seq, "device": "dev-b", "batchId": format!("b{seq}")}),
                &bytes,
            )
            .await;
        }
        send(
            &end,
            frame_type::ROWS_DONE,
            serde_json::json!({"headSeq": 3}),
            &[],
        )
        .await;
        end
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");
    let end = server.await.unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while client.stats().cursor != 3 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "gap repair never converged the cursor: {:?}",
            client.stats()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        *lock(&sink.rows),
        vec![
            (vec![0x01], 1),
            (vec![0x03], 1),
            (vec![0x02], 2),
            (vec![0x03], 3),
        ],
        "cursor held through the gap and walked by the repair"
    );
    drop(end);
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn checkpointless_amnesty_refetches_from_zero() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");

    let server = tokio::spawn(async move {
        let after = serve_join(
            &mut end,
            serde_json::json!({"headSeq": 3, "seqFloor": 0, "checkpointSeq": 0,
                "checkpointSize": 0, "rowCount": 3, "rowBytes": 96}),
            &[],
            vec![
                (1, "dev-b", vec![0x01]),
                (2, "dev-b", vec![0x02]),
                (3, "dev-b", vec![0x03]),
            ],
            false,
        )
        .await;
        assert_eq!(after, 0, "amnesty must refetch the whole log");
        end
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        3,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");
    let end = server.await.unwrap();

    assert_eq!(
        *lock(&sink.rows),
        vec![(vec![0x01], 1), (vec![0x02], 2), (vec![0x03], 3)],
        "all rows re-imported from zero"
    );
    assert_eq!(client.stats().cursor, 3);
    drop(end);
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn causal_gap_refetches_checkpoint_without_skipping_parked_row() {
    use std::sync::atomic::Ordering::Relaxed;
    let (first_pipe, mut first_end) = pipe_pair();
    let (second_pipe, mut second_end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    sink.frontier_contained.store(true, Relaxed);
    sink.pending_until_checkpoint.store(true, Relaxed);
    let (fetch, calls) = fetcher(b"complete-history");
    let server = tokio::spawn(async move {
        let state = serde_json::json!({"headSeq": 5, "seqFloor": 5,
            "checkpointSeq": 5, "checkpointSize": 1000, "rowCount": 0, "rowBytes": 0});
        serve_join(&mut first_end, state.clone(), b"frontier", vec![], false).await;
        send(
            &first_end,
            frame_type::ROW,
            serde_json::json!({"seq": 6, "device": "dev-b", "batchId": "b6"}),
            b"dependent-row",
        )
        .await;
        let hello = expect_kind(&mut second_end, frame_type::HELLO).await;
        assert_eq!(
            hello.header["cursor"], 5,
            "parked row must not advance cursor"
        );
        let mut state = state;
        state["headSeq"] = 6.into();
        send(&second_end, frame_type::STATE, state, b"frontier").await;
        let rows = expect_kind(&mut second_end, frame_type::ROWS_REQ).await;
        assert_eq!(rows.header["after"], 5);
        assert_eq!(
            rows.header["excludeOwn"], false,
            "repair includes every writer"
        );
        send(
            &second_end,
            frame_type::ROW,
            serde_json::json!({"seq": 6, "device": "dev-b", "batchId": "b6"}),
            b"dependent-row",
        )
        .await;
        send(
            &second_end,
            frame_type::ROWS_DONE,
            serde_json::json!({"headSeq": 6}),
            &[],
        )
        .await;
        (first_end, second_end)
    });
    let client = ChatClient::connect_with_tuned(
        connector(vec![first_pipe, second_pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        5,
        ChatTuning::default(),
    )
    .await
    .unwrap();
    let ends = server.await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while client.stats().cursor != 6 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "causal repair stalled"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        calls.load(Relaxed),
        1,
        "fetch despite the contained frontier"
    );
    assert_eq!(*lock(&sink.ops), vec!["ckpt@5", "row@6"]);
    drop(ends);
    client.shutdown().await;
}

struct FixedHttpRows {
    body: Vec<u8>,
    requests: Mutex<Vec<u64>>,
}

#[tokio::test(start_paused = true)]
async fn http_polling_returns_to_live_after_replay_and_rearms_on_revisit_or_failure() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    struct HttpRows {
        head: AtomicU64,
        fail_next: AtomicBool,
    }
    impl ChatTransport for HttpRows {
        fn fetch_rows(&self, after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
            let head = self.head.load(Relaxed);
            let fail = self.fail_next.swap(false, Relaxed);
            Box::pin(async move {
                if fail {
                    return Err(SyncError::Closed);
                }
                let mut frames = vec![encode(
                    frame_type::STATE,
                    &serde_json::json!({
                        "headSeq": head, "seqFloor": 0, "checkpointSeq": 0,
                        "checkpointSize": 0, "rowCount": head, "rowBytes": head,
                    }),
                    &[],
                )];
                for seq in after + 1..=head {
                    frames.push(encode(
                        frame_type::ROW,
                        &serde_json::json!({
                            "seq": seq, "device": "dev-b", "batchId": format!("b{seq}"),
                        }),
                        &[seq as u8],
                    ));
                }
                frames.push(encode(
                    frame_type::ROWS_DONE,
                    &serde_json::json!({"headSeq": head}),
                    &[],
                ));
                let mut body = Vec::new();
                for frame in frames {
                    body.extend_from_slice(&(frame.len() as u32).to_le_bytes());
                    body.extend_from_slice(&frame);
                }
                Ok(body)
            })
        }
        fn push(&self, _: String, _: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
            Box::pin(async { panic!("read-only test") })
        }
    }
    let transport = Arc::new(HttpRows {
        head: AtomicU64::new(1),
        fail_next: AtomicBool::new(false),
    });
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let client = ChatClient::connect_with_transport(
        connector(vec![]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
        Some(transport.clone()),
    )
    .await
    .unwrap();
    for head in 1..=5 {
        if head == 3 {
            client.probe();
        }
        if head == 5 {
            transport.fail_next.store(true, Relaxed);
        }
        transport.head.store(head, Relaxed);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        while client.stats().cursor != head {
            assert!(
                tokio::time::Instant::now() < deadline,
                "HTTP delivery stalled at {head}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    assert_eq!(
        *lock(&sink.replay_rows),
        vec![1, 3, 5],
        "ordinary foreground HTTP polls must retain live entrances"
    );
    client.shutdown().await;
}

impl ChatTransport for FixedHttpRows {
    fn fetch_rows(&self, after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        lock(&self.requests).push(after);
        let body = self.body.clone();
        Box::pin(async move { Ok(body) })
    }
    fn push(&self, _: String, _: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
        Box::pin(async { panic!("read-only recovery must not push") })
    }
}

#[tokio::test(start_paused = true)]
async fn http_catchup_crosses_a_contained_checkpoint_and_repairs_causal_gaps() {
    use std::sync::atomic::Ordering::Relaxed;
    for pending_dependencies in [false, true] {
        let sink = Arc::new(RecordingSink::default());
        sink.frontier_contained.store(true, Relaxed);
        sink.pending_until_checkpoint
            .store(pending_dependencies, Relaxed);
        let (fetch, calls) = fetcher(b"complete-history");
        let frames = [
            encode(
                frame_type::STATE,
                &serde_json::json!({"headSeq": 6, "seqFloor": 5,
                "checkpointSeq": 5, "checkpointSize": 1000, "rowCount": 1, "rowBytes": 20}),
                b"frontier",
            ),
            encode(
                frame_type::ROW,
                &serde_json::json!({"seq": 6, "device": "dev-b", "batchId": "b6"}),
                b"row",
            ),
            encode(
                frame_type::ROWS_DONE,
                &serde_json::json!({"headSeq": 6}),
                &[],
            ),
        ];
        let mut body = Vec::new();
        for frame in frames {
            body.extend_from_slice(&(frame.len() as u32).to_le_bytes());
            body.extend_from_slice(&frame);
        }
        let transport = Arc::new(FixedHttpRows {
            body,
            requests: Mutex::new(Vec::new()),
        });
        let client = ChatClient::connect_with_transport(
            connector(vec![]),
            sink.clone(),
            fetch,
            "dev-a",
            1,
            ChatTuning::default(),
            Some(transport.clone()),
        )
        .await
        .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while client.stats().cursor != 6 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "HTTP recovery stalled"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(calls.load(Relaxed), u64::from(pending_dependencies));
        assert_eq!(lock(&transport.requests)[0], 1);
        assert_eq!(lock(&sink.rows).last().unwrap().1, 6);
        assert_eq!(
            *lock(&sink.replay_rows).last().unwrap(),
            6,
            "HTTP recovery must carry the same replay provenance"
        );
        if pending_dependencies {
            assert_eq!(
                lock(&transport.requests)[1],
                5,
                "retry starts before the parked row"
            );
            assert_eq!(lock(&sink.ops)[0], "ckpt@5");
        }
        client.shutdown().await;
    }
}

struct JournalSink(crate::DocsStore, RecordingSink);
impl ChatDocSink for JournalSink {
    fn pending_updates(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        self.0
            .pending_chat_updates("impaired")
            .map_err(|e| e.to_string())
    }
    fn persist_update(&self, id: &str, bytes: &[u8]) -> Result<(), String> {
        self.0
            .enqueue_chat_update("impaired", id, bytes)
            .map_err(|e| e.to_string())
    }
    fn acknowledge_update(&self, id: &str) -> Result<(), String> {
        self.0
            .acknowledge_chat_update("impaired", id)
            .map_err(|e| e.to_string())
    }
    fn apply_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome {
        self.1.apply_row(bytes, cursor)
    }
    fn apply_checkpoint(&self, bytes: &[u8], cursor: u64) -> Result<(), String> {
        self.1.apply_checkpoint(bytes, cursor)
    }
    fn contains_frontier(&self, bytes: &[u8]) -> bool {
        self.1.contains_frontier(bytes)
    }
    fn advance_cursor(&self, cursor: u64) {
        self.1.advance_cursor(cursor);
    }
}

type AttemptedBatches = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

#[derive(Default)]
struct LostAckHttp {
    attempts: AttemptedBatches,
    committed: Arc<Mutex<std::collections::BTreeMap<String, Vec<u8>>>>,
}
impl ChatTransport for LostAckHttp {
    fn push(&self, id: String, bytes: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
        let attempts = self.attempts.clone();
        let committed = self.committed.clone();
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            lock(&attempts).push((id.clone(), bytes.clone()));
            let dup = lock(&committed).insert(id.clone(), bytes).is_some();
            if !dup {
                return Err(SyncError::Closed);
            }
            Ok(serde_json::json!({"batchId": id, "seq": 2, "dup": true}).to_string())
        })
    }
    fn fetch_rows(&self, after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        let committed = self.committed.clone();
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            let committed = lock(&committed);
            let head = if committed.is_empty() { 1 } else { 2 };
            let mut frames = vec![encode(
                frame_type::STATE,
                &serde_json::json!({
                    "headSeq": head, "seqFloor": 0, "checkpointSeq": 0,
                    "checkpointSize": 0, "rowCount": head, "rowBytes": 20
                }),
                &[],
            )];
            if after < 1 {
                frames.push(encode(
                    frame_type::ROW,
                    &serde_json::json!({
                        "seq": 1, "device": "remote", "batchId": "remote-batch"
                    }),
                    b"remote-row",
                ));
            }
            if after < 2 {
                for (id, bytes) in committed.iter() {
                    frames.push(encode(
                        frame_type::ROW,
                        &serde_json::json!({
                            "seq": 2, "device": "local", "batchId": id
                        }),
                        bytes,
                    ));
                }
            }
            frames.push(encode(
                frame_type::ROWS_DONE,
                &serde_json::json!({"headSeq": head}),
                &[],
            ));
            let mut body = Vec::new();
            for frame in frames {
                body.extend_from_slice(&(frame.len() as u32).to_le_bytes());
                body.extend(frame);
            }
            Ok(body)
        })
    }
}

#[tokio::test(start_paused = true)]
async fn blocked_websockets_deliver_reopened_outbox_over_http_despite_lost_ack() {
    let _serial = PATH_AND_TIMING.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let bytes = b"durable-local-row";
    {
        let store = crate::DocsStore::open(dir.path()).unwrap();
        store
            .enqueue_chat_update("impaired", "stable-batch", bytes)
            .unwrap();
    }
    let sink = Arc::new(JournalSink(
        crate::DocsStore::open(dir.path()).unwrap(),
        RecordingSink::default(),
    ));
    let transport = Arc::new(LostAckHttp::default());
    let blocked = FlakyConnector::new(vec![]);
    let (fetch, _) = fetcher(b"");
    let started = tokio::time::Instant::now();
    let client = ChatClient::connect_with_transport(
        blocked.clone(),
        sink.clone(),
        fetch,
        "local",
        0,
        ChatTuning::default(),
        Some(transport.clone()),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while client.stats().pending_pushes != 0 || client.stats().cursor != 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("HTTP fallback did not drain the durable outbox");
    assert!(!client.stats().connected, "no WebSocket ever connected");
    assert!(!blocked.dial_times().is_empty());
    assert_eq!(
        *lock(&transport.attempts),
        vec![("stable-batch".into(), bytes.to_vec()); 2]
    );
    assert_eq!(lock(&transport.committed).len(), 1);
    assert!(sink.pending_updates().unwrap().is_empty());
    assert_eq!(lock(&sink.1.rows)[0], (b"remote-row".to_vec(), 1));
    println!(
        "HTTP seam: all WS refused, reopened SQLite outbox, 1.2s/request, first ACK lost; attempts=2, unique batches=1, cursor=2, pending=0, convergence={:?}",
        started.elapsed()
    );
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn edits_do_not_retransmit_batches_waiting_for_slow_acknowledgments() {
    let (pipe, mut end) = pipe_pair();
    let (fetch, _) = fetcher(b"");
    let server = tokio::spawn(async move {
        serve_join(&mut end, empty_state_json(), &[], vec![], false).await;
        end
    });
    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        Arc::new(RecordingSink::default()),
        fetch,
        "sender",
        0,
        ChatTuning::default(),
    )
    .await
    .unwrap();
    let mut end = server.await.unwrap();
    let mut observed = Vec::new();
    for i in 0..20 {
        client.enqueue_batch(format!("b{i}"), vec![i]);
        let push = expect_kind(&mut end, frame_type::PUSH).await;
        assert_eq!(push.header["batchId"], format!("b{i}"));
        assert_eq!(push.payload, vec![i]);
        observed.push(push);
    }
    assert_eq!(client.stats().pending_pushes, 20);
    assert!(end.rx.try_recv().is_err(), "only 20 frames for 20 edits");
    for (i, push) in observed.iter().enumerate() {
        send(
            &end,
            frame_type::ACK,
            serde_json::json!({"batchId":push.header["batchId"],"seq":i+1,"dup":false}),
            &[],
        )
        .await;
    }
    let mut events = client.events();
    while client.stats().pending_pushes != 0 {
        events.recv().await.unwrap();
    }
    assert_eq!(client.stats().cursor, 20);
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn verified_snapshot_does_not_replay_thirteen_thousand_checkpoint_rows() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    sink.verified_cursor
        .store(true, std::sync::atomic::Ordering::Relaxed);
    sink.frontier_contained
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let (fetch, calls) = fetcher(b"checkpoint");
    let server = tokio::spawn(async move {
        let after = serve_join(
            &mut end,
            serde_json::json!({"headSeq": 69000, "seqFloor": 53000, "checkpointSeq": 53984,
                "checkpointSize": 21000000, "rowCount": 16000, "rowBytes": 30000000}),
            b"frontier",
            vec![],
            false,
        )
        .await;
        assert_eq!(
            after, 69000,
            "verified cursor must not clamp to the old checkpoint"
        );
        end
    });
    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        69000,
        ChatTuning::default(),
    )
    .await
    .unwrap();
    let end = server.await.unwrap();
    assert!(lock(&sink.rows).is_empty());
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 0);
    assert_eq!(client.stats().cursor, 69000);
    drop(end);
    client.shutdown().await;
}

#[tokio::test]
async fn shutdown_cancels_dial_and_joins_http_fallback() {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    struct HungConnector;
    impl BinConnector for HungConnector {
        fn connect(&self) -> BoxFuture<'static, Result<BinPipe, SyncError>> {
            Box::pin(std::future::pending())
        }
    }
    struct HungTransport(Arc<AtomicBool>);
    impl ChatTransport for HungTransport {
        fn fetch_rows(&self, _: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
            struct InFlight(Arc<AtomicBool>);
            impl Drop for InFlight {
                fn drop(&mut self) {
                    self.0.store(false, SeqCst);
                }
            }
            let active = self.0.clone();
            Box::pin(async move {
                active.store(true, SeqCst);
                let _guard = InFlight(active);
                std::future::pending().await
            })
        }
        fn push(&self, _: String, _: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
            Box::pin(std::future::pending())
        }
    }
    let active = Arc::new(AtomicBool::new(false));
    let (fetch, _) = fetcher(b"");
    let client = ChatClient::connect_with_transport(
        Arc::new(HungConnector),
        Arc::new(RecordingSink::default()),
        fetch,
        "device",
        0,
        ChatTuning::default(),
        Some(Arc::new(HungTransport(active.clone()))),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        while !active.load(SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_millis(200), client.shutdown())
        .await
        .expect("shutdown must interrupt both hanging transports");
    assert!(
        !active.load(SeqCst),
        "fallback must be dropped before final snapshot"
    );
}

#[tokio::test(start_paused = true)]
async fn cancelling_construction_closes_the_actor_pipe() {
    let (pipe, mut server) = pipe_pair();
    let connecting = tokio::spawn(ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        Arc::new(RecordingSink::default()),
        Arc::new(PendingFetcher),
        "cancelled",
        0,
        ChatTuning::default(),
    ));
    expect_kind(&mut server, frame_type::HELLO).await;
    connecting.abort();
    let _ = connecting.await;
    tokio::time::timeout(Duration::from_secs(1), server.tx.closed())
        .await
        .expect("cancelled constructor left a detached actor alive");
}

struct PendingTransport;
impl ChatTransport for PendingTransport {
    fn fetch_rows(&self, _: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        Box::pin(std::future::pending())
    }
    fn push(&self, _: String, _: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
        Box::pin(std::future::pending())
    }
}

#[tokio::test(start_paused = true)]
async fn shutdown_interrupts_hello_and_backfill_without_peer_disconnect() {
    for backfill in [false, true] {
        let (pipe, mut server) = pipe_pair();
        let client = ChatClient::connect_with_transport(
            connector(vec![pipe]),
            Arc::new(RecordingSink::default()),
            Arc::new(PendingFetcher),
            "shutdown",
            0,
            ChatTuning::default(),
            Some(Arc::new(PendingTransport)),
        )
        .await
        .unwrap();
        expect_kind(&mut server, frame_type::HELLO).await;
        if backfill {
            send(&server, frame_type::STATE, empty_state_json(), &[]).await;
            expect_kind(&mut server, frame_type::ROWS_REQ).await;
        }
        tokio::time::timeout(Duration::from_millis(200), client.shutdown())
            .await
            .expect("shutdown waited for the peer or a protocol deadline");
        assert!(server.tx.is_closed(), "actor still owns its receive pipe");
    }
}

#[tokio::test(start_paused = true)]
async fn cancelling_shutdown_still_aborts_the_owned_actor() {
    let (pipe, mut server) = pipe_pair();
    let mut client = ChatClient::connect_with_transport(
        connector(vec![pipe]),
        Arc::new(RecordingSink::default()),
        Arc::new(PendingFetcher),
        "cancel-close",
        0,
        ChatTuning::default(),
        Some(Arc::new(PendingTransport)),
    )
    .await
    .unwrap();
    expect_kind(&mut server, frame_type::HELLO).await;
    let actor = client.task.take().unwrap();
    actor.abort();
    actor.await.unwrap_err();
    client.task = Some(tokio::spawn(std::future::pending()));
    let abort = client.task.as_ref().unwrap().abort_handle();
    let mut closing = Box::pin(client.shutdown());
    assert!(futures::poll!(&mut closing).is_pending());
    drop(closing);
    tokio::task::yield_now().await;
    assert!(abort.is_finished(), "cancelled shutdown detached its actor");
}

async fn expect_refresh(end: &mut ServerEnd) -> wire::WireFrame {
    loop {
        let bytes = end.rx.recv().await.expect("client hung up during wake");
        let frame = decode(&bytes).unwrap();
        if frame.kind == frame_type::PROBE {
            send(
                end,
                frame_type::PROBE_OK,
                serde_json::json!({"headSeq":0}),
                &[],
            )
            .await;
        } else {
            assert_eq!(
                frame.kind,
                frame_type::ROWS_REQ,
                "wake must reuse the socket"
            );
            return frame;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn renewed_wakes_require_fresh_reads_without_reconnecting() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let server = tokio::spawn(async move {
        serve_join(
            &mut end,
            serde_json::json!({"headSeq":0,"seqFloor":0,
            "checkpointSeq":0,"checkpointSize":0,"rowCount":0,"rowBytes":0}),
            &[],
            vec![],
            false,
        )
        .await;
        end
    });
    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .unwrap();
    let mut end = server.await.unwrap();
    let first = client.request_catch_up();
    assert_eq!(expect_refresh(&mut end).await.header["after"], 0);
    assert!(!client.catch_up_completed(first));
    let second = client.request_catch_up();
    send(
        &end,
        frame_type::ROW,
        serde_json::json!({"seq":1,"device":"dev-b","batchId":"wake-row"}),
        b"remote edit",
    )
    .await;
    send(
        &end,
        frame_type::ROWS_DONE,
        serde_json::json!({"headSeq":1}),
        &[],
    )
    .await;
    assert_eq!(expect_refresh(&mut end).await.header["after"], 1);
    assert!(client.catch_up_completed(first));
    assert!(
        !client.catch_up_completed(second),
        "older read acknowledged newer wake"
    );
    let third = client.request_catch_up();
    send(
        &end,
        frame_type::ROWS_DONE,
        serde_json::json!({"headSeq":1}),
        &[],
    )
    .await;
    expect_refresh(&mut end).await;
    assert!(client.catch_up_completed(second));
    assert!(!client.catch_up_completed(third));
    send(
        &end,
        frame_type::ROWS_DONE,
        serde_json::json!({"headSeq":1}),
        &[],
    )
    .await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert!(client.catch_up_completed(third));
    assert_eq!(client.stats().disconnects, 0);
    assert_eq!(*lock(&sink.rows), vec![(b"remote edit".to_vec(), 1)]);
    assert!(
        lock(&sink.replay_rows).is_empty(),
        "wake reads classified live edits as history"
    );
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn wake_does_not_accept_an_older_gap_repair_as_its_confirmation() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let server = tokio::spawn(async move {
        serve_join(
            &mut end,
            serde_json::json!({"headSeq":0,"seqFloor":0,
            "checkpointSeq":0,"checkpointSize":0,"rowCount":0,"rowBytes":0}),
            &[],
            vec![],
            false,
        )
        .await;
        end
    });
    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink,
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .unwrap();
    let mut end = server.await.unwrap();
    send(
        &end,
        frame_type::ROW,
        serde_json::json!({"seq":2,"device":"dev-b","batchId":"b2"}),
        b"two",
    )
    .await;
    expect_refresh(&mut end).await;
    let ticket = client.request_catch_up();
    for seq in 1..=2 {
        send(
            &end,
            frame_type::ROW,
            serde_json::json!({"seq":seq,"device":"dev-b","batchId":format!("b{seq}")}),
            b"row",
        )
        .await;
    }
    send(
        &end,
        frame_type::ROWS_DONE,
        serde_json::json!({"headSeq":2}),
        &[],
    )
    .await;
    assert_eq!(expect_refresh(&mut end).await.header["after"], 2);
    assert!(!client.catch_up_completed(ticket));
    send(
        &end,
        frame_type::ROWS_DONE,
        serde_json::json!({"headSeq":2}),
        &[],
    )
    .await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert!(client.catch_up_completed(ticket));
    assert_eq!(client.stats().disconnects, 0);
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn http_wake_confirmation_ignores_a_pull_started_before_the_wake() {
    struct GatedHttp(mpsc::UnboundedSender<oneshot::Sender<Vec<u8>>>);
    impl ChatTransport for GatedHttp {
        fn fetch_rows(&self, _: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
            let (tx, rx) = oneshot::channel();
            self.0.send(tx).unwrap();
            Box::pin(async move { rx.await.map_err(|_| SyncError::Closed) })
        }
        fn push(&self, _: String, _: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
            Box::pin(async { panic!("no outgoing updates") })
        }
    }
    let mut body = Vec::new();
    for frame in [
        encode(
            frame_type::STATE,
            &serde_json::json!({"headSeq":0,"seqFloor":0,
            "checkpointSeq":0,"checkpointSize":0,"rowCount":0,"rowBytes":0}),
            &[],
        ),
        encode(
            frame_type::ROWS_DONE,
            &serde_json::json!({"headSeq":0}),
            &[],
        ),
    ] {
        body.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        body.extend_from_slice(&frame);
    }
    let (requests, mut pulls) = mpsc::unbounded_channel();
    let (fetch, _) = fetcher(b"");
    let client = ChatClient::connect_with_transport(
        connector(vec![]),
        Arc::new(RecordingSink::default()),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
        Some(Arc::new(GatedHttp(requests))),
    )
    .await
    .unwrap();
    let old_pull = pulls.recv().await.unwrap();
    let ticket = client.request_catch_up();
    old_pull.send(body.clone()).unwrap();
    let fresh_pull = pulls.recv().await.unwrap();
    assert!(
        !client.catch_up_completed(ticket),
        "stale HTTP pull retired the wake"
    );
    fresh_pull.send(body).unwrap();
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert!(client.catch_up_completed(ticket));
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_stalled_wake_or_older_gap_read_retains_its_ticket_and_recovers() {
    for older_gap in [false, true] {
        let (pipe, mut end) = pipe_pair();
        let (fetch, _) = fetcher(b"");
        let server = tokio::spawn(async move {
            serve_join(
                &mut end,
                serde_json::json!({"headSeq":0,"seqFloor":0,
                "checkpointSeq":0,"checkpointSize":0,"rowCount":0,"rowBytes":0}),
                &[],
                vec![],
                false,
            )
            .await;
            end
        });
        let client = ChatClient::connect_with_tuned(
            connector(vec![pipe]),
            Arc::new(RecordingSink::default()),
            fetch,
            "dev-a",
            0,
            ChatTuning::default(),
        )
        .await
        .unwrap();
        let mut end = server.await.unwrap();
        if older_gap {
            send(
                &end,
                frame_type::ROW,
                serde_json::json!({"seq":2,"device":"dev-b","batchId":"gap"}),
                b"row",
            )
            .await;
            expect_refresh(&mut end).await;
        }
        let ticket = client.request_catch_up();
        if older_gap {
            expect_kind(&mut end, frame_type::PROBE).await;
            send(
                &end,
                frame_type::PROBE_OK,
                serde_json::json!({"headSeq":2}),
                &[],
            )
            .await;
        } else {
            expect_refresh(&mut end).await;
        }
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(BACKFILL_DEADLINE + Duration::from_secs(1)).await;
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert!(!client.catch_up_completed(ticket));
        assert!(
            client.stats().disconnects >= 1,
            "stalled read prevented transport recovery"
        );
        client.shutdown().await;
    }
}

#[tokio::test(start_paused = true)]
async fn http_repairs_socket_gap_without_clearing_a_newer_gap() {
    struct GatedHttp(mpsc::UnboundedSender<oneshot::Sender<Vec<u8>>>);
    impl ChatTransport for GatedHttp {
        fn fetch_rows(&self, _: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
            let (tx, rx) = oneshot::channel();
            self.0.send(tx).unwrap();
            Box::pin(async move { rx.await.map_err(|_| SyncError::Closed) })
        }
        fn push(&self, _: String, _: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
            Box::pin(async { panic!("no outgoing updates") })
        }
    }
    fn response(head: u64) -> Vec<u8> {
        let mut frames = vec![encode(
            frame_type::STATE,
            &serde_json::json!({
                "headSeq":head,"seqFloor":0,"checkpointSeq":0,"checkpointSize":0,
                "rowCount":head,"rowBytes":0
            }),
            &[],
        )];
        for seq in 1..=head {
            frames.push(encode(
                frame_type::ROW,
                &serde_json::json!({
                    "seq":seq,"device":"peer","batchId":format!("b{seq}")
                }),
                b"edit",
            ));
        }
        frames.push(encode(
            frame_type::ROWS_DONE,
            &serde_json::json!({"headSeq":head}),
            &[],
        ));
        let mut body = Vec::new();
        for f in frames {
            body.extend_from_slice(&(f.len() as u32).to_le_bytes());
            body.extend(f);
        }
        body
    }
    let (requests, mut pulls) = mpsc::unbounded_channel();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let client = ChatClient::connect_with_transport(
        connector(vec![]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
        Some(Arc::new(GatedHttp(requests))),
    )
    .await
    .unwrap();
    let initial = pulls.recv().await.unwrap();
    apply_remote_row(&client.shared, sink.as_ref(), b"edit", 2, false);
    let ticket = client.request_catch_up();
    initial.send(response(0)).unwrap();
    let fresh = pulls.recv().await.unwrap();
    assert!(!client.catch_up_completed(ticket));
    apply_remote_row(&client.shared, sink.as_ref(), b"edit", 4, false);
    fresh.send(response(2)).unwrap();
    let repair = pulls.recv().await.unwrap();
    assert!(
        !client.catch_up_completed(ticket),
        "HTTP cleared a newer row gap"
    );
    assert!(!client.delivery_live());
    repair.send(response(4)).unwrap();
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert!(client.catch_up_completed(ticket));
    assert!(client.delivery_live(), "HTTP alone must restore delivery");
    assert_eq!(client.stats().cursor, 4);
    client.shutdown().await;
}

fn relay_for(sink: &Arc<RecordingSink>) -> crate::chat_relay::RelayHandle {
    crate::chat_relay::RelayHandle::spawn("dev-a", sink.clone(), Default::default())
}

#[tokio::test(start_paused = true)]
async fn without_the_relay_layer_hello_is_byte_identical() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let server = tokio::spawn(async move {
        let raw = end.rx.recv().await.expect("hello");
        assert_eq!(raw, encode(frame_type::HELLO, &serde_json::json!({"cursor": 0, "device": "dev-a"}), &[]));
    });
    let _join = tokio::time::timeout(
        Duration::from_secs(1),
        ChatClient::connect_with_tuned(connector(vec![pipe]), sink, fetch, "dev-a", 0, ChatTuning::default()),
    )
    .await;
    server.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_room_without_the_layer_leaves_the_session_on_stored_rows() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let relay = relay_for(&sink);
    let server = tokio::spawn(async move {
        let hello = expect_kind(&mut end, frame_type::HELLO).await;
        assert_eq!(hello.header["relay"], 1);
        send(&end, frame_type::STATE, serde_json::json!({"headSeq": 0, "seqFloor": 0,
            "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0}), &[]).await;
        expect_kind(&mut end, frame_type::ROWS_REQ).await;
        send(&end, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 0}), &[]).await;
        let push = expect_kind(&mut end, frame_type::PUSH).await;
        assert_eq!(push.payload, vec![7u8]);
        end
    });
    let client = ChatClient::connect_full(
        connector(vec![pipe]), sink, fetch, "dev-a", 0, ChatTuning::default(), None, Some(relay),
    )
    .await
    .unwrap();
    client.set_queue_pushes(true);
    assert!(!client.relay_room());
    client.enqueue_update(vec![7]);
    let _end = server.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_room_with_the_layer_queues_pushes_and_exchanges_relay_frames() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let relay = relay_for(&sink);
    let mut events = relay.events();
    let (retired_tx, retired_rx) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        expect_kind(&mut end, frame_type::HELLO).await;
        send(&end, frame_type::STATE, serde_json::json!({"headSeq": 0, "seqFloor": 0,
            "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0,
            "relay": 1, "legacyPeers": 1}), &[]).await;
        expect_kind(&mut end, frame_type::ROWS_REQ).await;
        send(&end, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 0}), &[]).await;
        expect_kind(&mut end, frame_type::QUEUE_REQ).await;
        let queued = expect_kind(&mut end, frame_type::ENQUEUE).await;
        assert_eq!(queued.payload, vec![9u8]);
        let batch = queued.header["batchId"].as_str().unwrap().to_string();
        send(&end, frame_type::QUEUED, serde_json::json!({"batchId": batch, "dup": false}), &[]).await;
        retired_rx.await.unwrap();
        send(&end, frame_type::LEGACY_PEER, serde_json::json!({"device": "old"}), &[]).await;
        end
    });
    let client = ChatClient::connect_full(
        connector(vec![pipe]), sink, fetch, "dev-a", 0, ChatTuning::default(), None, Some(relay.clone()),
    )
    .await
    .unwrap();
    client.set_queue_pushes(true);
    assert!(client.relay_room());
    let event = events.recv().await.unwrap();
    assert_eq!(event, crate::chat_relay::RelayEvent::LegacyPeer);
    client.enqueue_update(vec![9]);
    for _ in 0..100 {
        if client.stats().pending_pushes == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(client.stats().pending_pushes, 0, "queued retires the batch");
    assert_eq!(client.stats().cursor, 0, "the queue has no row seq");
    retired_tx.send(()).unwrap();
    let event = events.recv().await.unwrap();
    assert_eq!(event, crate::chat_relay::RelayEvent::LegacyPeer);
    let _end = server.await.unwrap();
}

struct RecordingPushTransport {
    pushes: Arc<std::sync::Mutex<Vec<String>>>,
}

impl ChatTransport for RecordingPushTransport {
    fn fetch_rows(&self, _after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn push(&self, batch: String, _bytes: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
        self.pushes.lock().unwrap().push(batch.clone());
        Box::pin(async move { Ok(serde_json::json!({"batchId": batch, "seq": 1}).to_string()) })
    }
}

#[derive(Default)]
struct OutboxSink {
    inner: RecordingSink,
    retired: std::sync::Mutex<Vec<String>>,
}

impl ChatDocSink for OutboxSink {
    fn pending_updates(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        let retired = self.retired.lock().unwrap();
        Ok(if retired.is_empty() { vec![("outbox-1".into(), vec![5])] } else { Vec::new() })
    }
    fn acknowledge_update(&self, batch: &str) -> Result<(), String> {
        self.retired.lock().unwrap().push(batch.into());
        Ok(())
    }
    fn apply_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome {
        self.inner.apply_row(bytes, cursor)
    }
    fn apply_checkpoint(&self, bytes: &[u8], cursor: u64) -> Result<(), String> {
        self.inner.apply_checkpoint(bytes, cursor)
    }
    fn contains_frontier(&self, frontier: &[u8]) -> bool {
        self.inner.contains_frontier(frontier)
    }
    fn advance_cursor(&self, cursor: u64) {
        self.inner.advance_cursor(cursor)
    }
}

#[tokio::test(start_paused = true)]
async fn a_send_for_the_queue_stays_off_https_and_goes_by_enqueue_once_a_socket_answers() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(OutboxSink::default());
    let (fetch, _) = fetcher(b"");
    let relay = crate::chat_relay::RelayHandle::spawn("dev-a", sink.clone(), Default::default());
    relay.set_queue_pushes(true);
    let pushes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let client = ChatClient::connect_full(
        connector(vec![pipe]), sink.clone(), fetch, "dev-a", 0, ChatTuning::default(),
        Some(Arc::new(RecordingPushTransport { pushes: pushes.clone() })),
        Some(relay),
    )
    .await
    .unwrap();
    expect_kind(&mut end, frame_type::HELLO).await;
    send(&end, frame_type::STATE, serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0, "relay": 1}), &[]).await;
    expect_kind(&mut end, frame_type::ROWS_REQ).await;
    let queued = expect_kind(&mut end, frame_type::ENQUEUE).await;
    assert_eq!(queued.header["batchId"], "outbox-1");
    assert_eq!(queued.payload, vec![5u8]);
    assert!(pushes.lock().unwrap().is_empty(), "the bootstrap pull must not store it");
    assert_eq!(client.stats().pending_pushes, 1, "still ours until the room has it");
    send(&end, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 0}), &[]).await;
    send(&end, frame_type::QUEUED, serde_json::json!({"batchId": "outbox-1", "dup": false}), &[]).await;
    for _ in 0..100 {
        if client.stats().pending_pushes == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(client.stats().pending_pushes, 0);
    assert_eq!(*sink.retired.lock().unwrap(), vec!["outbox-1".to_string()]);
}

#[tokio::test(start_paused = true)]
async fn a_send_for_the_queue_still_goes_over_https_on_a_network_with_no_sockets() {
    let sink = Arc::new(OutboxSink::default());
    let (fetch, _) = fetcher(b"");
    let relay = crate::chat_relay::RelayHandle::spawn("dev-a", sink.clone(), Default::default());
    relay.set_queue_pushes(true);
    let pushes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let client = ChatClient::connect_full(
        connector(Vec::new()), sink.clone(), fetch, "dev-a", 0, ChatTuning::default(),
        Some(Arc::new(RecordingPushTransport { pushes: pushes.clone() })),
        Some(relay),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(client.stats().pending_pushes > 0);
    assert!(pushes.lock().unwrap().is_empty(), "a socket may still answer");
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert!(!client.socketless(), "twenty seconds of failed dials isn't a network without sockets");
    assert_eq!(*pushes.lock().unwrap(), vec!["outbox-1".to_string()], "but the send doesn't wait for that");
    assert_eq!(client.stats().pending_pushes, 0);
    assert_eq!(*sink.retired.lock().unwrap(), vec!["outbox-1".to_string()]);
    drop(client);
}

#[derive(Default)]
struct DeferringSink {
    inner: RecordingSink,
    defer: std::sync::atomic::AtomicBool,
}

impl ChatDocSink for DeferringSink {
    fn apply_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome {
        self.inner.apply_row(bytes, cursor)
    }
    fn apply_checkpoint(&self, bytes: &[u8], cursor: u64) -> Result<(), String> {
        self.inner.apply_checkpoint(bytes, cursor)
    }
    fn contains_frontier(&self, _frontier: &[u8]) -> bool {
        false
    }
    fn advance_cursor(&self, cursor: u64) {
        self.inner.advance_cursor(cursor)
    }
    fn relay_defer_checkpoint(&self) -> bool {
        self.defer.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[tokio::test(start_paused = true)]
async fn a_deferred_checkpoint_downloads_nothing_until_it_is_asked_for_and_then_once() {
    let (first, mut first_end) = pipe_pair();
    let (second, mut second_end) = pipe_pair();
    let sink = Arc::new(DeferringSink::default());
    sink.defer.store(true, std::sync::atomic::Ordering::SeqCst);
    let (fetch, fetches) = fetcher(b"checkpoint");
    let state = serde_json::json!({"headSeq": 3, "seqFloor": 3,
        "checkpointSeq": 3, "checkpointSize": 10, "rowCount": 0, "rowBytes": 0, "relay": 1});
    let relay = crate::chat_relay::RelayHandle::spawn("dev-a", sink.clone(), Default::default());
    let join = ChatClient::connect_full(
        connector(vec![first, second]), sink.clone(), fetch, "dev-a", 3, ChatTuning::default(), None, Some(relay),
    );
    let (client, ()) = tokio::join!(join, async {
        expect_kind(&mut first_end, frame_type::HELLO).await;
        send(&first_end, frame_type::STATE, state.clone(), b"frontier").await;
        expect_kind(&mut first_end, frame_type::ROWS_REQ).await;
        send(&first_end, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 3}), &[]).await;
    });
    let client = client.unwrap();
    assert!(client.checkpoint_deferred());
    assert_eq!(fetches.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(client.stats().cursor, 3);

    client.read_deferred_checkpoint();
    expect_kind(&mut second_end, frame_type::HELLO).await;
    send(&second_end, frame_type::STATE, state, b"frontier").await;
    expect_kind(&mut second_end, frame_type::ROWS_REQ).await;
    send(&second_end, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 3}), &[]).await;
    for _ in 0..100 {
        if fetches.load(std::sync::atomic::Ordering::SeqCst) == 1 && client.caught_up() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(fetches.load(std::sync::atomic::Ordering::SeqCst), 1, "read once");
    assert!(!client.checkpoint_deferred());
    client.read_deferred_checkpoint();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(fetches.load(std::sync::atomic::Ordering::SeqCst), 1, "asking again does nothing");
}

#[tokio::test(start_paused = true)]
async fn a_phone_answers_only_its_host_and_never_exports_for_another_viewer() {
    use crate::chat_relay::{RelayHandle, RelayPolicy};
    #[derive(Default)]
    struct Exports(std::sync::atomic::AtomicU64);
    impl ChatDocSink for Exports {
        fn apply_row(&self, _: &[u8], _: u64) -> RowImportOutcome {
            RowImportOutcome::Applied
        }
        fn apply_checkpoint(&self, _: &[u8], _: u64) -> Result<(), String> {
            Ok(())
        }
        fn contains_frontier(&self, _: &[u8]) -> bool {
            true
        }
        fn advance_cursor(&self, _: u64) {}
        fn relay_version(&self) -> Option<Vec<u8>> {
            Some(vec![1])
        }
        fn relay_export(&self, _: &[u8]) -> Option<Vec<u8>> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(vec![9])
        }
    }
    let sink = Arc::new(Exports::default());
    let relay = RelayHandle::spawn("phone", sink.clone(), RelayPolicy::default());
    relay.set_serve_host_only(true);
    relay.set_host(Some("host".into()));
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    relay.room_up(tx);
    let ask = |from: &str| wire::decode(&encode(frame_type::SYNC_REQ, &serde_json::json!({ "device": from }), &[0])).unwrap();
    async fn next_sync_data(rx: &mut tokio::sync::mpsc::Receiver<Vec<u8>>) -> wire::WireFrame {
        loop {
            let frame = wire::decode(&rx.recv().await.unwrap()).unwrap();
            if frame.kind == frame_type::SYNC_DATA {
                return frame;
            }
        }
    }
    relay.room_frame(ask("other-viewer"));
    let refused = tokio::time::timeout(Duration::from_secs(5), next_sync_data(&mut rx)).await.unwrap();
    assert_eq!(refused.header["to"], "other-viewer");
    assert_eq!(refused.header["gone"], true);
    assert_eq!(sink.0.load(std::sync::atomic::Ordering::SeqCst), 0, "no export for it");
    relay.room_frame(ask("host"));
    let served = loop {
        tokio::task::yield_now().await;
        if let Ok(frame) = rx.try_recv() {
            let frame = wire::decode(&frame).unwrap();
            if frame.kind == frame_type::SYNC_DATA {
                break frame;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert_eq!(served.header["to"], "host");
    assert_eq!(served.payload.to_vec(), vec![9u8]);
    assert_eq!(sink.0.load(std::sync::atomic::Ordering::SeqCst), 1);
}

struct CountingTransport {
    plain: Arc<std::sync::atomic::AtomicU64>,
    fallback: Arc<std::sync::atomic::AtomicU64>,
}

impl ChatTransport for CountingTransport {
    fn fetch_rows(&self, _after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        self.plain.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async { Ok(Vec::new()) })
    }
    fn fetch_rows_fallback(&self, _after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        self.fallback.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async { Ok(Vec::new()) })
    }
    fn push(&self, _batch: String, _bytes: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
        Box::pin(async { Ok(String::new()) })
    }
}

async fn pulls_while_dials_fail(relay_on: bool) -> (u64, u64) {
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let plain = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let fallback = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let relay = relay_on.then(|| relay_for(&sink));
    let client = ChatClient::connect_full(
        connector(Vec::new()), sink, fetch, "dev-a", 0, ChatTuning::default(),
        Some(Arc::new(CountingTransport { plain: plain.clone(), fallback: fallback.clone() })),
        relay,
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(120)).await;
    drop(client);
    (
        plain.load(std::sync::atomic::Ordering::SeqCst),
        fallback.load(std::sync::atomic::Ordering::SeqCst),
    )
}

#[tokio::test(start_paused = true)]
async fn a_device_whose_sockets_keep_failing_tells_the_room_it_needs_rows() {
    let (plain, fallback) = pulls_while_dials_fail(true).await;
    assert!(plain >= 1, "the bootstrap pull isn't a fallback");
    assert!(fallback >= 1, "{plain} {fallback}");
}

#[tokio::test(start_paused = true)]
async fn without_the_relay_layer_a_pull_is_only_ever_a_pull() {
    let (plain, fallback) = pulls_while_dials_fail(false).await;
    assert!(plain >= 1);
    assert_eq!(fallback, 0);
}

#[derive(Default)]
struct ParkingSink {
    history: std::sync::atomic::AtomicBool,
    cursor: std::sync::atomic::AtomicU64,
}

impl ChatDocSink for ParkingSink {
    fn cursor_is_verified(&self) -> bool {
        true
    }
    fn apply_row(&self, _bytes: &[u8], cursor: u64) -> RowImportOutcome {
        if self.history.load(std::sync::atomic::Ordering::SeqCst) {
            self.cursor.store(cursor, std::sync::atomic::Ordering::SeqCst);
            RowImportOutcome::Applied
        } else {
            RowImportOutcome::PendingDependencies
        }
    }
    fn apply_checkpoint(&self, _bytes: &[u8], _cursor: u64) -> Result<(), String> {
        Ok(())
    }
    fn contains_frontier(&self, _frontier: &[u8]) -> bool {
        true
    }
    fn advance_cursor(&self, _cursor: u64) {}
}

#[tokio::test(start_paused = true)]
async fn a_row_waiting_on_relayed_history_holds_its_cursor_and_doesnt_redial() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(ParkingSink::default());
    let (fetch, fetches) = fetcher(b"");
    let relay = crate::chat_relay::RelayHandle::spawn("dev-a", sink.clone(), Default::default());
    let history = sink.clone();
    let row = |seq: u64| serde_json::json!({"seq": seq, "device": "b", "batchId": format!("b{seq}")});
    let server = tokio::spawn(async move {
        expect_kind(&mut end, frame_type::HELLO).await;
        send(&end, frame_type::STATE, serde_json::json!({"headSeq": 2, "seqFloor": 0,
            "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 2, "rowBytes": 2,
            "relay": 1, "legacyPeers": 0}), &[]).await;
        expect_kind(&mut end, frame_type::ROWS_REQ).await;
        send(&end, frame_type::ROW, row(1), &[1]).await;
        send(&end, frame_type::ROW, row(2), &[2]).await;
        send(&end, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 2}), &[]).await;
        let again = loop {
            let frame = decode(&end.rx.recv().await.expect("frame")).expect("decodes");
            if frame.kind == frame_type::ROWS_REQ {
                break frame;
            }
        };
        assert_eq!(again.header["after"], 0);
        history.history.store(true, std::sync::atomic::Ordering::SeqCst);
        send(&end, frame_type::ROW, row(1), &[1]).await;
        send(&end, frame_type::ROW, row(2), &[2]).await;
        send(&end, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 2}), &[]).await;
        end
    });
    let client = ChatClient::connect_full(
        connector(vec![pipe]), sink.clone(), fetch, "dev-a", 0, ChatTuning::default(), None, Some(relay),
    )
    .await
    .unwrap();
    let end = server.await.unwrap();
    for _ in 0..100 {
        if client.stats().cursor == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(client.stats().cursor, 2);
    assert_eq!(client.stats().disconnects, 0, "no redial");
    assert_eq!(client.stats().rejoins, 0, "no redial");
    assert_eq!(fetches.load(std::sync::atomic::Ordering::SeqCst), 0, "nothing to fetch");
    drop(end);
}

#[derive(Default)]
struct CheckpointDoc {
    imported: std::sync::atomic::AtomicU64,
}

impl ChatDocSink for CheckpointDoc {
    fn cursor_is_verified(&self) -> bool {
        true
    }
    fn apply_row(&self, _bytes: &[u8], _cursor: u64) -> RowImportOutcome {
        RowImportOutcome::PendingDependencies
    }
    fn apply_checkpoint(&self, _bytes: &[u8], _cursor: u64) -> Result<(), String> {
        self.imported.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
    fn contains_frontier(&self, _frontier: &[u8]) -> bool {
        self.imported.load(std::sync::atomic::Ordering::SeqCst) > 0
    }
    fn advance_cursor(&self, _cursor: u64) {}
}

#[tokio::test(start_paused = true)]
async fn a_row_parked_after_a_checkpoint_read_doesnt_read_it_again_or_redial() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(CheckpointDoc::default());
    let (fetch, fetches) = fetcher(b"the whole chat");
    let relay = crate::chat_relay::RelayHandle::spawn("dev-a", sink.clone(), Default::default());
    let server = tokio::spawn(async move {
        expect_kind(&mut end, frame_type::HELLO).await;
        send(&end, frame_type::STATE, serde_json::json!({"headSeq": 1, "seqFloor": 0,
            "checkpointSeq": 0, "checkpointSize": 14, "rowCount": 1, "rowBytes": 1,
            "relay": 1, "legacyPeers": 0}), b"frontier").await;
        expect_kind(&mut end, frame_type::ROWS_REQ).await;
        send(&end, frame_type::ROW, serde_json::json!({"seq": 1, "device": "b", "batchId": "b1"}), &[1]).await;
        send(&end, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 1}), &[]).await;
        std::future::pending::<()>().await;
        drop(end);
    });
    let client = ChatClient::connect_full(
        connector(vec![pipe]), sink.clone(), fetch, "dev-a", 0, ChatTuning::default(), None, Some(relay),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(fetches.load(std::sync::atomic::Ordering::SeqCst), 1, "reading it again can't fill the gap");
    assert_eq!(client.stats().disconnects, 0, "no redial");
    assert_eq!(client.stats().rejoins, 0, "no redial");
    server.abort();
}

struct HeldFetcher {
    calls: Arc<std::sync::atomic::AtomicU64>,
    release: Arc<tokio::sync::Notify>,
}

impl CheckpointFetcher for HeldFetcher {
    fn fetch(&self) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let release = self.release.clone();
        Box::pin(async move {
            release.notified().await;
            Ok(b"the whole chat".to_vec())
        })
    }
}

struct CheckpointRows;

impl ChatTransport for CheckpointRows {
    fn fetch_rows(&self, _after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        Box::pin(async {
            let frames = [
                encode(frame_type::STATE, &serde_json::json!({"headSeq": 0, "seqFloor": 0,
                    "checkpointSeq": 0, "checkpointSize": 14, "rowCount": 0, "rowBytes": 0}), b"frontier"),
                encode(frame_type::ROWS_DONE, &serde_json::json!({"headSeq": 0}), &[]),
            ];
            let mut body = Vec::new();
            for frame in frames {
                body.extend_from_slice(&(frame.len() as u32).to_le_bytes());
                body.extend_from_slice(&frame);
            }
            Ok(body)
        })
    }
    fn push(&self, _batch: String, _bytes: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
        Box::pin(async { Ok(String::new()) })
    }
}

#[tokio::test(start_paused = true)]
async fn the_bootstrap_pull_and_the_first_socket_share_one_checkpoint_download() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(CheckpointDoc::default());
    let calls = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let release = Arc::new(tokio::sync::Notify::new());
    let client = ChatClient::connect_full(
        connector(vec![pipe]),
        sink.clone(),
        Arc::new(HeldFetcher { calls: calls.clone(), release: release.clone() }),
        "dev-a",
        0,
        ChatTuning::default(),
        Some(Arc::new(CheckpointRows)),
        None,
    )
    .await
    .unwrap();
    expect_kind(&mut end, frame_type::HELLO).await;
    send(&end, frame_type::STATE, serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 14, "rowCount": 0, "rowBytes": 0}), b"frontier").await;
    expect_kind(&mut end, frame_type::ROWS_REQ).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1, "only one of them is downloading");
    release.notify_one();
    send(&end, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 0}), &[]).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1, "and the other found it there");
    assert_eq!(sink.imported.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(client.stats().connected);
}

#[tokio::test(start_paused = true)]
async fn without_the_layer_a_parked_row_takes_the_checkpoint_path_as_before() {
    let (pipe1, mut end1) = pipe_pair();
    let (pipe2, mut end2) = pipe_pair();
    let sink = Arc::new(ParkingSink::default());
    let (fetch, fetches) = fetcher(b"");
    let history = sink.clone();
    let server = tokio::spawn(async move {
        expect_kind(&mut end1, frame_type::HELLO).await;
        let state = serde_json::json!({"headSeq": 1, "seqFloor": 0, "checkpointSeq": 0,
            "checkpointSize": 8, "rowCount": 1, "rowBytes": 1});
        send(&end1, frame_type::STATE, state.clone(), &[]).await;
        expect_kind(&mut end1, frame_type::ROWS_REQ).await;
        send(&end1, frame_type::ROW,
            serde_json::json!({"seq": 1, "device": "b", "batchId": "b1"}), &[1]).await;
        send(&end1, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 1}), &[]).await;
        expect_kind(&mut end2, frame_type::HELLO).await;
        history.history.store(true, std::sync::atomic::Ordering::SeqCst);
        send(&end2, frame_type::STATE, state, &[]).await;
        expect_kind(&mut end2, frame_type::ROWS_REQ).await;
        send(&end2, frame_type::ROW,
            serde_json::json!({"seq": 1, "device": "b", "batchId": "b1"}), &[1]).await;
        send(&end2, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 1}), &[]).await;
        (end1, end2)
    });
    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe1, pipe2]), sink, fetch, "dev-a", 0, ChatTuning::default(),
    )
    .await
    .unwrap();
    let _ends = server.await.unwrap();
    for _ in 0..500 {
        if client.stats().cursor == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(client.stats().cursor, 1);
    assert_eq!(fetches.load(std::sync::atomic::Ordering::SeqCst), 1, "the checkpoint was read");
}

#[derive(Default)]
struct ForeverParked {
    checkpoints: std::sync::atomic::AtomicU64,
}
impl ChatDocSink for ForeverParked {
    fn apply_row(&self, _: &[u8], _: u64) -> RowImportOutcome {
        RowImportOutcome::PendingDependencies
    }
    fn apply_checkpoint(&self, _: &[u8], _: u64) -> Result<(), String> {
        self.checkpoints.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
    fn contains_frontier(&self, _: &[u8]) -> bool {
        true
    }
    fn advance_cursor(&self, _: u64) {}
}

struct RoomWithParkedRow {
    dials: Arc<std::sync::atomic::AtomicU64>,
}
impl BinConnector for RoomWithParkedRow {
    fn connect(&self) -> BoxFuture<'static, Result<BinPipe, SyncError>> {
        self.dials.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (pipe, mut end) = pipe_pair();
        tokio::spawn(async move {
            let state = serde_json::json!({"headSeq": 6, "seqFloor": 5,
                "checkpointSeq": 5, "checkpointSize": 16_000_000, "rowCount": 1, "rowBytes": 10});
            let _ = expect_kind(&mut end, frame_type::HELLO).await;
            send(&end, frame_type::STATE, state, b"frontier").await;
            let _ = expect_kind(&mut end, frame_type::ROWS_REQ).await;
            send(&end, frame_type::ROW,
                serde_json::json!({"seq": 6, "device": "viewer", "batchId": "drained"}), b"row").await;
            send(&end, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 6}), &[]).await;
            while end.rx.recv().await.is_some() {}
        });
        Box::pin(async move { Ok(pipe) })
    }
}

#[tokio::test(start_paused = true)]
async fn old_reader_with_the_host_away_stays_quiet() {
    use std::sync::atomic::Ordering::Relaxed;
    let sink = Arc::new(ForeverParked::default());
    let dials = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (fetch, fetches) = fetcher(b"the same stale checkpoint");
    let client = ChatClient::connect_with_tuned(
        Arc::new(RoomWithParkedRow { dials: dials.clone() }),
        sink.clone(),
        fetch,
        "old-phone",
        5,
        ChatTuning::default(),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(600)).await;
    let (d, f) = (dials.load(Relaxed), fetches.load(Relaxed));
    client.shutdown().await;
    assert!(d <= 6 && f <= 2, "dials={d} fetches={f}");
}

#[derive(Default)]
struct NeedsNewerCheckpoint {
    filled: std::sync::atomic::AtomicBool,
    cursor: std::sync::atomic::AtomicU64,
}

impl ChatDocSink for NeedsNewerCheckpoint {
    fn cursor_is_verified(&self) -> bool {
        true
    }
    fn apply_row(&self, _bytes: &[u8], cursor: u64) -> RowImportOutcome {
        if self.filled.load(std::sync::atomic::Ordering::SeqCst) {
            self.cursor.store(cursor, std::sync::atomic::Ordering::SeqCst);
            RowImportOutcome::Applied
        } else {
            RowImportOutcome::PendingDependencies
        }
    }
    fn apply_checkpoint(&self, bytes: &[u8], _cursor: u64) -> Result<(), String> {
        if bytes == b"v2" {
            self.filled.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        Ok(())
    }
    fn contains_frontier(&self, frontier: &[u8]) -> bool {
        frontier != b"f2" || self.filled.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn advance_cursor(&self, _cursor: u64) {}
}

struct VersionedFetcher {
    version: Arc<std::sync::atomic::AtomicU64>,
}
impl CheckpointFetcher for VersionedFetcher {
    fn fetch(&self) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        let v = self.version.load(std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move { Ok(format!("v{v}").into_bytes()) })
    }
}

struct HealthyRoom {
    version: Arc<std::sync::atomic::AtomicU64>,
}
impl BinConnector for HealthyRoom {
    fn connect(&self) -> BoxFuture<'static, Result<BinPipe, SyncError>> {
        let (pipe, mut end) = pipe_pair();
        let version = self.version.clone();
        tokio::spawn(async move {
            let _ = expect_kind(&mut end, frame_type::HELLO).await;
            let v = version.load(std::sync::atomic::Ordering::SeqCst);
            let state = serde_json::json!({"headSeq": 1, "seqFloor": 0, "checkpointSeq": 0,
                "checkpointSize": 8, "rowCount": 1, "rowBytes": 1});
            send(&end, frame_type::STATE, state, format!("f{v}").as_bytes()).await;
            while let Some(bytes) = end.rx.recv().await {
                let Some(frame) = decode(&bytes) else { continue };
                if frame.kind == frame_type::ROWS_REQ {
                    send(&end, frame_type::ROW,
                        serde_json::json!({"seq": 1, "device": "host", "batchId": "b1"}), &[1]).await;
                    send(&end, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 1}), &[]).await;
                }
            }
        });
        Box::pin(async move { Ok(pipe) })
    }
}

#[tokio::test(start_paused = true)]
async fn review_flag_off_parked_row_reads_a_checkpoint_posted_after_it_parked() {
    let sink = Arc::new(NeedsNewerCheckpoint::default());
    let version = Arc::new(std::sync::atomic::AtomicU64::new(1));
    let client = ChatClient::connect_with_tuned(
        Arc::new(HealthyRoom { version: version.clone() }),
        sink.clone(),
        Arc::new(VersionedFetcher { version: version.clone() }),
        "viewer",
        0,
        ChatTuning::default(),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(30)).await;
    version.store(2, std::sync::atomic::Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(600)).await;
    let cursor = client.stats().cursor;
    client.shutdown().await;
    assert_eq!(cursor, 1, "the parked row never imported: the newer checkpoint was never read");
}

#[tokio::test(start_paused = true)]
async fn a_redial_asked_while_down_doesnt_end_the_next_session() {
    let _serial = PATH_AND_TIMING.lock().await;
    let (pipe1, mut end1) = pipe_pair();
    let (pipe2, mut end2) = pipe_pair();
    let (pipe3, _end3) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let flaky = FlakyConnector::new(vec![Some(pipe1), None, Some(pipe2), Some(pipe3)]);
    let s1 = tokio::spawn({
        let state = empty_state_json();
        async move {
            serve_join(&mut end1, state, &[], vec![], false).await;
            end1
        }
    });
    let client = ChatClient::connect_with_tuned(flaky.clone(), sink, fetch, "dev-a", 0, ChatTuning::default())
        .await
        .expect("first join succeeds");
    drop(s1.await.unwrap());
    while flaky.dial_times().len() < 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    client.redial();
    let s2 = tokio::spawn({
        let state = empty_state_json();
        async move {
            serve_join(&mut end2, state, &[], vec![], true).await;
            end2
        }
    });
    let _keep = s2.await.unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(flaky.dial_times().len(), 3, "the join, the refusal, and one recovery");
    assert_eq!(client.stats().disconnects, 1);
    assert!(client.stats().connected);
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn relay_frames_go_out_before_the_backfill_finishes() {
    use crate::chat_relay::{RelayHandle, RelayPolicy};
    struct Versioned;
    impl ChatDocSink for Versioned {
        fn apply_row(&self, _: &[u8], _: u64) -> RowImportOutcome {
            RowImportOutcome::Applied
        }
        fn apply_checkpoint(&self, _: &[u8], _: u64) -> Result<(), String> {
            Ok(())
        }
        fn contains_frontier(&self, _: &[u8]) -> bool {
            true
        }
        fn advance_cursor(&self, _: u64) {}
        fn relay_version(&self) -> Option<Vec<u8>> {
            Some(vec![1])
        }
    }
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(Versioned);
    let (fetch, _) = fetcher(b"");
    let relay = RelayHandle::spawn("phone", sink.clone(), RelayPolicy::default());
    let server = tokio::spawn(async move {
        expect_kind(&mut end, frame_type::HELLO).await;
        send(&end, frame_type::STATE, serde_json::json!({"headSeq": 0, "seqFloor": 0,
            "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0,
            "relay": 1, "legacyPeers": 0}), &[]).await;
        expect_kind(&mut end, frame_type::ROWS_REQ).await;
        let announced = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let frame = decode(&end.rx.recv().await.expect("frame")).expect("decodes");
                if frame.kind == frame_type::ANNOUNCE {
                    return frame;
                }
            }
        })
        .await;
        send(&end, frame_type::ROWS_DONE, serde_json::json!({"headSeq": 0}), &[]).await;
        (announced.is_ok(), end)
    });
    let join = ChatClient::connect_full(
        connector(vec![pipe]), sink, fetch, "phone", 0, ChatTuning::default(), None, Some(relay),
    );
    let (client, served) = tokio::join!(join, server);
    let (announced, _end) = served.unwrap();
    assert!(announced, "the announce waited for the backfill");
    client.unwrap().shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn permanent_rejection_parks_subsequent_durable_rows_and_rejects_stale_replay_prefix() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let empty_state = serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0});
    let quota_sent = Arc::new(tokio::sync::Notify::new());
    let quota_sent_srv = quota_sent.clone();
    let batch_b_queued = Arc::new(tokio::sync::Notify::new());
    let batch_b_queued_srv = batch_b_queued.clone();

    let server = tokio::spawn(async move {
        serve_join(&mut end, empty_state, &[], vec![], false).await;
        let first = expect_kind(&mut end, frame_type::PUSH).await;
        let first_id = first.header["batchId"].as_str().unwrap().to_string();
        assert_eq!(first_id, "batch-a");
        send(
            &end,
            frame_type::ERROR,
            serde_json::json!({"code": "quota", "message": "wait", "batchId": first_id}),
            &[],
        )
        .await;
        quota_sent_srv.notify_one();
        batch_b_queued_srv.notified().await;
        let retry = expect_kind(&mut end, frame_type::PUSH).await;
        assert_eq!(retry.header["batchId"].as_str().unwrap(), "batch-a");
        send(
            &end,
            frame_type::ERROR,
            serde_json::json!({"code": "too_large", "message": "too big", "batchId": "batch-a"}),
            &[],
        )
        .await;
        let unexpected = tokio::time::timeout(Duration::from_millis(200), async {
            loop {
                let bytes = end.rx.recv().await?;
                let frame = decode(&bytes)?;
                if frame.kind == frame_type::PUSH {
                    return Some(frame);
                }
            }
        })
        .await;
        assert!(
            unexpected.is_err(),
            "dependent durable batch-b must be parked when batch-a is permanently rejected"
        );
        end
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");

    let epoch_before = client.rejection_epoch();
    let mut events = client.events();
    client.enqueue_batch_with_durability("batch-a".into(), vec![0x01], true);
    quota_sent.notified().await;
    while client.stats().rejected == 0 {
        tokio::task::yield_now().await;
    }
    client.enqueue_batch_with_durability("batch-b".into(), vec![0x02], true);
    assert_eq!(client.stats().pending_pushes, 2);
    batch_b_queued.notify_one();

    loop {
        if let Ok(ChatEvent::PushRejected) = events.recv().await {
            break;
        }
    }
    assert_eq!(
        client.stats().pending_pushes,
        0,
        "permanent rejection must drop both rejected batch-a and durable successor batch-b"
    );
    assert!(
        client.rejection_epoch() > epoch_before,
        "rejection epoch must advance on permanent rejection"
    );
    assert_eq!(
        client.enqueue_replay_prefix(
            epoch_before,
            vec![
                ("batch-a".into(), vec![0x01]),
                ("batch-b".into(), vec![0x02]),
            ],
        ),
        EnqueueReplayResult::StaleEpoch,
        "stale replay prefix captured before rejection must be rejected"
    );
    assert_eq!(client.stats().pending_pushes, 0);

    let _keep = server.await.unwrap();
    client.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn covering_frontier_during_rejection_cleanup_still_sends_dependent_batch() {
    struct BarrierRaceSink {
        rows: Mutex<Vec<(String, Vec<u8>, bool)>>,
        client: Mutex<Option<Arc<ChatClient>>>,
        rejected_written: (Mutex<bool>, std::sync::Condvar),
        allow_cleanup: (Mutex<bool>, std::sync::Condvar),
        resume_calls: std::sync::atomic::AtomicUsize,
    }

    impl BarrierRaceSink {
        fn new() -> Self {
            Self {
                rows: Mutex::new(vec![
                    ("batch-a".into(), vec![0x01], false),
                    ("batch-b".into(), vec![0x02], false),
                ]),
                client: Mutex::new(None),
                rejected_written: (Mutex::new(false), std::sync::Condvar::new()),
                allow_cleanup: (Mutex::new(false), std::sync::Condvar::new()),
                resume_calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn release_barrier(&self) {
            let client = lock(&self.client).clone();
            let Some(client) = client else {
                return;
            };
            loop {
                let epoch_before = client.rejection_epoch();
                let uploadable: Vec<(String, Vec<u8>)> = {
                    let rows = lock(&self.rows);
                    let mut out = Vec::new();
                    for (id, bytes, rejected) in rows.iter() {
                        if *rejected {
                            break;
                        }
                        out.push((id.clone(), bytes.clone()));
                    }
                    out
                };
                match client.enqueue_replay_prefix(epoch_before, uploadable) {
                    EnqueueReplayResult::Enqueued | EnqueueReplayResult::Deferred => return,
                    EnqueueReplayResult::StaleEpoch => continue,
                }
            }
        }
    }

    impl ChatDocSink for BarrierRaceSink {
        fn reject_update(&self, batch_id: &str) -> Result<(), String> {
            {
                let mut rows = lock(&self.rows);
                for (id, _, rejected) in rows.iter_mut() {
                    if id == batch_id {
                        *rejected = true;
                    }
                }
            }
            {
                let mut written = lock(&self.rejected_written.0);
                *written = true;
                self.rejected_written.1.notify_all();
            }
            let mut allow = lock(&self.allow_cleanup.0);
            while !*allow {
                allow = self
                    .allow_cleanup
                    .1
                    .wait(allow)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            Ok(())
        }

        fn observe_checkpoint_frontier(&self, frontier: &[u8]) {
            if frontier != b"covering-a" {
                return;
            }
            let retired = {
                let mut rows = lock(&self.rows);
                let before = rows.len();
                rows.retain(|(id, _, rejected)| !(id == "batch-a" && *rejected));
                rows.len() != before
            };
            if retired {
                self.release_barrier();
            }
        }

        fn resume_after_rejection(&self) {
            self.resume_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.release_barrier();
        }

        fn apply_row(&self, _bytes: &[u8], _cursor: u64) -> RowImportOutcome {
            RowImportOutcome::Applied
        }
        fn apply_checkpoint(&self, _bytes: &[u8], _cursor: u64) -> Result<(), String> {
            Ok(())
        }
        fn contains_frontier(&self, _frontier: &[u8]) -> bool {
            true
        }
        fn advance_cursor(&self, _cursor: u64) {}
    }

    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(BarrierRaceSink::new());
    let (fetch, _) = fetcher(b"");
    let empty_state = serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0});
    let quota_sent = Arc::new(tokio::sync::Notify::new());
    let quota_sent_srv = quota_sent.clone();
    let batch_b_queued = Arc::new(tokio::sync::Notify::new());
    let batch_b_queued_srv = batch_b_queued.clone();

    let server = tokio::spawn(async move {
        serve_join(&mut end, empty_state, &[], vec![], false).await;
        let first = expect_kind(&mut end, frame_type::PUSH).await;
        assert_eq!(first.header["batchId"].as_str().unwrap(), "batch-a");
        send(
            &end,
            frame_type::ERROR,
            serde_json::json!({"code": "quota", "message": "wait", "batchId": "batch-a"}),
            &[],
        )
        .await;
        quota_sent_srv.notify_one();
        batch_b_queued_srv.notified().await;
        send(
            &end,
            frame_type::ERROR,
            serde_json::json!({"code": "too_large", "message": "too big", "batchId": "batch-a"}),
            &[],
        )
        .await;
        let sent_b = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let bytes = end.rx.recv().await?;
                let frame = decode(&bytes)?;
                if frame.kind == frame_type::PUSH {
                    return Some(frame);
                }
            }
        })
        .await
        .expect("timed out waiting for batch-b after covering frontier")
        .expect("pipe closed before batch-b arrived");
        assert_eq!(sent_b.header["batchId"].as_str().unwrap(), "batch-b");
        send(
            &end,
            frame_type::ACK,
            serde_json::json!({"batchId": "batch-b", "seq": 1}),
            &[],
        )
        .await;
        end
    });

    let client = Arc::new(
        ChatClient::connect_with_tuned(
            connector(vec![pipe]),
            sink.clone(),
            fetch,
            "dev-a",
            0,
            ChatTuning::default(),
        )
        .await
        .expect("join succeeds"),
    );
    *lock(&sink.client) = Some(client.clone());

    client.enqueue_batch_with_durability("batch-a".into(), vec![0x01], true);
    quota_sent.notified().await;
    while client.stats().rejected == 0 {
        tokio::task::yield_now().await;
    }
    client.enqueue_batch_with_durability("batch-b".into(), vec![0x02], true);
    assert_eq!(client.stats().pending_pushes, 2);
    batch_b_queued.notify_one();

    let sink_wait = sink.clone();
    tokio::task::spawn_blocking(move || {
        let mut written = lock(&sink_wait.rejected_written.0);
        while !*written {
            written = sink_wait
                .rejected_written
                .1
                .wait(written)
                .unwrap_or_else(PoisonError::into_inner);
        }
    })
    .await
    .unwrap();

    sink.observe_checkpoint_frontier(b"covering-a");

    {
        let mut allow = lock(&sink.allow_cleanup.0);
        *allow = true;
        sink.allow_cleanup.1.notify_all();
    }

    let _keep = server.await.unwrap();
    assert!(
        sink.resume_calls.load(std::sync::atomic::Ordering::SeqCst) >= 1,
        "deferred replay must resume once rejection cleanup completes"
    );
    *lock(&sink.client) = None;
    if let Ok(client) = Arc::try_unwrap(client) {
        client.shutdown().await;
    }
}

#[tokio::test(start_paused = true)]
async fn permanent_rejection_parks_undurable_successor_and_never_sends_it() {
    #[derive(Default)]
    struct UndurableParkingSink {
        persisted: Mutex<Vec<String>>,
        parked: Mutex<Vec<(String, Vec<u8>)>>,
    }

    impl ChatDocSink for UndurableParkingSink {
        fn persist_update(&self, batch_id: &str, _bytes: &[u8]) -> Result<(), String> {
            lock(&self.persisted).push(batch_id.to_string());
            Ok(())
        }
        fn park_undurable_updates(&self, updates: Vec<(String, Vec<u8>)>) {
            lock(&self.parked).extend(updates);
        }
        fn apply_row(&self, _bytes: &[u8], _cursor: u64) -> RowImportOutcome {
            RowImportOutcome::Applied
        }
        fn apply_checkpoint(&self, _bytes: &[u8], _cursor: u64) -> Result<(), String> {
            Ok(())
        }
        fn contains_frontier(&self, _frontier: &[u8]) -> bool {
            true
        }
        fn advance_cursor(&self, _cursor: u64) {}
    }

    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(UndurableParkingSink::default());
    let (fetch, _) = fetcher(b"");
    let empty_state = serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0});
    let quota_sent = Arc::new(tokio::sync::Notify::new());
    let quota_sent_srv = quota_sent.clone();
    let batch_b_queued = Arc::new(tokio::sync::Notify::new());
    let batch_b_queued_srv = batch_b_queued.clone();
    let release_b = Arc::new(tokio::sync::Notify::new());
    let release_b_srv = release_b.clone();

    let server = tokio::spawn(async move {
        serve_join(&mut end, empty_state, &[], vec![], false).await;
        let first = expect_kind(&mut end, frame_type::PUSH).await;
        assert_eq!(first.header["batchId"].as_str().unwrap(), "batch-a");
        send(
            &end,
            frame_type::ERROR,
            serde_json::json!({"code": "quota", "message": "wait", "batchId": "batch-a"}),
            &[],
        )
        .await;
        quota_sent_srv.notify_one();
        batch_b_queued_srv.notified().await;
        send(
            &end,
            frame_type::ERROR,
            serde_json::json!({"code": "too_large", "message": "too big", "batchId": "batch-a"}),
            &[],
        )
        .await;
        let unexpected = tokio::time::timeout(Duration::from_millis(200), async {
            loop {
                let bytes = end.rx.recv().await?;
                let frame = decode(&bytes)?;
                if frame.kind == frame_type::PUSH {
                    return Some(frame);
                }
            }
        })
        .await;
        assert!(
            unexpected.is_err(),
            "undurable batch-b must not be persisted or pushed behind rejected batch-a"
        );
        release_b_srv.notify_one();
        let restored = expect_kind(&mut end, frame_type::PUSH).await;
        assert_eq!(restored.header["batchId"].as_str().unwrap(), "batch-b");
        send(
            &end,
            frame_type::ACK,
            serde_json::json!({"batchId": "batch-b", "seq": 1}),
            &[],
        )
        .await;
        end
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");

    let mut events = client.events();
    client.enqueue_batch_with_durability("batch-a".into(), vec![0x01], true);
    quota_sent.notified().await;
    while client.stats().rejected == 0 {
        tokio::task::yield_now().await;
    }
    let epoch = client.rejection_epoch();
    assert_eq!(
        client.enqueue_live_undurable(epoch, "batch-b".into(), vec![0x02]),
        EnqueueReplayResult::Enqueued
    );
    assert_eq!(client.stats().pending_pushes, 2);
    batch_b_queued.notify_one();

    loop {
        if let Ok(ChatEvent::PushRejected) = events.recv().await {
            break;
        }
    }
    assert_eq!(client.stats().pending_pushes, 0);
    assert!(
        lock(&sink.persisted).is_empty(),
        "ensure_durable must never persist parked undurable successor"
    );
    let parked = std::mem::take(&mut *lock(&sink.parked));
    assert_eq!(parked, vec![("batch-b".to_string(), vec![0x02])]);

    release_b.notified().await;
    assert_eq!(
        client.enqueue_replay_with_undurable(client.rejection_epoch(), Vec::new(), parked),
        EnqueueReplayResult::Enqueued
    );

    let _keep = server.await.unwrap();
    assert_eq!(lock(&sink.persisted).as_slice(), &["batch-b".to_string()]);
    client.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn take_undurable_on_teardown_waits_for_in_flight_rejection_handoff() {
    struct HandoffPauseSink {
        parked: Mutex<Vec<(String, Vec<u8>)>>,
        handoff_entered: (Mutex<bool>, Condvar),
        allow_handoff: (Mutex<bool>, Condvar),
    }

    impl HandoffPauseSink {
        fn new() -> Self {
            Self {
                parked: Mutex::new(vec![("oversized-c".into(), vec![0x03])]),
                handoff_entered: (Mutex::new(false), Condvar::new()),
                allow_handoff: (Mutex::new(false), Condvar::new()),
            }
        }
    }

    impl ChatDocSink for HandoffPauseSink {
        fn park_undurable_updates(&self, updates: Vec<(String, Vec<u8>)>) {
            {
                let mut entered = lock(&self.handoff_entered.0);
                *entered = true;
                self.handoff_entered.1.notify_all();
            }
            {
                let mut allow = lock(&self.allow_handoff.0);
                while !*allow {
                    allow = self
                        .allow_handoff
                        .1
                        .wait(allow)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
            let mut parked = lock(&self.parked);
            let mut merged = updates;
            merged.append(&mut *parked);
            *parked = merged;
        }
        fn apply_row(&self, _bytes: &[u8], _cursor: u64) -> RowImportOutcome {
            RowImportOutcome::Applied
        }
        fn apply_checkpoint(&self, _bytes: &[u8], _cursor: u64) -> Result<(), String> {
            Ok(())
        }
        fn contains_frontier(&self, _frontier: &[u8]) -> bool {
            true
        }
        fn advance_cursor(&self, _cursor: u64) {}
    }

    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(HandoffPauseSink::new());
    let (fetch, _) = fetcher(b"");
    let empty_state = serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0});
    let quota_sent = Arc::new(tokio::sync::Notify::new());
    let quota_sent_srv = quota_sent.clone();
    let batch_b_queued = Arc::new(tokio::sync::Notify::new());
    let batch_b_queued_srv = batch_b_queued.clone();

    let server = tokio::spawn(async move {
        serve_join(&mut end, empty_state, &[], vec![], false).await;
        let first = expect_kind(&mut end, frame_type::PUSH).await;
        assert_eq!(first.header["batchId"].as_str().unwrap(), "batch-a");
        send(
            &end,
            frame_type::ERROR,
            serde_json::json!({"code": "quota", "message": "wait", "batchId": "batch-a"}),
            &[],
        )
        .await;
        quota_sent_srv.notify_one();
        batch_b_queued_srv.notified().await;
        send(
            &end,
            frame_type::ERROR,
            serde_json::json!({"code": "too_large", "message": "too big", "batchId": "batch-a"}),
            &[],
        )
        .await;
        end
    });

    let client = Arc::new(
        ChatClient::connect_with_tuned(
            connector(vec![pipe]),
            sink.clone(),
            fetch,
            "dev-a",
            0,
            ChatTuning::default(),
        )
        .await
        .expect("join succeeds"),
    );

    client.enqueue_batch_with_durability("batch-a".into(), vec![0x01], true);
    quota_sent.notified().await;
    while client.stats().rejected == 0 {
        tokio::task::yield_now().await;
    }
    let epoch = client.rejection_epoch();
    assert_eq!(
        client.enqueue_live_undurable(epoch, "batch-b".into(), vec![0x02]),
        EnqueueReplayResult::Enqueued
    );
    batch_b_queued.notify_one();

    let sink_wait = sink.clone();
    tokio::task::spawn_blocking(move || {
        let mut entered = lock(&sink_wait.handoff_entered.0);
        while !*entered {
            entered = sink_wait
                .handoff_entered
                .1
                .wait(entered)
                .unwrap_or_else(PoisonError::into_inner);
        }
    })
    .await
    .unwrap();

    let teardown_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let teardown_done_flag = teardown_done.clone();
    let teardown_client = client.clone();
    let teardown_task = tokio::task::spawn_blocking(move || {
        let undurable = teardown_client.take_undurable_on_teardown();
        teardown_done_flag.store(true, std::sync::atomic::Ordering::SeqCst);
        undurable
    });

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !teardown_done.load(std::sync::atomic::Ordering::SeqCst),
        "teardown must wait for in-flight rejection handoff before draining"
    );

    {
        let mut allow = lock(&sink.allow_handoff.0);
        *allow = true;
        sink.allow_handoff.1.notify_all();
    }

    let remaining_undurable = tokio::time::timeout(Duration::from_secs(5), teardown_task)
        .await
        .expect("teardown should resume once rejection handoff finishes")
        .unwrap();
    assert!(remaining_undurable.is_empty());
    assert_eq!(
        *lock(&sink.parked),
        vec![
            ("batch-b".to_string(), vec![0x02]),
            ("oversized-c".to_string(), vec![0x03]),
        ]
    );

    let _keep = server.await.unwrap();
    if let Ok(client) = Arc::try_unwrap(client) {
        client.shutdown().await;
    }
}

#[test]
fn http_status_error_classifies_overload_and_rate_limit_with_retry_after() {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::RETRY_AFTER, "5".parse().unwrap());
    let err = crate::http_status_error(
        "chat push",
        reqwest::StatusCode::SERVICE_UNAVAILABLE,
        &headers,
    );
    assert!(matches!(
        err,
        SyncError::Throttled {
            retry_after: Some(d),
            ..
        } if d == Duration::from_secs(5)
    ));

    headers.insert(reqwest::header::RETRY_AFTER, " 12 ".parse().unwrap());
    let rate = crate::http_status_error(
        "chat push",
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        &headers,
    );
    assert!(matches!(
        rate,
        SyncError::Throttled {
            retry_after: Some(d),
            ..
        } if d == Duration::from_secs(12)
    ));

    let empty = reqwest::header::HeaderMap::new();
    let no_header = crate::http_status_error(
        "chat push",
        reqwest::StatusCode::SERVICE_UNAVAILABLE,
        &empty,
    );
    assert!(matches!(
        no_header,
        SyncError::Throttled {
            retry_after: None,
            ..
        }
    ));

    let internal = crate::http_status_error(
        "chat push",
        reqwest::StatusCode::INTERNAL_SERVER_ERROR,
        &headers,
    );
    assert!(matches!(internal, SyncError::Protocol(_)));
}

struct ThrottledPushTransport {
    pushes: Arc<std::sync::atomic::AtomicUsize>,
    pulls: Arc<std::sync::atomic::AtomicUsize>,
    fail_times: usize,
    retry_after: Option<Duration>,
}

impl ChatTransport for ThrottledPushTransport {
    fn fetch_rows(&self, _after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        self.pulls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async { Ok(Vec::new()) })
    }

    fn push(
        &self,
        batch_id: String,
        _bytes: Vec<u8>,
    ) -> BoxFuture<'static, Result<String, SyncError>> {
        let attempt = self
            .pushes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let fail = attempt < self.fail_times;
        let retry_after = self.retry_after;
        Box::pin(async move {
            if fail {
                Err(SyncError::Throttled {
                    message: "chat push http 503 Service Unavailable".into(),
                    retry_after,
                })
            } else {
                Ok(serde_json::json!({ "batchId": batch_id, "seq": 1, "dup": false }).to_string())
            }
        })
    }
}

struct SeededPushSink(Vec<(String, Vec<u8>)>);

impl ChatDocSink for SeededPushSink {
    fn pending_updates(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        Ok(self.0.clone())
    }
    fn apply_row(&self, _bytes: &[u8], _cursor: u64) -> RowImportOutcome {
        RowImportOutcome::Applied
    }
    fn apply_checkpoint(&self, _bytes: &[u8], _cursor: u64) -> Result<(), String> {
        Ok(())
    }
    fn contains_frontier(&self, _frontier: &[u8]) -> bool {
        true
    }
    fn advance_cursor(&self, _cursor: u64) {}
}

#[tokio::test(start_paused = true)]
async fn throttled_http_push_backs_off_exponentially_respecting_retry_after_and_skips_pull() {
    use std::sync::atomic::Ordering::SeqCst;

    let sink = Arc::new(SeededPushSink(vec![("b1".into(), vec![1, 2, 3])]));
    let (fetch, _) = fetcher(b"");
    let pushes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let pulls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let transport = Arc::new(ThrottledPushTransport {
        pushes: pushes.clone(),
        pulls: pulls.clone(),
        fail_times: 2,
        retry_after: Some(Duration::from_secs(5)),
    });
    let client = ChatClient::connect_full(
        connector(Vec::new()),
        sink,
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
        Some(transport),
        None,
    )
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(pushes.load(SeqCst), 1);
    assert_eq!(pulls.load(SeqCst), 0);

    tokio::time::sleep(Duration::from_secs(12)).await;
    assert_eq!(pushes.load(SeqCst), 2);
    assert_eq!(pulls.load(SeqCst), 0);

    tokio::time::sleep(Duration::from_secs(24)).await;
    assert_eq!(pushes.load(SeqCst), 3);
    assert!(pulls.load(SeqCst) >= 1);
    assert_eq!(client.stats().pending_pushes, 0);

    client.shutdown().await;
}

struct ThrottledConnector {
    dials: Arc<std::sync::atomic::AtomicUsize>,
    retry_after: Option<Duration>,
}

impl BinConnector for ThrottledConnector {
    fn connect(&self) -> BoxFuture<'static, Result<BinPipe, SyncError>> {
        self.dials.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let retry_after = self.retry_after;
        Box::pin(async move {
            Err(SyncError::Throttled {
                message: "ws http 503".into(),
                retry_after,
            })
        })
    }
}

fn test_actor(
    sink: Arc<dyn ChatDocSink>,
    transport: Option<Arc<dyn ChatTransport>>,
) -> (Actor, watch::Sender<bool>) {
    let (events, _) = broadcast::channel(16);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (nudge_tx, nudge_rx) = mpsc::channel(1);
    let (_probe_tx, probe_rx) = mpsc::channel(1);
    let (_redial_tx, redial_rx) = mpsc::channel(1);
    let (_presence_tx, presence_rx) = mpsc::channel(4);
    let (_ctrl_tx, ctrl_rx) = mpsc::channel(128);
    let (fetch, _) = fetcher(b"");
    let pending = sink
        .pending_updates()
        .unwrap()
        .into_iter()
        .map(|(batch_id, bytes)| PendingPush {
            batch_id,
            bytes,
            durable: true,
        })
        .collect();
    let shared = Arc::new(Mutex::new(Shared {
        pending,
        ..Shared::default()
    }));
    let actor = Actor {
        shared,
        rejection_done: Arc::new(Condvar::new()),
        sink,
        fetcher: fetch,
        device_id: "dev-a".to_string(),
        connector: connector(Vec::new()),
        tuning: ChatTuning::default(),
        events,
        shutdown: shutdown_rx,
        nudge: nudge_tx,
        nudge_rx,
        probe_rx,
        redial_rx,
        presence_rx,
        ctrl_rx,
        flags: Arc::new(Flags::default()),
        cursor_amnesty_done: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        transport,
        offline_task: Arc::new(Mutex::new(None)),
        sync_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        checkpoint_gate: Arc::new(tokio::sync::Mutex::new(())),
        relay: None,
        resumed: false,
    };
    (actor, shutdown_tx)
}

#[tokio::test(start_paused = true)]
async fn ws_throttle_does_not_block_http_fallback_drain() {
    use std::sync::atomic::Ordering::SeqCst;

    let dials = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let pushes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let pulls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let ws = Arc::new(ThrottledConnector {
        dials: dials.clone(),
        retry_after: Some(Duration::from_secs(10)),
    });
    let transport = Arc::new(ThrottledPushTransport {
        pushes: pushes.clone(),
        pulls: pulls.clone(),
        fail_times: 0,
        retry_after: None,
    });
    let sink = Arc::new(SeededPushSink(Vec::new()));
    let (fetch, _) = fetcher(b"");
    let client = ChatClient::connect_full(
        ws,
        sink,
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
        Some(transport),
        None,
    )
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(dials.load(SeqCst), 1);
    assert_eq!(pushes.load(SeqCst), 0);

    client.enqueue_batch("b-after-ws-throttle".into(), vec![7, 8, 9]);
    assert_eq!(client.stats().pending_pushes, 1);

    tokio::time::sleep(Duration::from_secs(14)).await;
    assert!(dials.load(SeqCst) >= 2);
    assert_eq!(pushes.load(SeqCst), 1);
    assert!(pulls.load(SeqCst) >= 2);
    assert_eq!(client.stats().pending_pushes, 0);

    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn wait_backoff_preserves_ws_retry_after_across_wake_and_online() {
    let sink = Arc::new(SeededPushSink(Vec::new()));
    let (mut actor, shutdown_tx) = test_actor(sink, None);
    let (wake_tx, mut wake_rx) = broadcast::channel(4);
    let (online_tx, mut online_rx) = broadcast::channel(4);

    note_throttle(&actor.flags.ws_backoff, Some(Duration::from_secs(10)));
    let started = tokio::time::Instant::now();
    let online_signal = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let _ = online_tx.send(());
    });
    let waited = actor
        .wait_backoff(&mut wake_rx, &mut online_rx, Duration::from_secs(30))
        .await;
    online_signal.await.unwrap();
    let elapsed = started.elapsed();
    assert!(matches!(waited, Waited::Woke));
    assert!(
        elapsed >= Duration::from_secs(10),
        "expected online wake to preserve 10s ws Retry-After, got {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(20),
        "expected online wake to beat 30s ordinary backoff, got {elapsed:?}"
    );

    clear_throttle(&actor.flags.ws_backoff);
    note_throttle(&actor.flags.ws_backoff, Some(Duration::from_secs(8)));
    let started = tokio::time::Instant::now();
    let wake_signal = tokio::spawn({
        let wake_tx = wake_tx.clone();
        async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let _ = wake_tx.send(());
        }
    });
    let waited = actor
        .wait_backoff(&mut wake_rx, &mut online_rx, Duration::from_secs(30))
        .await;
    wake_signal.await.unwrap();
    let elapsed = started.elapsed();
    assert!(matches!(waited, Waited::Woke));
    assert!(
        elapsed >= Duration::from_secs(8),
        "expected wake to preserve 8s ws Retry-After, got {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(20),
        "expected wake to beat 30s ordinary backoff, got {elapsed:?}"
    );

    clear_throttle(&actor.flags.ws_backoff);
    note_throttle(&actor.flags.ws_backoff, Some(Duration::from_secs(20)));
    let started = tokio::time::Instant::now();
    let stop_signal = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let _ = wake_tx.send(());
        tokio::time::sleep(Duration::from_secs(1)).await;
        let _ = shutdown_tx.send(true);
    });
    let waited = actor
        .wait_backoff(&mut wake_rx, &mut online_rx, Duration::from_secs(30))
        .await;
    stop_signal.await.unwrap();
    assert!(matches!(waited, Waited::Shutdown));
    assert!(started.elapsed() < Duration::from_secs(5));
}

struct GatedThrottledTransport {
    pushes: Arc<std::sync::atomic::AtomicUsize>,
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    retry_after: Option<Duration>,
}

impl ChatTransport for GatedThrottledTransport {
    fn fetch_rows(&self, _after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn push(
        &self,
        _batch_id: String,
        _bytes: Vec<u8>,
    ) -> BoxFuture<'static, Result<String, SyncError>> {
        self.pushes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let entered = self.entered.clone();
        let release = self.release.clone();
        let retry_after = self.retry_after;
        Box::pin(async move {
            entered.notify_one();
            release.notified().await;
            Err(SyncError::Throttled {
                message: "chat push http 503 Service Unavailable".into(),
                retry_after,
            })
        })
    }
}

#[tokio::test(start_paused = true)]
async fn spawn_offline_sync_checks_cooldown_after_claiming_sync_slot() {
    use std::sync::atomic::Ordering::{Acquire, SeqCst};

    let pushes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let transport = Arc::new(GatedThrottledTransport {
        pushes: pushes.clone(),
        entered: entered.clone(),
        release: release.clone(),
        retry_after: Some(Duration::from_secs(5)),
    });
    let sink = Arc::new(SeededPushSink(vec![("b1".into(), vec![1, 2, 3])]));
    let (actor, _shutdown_tx) = test_actor(sink, Some(transport));

    actor.spawn_offline_sync();
    entered.notified().await;
    assert_eq!(pushes.load(SeqCst), 1);
    assert!(actor.sync_busy.load(Acquire));

    actor.spawn_offline_sync();
    tokio::task::yield_now().await;
    assert_eq!(pushes.load(SeqCst), 1);

    let first_task = lock(&actor.offline_task).take().expect("offline task");
    release.notify_one();
    first_task.await.unwrap();

    actor.spawn_offline_sync();
    assert!(!actor.sync_busy.load(Acquire));
    assert!(lock(&actor.offline_task).is_none());
    assert_eq!(pushes.load(SeqCst), 1);

    tokio::time::sleep(Duration::from_secs(6)).await;
    actor.spawn_offline_sync();
    entered.notified().await;
    assert_eq!(pushes.load(SeqCst), 2);
    release.notify_one();
    let second_task = lock(&actor.offline_task).take();
    if let Some(task) = second_task {
        task.await.unwrap();
    }
}

#[tokio::test]
async fn read_only_viewer_or_frozen_suppresses_ws_and_http_pushes() {
    let (p1, mut end1) = pipe_pair();
    let (fetch, _) = fetcher(b"");
    let sink = Arc::new(SeededPushSink(vec![("b1".into(), vec![1, 2, 3])]));
    let pushes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let pulls = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    struct RecordingPushTransport {
        pushes: Arc<std::sync::atomic::AtomicUsize>,
        pulls: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl ChatTransport for RecordingPushTransport {
        fn push(&self, _batch_id: String, _bytes: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
            self.pushes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async { Ok(r#"{"batchId":"b1","seq":1}"#.to_string()) })
        }
        fn fetch_rows(&self, _after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
            self.pulls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut out = Vec::new();
            let frame = encode(
                frame_type::STATE,
                &serde_json::json!({
                    "headSeq": 0,
                    "seqFloor": 0,
                    "checkpointSeq": 0,
                    "checkpointSize": 0,
                    "role": "viewer",
                    "frozen": false
                }),
                &[],
            );
            out.extend_from_slice(&(frame.len() as u32).to_le_bytes());
            out.extend_from_slice(&frame);
            let done = encode(frame_type::ROWS_DONE, &serde_json::json!({ "headSeq": 0 }), &[]);
            out.extend_from_slice(&(done.len() as u32).to_le_bytes());
            out.extend_from_slice(&done);
            Box::pin(async move { Ok(out) })
        }
    }

    let transport = Arc::new(RecordingPushTransport {
        pushes: pushes.clone(),
        pulls: pulls.clone(),
    });
    let client = ChatClient::connect_full_with_read_only(
        connector(vec![p1]),
        sink,
        fetch,
        "dev-viewer",
        0,
        ChatTuning::default(),
        Some(transport),
        None,
        true,
    )
    .await
    .unwrap();

    // Even before WS join completes (offline HTTP sync runs first), read-only must NOT push rows.
    serve_join(
        &mut end1,
        serde_json::json!({
            "headSeq": 0,
            "seqFloor": 0,
            "checkpointSeq": 0,
            "checkpointSize": 0,
            "role": "viewer",
            "frozen": false
        }),
        &[],
        Vec::new(),
        false,
    )
    .await;

    // Enqueue another update while read-only and ensure nothing pushes over WS.
    client.enqueue_update(vec![9, 9]);
    let no_push = tokio::time::timeout(Duration::from_millis(80), end1.rx.recv()).await;
    assert!(no_push.is_err(), "read-only viewer must not push WS rows");
    assert_eq!(
        pushes.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "read-only viewer must not push HTTP /rows"
    );
    assert!(client.is_read_only());

    // Promote server state to driver & unfrozen, and clear explicit read-only -> queued batches push.
    send(
        &end1,
        frame_type::STATE,
        serde_json::json!({
            "headSeq": 0,
            "seqFloor": 0,
            "checkpointSeq": 0,
            "checkpointSize": 0,
            "role": "driver",
            "frozen": false
        }),
        &[],
    )
    .await;
    client.set_read_only(false);
    let pushed1 =
        tokio::time::timeout(Duration::from_secs(2), expect_kind(&mut end1, frame_type::PUSH))
            .await
            .expect("promoted driver should flush pending pushes");
    assert!(pushed1.header["batchId"].is_string());
    let pushed2 =
        tokio::time::timeout(Duration::from_secs(2), expect_kind(&mut end1, frame_type::PUSH))
            .await
            .expect("promoted driver should flush second queued push");
    assert!(pushed2.header["batchId"].is_string());

    // Frozen room detected from STATE re-engages read-only mode automatically.
    send(
        &end1,
        frame_type::STATE,
        serde_json::json!({
            "headSeq": 0,
            "seqFloor": 0,
            "checkpointSeq": 0,
            "checkpointSize": 0,
            "role": "driver",
            "frozen": true
        }),
        &[],
    )
    .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(client.is_read_only());
    client.enqueue_update(vec![7, 7]);
    let frozen_no_push = tokio::time::timeout(Duration::from_millis(80), end1.rx.recv()).await;
    assert!(frozen_no_push.is_err(), "frozen room must suppress pushes");

    client.shutdown().await;
}

#[tokio::test]
async fn presence_and_comment_frames_update_snapshots_and_emit_events() {
    let (p1, mut end1) = pipe_pair();
    let (fetch, _) = fetcher(b"");
    let sink = Arc::new(RecordingSink::default());

    let join = tokio::spawn(ChatClient::connect_with_tuned(
        connector(vec![p1]),
        sink,
        fetch,
        "dev-1",
        0,
        ChatTuning::default(),
    ));
    serve_join(
        &mut end1,
        serde_json::json!({
            "headSeq": 0,
            "seqFloor": 0,
            "checkpointSeq": 0,
            "checkpointSize": 0
        }),
        &[],
        Vec::new(),
        false,
    )
    .await;
    let client = join.await.unwrap().unwrap();
    let mut events = client.events();

    // Outbound presence state & comment post/sync requests
    client.send_presence_state(zeron_proto::PresenceState::Typing);
    let pres_out = expect_kind(&mut end1, frame_type::PRESENCE).await;
    assert_eq!(pres_out.header["state"], "typing");

    client
        .post_comment("check @u2", Some("m-1".into()), vec!["u2".into()])
        .unwrap();
    let post_out = expect_kind(&mut end1, frame_type::COMMENT_POST).await;
    assert_eq!(post_out.header["op"], "add");
    let post_payload: wire::CommentPostPayload = serde_json::from_slice(&post_out.payload).unwrap();
    assert_eq!(post_payload.body, "check @u2");
    assert_eq!(post_payload.reply_to_message_id.as_deref(), Some("m-1"));
    assert_eq!(post_payload.mentions, vec!["u2".to_string()]);

    client.request_comments(5).unwrap();
    let sync_out = expect_kind(&mut end1, frame_type::COMMENTS_SYNC).await;
    assert_eq!(sync_out.header["afterSeq"], 5);

    // Inbound presence: add then left
    send(
        &end1,
        frame_type::PRESENCE,
        serde_json::json!({
            "device": "dev-2",
            "at": 1000,
            "userId": "u2",
            "state": "commenting",
            "role": "viewer"
        }),
        &[],
    )
    .await;
    loop {
        if matches!(events.recv().await.unwrap(), ChatEvent::Presence) {
            break;
        }
    }
    let snap = client.presence_snapshot();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].user_id, "u2");
    assert_eq!(snap[0].device_id, "dev-2");
    assert_eq!(snap[0].state, zeron_proto::PresenceState::Commenting);
    assert_eq!(snap[0].role, Some(zeron_proto::ShareRole::Viewer));

    send(
        &end1,
        frame_type::PRESENCE,
        serde_json::json!({
            "device": "dev-2",
            "at": 2000,
            "userId": "u2",
            "state": "left"
        }),
        &[],
    )
    .await;
    loop {
        if matches!(events.recv().await.unwrap(), ChatEvent::Presence) {
            break;
        }
    }
    assert!(client.presence_snapshot().is_empty());

    // Inbound comments sync + live comment event
    let c1 = zeron_proto::SessionComment {
        seq: 1,
        id: "c1".into(),
        chat_id: "chat-1".into(),
        author_user_id: "u1".into(),
        body: "first".into(),
        reply_to_message_id: None,
        mentions: vec![],
        created_at: 100,
        edited_at: None,
        deleted_at: None,
    };
    let c2 = zeron_proto::SessionComment {
        seq: 2,
        id: "c2".into(),
        chat_id: "chat-1".into(),
        author_user_id: "u2".into(),
        body: "second".into(),
        reply_to_message_id: Some("m-1".into()),
        mentions: vec!["u1".into()],
        created_at: 200,
        edited_at: None,
        deleted_at: None,
    };
    send(
        &end1,
        frame_type::COMMENTS_SYNC,
        serde_json::json!({ "headSeq": 1, "afterSeq": 0, "count": 1 }),
        &serde_json::to_vec(&serde_json::json!({ "comments": [c1], "headSeq": 1 })).unwrap(),
    )
    .await;
    send(
        &end1,
        frame_type::COMMENT_EVENT,
        serde_json::json!({ "op": "add", "seq": 2, "id": "c2" }),
        &serde_json::to_vec(&serde_json::json!({ "op": "add", "comment": c2 })).unwrap(),
    )
    .await;

    let mut saw_sync = false;
    let mut saw_event = false;
    while !saw_sync || !saw_event {
        match events.recv().await.unwrap() {
            ChatEvent::CommentsSync { head_seq, comments } => {
                assert_eq!(head_seq, 1);
                assert_eq!(comments.len(), 1);
                saw_sync = true;
            }
            ChatEvent::CommentEvent { op, comment } => {
                assert_eq!(op, "add");
                assert_eq!(comment.id, "c2");
                saw_event = true;
            }
            _ => {}
        }
    }
    let (head_seq, all_comments) = client.comments_snapshot();
    assert_eq!(head_seq, 2);
    assert_eq!(all_comments.len(), 2);
    assert_eq!(all_comments[0].id, "c1");
    assert_eq!(all_comments[1].id, "c2");

    client.shutdown().await;
}
