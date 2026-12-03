//! RegistryDoc unit tests. The merge cases mirror
//! `edge/src/registry-core.test.ts` — shared vectors; change both together.
//! The typed-API cases mirror `workspace.rs`'s tests so the drop-in claim is
//! tested, not asserted.

use super::*;
use zeron_proto::{HarnessId, SandboxLevel, SessionStatus};

fn ts(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or(DateTime::UNIX_EPOCH)
}

fn hlc(ms: i64) -> String {
    encode_hlc(ms, 0, "dev-a")
}

fn hlc_by(ms: i64, device: &str) -> String {
    encode_hlc(ms, 0, device)
}

fn upsert(set: &[(&str, Value)], at: i64) -> RowOp {
    RowOp {
        kind: "chats".into(),
        id: "chat-1".into(),
        op: OpKind::Upsert,
        set: Some(
            set.iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        ),
        hlc: hlc(at),
        clocks: None,
    }
}

fn update(set: &[(&str, Value)], hlc: String) -> RowOp {
    RowOp {
        kind: "chats".into(),
        id: "chat-1".into(),
        op: OpKind::Update,
        set: Some(
            set.iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        ),
        hlc,
        clocks: None,
    }
}

fn delete(at: i64) -> RowOp {
    RowOp {
        kind: "chats".into(),
        id: "chat-1".into(),
        op: OpKind::Delete,
        set: None,
        hlc: hlc(at),
        clocks: None,
    }
}

fn applied(row: Option<&RegistryRow>, op: &RowOp) -> RegistryRow {
    let (next, changed) = apply_op(row, op);
    assert!(changed, "expected op to change the row");
    next.expect("row after change")
}

// ── merge semantics (mirror of registry-core.test.ts) ───────────────────────

#[test]
fn hlc_orders_lexicographically() {
    assert!(hlc(2) > hlc(1));
    assert!(encode_hlc(1, 2, "a") > encode_hlc(1, 1, "a"));
    assert!(encode_hlc(1, 1, "b") > encode_hlc(1, 1, "a"));
    assert!(hlc(10_000) > hlc(999));
}

#[test]
fn hlc_clock_is_monotonic_across_regressions() {
    let mut clock = HlcClock::default();
    let a = clock.next(1_000, "d");
    let b = clock.next(500, "d"); // wall clock went backwards
    let c = clock.next(1_000, "d"); // and stalled
    assert!(b > a);
    assert!(c > b);
}

#[test]
fn upsert_creates_update_never_does() {
    let row = applied(None, &upsert(&[("title", json!("hello"))], 1000));
    assert_eq!(row.fields["title"], json!("hello"));
    let (missing, changed) = apply_op(None, &update(&[("title", json!("x"))], hlc(2000)));
    assert!(!changed);
    assert!(missing.is_none());
}

#[test]
fn field_lww_newer_wins_older_and_ties_lose() {
    let row = applied(
        None,
        &upsert(
            &[("title", json!("hello")), ("archived", json!(false))],
            1000,
        ),
    );
    let (_, changed) = apply_op(Some(&row), &update(&[("title", json!("stale"))], hlc(500)));
    assert!(!changed);
    // Exact replay: strict-> compare makes re-pushes idempotent.
    let (_, changed) = apply_op(
        Some(&row),
        &upsert(
            &[("title", json!("hello")), ("archived", json!(false))],
            1000,
        ),
    );
    assert!(!changed);
    let renamed = applied(
        Some(&row),
        &update(&[("title", json!("renamed"))], hlc_by(2000, "dev-b")),
    );
    assert_eq!(renamed.fields["title"], json!("renamed"));
    assert_eq!(renamed.clocks["archived"], hlc(1000));
}

#[test]
fn same_ms_conflicts_settle_by_device_deterministically() {
    let base = applied(None, &upsert(&[("title", json!("hello"))], 1000));
    let from_a = update(&[("title", json!("A"))], hlc_by(5000, "dev-a"));
    let from_b = update(&[("title", json!("B"))], hlc_by(5000, "dev-b"));
    let ab = apply_op(apply_op(Some(&base), &from_a).0.as_ref(), &from_b)
        .0
        .unwrap();
    let ba = apply_op(apply_op(Some(&base), &from_b).0.as_ref(), &from_a)
        .0
        .unwrap();
    assert_eq!(ab.fields["title"], json!("B"));
    assert_eq!(ba.fields["title"], json!("B"));
}

#[test]
fn null_deletes_fields_with_a_clock() {
    let row = applied(
        None,
        &upsert(&[("title", json!("x")), ("name", json!("y"))], 1000),
    );
    let row = applied(Some(&row), &update(&[("name", Value::Null)], hlc(2000)));
    assert!(!row.fields.contains_key("name"));
    assert_eq!(row.clocks["name"], hlc(2000));
    let (_, changed) = apply_op(Some(&row), &update(&[("name", json!("zombie"))], hlc(1500)));
    assert!(!changed);
}

#[test]
fn delete_only_wins_when_causally_newer() {
    let row = applied(None, &upsert(&[("title", json!("hello"))], 1000));
    let (_, changed) = apply_op(Some(&row), &delete(500));
    assert!(!changed);
    let gone = applied(Some(&row), &delete(2000));
    assert!(gone.deleted);
    assert!(gone.fields.is_empty());
    // Updates never touch tombstones.
    let (_, changed) = apply_op(
        Some(&gone),
        &update(&[("title", json!("ghost"))], hlc(3000)),
    );
    assert!(!changed);
    // Older upsert can't revive; newer revives from ONLY its own fields.
    let (_, changed) = apply_op(Some(&gone), &upsert(&[("title", json!("old"))], 1500));
    assert!(!changed);
    let revived = applied(Some(&gone), &upsert(&[("title", json!("back"))], 4000));
    assert!(!revived.deleted);
    assert_eq!(revived.fields.len(), 1);
    assert_eq!(revived.fields["title"], json!("back"));
}

#[test]
fn delete_on_missing_plants_guard_tombstone() {
    let gone = applied(None, &delete(1000));
    assert!(gone.deleted);
    let (_, changed) = apply_op(Some(&gone), &upsert(&[("title", json!("late"))], 500));
    assert!(!changed);
}

#[test]
fn seed_ops_preserve_original_causality() {
    let row = applied(
        None,
        &upsert(&[("title", json!("old")), ("status", json!("idle"))], 1000),
    );
    let row = applied(
        Some(&row),
        &update(&[("status", json!("working"))], hlc(9000)),
    );
    let seeded = applied(None, &row_to_seed_op(&row));
    assert_eq!(seeded.fields, row.fields);
    assert_eq!(seeded.clocks, row.clocks);
    let (_, changed) = apply_op(
        Some(&seeded),
        &update(&[("status", json!("errored"))], hlc(5000)),
    );
    assert!(!changed);
    // Tombstones round-trip too.
    let gone = applied(None, &delete(7000));
    let reseeded = applied(None, &row_to_seed_op(&gone));
    assert!(reseeded.deleted);
    assert_eq!(reseeded.del_hlc.as_deref(), Some(hlc(7000).as_str()));
}

#[test]
fn wire_shapes_match_the_edge() {
    // The exact JSON the TS side produces/consumes (registry-core.ts).
    let op: RowOp = serde_json::from_value(json!({
        "kind": "chats", "id": "chat-1", "op": "upsert",
        "set": {"title": "hi", "gone": null},
        "hlc": "0000000001000-000000-dev-a",
        "clocks": {"title": "0000000002000-000000-dev-b"}
    }))
    .unwrap();
    assert_eq!(op.op, OpKind::Upsert);
    assert_eq!(op.clock_for("title"), "0000000002000-000000-dev-b");
    assert_eq!(op.clock_for("gone"), "0000000001000-000000-dev-a");
    let row: RegistryRow = serde_json::from_value(json!({
        "kind": "chats", "id": "chat-1", "seq": 7, "deleted": false,
        "fields": {"title": "hi"}, "clocks": {"title": "0000000001000-000000-dev-a"}
    }))
    .unwrap();
    assert_eq!(row.seq, 7);
    let back = serde_json::to_value(&row).unwrap();
    assert_eq!(back["delHlc"], Value::Null); // skipped, not "del_hlc"
    assert!(back.get("del_hlc").is_none());
    let del: RowOp = serde_json::from_value(json!({
        "kind": "chats", "id": "c", "op": "delete", "hlc": "0000000001000-000000-d"
    }))
    .unwrap();
    assert_eq!(del.op, OpKind::Delete);
}

// ── doc lifecycle ───────────────────────────────────────────────────────────

fn device(id: &str, name: &str) -> Device {
    Device {
        id: id.into(),
        name: name.into(),
        platform: "linux".into(),
        last_seen_at: Some(ts(1_000)),
        created_at: Some(ts(500)),
        version: Some("0.1.0".into()),
        cursor_sdk_version: Some("1.0.31".into()),
        capabilities: Vec::new(),
    }
}

fn chat(id: &str, device_id: &str) -> Chat {
    Chat {
        id: id.into(),
        device_id: device_id.into(),
        title: Some("First chat".into()),
        archived: false,
        cwd: Some("/tmp/repo".into()),
        branch: Some("main".into()),
        checkout_id: None,
        source_context: None,
        config: Some(ChatConfig {
            harness: HarnessId::Mock,
            model: Some("mock-1".into()),
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
            access: Default::default(),
            plan: false,
        }),
        last_message_preview: None,
        last_message_at: None,
        created_at: ts(2_000),
        harness_session_id: None,
        harness_session_cwd: None,
        harness_session_harness: None,
        parent_chat_id: Some("parent-chat".into()),
        child_kind: None,
        space_id: None,
        last_seen_at: None,
        room_gen: None,
        sleep: None,
    }
}

fn space(id: &str, device_id: &str, path: &str) -> Space {
    Space {
        id: id.into(),
        device_id: device_id.into(),
        path: path.into(),
        name: None,
        git_detected: false,
        git_checked_at: None,
        checkout_id: None,
        repository_id: None,
        github_repo: None,
        icon: None,
        created_at: ts(1_500),
    }
}

fn session(chat_id: &str, device_id: &str, status: SessionStatus) -> Session {
    Session {
        last_completed_turn: None,
        last_turn_outcome: None,
        terminal_activity: None,
        running_subagents: 0,
        background_tasks: Vec::new(),
        chat_id: chat_id.into(),
        device_id: device_id.into(),
        status,
        started_at: Some(ts(3_000)),
        updated_at: ts(3_500),
        waiting: None,
        blocked_on_wait: false,
    }
}

#[test]
fn background_processes_replicate_and_clear() {
    let mut host = RegistryDoc::new("host");
    let mut viewer = RegistryDoc::new("viewer");
    let mut row = session("chat", "host", SessionStatus::Idle);
    row.background_tasks = vec![zeron_proto::BackgroundTask {
        id: "bgsh".into(),
        command: "npm run dev".into(),
        description: Some("Start the dev server".into()),
        started_at: ts(3_100),
    }];
    host.upsert_session(&row).unwrap();
    let mut server = HashMap::new();
    let mut seq = 0;
    server_round(&mut server, &mut seq, &mut [&mut host, &mut viewer]);
    assert_eq!(viewer.read_sessions().unwrap(), vec![row.clone()]);

    // Every process ended: an empty list replaces the old one.
    row.background_tasks.clear();
    row.updated_at = ts(3_600);
    host.upsert_session(&row).unwrap();
    server_round(&mut server, &mut seq, &mut [&mut host, &mut viewer]);
    assert_eq!(viewer.read_sessions().unwrap(), vec![row]);
}

#[test]
fn program_activity_and_native_outcome_survive_replication_and_restart() {
    use zeron_proto::{
        DoneStatus, ProgramInputKind, ProgramState, ProgramStatus, TerminalActivity,
    };
    let now = ts(3_500);
    let mut host = RegistryDoc::new("host");
    let mut viewer = RegistryDoc::new("viewer");
    let mut row = session("chat", "host", SessionStatus::Idle);
    row.last_turn_outcome = Some(zeron_proto::NativeTurnOutcome {
        status: DoneStatus::Interrupted,
        finished_at: now,
        resumes: false,
    });
    row.terminal_activity = Some(TerminalActivity {
        terminal_id: "pty".into(),
        updated_at: ts(3_400),
        report: ProgramStatus {
            id: "worker".into(),
            state: ProgramState::Blocked,
            kind: Some(ProgramInputKind::Auth),
            app: Some("demo".into()),
            title: None,
            message: Some("Sign in".into()),
            progress: None,
        },
    });
    host.upsert_session(&row).unwrap();
    let mut server = HashMap::new();
    let mut seq = 0;
    server_round(&mut server, &mut seq, &mut [&mut host, &mut viewer]);
    assert_eq!(viewer.read_sessions().unwrap(), vec![row.clone()]);
    let restored = RegistryDoc::from_bytes(&viewer.to_bytes().unwrap(), "viewer").unwrap();
    assert_eq!(restored.read_sessions().unwrap(), vec![row.clone()]);
    row.terminal_activity = None;
    row.last_turn_outcome = Some(zeron_proto::NativeTurnOutcome {
        status: DoneStatus::Completed,
        finished_at: now,
        resumes: false,
    });
    host.upsert_session(&row).unwrap();
    server_round(&mut server, &mut seq, &mut [&mut host, &mut viewer]);
    assert_eq!(viewer.read_sessions().unwrap(), vec![row]);
}

/// Stand-in for the server: applies every pushable batch from `docs` to a row
/// table with the SAME merge fn, acks, and broadcasts merged rows to all.
fn server_round(
    server: &mut HashMap<(String, String), RegistryRow>,
    seq: &mut u64,
    docs: &mut [&mut RegistryDoc],
) {
    // Collect each doc's pushable batches first (server applies in order).
    let mut acks: Vec<(usize, String)> = Vec::new();
    let mut touched_all: Vec<RegistryRow> = Vec::new();
    let mut batches: Vec<(usize, PendingBatch)> = Vec::new();
    for (i, doc) in docs.iter_mut().enumerate() {
        for batch in doc.take_pushable() {
            batches.push((i, batch));
        }
    }
    for (i, batch) in batches {
        *seq += 1;
        let mut touched: Vec<RegistryRow> = Vec::new();
        for op in &batch.ops {
            let key = (op.kind.clone(), op.id.clone());
            let (next, changed) = apply_op(server.get(&key), op);
            if let Some(mut next) = next
                && changed
            {
                next.seq = *seq;
                server.insert(key, next.clone());
                touched.retain(|r| !(r.kind == next.kind && r.id == next.id));
                touched.push(next);
            }
        }
        acks.push((i, batch.batch));
        touched_all.extend(touched);
    }
    for doc in docs.iter_mut() {
        let _ = doc.apply_rows(*seq, touched_all.clone());
    }
    for (i, batch) in acks {
        docs[i].ack_batch(&batch, *seq);
    }
}

#[test]
fn rows_round_trip_and_upsert_refreshes() {
    let mut doc = RegistryDoc::new("dev-a");
    let mut device = device("dev-a", "laptop");
    device.capabilities = vec![zeron_proto::capabilities::MESSAGE_QUEUE_V1.into()];
    doc.upsert_device(&device).unwrap();
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    doc.upsert_session(&session("chat-1", "dev-a", SessionStatus::Working))
        .unwrap();

    let state = doc.read_all().unwrap();
    assert_eq!(state.devices, vec![device]);
    assert_eq!(state.chats, vec![chat("chat-1", "dev-a")]);
    assert_eq!(
        state.sessions,
        vec![session("chat-1", "dev-a", SessionStatus::Working)]
    );

    let mut updated = chat("chat-1", "dev-a");
    updated.title = None;
    updated.last_message_preview = Some("hello".into());
    updated.last_message_at = Some(ts(9_000));
    doc.upsert_chat(&updated).unwrap();
    let chats = doc.read_chats().unwrap();
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0].title, None);
    assert_eq!(chats[0].last_message_preview.as_deref(), Some("hello"));
}

#[test]
fn own_push_ack_never_advances_the_cursor() {
    // Field incident: on the HTTPS transport, push ran before pull in one
    // cycle — the ack jumped the cursor to OUR batch's seq, and the pull
    // then fetched "since" that jumped cursor, permanently skipping every
    // batch other devices wrote in between (new sessions never appeared in
    // a laptop's sidebar while updates to known rows kept flowing).
    let mut ws = RegistryDoc::new("dev-a");
    ws.apply_state(10, true, 0, Vec::new());
    assert_eq!(ws.cursor(), 10);
    ws.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let batch = ws.take_pushable().pop().expect("pending batch");
    // The server assigns our batch seq 15 — batches 11..=14 belong to peers
    // and have not reached us yet.
    assert!(ws.ack_batch(&batch.batch, 15));
    assert_eq!(
        ws.cursor(),
        10,
        "the next pull must still fetch the peers' batches 11..=14"
    );
    assert_eq!(ws.pending_len(), 0, "the ack still retires the batch");
}

#[test]
fn broadcast_seq_gap_applies_rows_but_holds_the_cursor() {
    let mut ws = RegistryDoc::new("dev-a");
    ws.apply_state(10, true, 0, Vec::new());
    let row = |id: &str, seq: u64| RegistryRow {
        kind: "chats".into(),
        id: id.into(),
        seq,
        deleted: false,
        del_hlc: None,
        fields: [
            ("id".to_owned(), json!(id)),
            ("deviceId".to_owned(), json!("dev-b")),
            ("createdAt".to_owned(), json!(1_000)),
        ]
        .into_iter()
        .collect(),
        clocks: Default::default(),
    };
    // Contiguous broadcast advances.
    assert!(ws.apply_rows(11, vec![row("chat-a", 11)]));
    assert_eq!(ws.cursor(), 11);
    // A GAPPED broadcast (12..=14 were missed) applies its rows but must
    // not advance — the caller resyncs and the reconnect hello backfills.
    assert!(!ws.apply_rows(15, vec![row("chat-b", 15)]));
    assert_eq!(ws.cursor(), 11, "cursor holds across the gap");
    assert_eq!(ws.read_chats().unwrap().len(), 2, "fresh rows still apply");
    // Idempotent replay of an already-seen batch is not a gap.
    assert!(ws.apply_rows(11, vec![row("chat-a", 11)]));
}

