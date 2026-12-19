use std::sync::Arc;

use zeron_doc::{MessagePart, MessageRole, SessionDoc, SessionMessageEntry};

use zeron_engine::local_import::{ImportEvent, marker_grants_read_root};
use zeron_engine::run_journal::journal_paths;
use zeron_engine::{EngineCore, EngineProfile, HarnessId, default_registry};

fn assemble(profile: EngineProfile) -> EngineCore {
    EngineCore::assemble_with_profile(profile, Arc::new(default_registry()), HarnessId::Mock, None)
        .expect("assemble profile")
}

async fn seed_local(data_dir: &std::path::Path) -> (String, String, String) {
    let local = assemble(EngineProfile::local(data_dir).expect("local profile"));
    let device = local.device_id.clone();

    local
        .workspace
        .create_space(
            "space-1",
            &device,
            "/tmp/proj",
            Some("Project".into()),
            false,
        )
        .expect("create space");
    local
        .workspace
        .create_chat("chat-doc", Some("space-1"), None, None, None)
        .expect("create chat with doc");
    local
        .workspace
        .rename_chat("chat-doc", "Fix the flaky test")
        .expect("title");
    local
        .workspace
        .create_chat("chat-bare", Some("space-1"), None, None, None)
        .expect("create bare chat");

    let doc = SessionDoc::init("chat-doc").expect("init doc");
    doc.push_message(&SessionMessageEntry {
        id: "m1".into(),
        role: MessageRole::User,
        parts: vec![MessagePart::Text {
            id: "t1".into(),
            text: "hello from local mode".into(),
        }],
        created_at: 1_700_000_000_000,
        device_id: device.clone(),
        status: None,
        continuation_of: None,
        duration_ms: None,
    })
    .expect("push message");
    let bytes = doc.export_snapshot().expect("snapshot");
    let store = zeron_sync::DocsStore::open(data_dir.join("profiles").join("local"))
        .expect("open local store");
    store
        .save_snapshot_with_cursor("chat-doc", &bytes, 0, 2)
        .expect("save doc");
    drop(store);

    let journals = data_dir.join("profiles").join("local").join("journals");
    std::fs::create_dir_all(&journals).expect("journals dir");
    let files = journal_paths(&journals, "chat-doc").expect("journal paths");
    std::fs::write(&files.events, "{\"seq\":1,\"event\":{}}\n").expect("journal");
    std::fs::write(&files.resume, "1").expect("resume");
    std::fs::write(
        &files.tool_policy,
        "{\"executionKey\":\"ek-1\",\"decision\":\"allowed\"}\n",
    )
    .expect("tool policy");

    let uploads = data_dir.join("profiles").join("local").join("uploads");
    std::fs::create_dir_all(&uploads).expect("uploads dir");
    std::fs::write(uploads.join("ab12cd34-shot.png"), b"png").expect("attachment");

    local.shutdown().await;
    (device, "chat-doc".into(), "chat-bare".into())
}

fn run_import(core: &EngineCore) -> Vec<ImportEvent> {
    let importer = core.local_import.clone().expect("synced runtime importer");
    let mut events = Vec::new();
    importer.run(|event| events.push(event)).expect("import");
    events
}

fn summary(events: &[ImportEvent]) -> (usize, usize, usize, usize) {
    match events.last().expect("summary event") {
        ImportEvent::Summary {
            imported_chats,
            imported_spaces,
            skipped_chats,
            skipped_spaces,
            errors,
            ..
        } => {
            assert!(errors.is_empty(), "import errors: {errors:?}");
            (
                *imported_chats,
                *imported_spaces,
                *skipped_chats,
                *skipped_spaces,
            )
        }
        other => panic!("last event must be a summary, got {other:?}"),
    }
}