#[test]
fn pre_epoch_snapshots_resync_in_full_once() {
    let mut ws = RegistryDoc::new("dev-a");
    ws.apply_state(42, true, 0, Vec::new());
    ws.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let bytes = ws.to_bytes().unwrap();

    // A current-epoch snapshot keeps its cursor.
    let restored = RegistryDoc::from_bytes(&bytes, "dev-a").unwrap();
    assert_eq!(restored.cursor(), 42);
    assert_eq!(restored.read_chats().unwrap().len(), 1);

    // A snapshot from BEFORE the cursor-integrity fixes (no epoch field)
    // may hide a jumped cursor: it zeroes on load so the next hello/pull is
    // a full state, healing any invisible-row window. Rows are kept.
    let mut v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    v.as_object_mut().unwrap().remove("resyncEpoch");
    let old = serde_json::to_vec(&v).unwrap();
    let healed = RegistryDoc::from_bytes(&old, "dev-a").unwrap();
    assert_eq!(
        healed.cursor(),
        0,
        "pre-epoch snapshot forces a full resync"
    );
    assert_eq!(
        healed.read_chats().unwrap().len(),
        1,
        "rows survive the reset"
    );
}

#[test]
fn future_harness_chat_rows_stay_visible_without_their_config() {
    // Field incident: a pre-v0.2.10 client received rows whose
    // config.harness said "opencode" — a variant it didn't have — and
    // dropped the WHOLE row ("skipping malformed registry row"), so new
    // sessions silently never appeared in that device's sidebar. Unknown
    // config values must cost the config, not the row.
    let mut ws = RegistryDoc::new("dev-a");
    ws.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let fields: std::collections::BTreeMap<String, serde_json::Value> = [
        ("id".to_owned(), json!("chat-2")),
        ("deviceId".to_owned(), json!("dev-b")),
        ("createdAt".to_owned(), json!(1_000)),
        (
            "config".to_owned(),
            json!({
                "harness": "harness-from-the-future",
                "model": "novel/model",
                "sandbox": "workspace-write",
            }),
        ),
    ]
    .into_iter()
    .collect();
    let _ = ws.apply_rows(
        7,
        vec![RegistryRow {
            kind: "chats".into(),
            id: "chat-2".into(),
            seq: 7,
            deleted: false,
            del_hlc: None,
            fields,
            clocks: Default::default(),
        }],
    );

    let chats = ws.read_chats().unwrap();
    assert_eq!(chats.len(), 2, "the future-harness row must not vanish");
    let newcomer = chats.iter().find(|c| c.id == "chat-2").expect("visible");
    assert_eq!(
        newcomer.config, None,
        "unknown config degrades, row survives"
    );
    // The well-formed sibling keeps its config untouched.
    assert!(chats.iter().any(|c| c.id == "chat-1" && c.config.is_some()));
}

#[test]
fn field_mutators_round_trip() {
    let mut ws = RegistryDoc::new("dev-a");
    ws.upsert_device(&device("dev-a", "laptop")).unwrap();
    ws.upsert_chat(&chat("chat-1", "dev-a")).unwrap();

    assert!(ws.rename_chat("chat-1", "Renamed").unwrap());
    assert!(ws.set_chat_archived("chat-1", true).unwrap());
    assert!(
        ws.set_chat_last_message("chat-1", "preview text", ts(5_000))
            .unwrap()
    );
    assert!(ws.rename_device("dev-a", "workstation").unwrap());
    assert!(ws.set_device_last_seen("dev-a", ts(6_000)).unwrap());
    assert!(!ws.rename_chat("nope", "x").unwrap());
    assert!(!ws.set_chat_archived("nope", true).unwrap());
    assert!(!ws.rename_device("nope", "x").unwrap());

    let chat = ws.chat("chat-1").unwrap().unwrap();
    assert_eq!(chat.title.as_deref(), Some("Renamed"));
    assert!(chat.archived);
    assert_eq!(chat.last_message_preview.as_deref(), Some("preview text"));
    assert_eq!(chat.last_message_at, Some(ts(5_000)));
    let dev = &ws.read_devices().unwrap()[0];
    assert_eq!(dev.cursor_sdk_version.as_deref(), Some("1.0.31"));
    assert_eq!(dev.name, "workstation");
    assert_eq!(dev.last_seen_at, Some(ts(6_000)));
}

/// Host stamps repeat on every turn; one that says nothing new pushes
/// nothing (each push is a stored row in the room and a broadcast).
#[test]
fn repeated_host_stamps_push_only_what_changed() {
    let mut ws = RegistryDoc::new("dev-a");
    ws.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    ws.take_pushable();
    let pushed = |ws: &mut RegistryDoc| -> Vec<Vec<String>> {
        ws.take_pushable()
            .into_iter()
            .flat_map(|b| b.ops)
            .map(|op| op.set.unwrap_or_default().into_keys().collect())
            .collect()
    };
    let context = |branch: &str, at: i64| zeron_proto::ConversationSourceContext {
        checkout_id: "co-1".into(),
        repo_root: "/repo".into(),
        cwd: "/repo".into(),
        branch: branch.into(),
        head_sha: None,
        observed_at: ts(at),
    };

    assert!(ws.set_chat_harness_session("chat-1", "hs-1", "/repo", Some("claude")).unwrap());
    assert_eq!(pushed(&mut ws).len(), 1);
    assert!(ws.set_chat_harness_session("chat-1", "hs-1", "/repo", Some("claude")).unwrap());
    assert!(pushed(&mut ws).is_empty(), "the same session again");
    ws.set_chat_harness_session("chat-1", "hs-2", "/repo", Some("claude")).unwrap();
    assert_eq!(pushed(&mut ws), vec![vec!["harnessSessionId".to_string()]]);

    ws.set_chat_source_context("chat-1", &context("main", 1_000)).unwrap();
    assert_eq!(pushed(&mut ws).len(), 1);
    ws.set_chat_source_context("chat-1", &context("main", 9_000)).unwrap();
    assert!(pushed(&mut ws).is_empty(), "only the observation time moved");
    ws.set_chat_source_context("chat-1", &context("feature", 9_000)).unwrap();
    assert_eq!(pushed(&mut ws), vec![vec!["branch".to_string(), "sourceContext".to_string()]]);

    ws.set_chat_branch("chat-1", "feature").unwrap();
    ws.set_chat_checkout("chat-1", "co-1").unwrap();
    ws.set_chat_room_gen("chat-1", 2).unwrap();
    assert_eq!(pushed(&mut ws), vec![vec!["roomGen".to_string()]]);
    ws.set_chat_room_gen("chat-1", 2).unwrap();
    ws.set_chat_cwd("chat-1", "/tmp").unwrap();
    assert_eq!(pushed(&mut ws), vec![vec!["cwd".to_string()]]);

    // A missing field reads as null: clearing it again is no write either.
    ws.set_chat_harness_session("chat-1", "hs-2", "/repo", None).unwrap();
    assert_eq!(pushed(&mut ws), vec![vec!["harnessSessionHarness".to_string()]]);
    ws.set_chat_harness_session("chat-1", "hs-2", "/repo", None).unwrap();
    assert!(pushed(&mut ws).is_empty());
    let row = ws.chat("chat-1").unwrap().unwrap();
    assert_eq!(row.harness_session_id.as_deref(), Some("hs-2"));
    assert_eq!(row.branch.as_deref(), Some("feature"));
}

#[test]
fn delete_chat_tombstones_row_and_session() {
    let mut ws = RegistryDoc::new("dev-a");
    ws.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    ws.upsert_session(&session("chat-1", "dev-a", SessionStatus::Idle))
        .unwrap();
    assert!(ws.delete_chat("chat-1").unwrap());
    assert!(ws.read_chats().unwrap().is_empty());
    assert!(ws.read_sessions().unwrap().is_empty());
    assert!(!ws.delete_chat("chat-1").unwrap());
}

#[test]
fn a_space_icon_is_set_whole_survives_upserts_and_clears() {
    use zeron_proto::SpaceIcon;
    let mut ws = RegistryDoc::new("dev-a");
    ws.upsert_space(&space("sp-1", "dev-a", "/home/u/project")).unwrap();
    assert_eq!(ws.space("sp-1").unwrap().unwrap().icon, None);

    let emoji = SpaceIcon { emoji: Some("🚀".into()), image: None, hue: Some("violet".into()) };
    assert!(ws.set_space_icon("sp-1", Some(&emoji)).unwrap());
    assert_eq!(ws.space("sp-1").unwrap().unwrap().icon, Some(emoji));

    // Another kind replaces it whole: no emoji left beside the image.
    let image = SpaceIcon { emoji: None, image: Some("https://edge.test/auth/avatars/ab".into()), hue: None };
    assert!(ws.set_space_icon("sp-1", Some(&image)).unwrap());
    assert_eq!(ws.space("sp-1").unwrap().unwrap().icon, Some(image.clone()));

    // An upsert of the row without one (a re-seed, a create) leaves it.
    ws.upsert_space(&space("sp-1", "dev-a", "/home/u/project")).unwrap();
    assert_eq!(ws.space("sp-1").unwrap().unwrap().icon, Some(image));

    assert!(ws.set_space_icon("sp-1", None).unwrap());
    assert_eq!(ws.space("sp-1").unwrap().unwrap().icon, None);
    assert!(!ws.set_space_icon("nope", None).unwrap());
}

#[test]
fn a_malformed_space_icon_is_no_icon_not_a_lost_row() {
    let mut ws = RegistryDoc::new("dev-a");
    ws.upsert_space(&space("sp-1", "dev-a", "/home/u/project")).unwrap();
    // (As a newer or broken writer might leave it.)
    ws.write(KIND_SPACES, "sp-1", OpKind::Update, fields([("icon", json!("🚀"))]));
    let row = ws.space("sp-1").unwrap().expect("the row stays");
    assert_eq!(row.icon, None);
    ws.write(KIND_SPACES, "sp-1", OpKind::Update, fields([("icon", json!({ "image": "file:///etc/passwd" }))]));
    assert_eq!(ws.space("sp-1").unwrap().unwrap().icon, None);
}

#[test]
fn spaces_round_trip_and_mutate() {
    let mut ws = RegistryDoc::new("dev-a");
    ws.upsert_space(&space("sp-1", "dev-a", "/home/u/project"))
        .unwrap();
    let row = ws.space("sp-1").unwrap().expect("row exists");
    assert_eq!(row.display_name(), "project");
    assert!(!row.git_detected);

    assert!(ws.rename_space("sp-1", Some("My Project")).unwrap());
    assert_eq!(
        ws.space("sp-1").unwrap().unwrap().display_name(),
        "My Project"
    );
    assert!(ws.rename_space("sp-1", None).unwrap());
    assert_eq!(ws.space("sp-1").unwrap().unwrap().display_name(), "project");

    assert!(
        ws.set_space_git(
            "sp-1",
            true,
            Some("checkout-abc"),
            Some("github.com/owner/project"),
            Some("acme/app"),
            ts(4_000),
        )
        .unwrap()
    );
    let row = ws.space("sp-1").unwrap().unwrap();
    assert!(row.git_detected);
    assert_eq!(row.checkout_id.as_deref(), Some("checkout-abc"));
    assert_eq!(
        row.repository_id.as_deref(),
        Some("github.com/owner/project")
    );
    assert_eq!(row.git_checked_at, Some(ts(4_000)));

    assert!(!ws.rename_space("nope", Some("x")).unwrap());
    assert!(
        !ws.set_space_git("nope", true, None, None, None, ts(1))
            .unwrap()
    );
}

#[test]
fn chat_seen_is_monotonic() {
    let mut ws = RegistryDoc::new("dev-a");
    ws.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    assert!(ws.set_chat_seen("chat-1", ts(5_000)).unwrap());
    assert_eq!(
        ws.chat("chat-1").unwrap().unwrap().last_seen_at,
        Some(ts(5_000))
    );
    // Older stamps are ignored without a write.
    let before = ws.pending_len();
    assert!(ws.set_chat_seen("chat-1", ts(4_000)).unwrap());
    assert_eq!(ws.pending_len(), before);
    assert_eq!(
        ws.chat("chat-1").unwrap().unwrap().last_seen_at,
        Some(ts(5_000))
    );
    assert!(!ws.set_chat_seen("nope", ts(1)).unwrap());
}

#[test]
fn two_docs_converge_through_a_server() {
    let mut a = RegistryDoc::new("dev-a");
    let mut b = RegistryDoc::new("dev-b");
    a.upsert_device(&device("dev-a", "laptop")).unwrap();
    a.upsert_chat(&chat("chat-a", "dev-a")).unwrap();
    a.upsert_session(&session("chat-a", "dev-a", SessionStatus::Working))
        .unwrap();
    b.upsert_device(&device("dev-b", "vps")).unwrap();
    b.upsert_chat(&chat("chat-b", "dev-b")).unwrap();

    let mut server = HashMap::new();
    let mut seq = 0u64;
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);

    let sa = a.read_all().unwrap();
    let sb = b.read_all().unwrap();
    assert_eq!(sa, sb);
    assert_eq!(
        sa.devices.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
        vec!["dev-a", "dev-b"]
    );
    assert_eq!(
        sa.chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        vec!["chat-a", "chat-b"]
    );
    assert_eq!(sa.sessions.len(), 1);
    assert_eq!(a.pending_len(), 0);
    assert_eq!(b.pending_len(), 0);

    // Concurrent same-field rename settles identically on both.
    a.rename_chat("chat-a", "from a").unwrap();
    b.rename_chat("chat-a", "from b").unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    let title_a = a.chat("chat-a").unwrap().unwrap().title;
    let title_b = b.chat("chat-a").unwrap().unwrap().title;
    assert_eq!(title_a, title_b);
    assert!(matches!(
        title_a.as_deref(),
        Some("from a") | Some("from b")
    ));
}

/// The command plane outruns the registry channel: the host's
/// claim-on-first-command lands with NEWER clocks than the viewer's earlier
/// `createChat`. The claim writes only the fields it knows, so the viewer's
/// `config`/`title` must still land on merge (a full-row claim's `Null`
/// writes deleted them — the missing-harness-icon clobber).
#[test]
fn late_create_chat_config_survives_a_prior_claim() {
    let mut viewer = RegistryDoc::new("dev-viewer");
    let mut host = RegistryDoc::new("dev-a");

    // Viewer writes the real row first (older clocks)…
    viewer.upsert_chat(&chat("chat-race", "dev-a")).unwrap();
    // …then the host claims the same chat before that row reaches it. (Real
    // claims trail by whole seconds; the sleep keeps the HLCs out of the
    // same-millisecond device-id tiebreak.)
    std::thread::sleep(std::time::Duration::from_millis(2));
    host.claim_chat("chat-race", Some("/tmp/repo"), Some("space-1"), ts(9_000));

    let mut server = HashMap::new();
    let mut seq = 0u64;
    server_round(&mut server, &mut seq, &mut [&mut viewer, &mut host]);

    for doc in [&viewer, &host] {
        let merged = doc.chat("chat-race").unwrap().expect("merged row");
        // Claimed fields (newer clocks) stand…
        assert_eq!(merged.device_id, "dev-a");
        assert_eq!(merged.space_id.as_deref(), Some("space-1"));
        // …and the fields the claim never wrote come from the createChat.
        assert_eq!(merged.config, chat("chat-race", "dev-a").config);
        assert_eq!(merged.title.as_deref(), Some("First chat"));
    }
}

#[test]
fn delete_space_cascades_and_converges() {
    let mut a = RegistryDoc::new("dev-a");
    a.upsert_space(&space("sp-1", "dev-a", "/tmp/one")).unwrap();
    a.upsert_space(&space("sp-2", "dev-a", "/tmp/two")).unwrap();
    let mut in_space = chat("chat-1", "dev-a");
    in_space.space_id = Some("sp-1".into());
    let mut other = chat("chat-2", "dev-a");
    other.space_id = Some("sp-2".into());
    a.upsert_chat(&in_space).unwrap();
    a.upsert_chat(&other).unwrap();
    a.upsert_session(&session("chat-1", "dev-a", SessionStatus::Working))
        .unwrap();
    let mut b = RegistryDoc::new("dev-b");
    let mut server = HashMap::new();
    let mut seq = 0u64;
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(a.read_all().unwrap(), b.read_all().unwrap());

    let deleted = a.delete_space("sp-1").unwrap();
    assert!(deleted.existed);
    assert_eq!(deleted.chat_ids, vec!["chat-1".to_string()]);
    // Overlay hides the cascade locally before the server even sees it.
    assert_eq!(a.read_spaces().unwrap().len(), 1);
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);

    for ws in [&a, &b] {
        let state = ws.read_all().unwrap();
        assert_eq!(
            state
                .spaces
                .iter()
                .map(|s| s.id.as_str())
                .collect::<Vec<_>>(),
            vec!["sp-2"]
        );
        assert_eq!(
            state
                .chats
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            vec!["chat-2"]
        );
        assert!(state.sessions.is_empty());
    }
    let again = b.delete_space("sp-1").unwrap();
    assert!(!again.existed);
    assert!(again.chat_ids.is_empty());
}

#[test]
fn persistence_round_trips_rows_pending_and_cursor() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    // Half-sync: authoritative row + one unacked rename.
    let mut server = HashMap::new();
    let mut seq = 0u64;
    server_round(&mut server, &mut seq, &mut [&mut doc]);
    doc.rename_chat("chat-1", "unacked").unwrap();
    assert_eq!(doc.pending_len(), 1);

    let bytes = doc.to_bytes().unwrap();
    let restored = RegistryDoc::from_bytes(&bytes, "dev-a").unwrap();
    assert_eq!(restored.cursor(), doc.cursor());
    assert_eq!(restored.pending_len(), 1);
    assert_eq!(restored.read_all().unwrap(), doc.read_all().unwrap());
    assert_eq!(
        restored.chat("chat-1").unwrap().unwrap().title.as_deref(),
        Some("unacked")
    );
}

#[test]
fn state_frames_delta_replace_and_reseed() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let mut server = HashMap::new();
    let mut seq = 0u64;
    server_round(&mut server, &mut seq, &mut [&mut doc]);
    assert_eq!(doc.cursor(), seq);

    // Delta: a row someone else pushed.
    let remote = applied(
        None,
        &RowOp {
            kind: "chats".into(),
            id: "chat-9".into(),
            op: OpKind::Upsert,
            set: Some(
                [
                    ("id".to_string(), json!("chat-9")),
                    ("deviceId".to_string(), json!("dev-b")),
                    ("createdAt".to_string(), json!(1)),
                ]
                .into(),
            ),
            hlc: hlc_by(50, "dev-b"),
            clocks: None,
        },
    );
    let outcome = doc.apply_state(seq + 1, false, 0, vec![remote.clone()]);
    assert_eq!(outcome, StateOutcome::Delta);
    assert_eq!(doc.read_chats().unwrap().len(), 2);
    assert_eq!(doc.cursor(), seq + 1);

    // Full replace at a newer seq drops rows the server no longer has…
    // …except it re-seeds rows the server never saw. Here the server returns
    // only chat-9, so chat-1 (authoritative locally) re-seeds.
    let outcome = doc.apply_state(seq + 2, true, 0, vec![remote]);
    assert_eq!(outcome, StateOutcome::Reseeded);
    assert!(doc.pending_len() > 0);
    let seeded = doc
        .chat("chat-1")
        .unwrap()
        .expect("kept via reseed overlay");
    assert_eq!(seeded.device_id, "dev-a");

    // Server behind us (wiped): local rows kept, reseed enqueued.
    let mut fresh = RegistryDoc::new("dev-a");
    fresh.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let mut server2 = HashMap::new();
    let mut seq2 = 0u64;
    server_round(&mut server2, &mut seq2, &mut [&mut fresh]);
    assert_eq!(fresh.pending_len(), 0);
    let outcome = fresh.apply_state(0, true, 0, vec![]);
    assert_eq!(outcome, StateOutcome::Reseeded);
    assert!(fresh.pending_len() > 0);
    assert_eq!(fresh.read_chats().unwrap().len(), 1);
}

#[test]
fn a_write_queued_behind_a_batch_held_over_https_waits_for_it() {
    // The HTTPS fallback holds the upsert creating a chat when the socket
    // comes back; a rename queued meanwhile must not reach the room first
    // (an update on a row not yet there is acked as a no-op).
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let https = doc.take_pushable_over_https();
    assert_eq!(https.len(), 1);
    assert!(doc.rename_chat("chat-1", "Renamed").unwrap());
    assert!(doc.take_pushable().is_empty(), "the socket waits behind it");
    // A socket drop leaves what HTTPS holds its own.
    doc.mark_disconnected();
    assert!(doc.take_pushable().is_empty());
    assert_eq!(doc.take_pushable_over_https().len(), 1, "HTTPS goes on in order");
    doc.release_https();
    // Released, the socket takes both, the upsert first.
    let socket = doc.take_pushable();
    assert_eq!(socket.len(), 2);
    assert_eq!(socket[0].batch, https[0].batch);
    assert!(socket[1].ops.iter().any(|op| op.id == "chat-1"
        && op.set.as_ref().and_then(|s| s.get("title")) == Some(&serde_json::json!("Renamed"))));
    // Acked over HTTPS instead, the socket goes straight on to the rename.
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let https = doc.take_pushable_over_https();
    assert!(doc.rename_chat("chat-1", "Renamed").unwrap());
    assert!(doc.take_pushable().is_empty());
    assert!(doc.ack_batch(&https[0].batch, 1));
    assert_eq!(doc.take_pushable().len(), 1);
}

#[test]
fn reconnect_replay_is_idempotent() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let mut server = HashMap::new();
    let mut seq = 0u64;
    // Push once, but the ack is "lost": simulate by applying to the server
    // without acking the doc.
    let batches = doc.take_pushable();
    for batch in &batches {
        seq += 1;
        for op in &batch.ops {
            let key = (op.kind.clone(), op.id.clone());
            let (next, changed) = apply_op(server.get(&key), op);
            if let Some(mut next) = next
                && changed
            {
                next.seq = seq;
                server.insert(key, next);
            }
        }
    }
    // Reconnect: batches become pushable again and re-apply as no-ops.
    doc.mark_disconnected();
    let replay = doc.take_pushable();
    assert_eq!(replay.len(), batches.len());
    for batch in &replay {
        for op in &batch.ops {
            let key = (op.kind.clone(), op.id.clone());
            let (_, changed) = apply_op(server.get(&key), op);
            assert!(!changed, "replayed op must be a no-op");
        }
    }
}

fn pin_sessions(doc: &mut RegistryDoc, ids: &[&str]) {
    for id in ids {
        if doc.chat(id).unwrap().is_none() {
            doc.upsert_chat(&chat(id, "desktop")).unwrap();
        }
        doc.change_sidebar_pin(&zeron_proto::SidebarPinChange::Pin {
            session_id: (*id).into(),
            after: None,
            before: None,
        })
        .unwrap();
    }
}

#[test]
fn sidebar_preferences_preserve_unknown_empty_and_ordered_states() {
    let mut doc = RegistryDoc::new("dev-a");
    assert_eq!(doc.sidebar_preferences(), None);
    assert!(!doc.reconcile_sidebar_pins(false).unwrap());
    assert!(doc.reconcile_sidebar_pins(true).unwrap());
    assert!(
        doc.sidebar_preferences()
            .unwrap()
            .pinned_session_ids
            .is_empty()
    );
    pin_sessions(&mut doc, &["chat-b", "chat-a"]);
    assert_eq!(
        doc.sidebar_preferences().unwrap().pinned_session_ids,
        ["chat-b", "chat-a"]
    );
}

#[test]
fn sidebar_cleanup_waits_for_authority_and_keeps_archived_pins() {
    let mut doc = RegistryDoc::new("desktop");
    pin_sessions(&mut doc, &["live", "archived", "deleted"]);
    let mut archived = chat("archived", "desktop");
    archived.archived = true;
    doc.upsert_chat(&archived).unwrap();
    doc.delete_chat("deleted").unwrap();
    assert!(!doc.reconcile_sidebar_pins(false).unwrap());
    assert_eq!(
        doc.sidebar_preferences().unwrap().pinned_session_ids.len(),
        3
    );
    assert!(doc.reconcile_sidebar_pins(true).unwrap());
    assert_eq!(
        doc.sidebar_preferences().unwrap().pinned_session_ids,
        ["live", "archived"]
    );
    assert!(!doc.reconcile_sidebar_pins(true).unwrap());
}

#[test]
fn sidebar_ignores_old_whole_list_preferences() {
    let mut doc = RegistryDoc::new("desktop");
    doc.upsert_chat(&chat("old", "desktop")).unwrap();
    doc.write(
        KIND_PREFERENCES,
        "sidebar-v1",
        OpKind::Upsert,
        fields([("pinnedSessionIds", json!(["old"]))]),
    );
    assert!(doc.sidebar_preferences().is_none());
    doc.reconcile_sidebar_pins(true).unwrap();
    assert!(
        doc.sidebar_preferences()
            .unwrap()
            .pinned_session_ids
            .is_empty()
    );
    pin_sessions(&mut doc, &["new"]);
    assert_eq!(
        doc.sidebar_preferences().unwrap().pinned_session_ids,
        ["new"]
    );
}

#[test]
fn sidebar_rejects_invalid_or_missing_sessions_before_writing() {
    use zeron_proto::SidebarPinChange;
    let mut doc = RegistryDoc::new("dev-a");
    for id in ["", "invalid id", "missing"] {
        assert!(
            doc.change_sidebar_pin(&SidebarPinChange::Pin {
                session_id: id.into(),
                after: None,
                before: None
            })
            .is_err()
        );
        assert!(doc.sidebar_preferences().is_none());
    }
}

#[test]
fn sidebar_independent_moves_merge_and_only_write_the_moved_pin() {
    use zeron_proto::SidebarPinChange;
    let mut desktop = RegistryDoc::new("desktop");
    let mut phone = RegistryDoc::new("phone");
    let mut server = HashMap::new();
    let mut seq = 0;
    for id in ["a", "b", "c", "d"] {
        desktop.upsert_chat(&chat(id, "desktop")).unwrap();
    }
    pin_sessions(&mut desktop, &["a", "b", "c", "d"]);
    server_round(&mut server, &mut seq, &mut [&mut desktop, &mut phone]);
    desktop
        .change_sidebar_pin(&SidebarPinChange::Move {
            session_id: "d".into(),
            after: None,
            before: Some("a".into()),
        })
        .unwrap();
    phone
        .change_sidebar_pin(&SidebarPinChange::Move {
            session_id: "b".into(),
            after: Some("d".into()),
            before: None,
        })
        .unwrap();
    for doc in [&desktop, &phone] {
        assert_eq!(doc.pending.len(), 1);
        let ops = &doc.pending[0].ops;
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].kind, KIND_SIDEBAR_PINS);
        assert_eq!(
            ops[0].set.as_ref().unwrap().keys().collect::<Vec<_>>(),
            vec!["orderKey"]
        );
    }
    server_round(&mut server, &mut seq, &mut [&mut desktop, &mut phone]);
    assert_eq!(desktop.sidebar_preferences(), phone.sidebar_preferences());
    assert_eq!(
        desktop.sidebar_preferences().unwrap().pinned_session_ids,
        ["d", "a", "c", "b"]
    );
}

#[test]
fn sidebar_unpin_survives_concurrent_move_and_replayed_pin() {
    use zeron_proto::SidebarPinChange;
    for reverse in [false, true] {
        let mut a = RegistryDoc::new("a");
        let mut b = RegistryDoc::new("b");
        let mut server = HashMap::new();
        let mut seq = 0;
        a.upsert_chat(&chat("pin", "a")).unwrap();
        pin_sessions(&mut a, &["pin"]);
        let seed = a.pending.last().unwrap().clone();
        server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
        a.change_sidebar_pin(&SidebarPinChange::Unpin {
            session_id: "pin".into(),
        })
        .unwrap();
        b.change_sidebar_pin(&SidebarPinChange::Move {
            session_id: "pin".into(),
            after: None,
            before: None,
        })
        .unwrap();
        if reverse {
            server_round(&mut server, &mut seq, &mut [&mut b, &mut a]);
        } else {
            server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
        }
        b.enqueue_ops(seed.ops);
        server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
        assert_eq!(a.sidebar_preferences(), b.sidebar_preferences());
        assert!(
            a.sidebar_preferences()
                .unwrap()
                .pinned_session_ids
                .is_empty()
        );
    }
}

#[test]
fn sidebar_concurrent_additions_keep_overflow_and_allow_removal_and_moves() {
    use zeron_proto::SidebarPinChange;
    let mut a = RegistryDoc::new("a");
    let mut b = RegistryDoc::new("b");
    let mut server = HashMap::new();
    let mut seq = 0;
    let ids: Vec<_> = (0..199).map(|i| format!("pin-{i}")).collect();
    for id in ids
        .iter()
        .map(String::as_str)
        .chain(["extra-a", "extra-b", "extra-c"])
    {
        a.upsert_chat(&chat(id, "a")).unwrap();
    }
    pin_sessions(&mut a, &ids.iter().map(String::as_str).collect::<Vec<_>>());
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    for (doc, id) in [(&mut a, "extra-a"), (&mut b, "extra-b")] {
        doc.change_sidebar_pin(&SidebarPinChange::Pin {
            session_id: id.into(),
            after: None,
            before: None,
        })
        .unwrap();
    }
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(
        a.sidebar_preferences().unwrap().pinned_session_ids.len(),
        201
    );
    assert!(!a.reconcile_sidebar_pins(true).unwrap());
    assert!(
        a.change_sidebar_pin(&SidebarPinChange::Pin {
            session_id: "extra-c".into(),
            after: None,
            before: None
        })
        .is_err()
    );
    a.change_sidebar_pin(&SidebarPinChange::Move {
        session_id: "extra-a".into(),
        after: None,
        before: Some("pin-0".into()),
    })
    .unwrap();
    a.change_sidebar_pin(&SidebarPinChange::Unpin {
        session_id: "extra-b".into(),
    })
    .unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(
        a.sidebar_preferences().unwrap().pinned_session_ids.len(),
        200
    );
    assert_eq!(a.sidebar_preferences(), b.sidebar_preferences());
}

#[test]
fn sidebar_keys_and_pending_membership_survive_restart() {
    use zeron_proto::SidebarPinChange;
    let mut a = RegistryDoc::new("a");
    a.upsert_chat(&chat("pin", "a")).unwrap();
    a.change_sidebar_pin(&SidebarPinChange::Pin {
        session_id: "pin".into(),
        after: None,
        before: None,
    })
    .unwrap();
    let reopened = RegistryDoc::from_bytes(&a.to_bytes().unwrap(), "a").unwrap();
    assert_eq!(a.sidebar_preferences(), reopened.sidebar_preferences());
    assert_eq!(a.ordered_sidebar_pins(), reopened.ordered_sidebar_pins());
}

#[test]
fn sidebar_local_edits_follow_an_observed_future_clock() {
    use zeron_proto::SidebarPinChange;
    let mut doc = RegistryDoc::new("local");
    pin_sessions(&mut doc, &["pin"]);
    let remote = RowOp {
        kind: KIND_SIDEBAR_PINS.into(),
        id: "pin".into(),
        op: OpKind::Upsert,
        set: Some(fields([("pinned", json!(true)), ("orderKey", json!("8"))])),
        hlc: "9999999999999-000001-remote".into(),
        clocks: None,
    };
    let mut row = apply_op(None, &remote).0.unwrap();
    row.seq = 1;
    let _ = doc.apply_rows(1, vec![row]);
    doc.change_sidebar_pin(&SidebarPinChange::Unpin {
        session_id: "pin".into(),
    })
    .unwrap();
    assert!(
        doc.sidebar_preferences()
            .unwrap()
            .pinned_session_ids
            .is_empty()
    );
    doc.change_sidebar_pin(&SidebarPinChange::Pin {
        session_id: "pin".into(),
        after: None,
        before: None,
    })
    .unwrap();
    assert_eq!(
        doc.sidebar_preferences().unwrap().pinned_session_ids,
        ["pin"]
    );
    assert!(doc.pending.last().unwrap().ops[0].hlc > remote.hlc);
}

#[test]
fn sidebar_concurrent_moves_of_one_pin_converge_by_clock_in_either_order() {
    use zeron_proto::SidebarPinChange;
    for reverse in [false, true] {
        let mut a = RegistryDoc::new("a");
        let mut b = RegistryDoc::new("b");
        let mut server = HashMap::new();
        let mut seq = 0;
        pin_sessions(&mut a, &["first", "moved", "last"]);
        server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
        a.change_sidebar_pin(&SidebarPinChange::Move {
            session_id: "moved".into(),
            after: None,
            before: Some("first".into()),
        })
        .unwrap();
        b.change_sidebar_pin(&SidebarPinChange::Move {
            session_id: "moved".into(),
            after: Some("last".into()),
            before: None,
        })
        .unwrap();
        let a_wins = a.pending[0].ops[0].hlc > b.pending[0].ops[0].hlc;
        let expected = if a_wins {
            ["moved", "first", "last"]
        } else {
            ["first", "last", "moved"]
        };
        if reverse {
            server_round(&mut server, &mut seq, &mut [&mut b, &mut a]);
        } else {
            server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
        }
        assert_eq!(a.sidebar_preferences(), b.sidebar_preferences());
        assert_eq!(
            a.sidebar_preferences().unwrap().pinned_session_ids,
            expected
        );
    }
}

#[test]
fn migration_seeds_pending_upserts_that_lose_to_live_writes() {
    // Build a legacy loro workspace doc, materialize, seed.
    let legacy = crate::workspace::WorkspaceDoc::new();
    legacy.upsert_device(&device("dev-a", "laptop")).unwrap();
    legacy
        .upsert_space(&space("sp-1", "dev-a", "/tmp/one"))
        .unwrap();
    let mut legacy_chat = chat("chat-1", "dev-a");
    legacy_chat.space_id = Some("sp-1".into());
    legacy_chat.title = Some("migrated title".into());
    legacy_chat.last_message_at = Some(ts(400_000));
    legacy.upsert_chat(&legacy_chat).unwrap();
    legacy
        .upsert_session(&session("chat-1", "dev-a", SessionStatus::Idle))
        .unwrap();

    let mut doc = RegistryDoc::new("dev-a");
    let seeded = doc
        .seed_from_workspace(&legacy.read_all().unwrap())
        .unwrap();
    assert_eq!(seeded, 4);
    // Instant: the overlay serves the full state before any server contact.
    let state = doc.read_all().unwrap();
    assert_eq!(state, legacy.read_all().unwrap());

    // Two devices seeding the same converged doc = identical result.
    let mut other = RegistryDoc::new("dev-b");
    other
        .seed_from_workspace(&legacy.read_all().unwrap())
        .unwrap();
    let mut server = HashMap::new();
    let mut seq = 0u64;
    server_round(&mut server, &mut seq, &mut [&mut doc, &mut other]);
    assert_eq!(doc.read_all().unwrap(), other.read_all().unwrap());
    assert_eq!(doc.read_all().unwrap(), legacy.read_all().unwrap());

    // A live rename (now-clock) beats the migrated title everywhere.
    other.rename_chat("chat-1", "live rename").unwrap();
    server_round(&mut server, &mut seq, &mut [&mut doc, &mut other]);
    assert_eq!(
        doc.chat("chat-1").unwrap().unwrap().title.as_deref(),
        Some("live rename")
    );
}

#[test]
fn completion_marker_replicates_and_survives_next_turn() {
    let mut source = RegistryDoc::new("dev-a");
    let mut viewer = RegistryDoc::new("dev-b");
    let mut server = HashMap::new();
    let mut seq = 0;
    let mut row = session("chat-1", "dev-a", SessionStatus::Idle);
    row.last_completed_turn = Some("turn-one".into());
    source.upsert_session(&row).unwrap();
    server_round(&mut server, &mut seq, &mut [&mut source, &mut viewer]);
    assert_eq!(viewer.read_sessions().unwrap(), vec![row.clone()]);
    row.status = SessionStatus::Working;
    source.upsert_session(&row).unwrap();
    server_round(&mut server, &mut seq, &mut [&mut source, &mut viewer]);
    assert_eq!(viewer.read_sessions().unwrap(), vec![row]);
}

fn section_change(doc: &mut RegistryDoc, change: zeron_proto::SidebarSectionChange) {
    doc.change_sidebar_pin(&zeron_proto::SidebarPinChange::Section { change })
        .unwrap();
}