#[tokio::test]
async fn local_work_imports_into_synced_profile_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_device, chat_doc, chat_bare) = seed_local(dir.path()).await;

    let synced = assemble(EngineProfile::synced(dir.path(), "org1", "user1"));

    let status = synced
        .local_import
        .as_ref()
        .expect("importer")
        .status()
        .expect("status");
    assert_eq!(status.available_chats, 2);
    assert_eq!(status.available_spaces, 1);
    assert!(!status.imported_before);

    let events = run_import(&synced);
    let (imported_chats, imported_spaces, skipped_chats, skipped_spaces) = summary(&events);
    assert_eq!((imported_chats, imported_spaces), (2, 1));
    assert_eq!((skipped_chats, skipped_spaces), (0, 0));

    let row = synced
        .workspace
        .chat(&chat_doc)
        .expect("read chat")
        .expect("imported chat row");
    assert_eq!(row.title.as_deref(), Some("Fix the flaky test"));
    assert_eq!(row.room_gen, Some(2), "imported chats must be chat2-born");
    assert_eq!(row.space_id.as_deref(), Some("space-1"));
    assert!(
        synced
            .workspace
            .chat(&chat_bare)
            .expect("read bare")
            .is_some(),
        "row-only chats import too"
    );
    assert!(
        synced
            .workspace
            .space("space-1")
            .expect("read space")
            .is_some()
    );

    let store = zeron_sync::DocsStore::open(dir.path().join("orgs").join("org1").join("user1"))
        .expect("open synced store");
    let (bytes, cursor, epoch) = store
        .load_snapshot_with_cursor(&chat_doc)
        .expect("load")
        .expect("imported doc row");
    assert_eq!((cursor, epoch), (0, 2));
    let source_store = zeron_sync::DocsStore::open(dir.path().join("profiles").join("local"))
        .expect("open source store");
    assert_eq!(
        source_store
            .load_snapshot(&chat_doc)
            .expect("source load")
            .expect("source doc bytes"),
        bytes,
        "imported doc bytes are a verbatim copy of the local snapshot"
    );
    drop((store, source_store));

    let imported_files = journal_paths(
        &dir.path()
            .join("orgs")
            .join("org1")
            .join("user1")
            .join("journals"),
        &chat_doc,
    )
    .expect("imported journal paths");
    assert!(imported_files.events.is_file(), "journal copied");
    assert!(imported_files.resume.is_file(), "resume budget copied");
    assert!(
        imported_files.tool_policy.is_file(),
        "tool-output policy copied alongside journal"
    );
    let imported_journal = zeron_engine::RunJournal::open(
        dir.path()
            .join("orgs")
            .join("org1")
            .join("user1")
            .join("journals"),
    )
    .expect("open imported journal");
    assert_eq!(
        imported_journal
            .tool_output_decision(&chat_doc, "ek-1")
            .expect("read imported policy"),
        Some(zeron_engine::run_journal::ToolOutputDecision::Allowed)
    );
    assert_eq!(
        imported_journal
            .tool_output_decision(&chat_bare, "ek-legacy")
            .expect("read legacy policy"),
        None
    );

    let granted = marker_grants_read_root(dir.path(), "org1", "user1")
        .expect("marker grants local uploads root");
    assert_eq!(
        granted,
        dir.path().join("profiles").join("local").join("uploads")
    );
    assert!(
        marker_grants_read_root(dir.path(), "org1", "other-user").is_none(),
        "grants are per (org, user)"
    );

    let status = synced
        .local_import
        .as_ref()
        .expect("importer")
        .status()
        .expect("status");
    assert_eq!(status.available_chats, 0);
    assert!(status.imported_before);
    let events = run_import(&synced);
    let (imported_chats, imported_spaces, skipped_chats, skipped_spaces) = summary(&events);
    assert_eq!((imported_chats, imported_spaces), (0, 0));
    assert_eq!((skipped_chats, skipped_spaces), (2, 1));

    synced.shutdown().await;
}

#[tokio::test]
async fn import_without_local_profile_is_a_clean_no_op() {
    let dir = tempfile::tempdir().expect("tempdir");
    let synced = assemble(EngineProfile::synced(dir.path(), "org1", "user1"));

    let status = synced
        .local_import
        .as_ref()
        .expect("importer")
        .status()
        .expect("status");
    assert_eq!((status.available_chats, status.available_spaces), (0, 0));

    let events = run_import(&synced);
    let (imported_chats, imported_spaces, ..) = summary(&events);
    assert_eq!((imported_chats, imported_spaces), (0, 0));

    synced.shutdown().await;
}

fn raw_summary(events: &[ImportEvent]) -> (usize, usize, Vec<String>) {
    match events.last().expect("summary event") {
        ImportEvent::Summary {
            imported_chats,
            skipped_chats,
            errors,
            ..
        } => (*imported_chats, *skipped_chats, errors.clone()),
        other => panic!("last event must be a summary, got {other:?}"),
    }
}

#[tokio::test]
async fn per_item_failures_surface_in_the_summary_and_leave_the_row_retryable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_device, chat_doc, chat_bare) = seed_local(dir.path()).await;

    let synced = assemble(EngineProfile::synced(dir.path(), "org1", "user1"));

    let target_journals = dir
        .path()
        .join("orgs")
        .join("org1")
        .join("user1")
        .join("journals");
    std::fs::remove_dir_all(&target_journals).expect("clear journals dir");
    std::fs::write(&target_journals, b"obstruction").expect("plant journals obstruction");

    let events = run_import(&synced);
    let (imported, _skipped, errors) = raw_summary(&events);
    assert_eq!(imported, 1, "the healthy chat still imports");
    assert_eq!(
        errors.len(),
        1,
        "the failure is reported, not swallowed: {errors:?}"
    );
    assert!(errors[0].contains(&chat_doc), "{errors:?}");

    assert!(
        synced
            .workspace
            .chat(&chat_doc)
            .expect("read chat")
            .is_none(),
        "failed chat must stay pending for retry"
    );
    assert!(
        synced
            .workspace
            .chat(&chat_bare)
            .expect("read chat")
            .is_some()
    );

    std::fs::remove_file(&target_journals).expect("clear obstruction");
    let events = run_import(&synced);
    let (imported, skipped, errors) = raw_summary(&events);
    assert!(errors.is_empty(), "retry is clean: {errors:?}");
    assert_eq!((imported, skipped), (1, 1));

    synced.shutdown().await;
}

#[tokio::test]
async fn corrupt_marker_is_moved_aside_not_clobbered() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (..) = seed_local(dir.path()).await;

    std::fs::write(dir.path().join("local-import.json"), b"{ not json").expect("plant corrupt");

    let synced = assemble(EngineProfile::synced(dir.path(), "org1", "user1"));
    let events = run_import(&synced);
    let (_, _, errors) = raw_summary(&events);
    assert!(
        errors.is_empty(),
        "a corrupt OLD marker fails nothing: {errors:?}"
    );

    assert!(
        dir.path().join("local-import.json.corrupt").is_file(),
        "corrupt bytes moved aside"
    );
    assert!(
        marker_grants_read_root(dir.path(), "org1", "user1").is_some(),
        "rebuilt marker grants the uploads root"
    );
    synced.shutdown().await;
}

#[tokio::test]
async fn marker_persistence_failure_is_an_import_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (..) = seed_local(dir.path()).await;

    std::fs::create_dir_all(dir.path().join("local-import.json")).expect("plant marker dir");

    let synced = assemble(EngineProfile::synced(dir.path(), "org1", "user1"));
    let events = run_import(&synced);
    let (imported, _, errors) = raw_summary(&events);
    assert_eq!(imported, 2, "data still imports");
    assert!(
        errors.iter().any(|e| e.contains("import marker")),
        "marker failure must be reported: {errors:?}"
    );
    synced.shutdown().await;
}

#[tokio::test]
async fn spaces_only_profile_imports_its_spaces() {
    let dir = tempfile::tempdir().expect("tempdir");
    let local = assemble(EngineProfile::local(dir.path()).expect("local profile"));
    let device = local.device_id.clone();
    local
        .workspace
        .create_space(
            "space-only",
            &device,
            "/tmp/proj",
            Some("Project".into()),
            false,
        )
        .expect("create space");
    local.shutdown().await;
    drop(local);

    let synced = assemble(EngineProfile::synced(dir.path(), "org1", "user1"));
    let status = synced
        .local_import
        .as_ref()
        .expect("importer")
        .status()
        .expect("status");
    assert_eq!((status.available_chats, status.available_spaces), (0, 1));

    let events = run_import(&synced);
    match events.last().expect("summary") {
        ImportEvent::Summary {
            imported_spaces,
            errors,
            ..
        } => {
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(*imported_spaces, 1);
        }
        other => panic!("expected summary, got {other:?}"),
    }
    assert!(
        synced
            .workspace
            .space("space-only")
            .expect("read space")
            .is_some()
    );
    synced.shutdown().await;
}