#[test]
fn sidebar_sections_keep_placed_order_across_devices() {
    use zeron_proto::SidebarSectionChange::*;
    let mut a = RegistryDoc::new("a");
    let mut b = RegistryDoc::new("b");
    let mut server = HashMap::new();
    let mut seq = 0;
    for id in ["one", "two", "three", "legacy"] {
        a.upsert_chat(&chat(id, "desktop")).unwrap();
    }
    section_change(
        &mut a,
        Create {
            id: "focus".into(),
            name: "Focus".into(),
        },
    );
    let place = |doc: &mut RegistryDoc, id: &str, after: Option<&str>, before: Option<&str>| {
        section_change(
            doc,
            Assign {
                session_id: id.into(),
                section_id: Some("focus".into()),
                after: after.map(Into::into),
                before: before.map(Into::into),
            },
        )
    };
    let order = |doc: &RegistryDoc| {
        doc.sidebar_preferences().unwrap().sections[0]
            .session_ids
            .clone()
    };
    // Anchorless assigns append, so membership no longer sorts by id.
    place(&mut a, "two", None, None);
    place(&mut a, "one", None, None);
    assert_eq!(order(&a), ["two", "one"]);
    // An engine that predates ordering writes a keyless member: it follows
    // the placed ones until the next placement keys it in place.
    a.write_sidebar_location("legacy", "focus");
    assert_eq!(order(&a), ["two", "one", "legacy"]);
    place(&mut a, "three", Some("two"), Some("one"));
    assert_eq!(order(&a), ["two", "three", "one", "legacy"]);
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(order(&b), ["two", "three", "one", "legacy"]);
    // A reorder on the other device converges back.
    place(&mut b, "legacy", None, Some("two"));
    server_round(&mut server, &mut seq, &mut [&mut b, &mut a]);
    assert_eq!(order(&a), ["legacy", "two", "three", "one"]);
    assert_eq!(order(&a), order(&b));
    // A keyless move into another section never inherits the old key.
    section_change(
        &mut a,
        Create {
            id: "later".into(),
            name: "Later".into(),
        },
    );
    a.write_sidebar_location("one", "later");
    assert_eq!(order(&a), ["legacy", "two", "three"]);
}

#[test]
fn sidebar_sections_reorder_and_converge_across_devices() {
    use zeron_proto::SidebarSectionChange::*;
    let mut a = RegistryDoc::new("a");
    let mut b = RegistryDoc::new("b");
    let mut server = HashMap::new();
    let mut seq = 0;
    let create = |doc: &mut RegistryDoc, id: &str| {
        section_change(
            doc,
            Create {
                id: id.into(),
                name: id.into(),
            },
        )
    };
    let moved = |doc: &mut RegistryDoc, id: &str, after: Option<&str>, before: Option<&str>| {
        section_change(
            doc,
            Move {
                id: id.into(),
                after: after.map(Into::into),
                before: before.map(Into::into),
            },
        )
    };
    let order = |doc: &RegistryDoc| {
        doc.sidebar_preferences()
            .unwrap()
            .sections
            .into_iter()
            .map(|s| s.id)
            .collect::<Vec<_>>()
    };
    for id in ["one", "two", "three"] {
        create(&mut a, id);
    }
    // Unmoved sections keep creation order.
    assert_eq!(order(&a), ["one", "two", "three"]);
    moved(&mut a, "three", None, Some("one"));
    assert_eq!(order(&a), ["three", "one", "two"]);
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(order(&b), ["three", "one", "two"]);
    // A section created later, keyless as an older engine writes it, appends.
    create(&mut b, "four");
    assert_eq!(order(&b), ["three", "one", "two", "four"]);
    // Concurrent moves of different sections both survive.
    moved(&mut a, "one", Some("two"), None);
    moved(&mut b, "four", None, Some("three"));
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(order(&a), order(&b));
    assert_eq!(order(&a), ["four", "three", "two", "one"]);
    // Concurrent moves of the same section: the later one wins everywhere.
    moved(&mut a, "two", None, Some("four"));
    std::thread::sleep(std::time::Duration::from_millis(5));
    moved(&mut b, "two", Some("one"), None);
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(order(&a), order(&b));
    assert_eq!(order(&a), ["four", "three", "one", "two"]);
    // Moving a deleted section is a no-op, and its anchors may be gone.
    section_change(&mut a, Delete { id: "three".into() });
    moved(&mut a, "three", None, Some("four"));
    moved(&mut a, "one", Some("three"), None);
    assert_eq!(order(&a), ["four", "two", "one"]);
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    // Keying a new section leaves the keyed ones alone, so a concurrent
    // move on another device survives a later move that keys it.
    moved(&mut a, "one", None, Some("four"));
    std::thread::sleep(std::time::Duration::from_millis(5));
    create(&mut b, "five");
    moved(&mut b, "two", Some("five"), None);
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(order(&a), order(&b));
    assert_eq!(order(&a), ["one", "four", "five", "two"]);
}

#[test]
fn sidebar_sections_sync_metadata_membership_and_delete_without_deleting_sessions() {
    use zeron_proto::SidebarSectionChange::*;
    let mut a = RegistryDoc::new("a");
    let mut b = RegistryDoc::new("b");
    let mut server = HashMap::new();
    let mut seq = 0;
    pin_sessions(&mut a, &["session"]);
    section_change(
        &mut a,
        Create {
            id: "focus".into(),
            name: "Focus".into(),
        },
    );
    section_change(
        &mut a,
        Assign {
            session_id: "session".into(),
            section_id: Some("focus".into()),
            after: None,
            before: None,
        },
    );
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    let prefs = b.sidebar_preferences().unwrap();
    assert!(prefs.pinned_session_ids.is_empty());
    assert_eq!(prefs.sections[0].session_ids, ["session"]);
    section_change(
        &mut b,
        Rename {
            id: "focus".into(),
            name: "Today".into(),
        },
    );
    section_change(
        &mut a,
        Collapse {
            id: "focus".into(),
            collapsed: true,
        },
    );
    server_round(&mut server, &mut seq, &mut [&mut b, &mut a]);
    let prefs = a.sidebar_preferences().unwrap();
    assert_eq!(prefs, b.sidebar_preferences().unwrap());
    assert_eq!(prefs.sections[0].name, "Today");
    assert!(prefs.sections[0].collapsed);
    let mut archived = a.chat("session").unwrap().unwrap();
    archived.archived = true;
    a.upsert_chat(&archived).unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(
        b.sidebar_preferences().unwrap().sections[0].session_ids,
        ["session"]
    );
    section_change(&mut b, Delete { id: "focus".into() });
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert!(a.sidebar_preferences().unwrap().sections.is_empty());
    assert!(a.chat("session").unwrap().is_some());
}

#[test]
fn sidebar_sections_concurrent_pin_and_section_moves_converge() {
    use zeron_proto::{SidebarPinChange, SidebarSectionChange::*};
    for reverse in [false, true] {
        let mut a = RegistryDoc::new("a");
        let mut b = RegistryDoc::new("b");
        let mut server = HashMap::new();
        let mut seq = 0;
        pin_sessions(&mut a, &["session"]);
        for id in ["focus", "later"] {
            section_change(
                &mut a,
                Create {
                    id: id.into(),
                    name: id.into(),
                },
            );
        }
        server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
        section_change(
            &mut a,
            Assign {
                session_id: "session".into(),
                section_id: Some("focus".into()),
                after: None,
                before: None,
            },
        );
        section_change(
            &mut b,
            Assign {
                session_id: "session".into(),
                section_id: Some("later".into()),
                after: None,
                before: None,
            },
        );
        if reverse {
            server_round(&mut server, &mut seq, &mut [&mut b, &mut a]);
        } else {
            server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
        }
        let prefs = a.sidebar_preferences().unwrap();
        assert_eq!(prefs, b.sidebar_preferences().unwrap());
        assert_eq!(
            prefs
                .sections
                .iter()
                .map(|s| s.session_ids.len())
                .sum::<usize>(),
            1
        );
        a.change_sidebar_pin(&SidebarPinChange::Pin {
            session_id: "session".into(),
            after: None,
            before: None,
        })
        .unwrap();
        section_change(
            &mut b,
            Assign {
                session_id: "session".into(),
                section_id: Some("focus".into()),
                after: None,
                before: None,
            },
        );
        if reverse {
            server_round(&mut server, &mut seq, &mut [&mut b, &mut a]);
        } else {
            server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
        }
        let prefs = a.sidebar_preferences().unwrap();
        assert_eq!(prefs, b.sidebar_preferences().unwrap());
        assert_eq!(
            prefs.pinned_session_ids.len()
                + prefs
                    .sections
                    .iter()
                    .map(|s| s.session_ids.len())
                    .sum::<usize>(),
            1
        );
    }
}

#[test]
fn sidebar_sections_migration_is_replay_safe_and_preserves_newer_remote_intent() {
    use zeron_proto::SidebarSectionChange::*;
    let mut a = RegistryDoc::new("a");
    let mut b = RegistryDoc::new("b");
    let mut server = HashMap::new();
    let mut seq = 0;
    a.upsert_chat(&chat("session", "a")).unwrap();
    let import = Import {
        sections: vec![zeron_proto::SidebarSection {
            id: "focus".into(),
            name: "Focus".into(),
            collapsed: true,
            session_ids: vec!["session".into()],
        }],
    };
    section_change(&mut a, import.clone());
    // Offline outbox survives restart before it reaches the other device.
    let mut a = RegistryDoc::from_bytes(&a.to_bytes().unwrap(), "a").unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert!(b.sidebar_preferences().unwrap().sections[0].collapsed);
    section_change(
        &mut b,
        Assign {
            session_id: "session".into(),
            section_id: None,
            after: None,
            before: None,
        },
    );
    section_change(
        &mut b,
        Rename {
            id: "focus".into(),
            name: "Renamed".into(),
        },
    );
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    section_change(&mut a, import.clone());
    assert_eq!(a.sidebar_preferences().unwrap().sections[0].name, "Renamed");
    assert!(
        a.sidebar_preferences().unwrap().sections[0]
            .session_ids
            .is_empty()
    );
    section_change(&mut b, Delete { id: "focus".into() });
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    section_change(&mut a, import);
    assert!(a.sidebar_preferences().unwrap().sections.is_empty());
    assert!(a.chat("session").unwrap().is_some());
}

#[test]
fn sidebar_sections_honor_pin_toggles_from_older_clients() {
    use zeron_proto::SidebarSectionChange::*;
    let mut doc = RegistryDoc::new("a");
    pin_sessions(&mut doc, &["session"]);
    section_change(
        &mut doc,
        Create {
            id: "focus".into(),
            name: "Focus".into(),
        },
    );
    section_change(
        &mut doc,
        Assign {
            session_id: "session".into(),
            section_id: Some("focus".into()),
            after: None,
            before: None,
        },
    );
    assert!(
        doc.sidebar_preferences()
            .unwrap()
            .pinned_session_ids
            .is_empty()
    );
    // An older client still only writes the existing per-pin fields.
    doc.write(
        KIND_SIDEBAR_PINS,
        "session",
        OpKind::Upsert,
        fields([("pinned", json!(true))]),
    );
    let prefs = doc.sidebar_preferences().unwrap();
    assert_eq!(prefs.pinned_session_ids, ["session"]);
    assert!(prefs.sections[0].session_ids.is_empty());
    doc.write(
        KIND_SIDEBAR_PINS,
        "session",
        OpKind::Upsert,
        fields([("pinned", json!(false))]),
    );
    let prefs = doc.sidebar_preferences().unwrap();
    assert!(prefs.pinned_session_ids.is_empty());
    assert!(prefs.sections[0].session_ids.is_empty());
    section_change(
        &mut doc,
        Assign {
            session_id: "session".into(),
            section_id: Some("focus".into()),
            after: None,
            before: None,
        },
    );
    assert_eq!(
        doc.sidebar_preferences().unwrap().sections[0].session_ids,
        ["session"]
    );
}

#[test]
fn side_chat_origin_syncs_and_survives_updates_and_restart() {
    let mut a = RegistryDoc::new("dev-a");
    let mut b = RegistryDoc::new("dev-b");
    let mut side = chat("side", "dev-a");
    side.parent_chat_id = Some("main".into());
    side.room_gen = Some(2);
    a.upsert_chat(&side).unwrap();
    let mut server = HashMap::new();
    let mut seq = 0;
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(b.chat("side").unwrap(), Some(side.clone()));
    b.rename_chat("side", "Investigate caching").unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(
        a.chat("side").unwrap().unwrap().parent_chat_id.as_deref(),
        Some("main")
    );
    let persisted = a.to_bytes().unwrap();
    let restored = RegistryDoc::from_bytes(&persisted, "dev-a").unwrap();
    assert_eq!(
        restored
            .chat("side")
            .unwrap()
            .unwrap()
            .parent_chat_id
            .as_deref(),
        Some("main")
    );
}

#[test]
fn a_child_kind_syncs_and_survives_updates_and_restart() {
    let mut a = RegistryDoc::new("dev-a");
    let mut b = RegistryDoc::new("dev-b");
    let mut sub = chat("sub", "dev-a");
    sub.parent_chat_id = Some("main".into());
    sub.child_kind = Some(zeron_proto::ChildKind::Subagent);
    a.upsert_chat(&sub).unwrap();
    // A person's side chat records none.
    let mut side = chat("side", "dev-a");
    side.parent_chat_id = Some("main".into());
    a.upsert_chat(&side).unwrap();
    let mut server = HashMap::new();
    let mut seq = 0;
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(b.chat("sub").unwrap(), Some(sub.clone()));
    assert_eq!(b.chat("side").unwrap().unwrap().child_kind, None);
    b.rename_chat("sub", "Survey the tests").unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(
        a.chat("sub").unwrap().unwrap().child_kind,
        Some(zeron_proto::ChildKind::Subagent)
    );
    let restored = RegistryDoc::from_bytes(&a.to_bytes().unwrap(), "dev-a").unwrap();
    assert_eq!(
        restored.chat("sub").unwrap().unwrap().child_kind,
        Some(zeron_proto::ChildKind::Subagent)
    );
}

// ── bounded pending: local-only folding and tail coalescing ─────────────────

/// Deterministic xorshift — random op shapes without a rand dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }

    fn hlc(&mut self) -> String {
        let device = if self.next(2) == 0 { "dev-a" } else { "dev-b" };
        encode_hlc(1 + self.next(12) as i64, 0, device)
    }

    /// An op on `chats/chat-1` with a random kind, field subset (nulls
    /// included), revival clock and per-field clock overrides.
    fn op(&mut self) -> RowOp {
        let kind = match self.next(5) {
            0 => OpKind::Delete,
            1 | 2 => OpKind::Update,
            _ => OpKind::Upsert,
        };
        let mut set = BTreeMap::new();
        let mut clocks = BTreeMap::new();
        for field in ["a", "b", "c"] {
            if self.next(3) == 0 {
                continue;
            }
            let value = match self.next(4) {
                0 => Value::Null,
                v => json!(v),
            };
            set.insert(field.to_string(), value);
            if self.next(3) == 0 {
                clocks.insert(field.to_string(), self.hlc());
            }
        }
        RowOp {
            kind: "chats".into(),
            id: "chat-1".into(),
            op: kind,
            set: (kind != OpKind::Delete).then_some(set),
            hlc: self.hlc(),
            clocks: (kind != OpKind::Delete && !clocks.is_empty()).then_some(clocks),
        }
    }
}

/// Overlay-style sequential replay (tombstones kept, so they compare too).
fn replay(base: Option<RegistryRow>, ops: &[&RowOp]) -> Option<RegistryRow> {
    let mut row = base;
    for op in ops {
        if let Some(next) = apply_op(row.as_ref(), op).0 {
            row = Some(next);
        }
    }
    row
}

#[test]
fn coalesced_ops_are_exact_on_every_row_state() {
    let mut rng = Rng(0x5eed_cafe_f00d);
    let mut merged = 0;
    for _ in 0..50_000 {
        // Bases: missing, live, tombstoned and revived rows with mixed clocks.
        let history: Vec<RowOp> = (0..rng.next(4)).map(|_| rng.op()).collect();
        let base = replay(None, &history.iter().collect::<Vec<_>>());
        let (a, b) = (rng.op(), rng.op());
        let Some(c) = coalesce_ops(&a, &b) else {
            continue;
        };
        merged += 1;
        assert_eq!(
            replay(base.clone(), &[&c]),
            replay(base.clone(), &[&a, &b]),
            "a={a:?}\nb={b:?}\nc={c:?}\nbase={base:?}"
        );
    }
    assert!(merged > 10_000, "only {merged} pairs coalesced");
}

#[test]
fn steady_state_writers_coalesce_to_a_bounded_queue() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    for i in 0..500 {
        let mut touch = session("chat-1", "dev-a", SessionStatus::Working);
        touch.updated_at = ts(10_000 + i * 10_000);
        doc.upsert_session(&touch).unwrap();
        doc.set_chat_last_message("chat-1", &format!("msg {i}"), ts(10_000 + i))
            .unwrap();
    }
    doc.rename_chat("chat-1", "Renamed").unwrap();
    // chat: the creating upsert (it gates notifications, so it never moves
    // past the session touches) + every later update folded into one;
    // sessions: the run head + one op for the other 499 keepalives.
    assert_eq!(doc.pending_ops_len(), 4);
    let chat = doc.chat("chat-1").unwrap().unwrap();
    assert_eq!(chat.title.as_deref(), Some("Renamed"));
    assert_eq!(chat.last_message_preview.as_deref(), Some("msg 499"));
    assert_eq!(
        doc.read_sessions().unwrap()[0].updated_at,
        ts(10_000 + 499 * 10_000)
    );
}

/// Session statuses of the queued `sessions` ops, in push order.
fn queued_statuses(doc: &RegistryDoc) -> Vec<String> {
    doc.pending_ops()
        .filter(|op| op.kind == KIND_SESSIONS)
        .map(|op| op.set.as_ref().unwrap()["status"].as_str().unwrap().into())
        .collect()
}

#[test]
fn status_changes_never_coalesce_but_keepalives_do() {
    let mut doc = RegistryDoc::new("dev-a");
    let mut at = 10_000;
    let mut touch = |doc: &mut RegistryDoc, status| {
        at += 10_000;
        let mut row = session("chat-1", "dev-a", status);
        row.updated_at = ts(at);
        doc.upsert_session(&row).unwrap();
    };
    touch(&mut doc, SessionStatus::Working);
    touch(&mut doc, SessionStatus::AwaitingInput);
    touch(&mut doc, SessionStatus::Working);
    // working → needs input → working: each transition can raise a push.
    assert_eq!(
        queued_statuses(&doc),
        ["working", "awaitingInput", "working"]
    );
    for _ in 0..50 {
        touch(&mut doc, SessionStatus::Working);
    }
    // The keepalives fold into one op behind the run head.
    assert_eq!(
        queued_statuses(&doc),
        ["working", "awaitingInput", "working", "working"]
    );
}

/// Mirror of `notificationFor` (edge/src/push-notify.ts).
fn notification(
    before: Option<&RegistryRow>,
    after: &RegistryRow,
    now: i64,
) -> Option<&'static str> {
    let before = before.filter(|r| !r.deleted)?;
    if after.deleted {
        return None;
    }
    let indicator = |row: &RegistryRow| {
        let updated = row
            .fields
            .get("updatedAt")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        match row.fields.get("status").and_then(Value::as_str) {
            Some("errored") => "errored",
            Some("working") if now - updated <= 45_000 => "working",
            Some("awaitingInput") if now - updated <= 45_000 => "awaiting",
            _ => "none",
        }
    };
    let (prev, next) = (indicator(before), indicator(after));
    if next == "errored" && prev != "errored" {
        return Some("failed");
    }
    if next == "awaiting" && prev != "awaiting" {
        return Some("input");
    }
    let turn = |row: &RegistryRow| {
        row.fields
            .get("lastCompletedTurn")
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let updated = after
        .fields
        .get("updatedAt")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let fresh = now - updated <= 45_000;
    (fresh && turn(after).is_some() && turn(after) != turn(before)).then_some("done")
}

/// Push `batches` the way the room does: apply each atomically, then derive
/// one notification per touched session from its before/after rows.
fn pushed_notifications(
    base: &HashMap<(String, String), RegistryRow>,
    batches: &[Vec<RowOp>],
    now: i64,
) -> Vec<&'static str> {
    let mut rows = base.clone();
    let mut out = Vec::new();
    for batch in batches {
        let mut before: HashMap<String, Option<RegistryRow>> = HashMap::new();
        for op in batch {
            let key = (op.kind.clone(), op.id.clone());
            if op.kind == KIND_SESSIONS {
                before
                    .entry(op.id.clone())
                    .or_insert_with(|| rows.get(&key).cloned());
            }
            if let (Some(next), true) = apply_op(rows.get(&key), op) {
                rows.insert(key, next);
            }
        }
        for (id, prev) in before {
            if let Some(after) = rows.get(&(KIND_SESSIONS.to_string(), id)) {
                out.extend(notification(prev.as_ref(), after, now));
            }
        }
    }
    out
}

#[test]
fn coalescing_preserves_every_push_notification() {
    let mut rng = Rng(0xa1e7_5eed);
    let statuses = ["working", "awaitingInput", "errored", "idle"];
    let mut notified = 0;
    for _ in 0..300 {
        let mut doc = RegistryDoc::new("dev-a");
        let mut base = HashMap::new();
        let mut at = 100_000 + rng.next(100_000) as i64;
        let mut turn = 0;
        let row_for = |rng: &mut Rng, at: &mut i64, turn: &mut i32, ms: i64| {
            *at += 1 + rng.next(30_000) as i64;
            if rng.next(4) == 0 {
                *turn += 1;
            }
            let set: BTreeMap<String, Value> = [
                ("chatId".to_string(), json!("chat-1")),
                ("status".to_string(), json!(statuses[rng.next(4) as usize])),
                ("lastCompletedTurn".to_string(), json!(format!("t{turn}"))),
                ("updatedAt".to_string(), json!(*at)),
            ]
            .into();
            RowOp {
                kind: KIND_SESSIONS.into(),
                id: "chat-1".into(),
                op: OpKind::Upsert,
                set: Some(set),
                hlc: encode_hlc(ms, 0, "dev-a"),
                clocks: None,
            }
        };
        // The room already holds an older version of the row.
        let seed = row_for(&mut rng, &mut at, &mut turn, 1);
        base.insert(
            (KIND_SESSIONS.to_string(), "chat-1".to_string()),
            apply_op(None, &seed).0.unwrap(),
        );
        // Long status runs (keepalives) with occasional transitions.
        let mut ops = Vec::new();
        let mut current = row_for(&mut rng, &mut at, &mut turn, 2);
        for i in 0..20 + rng.next(40) as i64 {
            if rng.next(6) == 0 {
                current = row_for(&mut rng, &mut at, &mut turn, 3 + i);
            } else {
                at += 1 + rng.next(30_000) as i64;
                let set = current.set.as_mut().unwrap();
                set.insert("updatedAt".into(), json!(at));
                current.hlc = encode_hlc(3 + i, 0, "dev-a");
            }
            ops.push(current.clone());
            doc.enqueue_ops(vec![current.clone()]);
        }
        let original: Vec<Vec<RowOp>> = ops.iter().map(|op| vec![op.clone()]).collect();
        let coalesced: Vec<Vec<RowOp>> = doc.pending.iter().map(|b| b.ops.clone()).collect();
        assert!(coalesced.len() <= original.len());
        // Any push time: before, during and after the queued window.
        for _ in 0..8 {
            let now = 100_000 + rng.next((at - 50_000).max(1) as u64 + 200_000) as i64;
            let expected = pushed_notifications(&base, &original, now);
            assert_eq!(
                pushed_notifications(&base, &coalesced, now),
                expected,
                "now={now}"
            );
            notified += expected.len();
        }
    }
    assert!(notified > 500, "only {notified} notifications exercised");
}

#[test]
fn a_session_op_never_moves_past_a_notification_gating_chat_op() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let touch = |doc: &mut RegistryDoc, ms| {
        let mut row = session("chat-1", "dev-a", SessionStatus::Working);
        row.updated_at = ts(ms);
        doc.upsert_session(&row).unwrap();
    };
    touch(&mut doc, 10_000);
    touch(&mut doc, 20_000);
    // Archiving silences the chat's pushes: the follower touch before it
    // must not be carried past it (nor the archive past the next touch).
    doc.set_chat_archived("chat-1", true).unwrap();
    touch(&mut doc, 30_000);
    let order: Vec<(String, bool)> = doc
        .pending_ops()
        .map(|op| {
            (
                op.kind.clone(),
                op.set
                    .as_ref()
                    .is_some_and(|s| s.contains_key("archived") && op.op == OpKind::Update),
            )
        })
        .collect();
    assert_eq!(
        order,
        [
            ("chats".to_string(), false),
            ("sessions".to_string(), false),
            ("sessions".to_string(), false),
            ("chats".to_string(), true),
            ("sessions".to_string(), false),
        ]
    );
    // Freshness writes gate nothing and still fold across session touches.
    let before = doc.pending_ops_len();
    for i in 0..20 {
        doc.set_chat_last_message("chat-1", &format!("m{i}"), ts(40_000 + i))
            .unwrap();
        touch(&mut doc, 40_000 + i * 1_000);
    }
    assert!(
        doc.pending_ops_len() <= before + 2,
        "{}",
        doc.pending_ops_len()
    );
}

#[test]
fn merges_that_would_exceed_the_op_budget_stay_separate() {
    let big = |field: &str, at: i64| {
        let mut op = update(&[(field, json!("x".repeat(9 * 1024)))], hlc(at));
        op.kind = KIND_SPACES.into();
        op
    };
    let (a, b) = (big("name", 1), big("path", 2));
    assert!(fits_op_budget(&a) && fits_op_budget(&b));
    assert_eq!(coalesce_ops(&a, &b), None);
    // Same field: the merge is no larger than `b`, so it folds.
    assert!(coalesce_ops(&a, &big("name", 2)).is_some());

    let mut doc = RegistryDoc::new("dev-a");
    doc.enqueue_ops(vec![a.clone()]);
    doc.enqueue_ops(vec![b.clone()]);
    assert_eq!(doc.pending_ops_len(), 2);
    for batch in doc.take_pushable() {
        assert!(batch.ops.iter().all(fits_op_budget));
    }
}

#[test]
fn multi_op_batches_keep_their_ops_in_place() {
    let mut doc = RegistryDoc::new("dev-a");
    let state = WorkspaceState {
        devices: vec![device("dev-a", "laptop")],
        spaces: vec![space("space-1", "dev-a", "/p")],
        chats: vec![chat("chat-1", "dev-a")],
        sessions: vec![],
    };
    doc.seed_from_workspace(&state).unwrap();
    let seed = doc.pending[0].clone();
    assert_eq!(seed.ops.len(), 3);
    for i in 0..5 {
        doc.rename_chat("chat-1", &format!("t{i}")).unwrap();
    }
    // The migration batch is untouched (id and every op); the renames fold
    // among themselves.
    assert_eq!(doc.pending[0].batch, seed.batch);
    assert_eq!(doc.pending[0].ops, seed.ops);
    assert_eq!(doc.pending_ops_len(), 4);
    assert_eq!(
        doc.chat("chat-1").unwrap().unwrap().title.as_deref(),
        Some("t4")
    );
}

#[test]
fn tail_coalescing_preserves_the_overlay_and_the_server_outcome() {
    let mut rng = Rng(0x0dd_ba11);
    for _ in 0..300 {
        let mut doc = RegistryDoc::new("dev-a");
        let history: Vec<RowOp> = (0..rng.next(4)).map(|_| rng.op()).collect();
        let base = replay(None, &history.iter().collect::<Vec<_>>());
        if let Some(row) = base.clone() {
            doc.put_authoritative(row);
        }
        let ops: Vec<RowOp> = (0..1 + rng.next(30)).map(|_| rng.op()).collect();
        for op in &ops {
            doc.enqueue_ops(vec![op.clone()]);
        }
        let expected = replay(base.clone(), &ops.iter().collect::<Vec<_>>());
        assert!(doc.pending_ops_len() <= ops.len());
        // The local overlay…
        assert_eq!(
            doc.overlay_row("chats", "chat-1"),
            expected.clone().filter(|r| !r.deleted)
        );
        // …and a server holding the same base row applying the pushed queue.
        let pushed: Vec<RowOp> = doc
            .take_pushable()
            .into_iter()
            .flat_map(|b| b.ops)
            .collect();
        assert_eq!(replay(base, &pushed.iter().collect::<Vec<_>>()), expected);
    }
}

#[test]
fn in_flight_batches_are_never_coalesced_and_still_ack() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let sent = doc.take_pushable();
    assert_eq!(sent.len(), 1);
    for i in 0..10 {
        doc.rename_chat("chat-1", &format!("title {i}")).unwrap();
    }
    // The in-flight upsert keeps its id and ops; the ten renames are one op.
    assert_eq!(doc.pending_len(), 2);
    assert_eq!(doc.pending[0].batch, sent[0].batch);
    assert_eq!(doc.pending[0].ops, sent[0].ops);
    assert_eq!(doc.pending[1].ops.len(), 1);
    // The room broadcasts merged rows before the ack.
    assert!(doc.apply_rows(1, vec![applied(None, &sent[0].ops[0])]));
    assert!(doc.ack_batch(&sent[0].batch, 1));
    assert_eq!(doc.pending_len(), 1);
    assert_eq!(
        doc.chat("chat-1").unwrap().unwrap().title.as_deref(),
        Some("title 9")
    );
    let renames = doc.take_pushable();
    assert!(doc.ack_batch(&renames[0].batch, 2));
    assert_eq!(doc.pending_len(), 0);
}

#[test]
fn a_late_ack_for_a_coalesced_away_batch_cannot_drop_newer_writes() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    // Pushed over HTTPS, then the socket drops before the ack lands.
    let raced = doc.take_pushable().pop().unwrap();
    doc.mark_disconnected();
    doc.rename_chat("chat-1", "after the drop").unwrap();
    // The upsert folded forward into a batch under a FRESH id…
    assert_eq!(doc.pending_len(), 1);
    assert_ne!(doc.pending[0].batch, raced.batch);
    // …so the stale ack retires nothing and the rename still pushes.
    assert!(!doc.ack_batch(&raced.batch, 1));
    assert_eq!(doc.pending_ops_len(), 1);
    assert_eq!(
        doc.chat("chat-1").unwrap().unwrap().title.as_deref(),
        Some("after the drop")
    );
}

#[test]
fn local_only_writes_fold_and_keep_pending_empty() {
    let mut local = RegistryDoc::new("dev-a");
    local.set_local_only(true);
    let mut queued = RegistryDoc::new("dev-a");
    for doc in [&mut local, &mut queued] {
        doc.upsert_device(&device("dev-a", "laptop")).unwrap();
        doc.upsert_space(&space("space-1", "dev-a", "/p")).unwrap();
        doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
        doc.upsert_chat(&chat("chat-2", "dev-a")).unwrap();
        for _ in 0..50 {
            doc.upsert_session(&session("chat-1", "dev-a", SessionStatus::Working))
                .unwrap();
        }
        doc.rename_chat("chat-1", "renamed").unwrap();
        doc.delete_chat("chat-2").unwrap();
        pin_sessions(doc, &["chat-1"]);
    }
    assert_eq!(local.pending_len(), 0);
    assert!(queued.pending_len() > 0);
    assert_eq!(local.read_all().unwrap(), queued.read_all().unwrap());
    assert_eq!(local.sidebar_preferences(), queued.sidebar_preferences());
    assert_eq!(local.read_chats().unwrap().len(), 1);
}

/// A pre-fix snapshot: every write its own batch, none ever acked. Marking
/// each batch in flight as it is written keeps the doc from coalescing,
/// and `in_flight` is not persisted, so the snapshot reloads all-unsent.
fn bloated_snapshot() -> (Vec<u8>, Vec<RowOp>) {
    let mut doc = RegistryDoc::new("dev-a");
    let mut ops = Vec::new();
    let mut write = |doc: &mut RegistryDoc, f: &dyn Fn(&mut RegistryDoc)| {
        f(doc);
        ops.extend(doc.take_pushable().into_iter().flat_map(|b| b.ops));
    };
    write(&mut doc, &|d| {
        d.upsert_device(&device("dev-a", "laptop")).unwrap()
    });
    write(&mut doc, &|d| {
        d.upsert_chat(&chat("chat-1", "dev-a")).unwrap()
    });
    write(&mut doc, &|d| {
        d.upsert_chat(&chat("chat-2", "dev-a")).unwrap()
    });
    for i in 0..2_000 {
        write(&mut doc, &|d| {
            d.upsert_session(&session("chat-1", "dev-a", SessionStatus::Working))
                .unwrap()
        });
        if i % 10 == 0 {
            write(&mut doc, &|d| {
                d.set_chat_seen("chat-1", ts(5_000 + i)).unwrap();
            });
        }
    }
    write(&mut doc, &|d| {
        d.delete_chat("chat-2").unwrap();
    });
    assert_eq!(doc.pending_ops_len(), ops.len());
    (doc.to_bytes().unwrap(), ops)
}

#[test]
fn loading_a_bloated_snapshot_coalesces_it() {
    let (bytes, ops) = bloated_snapshot();
    assert!(ops.len() > 2_000);
    let doc = RegistryDoc::from_bytes(&bytes, "dev-a").unwrap();
    // device; chat-1's creating upsert + its folded seen-markers; session-1's
    // run head + folded keepalives; chat-2's upsert and its two-op delete
    // batch (deletes never fold, multi-op batches stay whole) — 8, not 2k.
    assert_eq!(doc.pending_ops_len(), 8);
    let expected = {
        let mut server = HashMap::new();
        for op in &ops {
            let key = (op.kind.clone(), op.id.clone());
            if let Some(next) = apply_op(server.get(&key), op).0 {
                server.insert(key, next);
            }
        }
        server
    };
    // Pushing the compacted queue lands the server on the same rows.
    let mut server = HashMap::new();
    let mut seq = 0;
    let mut doc = doc;
    server_round(&mut server, &mut seq, &mut [&mut doc]);
    assert_eq!(server.len(), expected.len());
    for (key, row) in &expected {
        let got = &server[key];
        assert_eq!(
            (&got.fields, &got.clocks, got.deleted),
            (&row.fields, &row.clocks, row.deleted)
        );
    }
    assert!(doc.to_bytes().unwrap().len() * 50 < bytes.len());
}

#[test]
fn loading_a_bloated_snapshot_local_only_folds_it() {
    let (bytes, _) = bloated_snapshot();
    let queued = RegistryDoc::from_bytes(&bytes, "dev-a").unwrap();
    let mut doc = RegistryDoc::from_bytes(&bytes, "dev-a").unwrap();
    doc.set_local_only(true);
    assert_eq!(doc.pending_len(), 0);
    assert_eq!(doc.read_all().unwrap(), queued.read_all().unwrap());
    // The compacted snapshot round-trips with nothing queued.
    let compact = doc.to_bytes().unwrap();
    assert!(compact.len() * 50 < bytes.len());
    let restored = RegistryDoc::from_bytes(&compact, "dev-a").unwrap();
    assert_eq!(restored.pending_len(), 0);
    assert_eq!(restored.read_all().unwrap(), queued.read_all().unwrap());
}

#[test]
fn attaching_an_edge_after_local_only_writes_reseeds_them() {
    // Synced once, then edited with no edge (e.g. a dev profile run
    // without a token), then attached again.
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let mut server = HashMap::new();
    let mut seq = 0;
    server_round(&mut server, &mut seq, &mut [&mut doc]);
    let mut doc = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
    doc.set_local_only(true);
    doc.rename_chat("chat-1", "offline edit").unwrap();
    doc.upsert_chat(&chat("chat-2", "dev-a")).unwrap();
    assert_eq!(doc.pending_len(), 0);

    // The flag survives a restart; leaving local-only queues a re-seed.
    let mut doc = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
    doc.set_local_only(false);
    assert!(doc.pending_len() > 0);
    // A full state carrying the server's OLDER chat-1 must not erase the
    // offline rename: the re-seed overlays it and wins LWW on push.
    let rows: Vec<RegistryRow> = server.values().cloned().collect();
    doc.apply_state(seq, true, 0, rows);
    let title = |d: &RegistryDoc| d.chat("chat-1").unwrap().unwrap().title;
    assert_eq!(title(&doc).as_deref(), Some("offline edit"));
    server_round(&mut server, &mut seq, &mut [&mut doc]);
    assert_eq!(doc.pending_len(), 0);
    assert_eq!(title(&doc).as_deref(), Some("offline edit"));
    assert_eq!(doc.read_chats().unwrap().len(), 2);
    let key = ("chats".to_string(), "chat-1".to_string());
    assert_eq!(server[&key].fields["title"], json!("offline edit"));

    // Re-seeding is one-shot: the next attach queues nothing.
    let mut doc = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
    doc.set_local_only(false);
    assert_eq!(doc.pending_len(), 0);
}

#[test]
fn a_deleted_device_row_reads_as_deleted_not_unknown() {
    let mut ws = RegistryDoc::new("dev-a");
    ws.upsert_device(&device("laptop", "Laptop")).unwrap();
    assert!(!ws.device_deleted("laptop"));
    assert!(!ws.device_deleted("never-heard-of"));
    // The edge tombstones a deleted Cloud session's device.
    let _ = ws.apply_rows(
        1,
        vec![RegistryRow::tombstone(
            KIND_DEVICES,
            "cloud-1",
            hlc_by(5_000, "cloud-edge"),
        )],
    );
    assert!(ws.device_deleted("cloud-1"));
    assert!(ws.read_devices().unwrap().iter().all(|d| d.id != "cloud-1"));
    // A device that comes back revives its row.
    let mut back = device("cloud-1", "Cloud session");
    back.last_seen_at = Some(ts(9_000));
    ws.upsert_device(&back).unwrap();
    assert!(!ws.device_deleted("cloud-1"));
}