#[tokio::test]
async fn marker_keeps_one_entry_per_account() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (..) = seed_local(dir.path()).await;

    let first = assemble(EngineProfile::synced(dir.path(), "org1", "user1"));
    run_import(&first);
    first.shutdown().await;
    drop(first);

    let second = assemble(EngineProfile::synced(dir.path(), "org2", "user2"));
    run_import(&second);
    second.shutdown().await;

    assert!(marker_grants_read_root(dir.path(), "org1", "user1").is_some());
    assert!(marker_grants_read_root(dir.path(), "org2", "user2").is_some());
}

#[tokio::test]
async fn later_local_work_imports_as_a_delta() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (device, ..) = seed_local(dir.path()).await;

    let synced = assemble(EngineProfile::synced(dir.path(), "org1", "user1"));
    let events = run_import(&synced);
    assert_eq!(summary(&events).0, 2);
    synced.shutdown().await;
    drop(synced);

    let local = assemble(EngineProfile::local(dir.path()).expect("local profile"));
    local
        .workspace
        .create_chat("chat-later", None, Some(&device), None, Some("/tmp".into()))
        .expect("create later chat");
    local.shutdown().await;
    drop(local);

    let synced = assemble(EngineProfile::synced(dir.path(), "org1", "user1"));
    let status = synced
        .local_import
        .as_ref()
        .expect("importer")
        .status()
        .expect("status");
    assert_eq!(status.available_chats, 1);
    assert!(status.imported_before);
    let events = run_import(&synced);
    let (imported_chats, _, skipped_chats, _) = summary(&events);
    assert_eq!(imported_chats, 1);
    assert_eq!(skipped_chats, 2);
    synced.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn interrupted_tool_policy_copy_never_publishes_partial_file_and_recovers_on_retry() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().expect("tempdir");
    let (_device, chat_doc, _chat_bare) = seed_local(dir.path()).await;

    let src_policy = dir
        .path()
        .join("profiles")
        .join("local")
        .join("journals")
        .join(format!("{chat_doc}.tool-policy"));
    let dst_journals = dir
        .path()
        .join("orgs")
        .join("org1")
        .join("user1")
        .join("journals");
    let dst_policy = dst_journals.join(format!("{chat_doc}.tool-policy"));
    assert!(src_policy.is_file());

    std::fs::set_permissions(&src_policy, std::fs::Permissions::from_mode(0o000))
        .expect("revoke read permission on source policy");

    let synced = assemble(EngineProfile::synced(dir.path(), "org1", "user1"));
    let events = run_import(&synced);
    let (_imported, _skipped, errors) = raw_summary(&events);
    assert!(
        errors.iter().any(|e| e.contains(&chat_doc)),
        "policy copy failure must surface as an import error for {chat_doc}: {errors:?}"
    );
    assert!(
        !dst_policy.exists(),
        "failed policy copy must NEVER leave a partial file at final destination"
    );
    assert!(
        synced.workspace.chat(&chat_doc).expect("chat lookup").is_none(),
        "failed policy copy must leave the chat row unpublished and retryable"
    );
    let leftover_tmps: Vec<_> = std::fs::read_dir(&dst_journals)
        .expect("read dst_journals")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with(".imp-"))
        .collect();
    assert!(
        leftover_tmps.is_empty(),
        "failed atomic copy must clean up its temporary sibling file: {leftover_tmps:?}"
    );

    std::fs::set_permissions(&src_policy, std::fs::Permissions::from_mode(0o600))
        .expect("restore read permission on source policy");
    let retry = run_import(&synced);
    let (retry_imported, _retry_skipped, retry_errors) = raw_summary(&retry);
    assert!(retry_errors.is_empty(), "retry must succeed cleanly: {retry_errors:?}");
    assert_eq!(retry_imported, 1);
    assert!(dst_policy.is_file());
    assert!(synced.workspace.chat(&chat_doc).expect("chat lookup").is_some());

    let imported_journal = zeron_engine::RunJournal::open(&dst_journals).expect("open journal");
    assert_eq!(
        imported_journal
            .tool_output_decision(&chat_doc, "ek-1")
            .expect("read imported policy"),
        Some(zeron_engine::run_journal::ToolOutputDecision::Allowed)
    );
    synced.shutdown().await;
}