#[test]
fn a_device_removed_from_another_is_gone_everywhere_and_comes_back_on_its_own_boot() {
    let mut a = RegistryDoc::new("dev-a");
    a.upsert_device(&device("dev-a", "Laptop")).unwrap();
    let mut b = RegistryDoc::new("dev-b");
    b.upsert_device(&device("dev-b", "Old box")).unwrap();
    let mut box_chat = chat("chat-b", "dev-b");
    box_chat.space_id = Some("sp-b".into());
    b.upsert_chat(&box_chat).unwrap();
    b.upsert_space(&space("sp-b", "dev-b", "/srv/app")).unwrap();
    let mut server = HashMap::new();
    let mut seq = 0u64;
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(a.read_devices().unwrap().len(), 2);

    // Removed from the laptop: gone there at once, then on the box too.
    assert!(a.delete_device("dev-b").unwrap());
    assert!(a.read_devices().unwrap().iter().all(|d| d.id != "dev-b"));
    assert!(a.device_deleted("dev-b"));
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    for ws in [&a, &b] {
        let ids: Vec<String> = ws.read_devices().unwrap().into_iter().map(|d| d.id).collect();
        assert_eq!(ids, vec!["dev-a".to_string()]);
        assert!(ws.device_deleted("dev-b"));
        // Its chats and projects stay, readable.
        assert_eq!(ws.read_chats().unwrap().len(), 1);
        assert_eq!(ws.read_spaces().unwrap().len(), 1);
    }
    // Already gone: nothing to do, nothing pushed; a rename finds no row.
    assert!(!a.delete_device("dev-b").unwrap());
    assert!(!a.delete_device("never-heard-of").unwrap());
    assert!(!a.rename_device("dev-b", "x").unwrap());
    assert_eq!(a.pending_len(), 0);

    // Zeron opening on the box again revives its row everywhere.
    b.upsert_device(&device("dev-b", "Old box")).unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    for ws in [&a, &b] {
        assert!(!ws.device_deleted("dev-b"));
        assert_eq!(ws.read_devices().unwrap().len(), 2);
    }
}

#[test]
fn a_chat_sleeps_wakes_once_and_clears() {
    use zeron_proto::{ChatSleep, SleepState};
    let mut ws = RegistryDoc::new("dev-a");
    ws.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    assert!(!ws.wake_chat("chat-1", ts(2_000)).unwrap(), "nothing to wake");

    assert!(ws.set_chat_sleep("chat-1", Some(ts(9_000)), ts(1_000)).unwrap());
    let sleep = ws.chat("chat-1").unwrap().unwrap().sleep;
    assert_eq!(sleep, Some(ChatSleep { until: ts(9_000), at: ts(1_000), woke_at: None }));

    // Woken early, once.
    assert!(ws.wake_chat("chat-1", ts(3_000)).unwrap());
    assert!(!ws.wake_chat("chat-1", ts(4_000)).unwrap(), "the first wake is the one shown");
    let woke = ws.chat("chat-1").unwrap().unwrap();
    assert_eq!(woke.sleep.as_ref().unwrap().woke_at, Some(ts(3_000)));
    assert_eq!(woke.sleep_state(ts(3_500)), SleepState::Woke { at: ts(3_000) });

    // Put to sleep again: a fresh sleep, the old wake gone. Cleared: awake.
    assert!(ws.set_chat_sleep("chat-1", Some(ts(20_000)), ts(5_000)).unwrap());
    assert_eq!(ws.chat("chat-1").unwrap().unwrap().sleep.unwrap().woke_at, None);
    assert!(ws.set_chat_sleep("chat-1", None, ts(6_000)).unwrap());
    assert_eq!(ws.chat("chat-1").unwrap().unwrap().sleep, None);
    assert!(!ws.set_chat_sleep("missing", Some(ts(9_000)), ts(1_000)).unwrap());
}

#[test]
fn a_sleep_set_on_one_device_and_a_wake_on_its_host_both_land() {
    let mut host = RegistryDoc::new("host");
    let mut viewer = RegistryDoc::new("viewer");
    host.upsert_chat(&chat("chat-1", "host")).unwrap();
    let mut server = HashMap::new();
    let mut seq = 0;
    server_round(&mut server, &mut seq, &mut [&mut host, &mut viewer]);
    assert!(viewer.set_chat_sleep("chat-1", Some(ts(90_000)), ts(1_000)).unwrap());
    server_round(&mut server, &mut seq, &mut [&mut host, &mut viewer]);
    assert_eq!(host.chat("chat-1").unwrap().unwrap().sleep.unwrap().until, ts(90_000));
    // (Later than the sleep, as a wake always is: the same millisecond
    // settles by device, and "viewer" would take the tie.)
    std::thread::sleep(std::time::Duration::from_millis(3));
    assert!(host.wake_chat("chat-1", ts(2_000)).unwrap());
    server_round(&mut server, &mut seq, &mut [&mut host, &mut viewer]);
    let seen = viewer.chat("chat-1").unwrap().unwrap().sleep.unwrap();
    assert_eq!((seen.until, seen.woke_at), (ts(90_000), Some(ts(2_000))));
}

#[test]
fn a_wait_replicates_and_an_unreadable_one_costs_only_the_wait() {
    let mut host = RegistryDoc::new("host");
    let mut viewer = RegistryDoc::new("viewer");
    let mut row = session("chat", "host", SessionStatus::Idle);
    row.waiting = Some(zeron_proto::SessionWaiting {
        since: ts(3_000),
        on: vec![zeron_proto::WaitingOn::runtime("bn1", zeron_proto::WaitingKind::Agent, "Review the diff")],
    });
    host.upsert_session(&row).unwrap();
    let mut server = HashMap::new();
    let mut seq = 0;
    server_round(&mut server, &mut seq, &mut [&mut host, &mut viewer]);
    assert_eq!(viewer.read_sessions().unwrap(), vec![row.clone()]);

    // A newer peer's shape this build can't read: the row stays, waitless.
    host.write(KIND_SESSIONS, "chat", OpKind::Update, fields([("waiting", json!({ "since": "soon" }))]));
    server_round(&mut server, &mut seq, &mut [&mut host, &mut viewer]);
    let read = viewer.read_sessions().unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].waiting, None);
}

// ── a repository's name and icon, on every copy ─────────────────────────────

const REPOSITORY: &str = "commit:root1";

/// A copy of a repository as its owner adds it: created, then stamped.
fn add_copy(doc: &mut RegistryDoc, id: &str, path: &str, repository: Option<&str>) {
    let device = doc.device_id().to_owned();
    doc.upsert_space(&space(id, &device, path)).unwrap();
    doc.set_space_git(id, true, None, repository, None, ts(2_000)).unwrap();
}

fn shown_name(doc: &RegistryDoc, id: &str) -> String {
    doc.space(id).unwrap().expect("the row").display_name().to_owned()
}

fn rocket() -> zeron_proto::SpaceIcon {
    zeron_proto::SpaceIcon { emoji: Some("🚀".into()), image: None, hue: Some("violet".into()) }
}

fn shown_emoji(doc: &RegistryDoc, id: &str) -> Option<String> {
    doc.space(id).unwrap().expect("the row").icon.and_then(|icon| icon.emoji)
}

/// A copy already in the registry from before look rows: written at
/// `created_ms`, with what its device chose on each field's own clock.
fn existing_copy(
    doc: &mut RegistryDoc,
    id: &str,
    device: &str,
    path: &str,
    created_ms: i64,
    name: Option<(&str, i64)>,
    icon: Option<(&str, i64)>,
) {
    let mut set = fields([
        ("id", json!(id)),
        ("deviceId", json!(device)),
        ("path", json!(path)),
        ("repositoryId", json!(REPOSITORY)),
        ("createdAt", json!(1_500)),
    ]);
    let mut clocks = BTreeMap::new();
    if let Some((name, ms)) = name {
        set.insert("name".into(), json!(name));
        clocks.insert("name".to_owned(), encode_hlc(ms, 0, device));
    }
    if let Some((emoji, ms)) = icon {
        set.insert("icon".into(), json!({ "emoji": emoji }));
        clocks.insert("icon".to_owned(), encode_hlc(ms, 0, device));
    }
    doc.enqueue_ops(vec![RowOp {
        kind: KIND_SPACES.into(),
        id: id.into(),
        op: OpKind::Upsert,
        set: Some(set),
        hlc: encode_hlc(created_ms, 0, device),
        clocks: Some(clocks),
    }]);
}

#[test]
fn a_rename_on_one_device_shows_on_every_copy_of_the_repository() {
    let mut server = HashMap::new();
    let mut seq = 0;
    let mut a = RegistryDoc::new("dev-a");
    let mut b = RegistryDoc::new("dev-b");
    add_copy(&mut a, "sp-a", "/home/a/flint", Some(REPOSITORY));
    add_copy(&mut b, "sp-b", "/Users/b/flint-copy", Some(REPOSITORY));
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(shown_name(&a, "sp-b"), "flint-copy", "no choice yet: its own folder");

    assert!(a.rename_space("sp-a", Some("Flint")).unwrap());
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    for doc in [&a, &b] {
        assert_eq!(shown_name(doc, "sp-a"), "Flint");
        assert_eq!(shown_name(doc, "sp-b"), "Flint");
        assert!(doc.read_spaces().unwrap().iter().all(|s| s.name.as_deref() == Some("Flint")));
    }

    // Set from the other copy, on a later clock, it moves back the other way.
    std::thread::sleep(std::time::Duration::from_millis(2));
    assert!(b.rename_space("sp-b", Some("Flint 2")).unwrap());
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(shown_name(&a, "sp-a"), "Flint 2");

    // Cleared, each copy is its own folder again.
    std::thread::sleep(std::time::Duration::from_millis(2));
    assert!(a.rename_space("sp-a", None).unwrap());
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(shown_name(&b, "sp-a"), "flint");
    assert_eq!(shown_name(&b, "sp-b"), "flint-copy");
}

#[test]
fn an_icon_set_on_one_device_shows_on_every_copy_and_clears_for_all() {
    let mut server = HashMap::new();
    let mut seq = 0;
    let mut a = RegistryDoc::new("dev-a");
    let mut b = RegistryDoc::new("dev-b");
    add_copy(&mut a, "sp-a", "/home/a/flint", Some(REPOSITORY));
    add_copy(&mut b, "sp-b", "/Users/b/flint", Some(REPOSITORY));
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);

    assert!(b.set_space_icon("sp-b", Some(&rocket())).unwrap());
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    for doc in [&a, &b] {
        assert_eq!(doc.space("sp-a").unwrap().unwrap().icon, Some(rocket()));
        assert_eq!(doc.space("sp-b").unwrap().unwrap().icon, Some(rocket()));
    }

    std::thread::sleep(std::time::Duration::from_millis(2));
    assert!(a.set_space_icon("sp-a", None).unwrap());
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    for doc in [&a, &b] {
        assert_eq!(shown_emoji(doc, "sp-a"), None);
        assert_eq!(shown_emoji(doc, "sp-b"), None);
    }
}

#[test]
fn a_device_adding_the_repository_later_inherits_both() {
    let mut server = HashMap::new();
    let mut seq = 0;
    let mut a = RegistryDoc::new("dev-a");
    add_copy(&mut a, "sp-a", "/home/a/flint", Some(REPOSITORY));
    server_round(&mut server, &mut seq, &mut [&mut a]);
    a.rename_space("sp-a", Some("Flint")).unwrap();
    a.set_space_icon("sp-a", Some(&rocket())).unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a]);

    // Joins well after, and its own create writes `name: null` on a newer
    // clock than the rename: that is no clear.
    std::thread::sleep(std::time::Duration::from_millis(2));
    let mut c = RegistryDoc::new("dev-c");
    c.apply_state(seq, true, 0, server.values().cloned().collect());
    add_copy(&mut c, "sp-c", "/srv/flint-three", Some(REPOSITORY));
    assert_eq!(shown_name(&c, "sp-c"), "Flint");
    assert_eq!(shown_emoji(&c, "sp-c").as_deref(), Some("🚀"));
    server_round(&mut server, &mut seq, &mut [&mut a, &mut c]);
    assert_eq!(shown_name(&a, "sp-a"), "Flint", "the newcomer changes nobody");
    assert_eq!(shown_name(&a, "sp-c"), "Flint");
    assert_eq!(shown_emoji(&a, "sp-a").as_deref(), Some("🚀"));
}

#[test]
fn a_copy_stamped_after_it_was_named_joins_with_its_choice() {
    let mut doc = RegistryDoc::new("dev-a");
    add_copy(&mut doc, "sp-a", "/a/flint", Some(REPOSITORY));
    doc.upsert_space(&space("sp-b", "dev-a", "/b/flint")).unwrap();
    doc.rename_space("sp-b", Some("Named early")).unwrap();
    assert_eq!(shown_name(&doc, "sp-a"), "flint", "not known as a copy yet");
    doc.set_space_git("sp-b", true, None, Some(REPOSITORY), None, ts(2_000)).unwrap();
    assert_eq!(shown_name(&doc, "sp-a"), "Named early");
}

#[test]
fn copies_that_already_disagree_settle_on_the_most_recently_set() {
    // Whatever order the rows arrive in, on any reader.
    let mut one = RegistryDoc::new("reader-1");
    existing_copy(&mut one, "sp-a", "dev-a", "/a/flint", 1_000_000_000_000, Some(("Older", 1_000_000_000_100)), Some(("🆕", 1_000_000_000_400)));
    existing_copy(&mut one, "sp-b", "dev-b", "/b/flint", 1_000_000_000_000, Some(("Newer", 1_000_000_000_300)), Some(("🐢", 1_000_000_000_200)));
    let mut two = RegistryDoc::new("reader-2");
    existing_copy(&mut two, "sp-b", "dev-b", "/b/flint", 1_000_000_000_000, Some(("Newer", 1_000_000_000_300)), Some(("🐢", 1_000_000_000_200)));
    existing_copy(&mut two, "sp-a", "dev-a", "/a/flint", 1_000_000_000_000, Some(("Older", 1_000_000_000_100)), Some(("🆕", 1_000_000_000_400)));
    for doc in [&one, &two] {
        for id in ["sp-a", "sp-b"] {
            // Each field on its own clock: the name from one, the icon from the other.
            assert_eq!(shown_name(doc, id), "Newer");
            assert_eq!(shown_emoji(doc, id).as_deref(), Some("🆕"));
        }
    }

    // And a choice made now beats them all.
    assert!(one.rename_space("sp-a", Some("Now")).unwrap());
    assert_eq!(shown_name(&one, "sp-b"), "Now");
}

#[test]
fn a_name_written_only_at_creation_is_no_choice_unless_it_says_something() {
    // (A create naming the row after its folder, on a newer clock than the
    // real rename: the rename stands.)
    let mut doc = RegistryDoc::new("reader");
    existing_copy(&mut doc, "sp-a", "dev-a", "/a/flint", 1_000_000_000_000, Some(("Chosen", 1_000_000_000_100)), None);
    let mut folder = space("sp-b", "dev-b", "/b/flint");
    folder.name = Some("flint".into());
    folder.repository_id = Some(REPOSITORY.into());
    doc.upsert_space(&folder).unwrap();
    assert_eq!(shown_name(&doc, "sp-b"), "Chosen");

    // A name migrated from before the registry shares one clock with its row,
    // and is someone's choice: it still counts.
    let mut doc = RegistryDoc::new("reader");
    let migrated = encode_hlc(1_000_000_000_500, 0, "migration");
    doc.enqueue_ops(vec![RowOp {
        kind: KIND_SPACES.into(),
        id: "sp-m".into(),
        op: OpKind::Upsert,
        set: Some(fields([
            ("id", json!("sp-m")),
            ("deviceId", json!("dev-m")),
            ("path", json!("/m/flint")),
            ("name", json!("Migrated")),
            ("repositoryId", json!(REPOSITORY)),
            ("createdAt", json!(1_500)),
        ])),
        hlc: migrated,
        clocks: None,
    }]);
    add_copy(&mut doc, "sp-a", "/a/flint", Some(REPOSITORY));
    assert_eq!(shown_name(&doc, "sp-a"), "Migrated");
}

#[test]
fn local_and_folder_projects_keep_their_own_name_and_icon() {
    let mut server = HashMap::new();
    let mut seq = 0;
    let local = Some("local:abc");
    let mut a = RegistryDoc::new("dev-a");
    let mut b = RegistryDoc::new("dev-b");
    add_copy(&mut a, "local-a", "/a/scratch", local);
    add_copy(&mut b, "local-b", "/b/scratch", local);
    a.upsert_space(&space("folder-a", "dev-a", "/a/notes")).unwrap();
    b.upsert_space(&space("folder-b", "dev-b", "/b/notes")).unwrap();
    a.rename_space("local-a", Some("Mine")).unwrap();
    a.set_space_icon("local-a", Some(&rocket())).unwrap();
    a.rename_space("folder-a", Some("My notes")).unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);

    for doc in [&a, &b] {
        assert_eq!(shown_name(doc, "local-a"), "Mine", "shown everywhere, as ever");
        assert_eq!(shown_emoji(doc, "local-a").as_deref(), Some("🚀"));
        assert_eq!(shown_name(doc, "local-b"), "scratch");
        assert_eq!(shown_emoji(doc, "local-b"), None);
        assert_eq!(shown_name(doc, "folder-a"), "My notes");
        assert_eq!(shown_name(doc, "folder-b"), "notes");
    }
}

#[test]
fn an_older_engine_writing_only_its_own_row_still_reaches_every_copy() {
    let mut doc = RegistryDoc::new("dev-a");
    add_copy(&mut doc, "sp-a", "/a/flint", Some(REPOSITORY));
    add_copy(&mut doc, "sp-b", "/b/flint", Some(REPOSITORY));
    assert!(doc.rename_space("sp-a", Some("From a new engine")).unwrap());
    doc.set_space_icon("sp-a", Some(&rocket())).unwrap();

    // What 0.2.126 (or a Cloud runner, refused the look row) writes.
    std::thread::sleep(std::time::Duration::from_millis(2));
    doc.write(KIND_SPACES, "sp-b", OpKind::Update, fields([("name", json!("From an old engine"))]));
    assert_eq!(shown_name(&doc, "sp-a"), "From an old engine");

    // Its clear is a clock on its own row too, and only a later one.
    std::thread::sleep(std::time::Duration::from_millis(2));
    doc.write(KIND_SPACES, "sp-b", OpKind::Update, fields([("icon", Value::Null)]));
    assert_eq!(shown_emoji(&doc, "sp-a"), None);
}