async fn device_profile(root: &std::path::Path, org: &str, user: &str) -> EngineProfile {
    let config = zeron_engine::EngineConfig {
        data_dir: root.to_owned(),
        edge_url: "http://127.0.0.1:9".into(),
        edge_token: None,
        ipc_port: 0,
        default_harness: HarnessId::Mock,
        org_id: None,
        workos_client_id: Some("client_test".into()),
    };
    let session = serde_json::json!({
        "refreshToken": "unused",
        "user": {"id": user, "email": "user@example.com"},
        "orgId": org,
    });
    std::fs::write(root.join("session.json"), session.to_string()).unwrap();
    zeron_proto::set_keep_chats_local(root, true).unwrap();
    let auth = zeron_engine::Engine::build_auth(&config).await;
    let scope = zeron_engine::Engine::initial_workspace_scope(&auth);
    assert_eq!(scope, zeron_engine::WorkspaceScope::Local);
    zeron_engine::Engine::resolve_profile(&config, &auth, scope)
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn carried_chats_stay_out_of_signed_out_and_other_accounts_imports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a = assemble(EngineProfile::synced(root, "team", "alice"));
    a.workspace
        .create_space("project-a", &a.device_id, "/tmp/a", None, false)
        .unwrap();
    a.workspace
        .create_chat("chat-a", Some("project-a"), None, None, None)
        .unwrap();
    a.shutdown().await;
    drop(a);

    let private = assemble(device_profile(root, "team", "alice").await);
    assert!(private.workspace.chat("chat-a").unwrap().is_some());
    assert!(private.workspace.space("project-a").unwrap().is_some());
    private
        .workspace
        .create_chat("offline-a", None, Some(&private.device_id), None, None)
        .unwrap();
    private.shutdown().await;
    drop(private);

    std::fs::remove_file(root.join("session.json")).unwrap();
    let signed_out = assemble(EngineProfile::local(root).unwrap());
    assert!(signed_out.workspace.chat("chat-a").unwrap().is_none());
    assert!(signed_out.workspace.chat("offline-a").unwrap().is_none());
    assert!(signed_out.workspace.space("project-a").unwrap().is_none());
    signed_out
        .workspace
        .create_chat("guest", None, Some(&signed_out.device_id), None, None)
        .unwrap();
    signed_out.shutdown().await;
    drop(signed_out);

    // Both the user and the organization are part of the boundary.
    for (org, user) in [("team", "bob"), ("other", "alice")] {
        let private = assemble(device_profile(root, org, user).await);
        assert!(private.workspace.chat("chat-a").unwrap().is_none());
        assert!(private.workspace.chat("offline-a").unwrap().is_none());
        assert!(private.workspace.space("project-a").unwrap().is_none());
        private.shutdown().await;
        drop(private);

        zeron_proto::set_keep_chats_local(root, false).unwrap();
        let synced = assemble(EngineProfile::synced(root, org, user));
        let status = synced.local_import.as_ref().unwrap().status().unwrap();
        assert_eq!((status.available_chats, status.available_spaces), (1, 0));
        assert_eq!(summary(&run_import(&synced)), (1, 0, 0, 0));
        assert!(synced.workspace.chat("guest").unwrap().is_some());
        assert!(synced.workspace.chat("chat-a").unwrap().is_none());
        assert!(synced.workspace.chat("offline-a").unwrap().is_none());
        synced.shutdown().await;
        drop(synced);
    }
    let again = assemble(device_profile(root, "team", "alice").await);
    assert!(again.workspace.chat("offline-a").unwrap().is_some());
    again.shutdown().await;
}

#[tokio::test]
async fn account_reentry_adds_missing_chats_and_preserves_local_work_and_source_cursors() {
    use zeron_proto::{AgentEvent, DoneStatus};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let profile = EngineProfile::synced(root, "team", "alice");
    let synced = assemble(profile.clone());
    synced
        .workspace
        .create_chat("parent", None, Some(&synced.device_id), None, None)
        .unwrap();
    synced.shutdown().await;
    drop(synced);
    let child = "parent--sub--tool";
    let store = zeron_sync::DocsStore::open(profile.store_root()).unwrap();
    for id in ["parent", child, "parent-other--sub--tool"] {
        let bytes = SessionDoc::init(id).unwrap().export_snapshot().unwrap();
        store.save_snapshot_with_cursor(id, &bytes, 17, 2).unwrap();
    }
    drop(store);
    let journals = profile.store_root().join("journals");
    let journal = zeron_engine::RunJournal::open(&journals).unwrap();
    journal
        .append(
            "parent",
            &AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            },
        )
        .unwrap();
    drop(journal);
    std::fs::write(journal_paths(&journals, "parent").unwrap().resume, "1").unwrap();

    let local_profile = device_profile(root, "team", "alice").await;
    let local = assemble(local_profile.clone());
    local
        .workspace
        .rename_chat("parent", "Local title")
        .unwrap();
    local.shutdown().await;
    drop(local);
    let local_store = zeron_sync::DocsStore::open(local_profile.store_root()).unwrap();
    let source = zeron_sync::DocsStore::open(profile.store_root()).unwrap();
    for id in ["parent", child] {
        let (bytes, cursor, _) = source.load_snapshot_with_cursor(id).unwrap().unwrap();
        assert_eq!(cursor, 17);
        assert_eq!(local_store.load_snapshot(id).unwrap(), Some(bytes));
    }
    assert!(!local_store.has_snapshot("parent-other--sub--tool").unwrap());
    drop((source, local_store));
    let files = journal_paths(&local_profile.store_root().join("journals"), "parent").unwrap();
    assert!(files.events.is_file());
    assert!(!files.resume.exists());
    assert!(marker_grants_read_root(root, "team", "alice").is_none());

    zeron_proto::set_keep_chats_local(root, false).unwrap();
    let synced = assemble(profile);
    assert_ne!(
        synced
            .workspace
            .chat("parent")
            .unwrap()
            .unwrap()
            .title
            .as_deref(),
        Some("Local title")
    );
    synced
        .workspace
        .create_chat("later", None, Some(&synced.device_id), None, None)
        .unwrap();
    synced.shutdown().await;
    drop(synced);
    let again = assemble(device_profile(root, "team", "alice").await);
    assert!(again.workspace.chat("later").unwrap().is_some());
    assert_eq!(
        again
            .workspace
            .chat("parent")
            .unwrap()
            .unwrap()
            .title
            .as_deref(),
        Some("Local title")
    );
    again.shutdown().await;
}

#[tokio::test]
async fn account_copy_cannot_replay_queued_prompts_or_pending_commands() {
    use zeron_doc::{
        QueuedMessage, SessionCommandEntry, SessionCommandPayload, SessionCommandStatus,
    };

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let profile = EngineProfile::synced(root, "team", "alice");
    let synced = assemble(profile.clone());
    let device = synced.device_id.clone();
    synced
        .workspace
        .create_chat("chat", None, Some(&device), None, None)
        .unwrap();
    synced.shutdown().await;
    drop(synced);

    let ids = ["chat", "chat--sub--child"];
    let source = zeron_sync::DocsStore::open(profile.store_root()).unwrap();
    for id in ids {
        let doc = SessionDoc::init(id).unwrap();
        doc.push_queued(&QueuedMessage::new("q", "wait", &device))
            .unwrap();
        doc.queue_command(&SessionCommandEntry {
            id: "command".into(),
            payload: SessionCommandPayload::Interrupt {},
            issued_by: device.clone(),
            issued_at: 1,
            based_on: None,
            expires_at: None,
            status: SessionCommandStatus::Pending,
            resolution: None,
        })
        .unwrap();
        source
            .save_snapshot_with_cursor(id, &doc.export_snapshot().unwrap(), 9, 2)
            .unwrap();
    }
    drop(source);

    let private = device_profile(root, "team", "alice").await;
    let local = assemble(private.clone());
    local.shutdown().await;
    drop(local);
    for (profile, status, queued) in [
        (private, SessionCommandStatus::Cancelled, 0),
        (profile, SessionCommandStatus::Pending, 1),
    ] {
        let store = zeron_sync::DocsStore::open(profile.store_root()).unwrap();
        for id in ids {
            let doc = SessionDoc::init(id).unwrap();
            doc.import(&store.load_snapshot(id).unwrap().unwrap())
                .unwrap();
            assert_eq!(doc.read_commands_whole().unwrap()[0].status, status);
            assert_eq!(doc.read_queue().unwrap().len(), queued);
        }
    }
}