#[test]
fn an_older_engine_still_reads_the_name_and_icon_on_the_row_they_were_set_on() {
    // It reads a Space's row and nothing else, so the row a device changed
    // carries the change, and no other copy's row is touched.
    let mut doc = RegistryDoc::new("dev-a");
    add_copy(&mut doc, "sp-a", "/a/flint", Some(REPOSITORY));
    add_copy(&mut doc, "sp-b", "/b/flint", Some(REPOSITORY));
    let before = doc.overlay_row(KIND_SPACES, "sp-b").unwrap();
    doc.rename_space("sp-a", Some("Flint")).unwrap();
    doc.set_space_icon("sp-a", Some(&rocket())).unwrap();

    let own = doc.overlay_row(KIND_SPACES, "sp-a").unwrap();
    assert_eq!(own.fields.get("name"), Some(&json!("Flint")));
    assert_eq!(own.fields.get("icon"), Some(&json!(rocket())));
    assert_eq!(doc.overlay_row(KIND_SPACES, "sp-b").unwrap(), before);
}

#[test]
fn a_look_outlives_a_deleted_copy_and_comes_back_with_the_next() {
    let mut doc = RegistryDoc::new("dev-a");
    add_copy(&mut doc, "sp-a", "/a/flint", Some(REPOSITORY));
    doc.rename_space("sp-a", Some("Flint")).unwrap();
    doc.delete_space("sp-a").unwrap();
    assert!(doc.read_spaces().unwrap().is_empty());
    add_copy(&mut doc, "sp-b", "/b/flint", Some(REPOSITORY));
    assert_eq!(shown_name(&doc, "sp-b"), "Flint");
}

#[test]
fn an_unreadable_look_never_loses_a_project_row() {
    let mut doc = RegistryDoc::new("dev-a");
    add_copy(&mut doc, "sp-a", "/a/flint", Some(REPOSITORY));
    doc.rename_space("sp-a", Some("Flint")).unwrap();
    doc.set_space_icon("sp-a", Some(&rocket())).unwrap();
    // A later writer's values this build can't read: every look row replaced.
    std::thread::sleep(std::time::Duration::from_millis(2));
    for row in doc.overlay_rows("repositoryLooks") {
        doc.write(&row.kind, &row.id, OpKind::Update, fields([("name", json!(7)), ("icon", json!("🚀"))]));
    }
    assert_eq!(doc.read_spaces().unwrap().len(), 1);
    assert_eq!(shown_name(&doc, "sp-a"), "Flint");
    assert_eq!(shown_emoji(&doc, "sp-a").as_deref(), Some("🚀"));

    // Nothing readable left at all: no icon, and still the row.
    doc.write(KIND_SPACES, "sp-a", OpKind::Update, fields([("icon", json!({ "image": "file:///etc/passwd" }))]));
    assert_eq!(doc.read_spaces().unwrap().len(), 1);
    assert_eq!(shown_emoji(&doc, "sp-a"), None);
}

/// The publish path reconciles pins against the chats `read_all` already
/// read: same outcome as the self-reading form, and the lists `read_all`
/// returns are the same before and after (pins live in other rows).
#[test]
fn sidebar_reconcile_with_read_chats_matches_and_leaves_lists_alone() {
    let build = || {
        let mut doc = RegistryDoc::new("desktop");
        pin_sessions(&mut doc, &["live", "archived", "deleted"]);
        let mut archived = chat("archived", "desktop");
        archived.archived = true;
        doc.upsert_chat(&archived).unwrap();
        doc.delete_chat("deleted").unwrap();
        doc
    };
    let mut reference = build();
    let mut publishing = build();
    let before = publishing.read_all().unwrap();
    for authoritative in [false, true, true] {
        let expected = reference.reconcile_sidebar_pins(authoritative).unwrap();
        let state = publishing.read_all().unwrap();
        let got = publishing
            .reconcile_sidebar_pins_with(authoritative, state.chats.iter().map(|c| c.id.as_str()))
            .unwrap();
        assert_eq!(got, expected);
        assert_eq!(publishing.sidebar_preferences(), reference.sidebar_preferences());
    }
    assert_eq!(
        publishing.sidebar_preferences().unwrap().pinned_session_ids,
        ["live", "archived"]
    );
    assert_eq!(publishing.read_all().unwrap(), before);
}

/// Every kind of mutation, in random order, with typed reads after each:
/// the read cache (row_cache) must match a full read every time. In debug
/// builds each cached read checks itself against a full one, so a mutation
/// path that forgets to record its rows panics here.
#[test]
fn cached_reads_match_full_reads_under_every_mutation() {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let statuses = [SessionStatus::Idle, SessionStatus::Working, SessionStatus::AwaitingInput];
    let mut doc = RegistryDoc::new("host");
    // A second replica stands in for the server: its pending ops become
    // authoritative rows for `doc`.
    let mut other = RegistryDoc::new("peer");
    let mut server_seq = 0u64;
    let mut local_only = false;
    for step in 0..3_000 {
        let id = format!("c{}", next(24));
        match next(11) {
            0 => doc.upsert_chat(&chat(&id, "host")).unwrap(),
            1 => {
                doc.rename_chat(&id, &format!("title {step}")).unwrap();
            }
            2 => {
                doc.delete_chat(&id).unwrap();
            }
            3 => doc
                .upsert_session(&session(&id, "host", statuses[next(3) as usize]))
                .unwrap(),
            4 => {
                // The server acks the oldest pushed batch.
                let pushed = doc.take_pushable();
                if let Some(batch) = pushed.first() {
                    server_seq += 1;
                    doc.ack_batch(&batch.batch, server_seq);
                }
            }
            5 | 6 => {
                // A peer's writes arrive as authoritative rows.
                if next(2) == 0 {
                    other.upsert_chat(&chat(&id, "peer")).unwrap();
                } else {
                    other
                        .upsert_session(&session(&id, "peer", statuses[next(3) as usize]))
                        .unwrap();
                }
                let rows: Vec<RegistryRow> = other
                    .take_pushable()
                    .iter()
                    .flat_map(|b| &b.ops)
                    .filter_map(|op| apply_op(None, op).0)
                    .collect();
                server_seq += 1;
                let _ = doc.apply_rows(server_seq, rows);
            }
            7 => {
                // A full state frame: the peer's rows replace ours.
                let rows: Vec<RegistryRow> = other
                    .read_chats()
                    .unwrap()
                    .iter()
                    .map(|c| {
                        let mut row = RegistryRow {
                            kind: KIND_CHATS.into(),
                            id: c.id.clone(),
                            seq: server_seq,
                            deleted: false,
                            del_hlc: None,
                            fields: Default::default(),
                            clocks: Default::default(),
                        };
                        row.fields.insert("id".into(), json!(c.id));
                        row.fields.insert("deviceId".into(), json!(c.device_id));
                        row.fields.insert("createdAt".into(), json!(c.created_at.timestamp_millis()));
                        row
                    })
                    .collect();
                server_seq += 1;
                let _ = doc.apply_state(server_seq, next(2) == 0, 0, rows);
            }
            8 => {
                local_only = !local_only;
                doc.set_local_only(local_only);
            }
            9 => doc.mark_disconnected(),
            _ => {
                doc.set_chat_archived(&id, next(2) == 0).unwrap();
            }
        }
        if next(3) > 0 {
            // Reads in between steps (some steps stack before a read).
            doc.read_chats().unwrap();
            doc.read_sessions().unwrap();
            doc.read_devices().unwrap();
        }
    }
    doc.read_chats().unwrap();
    doc.read_sessions().unwrap();
}

/// A steady stream of session-status changes re-parses only the session
/// that changed, and no chat row: a full read on every change (hundreds of
/// rows each) must not come back.
#[test]
fn a_session_status_stream_parses_only_the_rows_that_changed() {
    let mut doc = RegistryDoc::new("host");
    doc.set_local_only(true);
    for i in 0..300 {
        doc.upsert_chat(&chat(&format!("c{i}"), "host")).unwrap();
        doc.upsert_session(&session(&format!("c{i}"), "host", SessionStatus::Idle)).unwrap();
    }
    // Warm: the first reads parse everything once.
    doc.read_chats().unwrap();
    doc.read_sessions().unwrap();
    let chats_version = doc.kind_version(KIND_CHATS);
    let statuses = [SessionStatus::Working, SessionStatus::Idle];
    let before = doc.rows_parsed();
    for turn in 0..200 {
        let id = format!("c{}", turn % 5);
        doc.upsert_session(&session(&id, "host", statuses[turn % 2])).unwrap();
        let sessions = doc.read_sessions().unwrap();
        assert_eq!(sessions.len(), 300);
    }
    let parsed = doc.rows_parsed() - before;
    // Tests also run a full check per read; that one isn't counted.
    assert!(parsed <= 200, "{parsed} rows parsed for 200 one-row changes");
    assert_eq!(doc.kind_version(KIND_CHATS), chats_version, "a session change counted as a chat change");
}

fn same_replica(a: &RegistryDoc, b: &RegistryDoc) {
    assert_eq!(a.read_chats().unwrap(), b.read_chats().unwrap());
    assert_eq!(a.read_sessions().unwrap(), b.read_sessions().unwrap());
    assert_eq!(a.read_devices().unwrap(), b.read_devices().unwrap());
    assert_eq!(a.cursor(), b.cursor());
    // A load coalesces the queued writes (nothing is in flight after one),
    // as a whole-snapshot load always has: compare what they show and that
    // something still waits to be pushed, not the op count.
    assert_eq!(a.pending_len() == 0, b.pending_len() == 0);
}

/// A whole save, then deltas of what changed: loading them gives back the
/// same replica, rows, cursor and pending writes alike.
#[test]
fn a_registry_saved_as_deltas_loads_back_the_same() {
    let mut doc = RegistryDoc::new("host");
    let mut peer = RegistryDoc::new("peer");
    for i in 0..50 {
        doc.upsert_chat(&chat(&format!("c{i}"), "host")).unwrap();
    }
    let base = doc.to_bytes().unwrap();
    doc.mark_saved();
    let mut deltas = Vec::new();
    for step in 0..60u64 {
        let id = format!("c{}", step % 7);
        match step % 4 {
            0 => doc.upsert_session(&session(&id, "host", SessionStatus::Working)).unwrap(),
            1 => {
                doc.rename_chat(&id, &format!("t{step}")).unwrap();
            }
            2 => {
                peer.upsert_session(&session(&format!("p{step}"), "peer", SessionStatus::Idle)).unwrap();
                let rows: Vec<RegistryRow> = peer
                    .take_pushable()
                    .iter()
                    .flat_map(|b| &b.ops)
                    .filter_map(|op| apply_op(None, op).0)
                    .collect();
                let _ = doc.apply_rows(step + 1, rows);
            }
            _ => {
                if let Some(batch) = doc.take_pushable().first() {
                    doc.ack_batch(&batch.batch.clone(), step);
                }
            }
        }
        deltas.push(doc.delta_bytes().unwrap().expect("incremental"));
        doc.mark_saved();
    }
    let (loaded, clean) = RegistryDoc::from_saved(&base, &deltas, &[], "host").unwrap();
    assert!(clean);
    same_replica(&doc, &loaded);
}

/// One session-status change is one row in a delta, not the registry.
#[test]
fn a_session_status_change_saves_one_row_not_the_registry() {
    let mut doc = RegistryDoc::new("host");
    doc.set_local_only(true);
    for i in 0..300 {
        doc.upsert_chat(&chat(&format!("c{i}"), "host")).unwrap();
        doc.upsert_session(&session(&format!("c{i}"), "host", SessionStatus::Idle)).unwrap();
    }
    let whole = doc.to_bytes().unwrap().len();
    doc.mark_saved();
    let statuses = [SessionStatus::Working, SessionStatus::Idle];
    for turn in 0..100 {
        doc.upsert_session(&session(&format!("c{}", turn % 5), "host", statuses[turn % 2])).unwrap();
        let delta = doc.delta_bytes().unwrap().expect("incremental").len();
        assert!(delta < 2_000, "a one-row change saved {delta} B (whole registry {whole} B)");
        doc.mark_saved();
    }
    assert!(whole > 100_000, "fixture too small: {whole} B");
}

/// A full state replace changes every row: only a whole save records it.
#[test]
fn a_full_replace_needs_a_whole_save() {
    let mut doc = RegistryDoc::new("host");
    doc.upsert_chat(&chat("c1", "host")).unwrap();
    doc.mark_saved();
    let _ = doc.apply_state(5, true, 0, Vec::new());
    assert!(doc.delta_bytes().unwrap().is_none());
    doc.mark_saved();
    doc.upsert_chat(&chat("c2", "host")).unwrap();
    assert!(doc.delta_bytes().unwrap().is_some());
}

/// A delta that doesn't decode ends the chain: what follows contributes its
/// pending writes (nothing else holds them), not its rows or cursor, and
/// the load says the next save should be whole.
#[test]
fn a_broken_delta_chain_keeps_its_pending_writes() {
    let mut doc = RegistryDoc::new("host");
    let base = doc.to_bytes().unwrap();
    doc.mark_saved();
    doc.upsert_chat(&chat("kept", "host")).unwrap();
    let first = doc.delta_bytes().unwrap().unwrap();
    doc.mark_saved();
    doc.upsert_chat(&chat("after", "host")).unwrap();
    let after = doc.delta_bytes().unwrap().unwrap();
    let (loaded, clean) =
        RegistryDoc::from_saved(&base, &[first, b"not json".to_vec(), after], &[], "host").unwrap();
    assert!(!clean);
    let ids: Vec<String> = loaded.read_chats().unwrap().into_iter().map(|c| c.id).collect();
    assert_eq!(ids, ["after", "kept"], "the pending write after the break was lost");
}

// ── the room's op size limit ────────────────────────────────────────────────

/// The shape the room refused for good: an agent's background shell whose
/// command is an 11 KB heredoc, listed again as its description (field
/// incident: 176 queued rewrites of three such rows, 23 KB each).
fn heredoc_session(chat: &str, at: i64) -> Session {
    let heredoc = format!(
        "cat > tests/settings.rs <<'EOF'\n{}EOF",
        "// settings test line\n".repeat(530)
    );
    let mut row = session(chat, "dev-a", SessionStatus::Idle);
    row.updated_at = ts(at);
    row.background_tasks = vec![zeron_proto::BackgroundTask {
        id: "bgsh".into(),
        command: heredoc.clone(),
        description: Some(heredoc),
        started_at: ts(3_100),
    }];
    row
}

/// What re-sending `batches` costs: their push frames as the client sends
/// them, every one again on each reconnect while the room refuses them.
fn push_frame_bytes(batches: &[PendingBatch]) -> usize {
    batches
        .iter()
        .map(|b| {
            serde_json::to_vec(&json!({ "t": "push", "batch": b.batch, "ops": b.ops }))
                .unwrap()
                .len()
        })
        .sum()
}

/// A write an older build could queue: one op whose JSON is `bytes` long.
fn raw_op_of_len(id: &str, bytes: usize) -> RowOp {
    let mut op = RowOp {
        kind: "chats".into(),
        id: id.into(),
        op: OpKind::Upsert,
        set: Some(BTreeMap::from([("note".to_string(), json!(""))])),
        hlc: hlc(4_000),
        clocks: None,
    };
    let base = serde_json::to_vec(&op).unwrap().len();
    op.set
        .as_mut()
        .unwrap()
        .insert("note".into(), json!("n".repeat(bytes - base)));
    assert_eq!(serde_json::to_vec(&op).unwrap().len(), bytes);
    op
}

fn single(batch: &str, op: RowOp) -> PendingBatch {
    PendingBatch {
        batch: batch.into(),
        ops: vec![op],
        in_flight: false,
        over_https: false,
        held: false,
    }
}

fn queued(doc: &RegistryDoc) -> Vec<(String, Vec<String>)> {
    doc.pending
        .iter()
        .map(|b| (b.batch.clone(), b.ops.iter().map(|o| o.id.clone()).collect()))
        .collect()
}

#[test]
fn a_session_with_a_long_background_command_queues_only_ops_that_fit() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.mark_saved();
    for i in 0..176 {
        doc.upsert_session(&heredoc_session("chat-1", 4_000 + i * 10_000))
            .unwrap();
    }
    assert!(doc.pending_ops().all(fits_op_budget));
    // Small again, the keepalive rewrites coalesce: the run's head plus one.
    assert_eq!(doc.pending_ops_len(), 2);
    let read = doc.read_sessions().unwrap();
    let task = &read[0].background_tasks[0];
    assert!(task.command.len() <= SYNCED_TASK_COMMAND_BYTES);
    assert!(task.command.starts_with("cat > tests/settings.rs") && task.command.ends_with('…'));
    assert_eq!(task.description, None, "a description that repeats the command is dropped");

    let reconnect = push_frame_bytes(&doc.pending);
    let save = doc.delta_bytes().unwrap().unwrap().len();
    eprintln!(
        "176 heredoc session rewrites: {} queued ops, {reconnect} bytes re-sent per reconnect, \
         {save} bytes per registry save",
        doc.pending_ops_len()
    );
    assert!(reconnect < 4 * 1024, "{reconnect}");
    assert!(save < 8 * 1024, "{save}");
}

#[test]
fn a_session_waiting_on_long_commands_queues_only_ops_that_fit_and_coalesces() {
    // The agent waits on two heredoc shells with no description: each
    // label is the whole command, 22 KB of `waiting` uncapped. Split to
    // fit, every keepalive was a 2-op batch that never coalesced.
    let mut doc = RegistryDoc::new("dev-a");
    doc.mark_saved();
    let waiting_row = |at: i64| {
        let mut row = heredoc_session("chat-1", at);
        let heredoc = row.background_tasks[0].command.clone();
        row.waiting = Some(zeron_proto::SessionWaiting {
            since: ts(3_200),
            on: ["bgsh", "bgsh2"]
                .map(|id| zeron_proto::WaitingOn {
                    id: id.into(),
                    kind: zeron_proto::WaitingKind::Process,
                    label: heredoc.clone(),
                    child_chat_id: None,
                    device_id: None,
                    harness: None,
                    started_at: None,
                })
                .into(),
        });
        row
    };
    for i in 0..176 {
        doc.upsert_session(&waiting_row(4_000 + i * 10_000))
            .unwrap();
    }
    assert!(doc.pending_ops().all(fits_op_budget));
    assert_eq!(doc.pending_ops_len(), 2, "the keepalive rewrites coalesce");
    let waiting = doc.read_sessions().unwrap()[0].waiting.clone().unwrap();
    assert_eq!(waiting.since, ts(3_200));
    assert_eq!(
        waiting.on.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
        ["bgsh", "bgsh2"]
    );
    for on in &waiting.on {
        assert_eq!(on.kind, zeron_proto::WaitingKind::Process);
        assert!(on.label.len() <= SYNCED_WAITING_LABEL_BYTES);
        assert!(on.label.starts_with("cat > tests/settings.rs") && on.label.ends_with('…'));
    }
    let reconnect = push_frame_bytes(&doc.pending);
    assert!(reconnect < 6 * 1024, "{reconnect}");
}

#[test]
fn a_split_op_keeps_its_pieces_in_one_batch() {
    let mut doc = RegistryDoc::new("dev-a");
    let mut ops: Vec<RowOp> = (0..399)
        .map(|i| raw_op_of_len(&format!("c-{i}"), 200))
        .collect();
    let mut big = raw_op_of_len("big", 200);
    for f in ["a", "b", "c"] {
        big.set.as_mut().unwrap().insert(f.into(), json!("x".repeat(7_000)));
    }
    ops.push(big);
    doc.enqueue_ops(ops);
    let holding: Vec<usize> = doc
        .pending
        .iter()
        .map(|b| b.ops.iter().filter(|o| o.id == "big").count())
        .filter(|&n| n > 0)
        .collect();
    assert_eq!(holding.len(), 1);
    assert!(holding[0] > 1);
    assert!(doc.pending.iter().all(|b| b.ops.len() <= 400));
}

fn assert_batches_sendable(doc: &RegistryDoc) {
    for b in &doc.pending {
        let frame = serde_json::to_vec(&json!({ "t": "push", "batch": b.batch, "ops": b.ops }))
            .unwrap()
            .len();
        assert!(b.ops.len() <= MAX_OPS_PER_BATCH, "{} ops", b.ops.len());
        assert!(frame < 1_000_000, "{frame} bytes");
    }
}

#[test]
fn a_write_heavier_than_a_frame_is_split_into_batches_that_send() {
    let ops: Vec<RowOp> = (0..400)
        .map(|i| raw_op_of_len(&format!("c-{i}"), 12_000))
        .collect();
    let ids: Vec<String> = ops.iter().map(|o| o.id.clone()).collect();
    let mut doc = RegistryDoc::new("dev-a");
    doc.enqueue_ops(ops);
    assert!(doc.pending.len() > 1);
    assert_batches_sendable(&doc);
    let queued: Vec<String> = doc.pending_ops().map(|o| o.id.clone()).collect();
    assert_eq!(queued, ids);
}

#[test]
fn load_splits_a_queued_batch_too_big_to_send() {
    let ops: Vec<RowOp> = (0..400)
        .map(|i| raw_op_of_len(&format!("c-{i}"), 12_000))
        .collect();
    let ids: Vec<String> = ops.iter().map(|o| o.id.clone()).collect();
    let mut doc = RegistryDoc::new("dev-a");
    doc.pending.push(PendingBatch {
        batch: "b-old".into(),
        ops,
        in_flight: false,
        over_https: false,
        held: false,
    });
    let bytes = doc.to_bytes().unwrap();
    let (loaded, _) = RegistryDoc::from_saved(&bytes, &[], &[], "dev-a").unwrap();
    assert!(loaded.pending.len() > 1);
    assert!(loaded.pending.iter().all(|b| b.batch != "b-old"));
    assert_batches_sendable(&loaded);
    let queued: Vec<String> = loaded.pending_ops().map(|o| o.id.clone()).collect();
    assert_eq!(queued, ids);
}

#[test]
fn a_short_waiting_label_syncs_as_is() {
    let mut doc = RegistryDoc::new("dev-a");
    let mut row = session("chat-1", "dev-a", SessionStatus::Idle);
    row.waiting = Some(zeron_proto::SessionWaiting {
        since: ts(3_200),
        on: vec![zeron_proto::WaitingOn {
            id: "agent-1".into(),
            kind: zeron_proto::WaitingKind::Agent,
            label: "Review the diff".into(),
            child_chat_id: Some("child-1".into()),
            device_id: Some("dev-b".into()),
            harness: None,
            started_at: Some(ts(3_100)),
        }],
    });
    doc.upsert_session(&row).unwrap();
    assert_eq!(doc.read_sessions().unwrap(), vec![row]);
}

#[test]
fn a_description_is_kept_when_it_says_something_else() {
    let mut doc = RegistryDoc::new("dev-a");
    let mut row = session("chat-1", "dev-a", SessionStatus::Working);
    row.background_tasks = vec![zeron_proto::BackgroundTask {
        id: "bgsh".into(),
        command: "npm run dev".into(),
        description: Some("Start the dev server".into()),
        started_at: ts(3_100),
    }];
    doc.upsert_session(&row).unwrap();
    assert_eq!(doc.read_sessions().unwrap(), vec![row]);
}

#[test]
fn any_write_over_the_limit_is_split_into_ops_that_fit_and_replicates_whole() {
    let mut host = RegistryDoc::new("host");
    let mut viewer = RegistryDoc::new("viewer");
    // A chat row whose fields together pass the limit, each one well under.
    let mut chat_row = chat("chat-1", "host");
    chat_row.title = Some("t".repeat(9_000));
    chat_row.last_message_preview = Some("p".repeat(9_000));
    host.upsert_chat(&chat_row).unwrap();
    assert!(host.pending_ops_len() > 1);
    assert!(host.pending_ops().all(fits_op_budget));
    let mut server = HashMap::new();
    let mut seq = 0;
    server_round(&mut server, &mut seq, &mut [&mut host, &mut viewer]);
    let seen = viewer.read_chats().unwrap();
    assert_eq!(seen[0].title, chat_row.title);
    assert_eq!(seen[0].last_message_preview, chat_row.last_message_preview);
}

#[test]
fn load_fits_the_writes_the_room_can_never_accept_and_keeps_the_rest_as_is() {
    let mut old = RegistryDoc::new("dev-a");
    old.pending = vec![
        single("b-1", raw_op_of_len("good-1", 900)),
        single("b-2", raw_op_of_len("too-big-1", 23_234)),
        single("b-3", raw_op_of_len("good-2", 900)),
        // Exactly at the limit: the room takes it, so it stays as is.
        single("b-4", raw_op_of_len("at-limit", MAX_OP_BYTES)),
        single("b-5", raw_op_of_len("one-past", MAX_OP_BYTES + 1)),
        PendingBatch {
            batch: "b-6".into(),
            ops: vec![raw_op_of_len("good-3", 900), raw_op_of_len("too-big-2", 24_000)],
            in_flight: false,
            over_https: false,
            held: false,
        },
        single("b-7", raw_op_of_len("good-4", 900)),
    ];
    let bytes = old.to_bytes().unwrap();
    let loaded = RegistryDoc::from_bytes(&bytes, "dev-a").unwrap();
    // Every write stays, in its batch and in order.
    let kept = vec![
        ("b-1".to_string(), vec!["good-1".to_string()]),
        ("b-2".to_string(), vec!["too-big-1".to_string()]),
        ("b-3".to_string(), vec!["good-2".to_string()]),
        ("b-4".to_string(), vec!["at-limit".to_string()]),
        ("b-5".to_string(), vec!["one-past".to_string()]),
        ("b-6".to_string(), vec!["good-3".to_string(), "too-big-2".to_string()]),
        ("b-7".to_string(), vec!["good-4".to_string()]),
    ];
    assert_eq!(queued(&loaded), kept);
    // Those over the limit now fit it (their note cut); the rest are untouched.
    let before: Vec<&RowOp> = old.pending.iter().flat_map(|b| &b.ops).collect();
    for (was, now) in before.iter().zip(loaded.pending_ops()) {
        assert!(fits_op_budget(now), "{} still over the limit", now.id);
        let note = now.set.as_ref().unwrap()["note"].as_str().unwrap();
        if op_budget::never_accepted(was).is_some() {
            assert!(note.ends_with('…'), "{} not cut", now.id);
        } else {
            assert_eq!(now, *was);
        }
    }
    // A sweep that finds nothing changes nothing.
    let again = RegistryDoc::from_bytes(&loaded.to_bytes().unwrap(), "dev-a").unwrap();
    assert_eq!(queued(&again), kept);
    assert!(again.pending_ops().eq(loaded.pending_ops()));
}

#[test]
fn load_keeps_the_create_a_queued_update_needs_when_it_was_over_the_limit() {
    // An older build queued a chat create over the limit (a long title and
    // preview), then its archive on its own (merged, it was too big).
    let mut old = RegistryDoc::new("dev-a");
    let create = RowOp {
        kind: KIND_CHATS.into(),
        id: "chat-1".into(),
        op: OpKind::Upsert,
        set: Some(fields([
            ("deviceId", json!("dev-a")),
            ("title", json!("t".repeat(9_000))),
            ("lastMessagePreview", json!("p".repeat(9_000))),
        ])),
        hlc: hlc(4_000),
        clocks: None,
    };
    assert!(op_budget::never_accepted(&create).is_some());
    let archive = RowOp {
        kind: KIND_CHATS.into(),
        id: "chat-1".into(),
        op: OpKind::Update,
        set: Some(fields([("archived", json!(true))])),
        hlc: hlc(5_000),
        clocks: None,
    };
    old.pending = vec![single("b-1", create), single("b-2", archive)];
    let mut loaded = RegistryDoc::from_bytes(&old.to_bytes().unwrap(), "dev-a").unwrap();

    // Replayed into an empty room that, as the real one, refuses a batch
    // with an op over the limit and takes an update of a missing row as a
    // no-op: the chat is there, whole and archived. With the create
    // dropped on load, the archive was acked as a no-op and nothing was.
    let mut room: HashMap<(String, String), RegistryRow> = HashMap::new();
    for batch in loaded.take_pushable() {
        assert!(batch.ops.iter().all(fits_op_budget));
        for op in &batch.ops {
            let key = (op.kind.clone(), op.id.clone());
            if let (Some(next), true) = apply_op(room.get(&key), op) {
                room.insert(key, next);
            }
        }
        loaded.ack_batch(&batch.batch, 1);
    }
    let row = room
        .get(&(KIND_CHATS.to_string(), "chat-1".to_string()))
        .expect("the chat reached the room");
    assert_eq!(row.fields["archived"], json!(true));
    assert_eq!(row.fields["title"], json!("t".repeat(9_000)));
    assert_eq!(row.fields["lastMessagePreview"], json!("p".repeat(9_000)));
    assert_eq!(loaded.pending_len(), 0);
}

#[test]
fn a_restart_in_the_middle_of_the_sweep_loses_no_write() {
    let mut old = RegistryDoc::new("dev-a");
    old.pending = vec![
        single("b-1", raw_op_of_len("good-1", 900)),
        single("b-2", raw_op_of_len("too-big", 23_234)),
        single("b-3", raw_op_of_len("good-2", 900)),
    ];
    let base = old.to_bytes().unwrap();

    // Swept on load, a new write queued and saved as a delta on the old
    // whole save; then the process stops.
    let mut first = RegistryDoc::from_bytes(&base, "dev-a").unwrap();
    first.mark_saved();
    first.upsert_chat(&chat("chat-new", "dev-a")).unwrap();
    let delta = first.delta_bytes().unwrap().unwrap();
    let expected = queued(&first);
    assert_eq!(
        expected.iter().map(|(_, ids)| ids.concat()).collect::<Vec<_>>(),
        ["good-1", "too-big", "good-2", "chat-new"]
    );

    // Loaded from the whole save plus that delta: the same queue.
    let (second, clean) = RegistryDoc::from_saved(&base, &[delta], &[], "dev-a").unwrap();
    assert!(clean);
    assert_eq!(queued(&second), expected);
    assert!(second.pending_ops().eq(first.pending_ops()));

    // Stopped before any save after the sweep: the old save sweeps again
    // to the same writes.
    let (third, _) = RegistryDoc::from_saved(&base, &[], &[], "dev-a").unwrap();
    assert_eq!(queued(&third), expected[..3].to_vec());
    assert!(third.pending_ops().eq(first.pending_ops().take(3)));
}

#[test]
fn a_held_batch_holds_back_the_writes_to_its_rows_on_either_transport_until_acked() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    // HTTPS takes the create; the rename, queued meanwhile, is a batch of
    // its own, and so is an unrelated chat.
    let create = doc.take_pushable_over_https();
    assert!(doc.rename_chat("chat-1", "Renamed").unwrap());
    doc.upsert_chat(&chat("chat-2", "dev-a")).unwrap();
    assert_eq!(doc.pending_len(), 3);
    let rename = doc.pending[1].batch.clone();
    // The room refuses the create, not for good.
    assert!(doc.hold_batch(&create[0].batch));
    assert!(doc.is_held(&create[0].batch));
    doc.release_https();
    let sent = |batches: Vec<PendingBatch>| batches.into_iter().map(|b| b.batch).collect::<Vec<_>>();
    let unrelated = doc.pending[2].batch.clone();
    let without_rename = vec![create[0].batch.clone(), unrelated.clone()];
    // Handed to the socket: it retries the create and sends the unrelated
    // chat, not the rename (it would be a no-op, acked, if the create is
    // refused again).
    assert_eq!(sent(doc.take_pushable()), without_rename);
    assert!(doc.take_pushable().is_empty());
    doc.mark_disconnected();
    // Back on HTTPS, the same.
    assert_eq!(sent(doc.take_pushable_over_https()), without_rename);
    doc.release_https();
    // After a restart too (and the load's compaction doesn't fold the
    // rename into the held create).
    let mut restored = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
    assert_eq!(sent(restored.take_pushable()), without_rename);
    // The create acked: the rename goes.
    assert!(restored.ack_batch(&create[0].batch, 1));
    assert_eq!(sent(restored.take_pushable()), vec![rename]);
}

#[test]
fn a_state_older_than_the_cursor_now_is_dropped_and_one_from_a_room_behind_it_is_not() {
    let mut doc = RegistryDoc::new("dev-a");
    let op = |op: OpKind, title: &str, ms| RowOp {
        kind: KIND_CHATS.into(),
        id: "chat-1".into(),
        op,
        set: Some(fields([("title", json!(title))])),
        hlc: hlc_by(ms, "dev-b"),
        clocks: None,
    };
    let mut old = applied(None, &op(OpKind::Upsert, "Old", 10));
    old.seq = 1;
    let mut new = applied(Some(&old), &op(OpKind::Update, "New", 20));
    new.seq = 2;
    // A pull asked at cursor 0 and answered at seq 1; while it was on its
    // way the socket applied seq 1 and 2.
    assert!(doc.apply_rows(1, vec![old.clone()]));
    assert!(doc.apply_rows(2, vec![new]));
    let title = |doc: &RegistryDoc| doc.authoritative[KIND_CHATS]["chat-1"].fields["title"].clone();
    assert_eq!(doc.apply_state_since(0, 1, false, 0, vec![old.clone()]), None);
    assert_eq!(title(&doc), json!("New"));
    assert_eq!(doc.cursor(), 2);
    // A full answer as old isn't a wiped room: nothing is re-seeded.
    assert_eq!(doc.apply_state_since(0, 1, true, 0, vec![old.clone()]), None);
    assert_eq!(doc.pending_len(), 0);
    assert_eq!(title(&doc), json!("New"));
    // An answer as new as the cursor applies.
    assert_eq!(
        doc.apply_state_since(0, 2, false, 0, vec![]),
        Some(StateOutcome::Delta)
    );
    // A room behind the cursor it was asked at was wiped: re-seeded.
    assert_eq!(
        doc.apply_state_since(2, 0, true, 0, vec![]),
        Some(StateOutcome::Reseeded)
    );
    assert_eq!(doc.cursor(), 0);
    assert!(doc.pending_len() > 0);
}

#[test]
fn a_batch_the_room_refused_for_good_is_dropped_and_the_rest_stay() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    doc.upsert_chat(&chat("chat-2", "dev-a")).unwrap();
    let pushed = doc.take_pushable();
    assert!(doc.reject_batch(&pushed[0].batch, "chats/chat-1: bad id"));
    assert!(!doc.reject_batch(&pushed[0].batch, "again"));
    assert_eq!(queued(&doc), vec![(pushed[1].batch.clone(), vec!["chat-2".to_string()])]);
}

#[test]
fn cloud_agent_choices_are_kept_per_field_and_written_only_when_changed() {
    let mut doc = RegistryDoc::new("desktop");
    assert_eq!(doc.cloud_agent_choices("codex"), CloudAgentChoices::default());
    doc.set_cloud_agent_choice("codex", CloudAgentChoice::ZeronMcpOnly, true);
    doc.set_cloud_agent_choice("codex", CloudAgentChoice::CodeMode, false);
    let choices = doc.cloud_agent_choices("codex");
    assert_eq!(choices.zeron_mcp_only, Some(true));
    assert_eq!(choices.code_mode, Some(false));
    assert_eq!(choices.native_subagents, None, "never chosen: no choice");
    // The same choice again writes nothing.
    let pending = doc.pending_ops_len();
    doc.set_cloud_agent_choice("codex", CloudAgentChoice::ZeronMcpOnly, true);
    assert_eq!(doc.pending_ops_len(), pending);
    // Each is an upsert on the agent's row: a first one makes it.
    let ops: Vec<RowOp> = doc.take_pushable().into_iter().flat_map(|b| b.ops).collect();
    assert!(ops.iter().all(|op| op.kind == KIND_CLOUD_AGENTS && op.id == "codex" && op.op == OpKind::Upsert));
    assert_eq!(doc.all_cloud_agent_choices().len(), 1);
}

#[test]
fn a_cloud_agent_choice_made_elsewhere_keeps_the_others() {
    let mut doc = RegistryDoc::new("cloud-1");
    // Made on the laptop: Claude Code with only Zeron's servers.
    let row = applied(None, &RowOp {
        kind: KIND_CLOUD_AGENTS.into(),
        id: "claude-code".into(),
        op: OpKind::Upsert,
        set: Some(fields([("zeronMcpOnly", json!(true)), ("codeMode", json!(true))])),
        hlc: hlc_by(10, "laptop"),
        clocks: None,
    });
    assert!(doc.apply_rows(1, vec![row.clone()]));
    // Then, on the phone, Code Mode turned off alone.
    let row = applied(Some(&row), &RowOp {
        kind: KIND_CLOUD_AGENTS.into(),
        id: "claude-code".into(),
        op: OpKind::Upsert,
        set: Some(fields([("codeMode", json!(false))])),
        hlc: hlc_by(20, "phone"),
        clocks: None,
    });
    assert!(doc.apply_rows(2, vec![row]));
    let choices = doc.cloud_agent_choices("claude-code");
    assert_eq!(choices.zeron_mcp_only, Some(true));
    assert_eq!(choices.code_mode, Some(false));
}
