//! M4a integration: two `EngineCore`s (distinct data dirs + device ids) sharing one
//! per-org workspace doc.
//!
//! The in-memory bridge below stands in for the edge room: it cross-imports Loro
//! updates (`export(updates)`) between the two engines' workspace docs on a timer,
//! which is exactly what `RoomClient` + the SessionRoom DO do over the wire. A live
//! variant against a real edge runs behind `#[ignore]` (ZERON_EDGE_WS, like
//! zeron-sync's edge_convergence test).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use zeron_doc::{CommandBasedOn, SessionCommandEntry, SessionCommandPayload, SessionCommandStatus};
use zeron_engine::{EngineCore, HarnessRegistry};
use zeron_harness::{Harness, HarnessError, RunControls};
use zeron_proto::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SleepState, SteeringMode,
};
use zeron_rpc::methods;

const VIEWER: &str = "viewer-device";

/// Scripted harness: emits SessionStarted + text + Done with a per-event delay (so
/// `Working` is observable across the bridge).
struct ScriptedHarness {
    id: HarnessId,
    text: &'static str,
    step_delay: Duration,
}

#[async_trait]
impl Harness for ScriptedHarness {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn display_name(&self) -> &str {
        "Scripted"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        _request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
        let harness = self.id;
        let text = self.text;
        let delay = self.step_delay;
        tokio::spawn(async move {
            let script = vec![
                AgentEvent::SessionStarted {
                    harness,
                    model: "scripted-1".into(),
                    tools: vec![],
                    cwd: "/tmp".into(),
                    session_id: "hs-1".into(),
                    assistant_message_id: "a-1".into(),
                },
                AgentEvent::TextDelta { text: text.into() },
                AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: Some("hs-1".into()),
                },
            ];
            for event in script {
                if tx.send(Ok(event)).await.is_err() {
                    return;
                }
                tokio::time::sleep(delay).await;
            }
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

fn registry() -> Arc<HarnessRegistry> {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(ScriptedHarness {
        id: HarnessId::Mock,
        text: "Hello",
        step_delay: Duration::from_millis(60),
    }));
    registry.register(Arc::new(ScriptedHarness {
        id: HarnessId::Cursor,
        text: "From cursor",
        step_delay: Duration::from_millis(10),
    }));
    Arc::new(registry)
}

/// Assemble an engine with a fixed device id under its own data dir (offline).
fn assemble(dir: &std::path::Path, device_id: &str) -> EngineCore {
    std::fs::create_dir_all(dir).expect("create data dir");
    std::fs::write(dir.join("device-id"), device_id).expect("write device id");
    EngineCore::assemble(dir, registry(), HarnessId::Mock, None).expect("engine core assembles")
}

/// The in-process room: an in-memory registry server speaking the DO's JSON
/// WS protocol (what the RegistryRoom DO does over the wire), with both
/// engines' hosts wired to it via the test seam.
async fn bridge(
    a: &EngineCore,
    b: &EngineCore,
) -> zeron_sync::registry::mock_server::MockRegistryServer {
    let server = zeron_sync::registry::mock_server::MockRegistryServer::start().await;
    a.workspace.connect_registry_url(&server.url());
    b.workspace.connect_registry_url(&server.url());
    server
}

async fn wait_for<F>(mut predicate: F, what: &str)
where
    F: FnMut() -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !predicate() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn run_request(prompt: &str) -> RunRequest {
    RunRequest {
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: "/tmp".into(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        access: Default::default(),
        plan: false,
        code_mode: false,
        zeron_mcp_only: false,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
        env: Default::default(),
        extra_mcp: Vec::new(),
        system_instructions: None,
        disable_native_subagents: false,
    }
}

/// Queue a run command into a chat doc the way a remote viewer would (ledger rule 1).
fn queue_run(core: &EngineCore, chat_id: &str, command_id: &str, message_id: &str) {
    queue_run_with(
        core,
        chat_id,
        command_id,
        message_id,
        run_request("go do it"),
    );
}

fn queue_run_with(
    core: &EngineCore,
    chat_id: &str,
    command_id: &str,
    message_id: &str,
    request: RunRequest,
) {
    let handle = core.doc_host.open(chat_id).expect("open chat");
    let now = chrono::Utc::now().timestamp_millis();
    handle
        .doc()
        .queue_command(&SessionCommandEntry {
            id: command_id.into(),
            payload: SessionCommandPayload::Run {
                request,
                message_id: message_id.into(),
            },
            issued_by: VIEWER.into(),
            issued_at: now,
            based_on: None::<CommandBasedOn>,
            expires_at: None,
            status: SessionCommandStatus::Pending,
            resolution: None,
        })
        .expect("queue command");
}

#[tokio::test]
async fn two_engines_share_a_workspace() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let a = assemble(dir_a.path(), "dev-a");
    let b = assemble(dir_b.path(), "dev-b");
    let link = bridge(&a, &b).await;

    // Device rows from BOTH engines appear on both sides.
    for core in [&a, &b] {
        wait_for(
            || {
                let ids: Vec<String> = core
                    .workspace
                    .read_devices()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|d| d.id)
                    .collect();
                ids == ["dev-a", "dev-b"]
            },
            "both device rows",
        )
        .await;
    }

    // CreateSpace + CreateChat on A (Mutate over the real RPC surface), hosted
    // by dev-a via the space.
    let client_a = zeron_rpc::memory_client(a.rpc_service());
    let client_b = zeron_rpc::memory_client(b.rpc_service());
    client_a
        .call(
            methods::MUTATE,
            serde_json::json!({
                "op": "createSpace", "spaceId": "space-1", "deviceId": "dev-a", "path": "/tmp"
            }),
        )
        .await
        .expect("create space");
    client_a
        .call(
            methods::MUTATE,
            serde_json::json!({
                "op": "createChat", "chatId": "chat-1", "spaceId": "space-1"
            }),
        )
        .await
        .expect("create chat");
    // The space row crosses to B alongside the chat row.
    wait_for(
        || {
            b.workspace
                .read_spaces()
                .unwrap_or_default()
                .iter()
                .any(|s| s.id == "space-1" && s.device_id == "dev-a" && s.path == "/tmp")
        },
        "space row on B",
    )
    .await;
    wait_for(
        || b.workspace.chat("chat-1").ok().flatten().is_some(),
        "chat row on B",
    )
    .await;

    // Run on A: B's workspace view shows the session Working, then Idle.
    queue_run(&a, "chat-1", "cmd-run-1", "m-1");
    let b_status = |wanted: SessionStatus| {
        let ws = b.workspace.clone();
        move || {
            ws.read_sessions()
                .unwrap_or_default()
                .iter()
                .any(|s| s.chat_id == "chat-1" && s.device_id == "dev-a" && s.status == wanted)
        }
    };
    wait_for(b_status(SessionStatus::Working), "Working on B").await;
    wait_for(b_status(SessionStatus::Idle), "Idle on B").await;

    // Sidebar freshness crossed too: the chat row's preview settles on the
    // assistant's final text (first-120-chars policy).
    wait_for(
        || {
            b.workspace
                .chat("chat-1")
                .ok()
                .flatten()
                .and_then(|c| c.last_message_preview)
                .as_deref()
                == Some("Hello")
        },
        "assistant preview on B",
    )
    .await;

    // Rename + archive from B (LWW from any device) become visible on A.
    client_b
        .call(
            methods::MUTATE,
            serde_json::json!({ "op": "renameChat", "chatId": "chat-1", "title": "Renamed from B" }),
        )
        .await
        .expect("rename chat");
    client_b
        .call(
            methods::MUTATE,
            serde_json::json!({ "op": "setChatArchived", "chatId": "chat-1", "archived": true }),
        )
        .await
        .expect("archive chat");
    wait_for(
        || {
            a.workspace
                .chat("chat-1")
                .ok()
                .flatten()
                .is_some_and(|c| c.title.as_deref() == Some("Renamed from B") && c.archived)
        },
        "rename + archive on A",
    )
    .await;

    // A project's picture from B (whole, LWW) shows on A; a bad one is
    // refused and changes nothing.
    client_b
        .call(
            methods::MUTATE,
            serde_json::json!({ "op": "setSpaceIcon", "spaceId": "space-1",
                "icon": { "emoji": "🚀", "hue": "amber" } }),
        )
        .await
        .expect("set space icon");
    wait_for(
        || {
            a.workspace.read_spaces().unwrap_or_default().iter().any(|s| {
                s.id == "space-1"
                    && s.icon.as_ref().is_some_and(|i| i.emoji.as_deref() == Some("🚀") && i.hue.as_deref() == Some("amber"))
            })
        },
        "space icon on A",
    )
    .await;
    assert!(
        client_b
            .call(
                methods::MUTATE,
                serde_json::json!({ "op": "setSpaceIcon", "spaceId": "space-1",
                    "icon": { "image": "file:///etc/passwd" } }),
            )
            .await
            .is_err()
    );
    let kept = b.workspace.read_spaces().unwrap().into_iter().find(|s| s.id == "space-1").unwrap();
    assert_eq!(kept.icon.and_then(|i| i.emoji).as_deref(), Some("🚀"));

    // Device rename from B visible on A.
    client_b
        .call(
            methods::MUTATE,
            serde_json::json!({ "op": "renameDevice", "deviceId": "dev-b", "name": "B's VPS" }),
        )
        .await
        .expect("rename device");
    wait_for(
        || {
            a.workspace
                .read_devices()
                .unwrap_or_default()
                .iter()
                .any(|d| d.id == "dev-b" && d.name == "B's VPS")
        },
        "device rename on A",
    )
    .await;

    drop(link);
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn claim_on_first_command_creates_the_chat_row() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let a = assemble(dir_a.path(), "dev-a");
    let b = assemble(dir_b.path(), "dev-b");
    let link = bridge(&a, &b).await;

    // No CreateChat: the first run command claims the chat under A's device id.
    queue_run(&a, "chat-claimed", "cmd-claim-1", "m-1");
    wait_for(
        || {
            b.workspace
                .chat("chat-claimed")
                .ok()
                .flatten()
                .is_some_and(|c| c.device_id == "dev-a" && c.cwd.as_deref() == Some("/tmp"))
        },
        "claimed chat row on B",
    )
    .await;

    drop(link);
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn projectless_claim_syncs_after_offline_creation_and_survives_viewer_restart() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let a = assemble(dir_a.path(), "dev-a");
    let b = assemble(dir_b.path(), "dev-b");
    let mut request = run_request("projectless while offline");
    request.cwd = "~".into();
    a.doc_host
        .queue_command(
            "projectless-offline",
            SessionCommandPayload::Run {
                request,
                message_id: "projectless-msg".into(),
            },
        )
        .unwrap();
    wait_for(
        || a.workspace.chat("projectless-offline").unwrap().is_some(),
        "offline claim",
    )
    .await;
    let link = bridge(&a, &b).await;
    wait_for(
        || b.workspace.chat("projectless-offline").unwrap().is_some(),
        "projectless sync",
    )
    .await;
    let row = b.workspace.chat("projectless-offline").unwrap().unwrap();
    assert_eq!(row.device_id, "dev-a");
    assert_eq!(row.space_id, None);
    // The claim gives the new chat its own scratch folder, not `~`.
    assert!(zeron_proto::projectless::is_scratch_cwd(
        row.cwd.as_deref().unwrap()
    ));
    assert!(a.workspace.read_spaces().unwrap().is_empty());
    assert!(b.workspace.read_spaces().unwrap().is_empty());
    b.shutdown().await;
    drop(b);
    let b = assemble(dir_b.path(), "dev-b");
    let row = b.workspace.chat("projectless-offline").unwrap().unwrap();
    assert_eq!(row.space_id, None);
    assert_eq!(row.device_id, "dev-a");
    assert_eq!(b.workspace.read_chats().unwrap().len(), 1);
    assert!(b.workspace.read_spaces().unwrap().is_empty());
    drop(link);
    a.shutdown().await;
    b.shutdown().await;
}

/// A first command whose cwd is a linked WORKTREE must attribute the chat to
/// the parent checkout's space — claiming at the worktree path minted a
/// phantom sidebar space named after the worktree folder.
#[tokio::test]
async fn claim_resolves_a_worktree_cwd_to_the_repo_root_space() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), "dev-a");
    let client = zeron_rpc::memory_client(core.rpc_service());

    // A checkout with a linked worktree — fs layout only; the claim path
    // reads `.git` without spawning git.
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path().join("proj");
    let wt = repo.path().join("clever-ember");
    std::fs::create_dir_all(root.join(".git/worktrees/clever-ember")).unwrap();
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(
        wt.join(".git"),
        format!(
            "gitdir: {}\n",
            root.join(".git/worktrees/clever-ember").display()
        ),
    )
    .unwrap();

    // The project's space already exists (the normal state — sessions are
    // created FROM a space).
    client
        .call(
            methods::MUTATE,
            serde_json::json!({
                "op": "createSpace", "spaceId": "space-proj", "deviceId": "dev-a",
                "path": root.to_string_lossy(),
            }),
        )
        .await
        .expect("create space");

    let request = RunRequest {
        cwd: wt.to_string_lossy().into_owned(),
        ..run_request("go do it")
    };
    queue_run_with(&core, "chat-wt", "cmd-wt-1", "m-1", request);
    wait_for(
        || {
            core.workspace
                .chat("chat-wt")
                .ok()
                .flatten()
                .is_some_and(|c| c.space_id.as_deref() == Some("space-proj"))
        },
        "worktree chat attributed to the project space",
    )
    .await;
    let spaces = core.workspace.read_spaces().unwrap_or_default();
    assert_eq!(
        spaces.len(),
        1,
        "no phantom space for the worktree: {spaces:?}"
    );
    core.shutdown().await;
}

/// The claimed row records the harness the run actually dispatched on (the
/// request carries the picked harness) — without it the sidebar renders no
/// harness glyph and later dispatches silently fall back to the default.
#[tokio::test]
async fn claimed_chat_row_records_the_run_harness() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), "dev-a");

    let request = RunRequest {
        harness: Some(HarnessId::Cursor),
        ..run_request("go do it")
    };
    queue_run_with(&core, "chat-glyph", "cmd-glyph-1", "m-1", request);
    wait_for(
        || {
            core.workspace
                .chat("chat-glyph")
                .ok()
                .flatten()
                .and_then(|c| c.config)
                .is_some_and(|c| c.harness == HarnessId::Cursor)
        },
        "claimed row carries the dispatched harness",
    )
    .await;
    core.shutdown().await;
}

#[tokio::test]
async fn non_host_engine_leaves_remote_chats_commands_alone() {
    let dir_a = tempfile::tempdir().unwrap();
    let a = assemble(dir_a.path(), "dev-a");

    // The workspace says dev-b hosts this chat (via its dev-b space); a run
    // command in A's local copy of the session doc must NOT execute on A
    // (is_host gating).
    a.workspace
        .create_space("space-remote", "dev-b", "/tmp/remote", None, false)
        .expect("create remote space row");
    a.workspace
        .create_chat("chat-remote", Some("space-remote"), None, None, None)
        .expect("create remote-hosted chat row");
    queue_run(&a, "chat-remote", "cmd-remote-1", "m-1");

    tokio::time::sleep(Duration::from_millis(400)).await;
    let handle = a.doc_host.open("chat-remote").expect("open chat");
    let commands = handle.doc().read_commands().expect("read commands");
    assert_eq!(commands.len(), 1);
    assert_eq!(
        commands[0].status,
        SessionCommandStatus::Pending,
        "command must stay pending"
    );
    let entries = handle.doc().read_entries().expect("read entries");
    assert!(
        entries.is_empty(),
        "non-host must not write entries: {entries:#?}"
    );
    assert!(a.sessions.session_status("chat-remote").is_none());

    a.shutdown().await;
}

#[tokio::test]
async fn chat_config_selects_the_run_harness() {
    let dir_a = tempfile::tempdir().unwrap();
    let a = assemble(dir_a.path(), "dev-a"); // default harness = Mock ("Hello")

    a.workspace
        .create_space("space-cfg", "dev-a", "/tmp/cfg", None, false)
        .expect("create space");
    a.workspace
        .create_chat(
            "chat-cfg",
            Some("space-cfg"),
            None,
            Some(ChatConfig {
                harness: HarnessId::Cursor,
                model: None,
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
                access: Default::default(),
                plan: false,
            }),
            None,
        )
        .expect("create configured chat");
    queue_run(&a, "chat-cfg", "cmd-cfg-1", "m-1");

    // The configured harness (Cursor, "From cursor") ran — not the default Mock.
    let handle = a.doc_host.open("chat-cfg").expect("open chat");
    wait_for(
        || {
            handle.doc().read_entries().unwrap_or_default().iter().any(|e| {
                e.parts.iter().any(
                    |p| matches!(p, zeron_doc::MessagePart::Text { text, .. } if text == "From cursor"),
                )
            })
        },
        "configured-harness output",
    )
    .await;

    a.shutdown().await;
}

/// Live-edge variant: the same convergence through a real workspace room. Requires
/// the TS edge (`wrangler dev` in `edge/` with AUTH_MODE=dev):
///
/// ```sh
/// ZERON_EDGE_WS=ws://127.0.0.1:8787 cargo test -p zeron-engine -- --ignored
/// ```
#[tokio::test]
#[ignore = "requires a live edge: set ZERON_EDGE_WS (e.g. ws://127.0.0.1:8787)"]
async fn two_engines_converge_through_a_real_workspace_room() {
    use zeron_engine::doc_host::EdgeConfig;

    let base = std::env::var("ZERON_EDGE_WS")
        .expect("set ZERON_EDGE_WS to the edge origin, e.g. ws://127.0.0.1:8787");
    let org = format!("org-{}", uuid::Uuid::new_v4().simple());

    let assemble_live = |dir: &std::path::Path, device_id: &str, user: &str| {
        std::fs::create_dir_all(dir).expect("create data dir");
        std::fs::write(dir.join("device-id"), device_id).expect("write device id");
        // Dev-mode bearer `user@org` carries the org claim the workspace route checks.
        let edge = Some(EdgeConfig::with_static_token(
            base.clone(),
            format!("{user}@{org}"),
        ));
        EngineCore::assemble_with_identity(dir, registry(), HarnessId::Mock, edge, &org, user)
            .expect("engine core assembles")
    };

    // Workspace docs are per-user (`ws3/{org}/{user}`): convergence is across
    // ONE user's devices — two engines, same user, different device ids.
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let a = assemble_live(dir_a.path(), "dev-live-a", "alice");
    let b = assemble_live(dir_b.path(), "dev-live-b", "alice");

    // Both device rows converge through the real room.
    for core in [&a, &b] {
        wait_for(
            || {
                let ids: Vec<String> = core
                    .workspace
                    .read_devices()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|d| d.id)
                    .collect();
                ids == ["dev-live-a", "dev-live-b"]
            },
            "both device rows through the edge",
        )
        .await;
    }

    // A rename from B lands on A.
    b.workspace
        .rename_device("dev-live-a", "renamed by b")
        .expect("rename");
    wait_for(
        || {
            a.workspace
                .read_devices()
                .unwrap_or_default()
                .iter()
                .any(|d| d.id == "dev-live-a" && d.name == "renamed by b")
        },
        "device rename through the edge",
    )
    .await;

    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn legacy_workspace_doc_migrates_instantly_on_first_boot() {
    use zeron_proto::{Chat, Device, Session, Space};

    let dir_a = tempfile::tempdir().unwrap();
    // Seed the identity-scoped store with a LEGACY Loro workspace snapshot —
    // what an updated engine finds on its first boot after the registry change.
    let org_dir = dir_a.path().join("orgs").join("dev-org").join("dev-user");
    {
        let store = zeron_sync::DocsStore::open(&org_dir).expect("open store");
        let legacy = zeron_doc::WorkspaceDoc::new();
        let now = chrono::Utc::now();
        legacy
            .upsert_device(&Device {
                id: "dev-a".into(),
                name: "old laptop".into(),
                platform: "linux".into(),
                last_seen_at: Some(now),
                created_at: Some(now),
                version: Some("0.1.17".into()),
                cursor_sdk_version: None,
                capabilities: Vec::new(),
            })
            .unwrap();
        legacy
            .upsert_space(&Space {
                id: "space-legacy".into(),
                device_id: "dev-a".into(),
                path: "/tmp/legacy".into(),
                name: Some("Legacy Space".into()),
                git_detected: true,
                git_checked_at: Some(now),
                checkout_id: Some("co-1".into()),
                repository_id: None,
                github_repo: None,
                icon: None,
                created_at: now,
            })
            .unwrap();
        legacy
            .upsert_chat(&Chat {
                id: "chat-legacy".into(),
                device_id: "dev-a".into(),
                title: Some("Migrated chat".into()),
                archived: false,
                cwd: Some("/tmp/legacy".into()),
                branch: Some("main".into()),
                checkout_id: None,
                source_context: None,
                config: None,
                last_message_preview: Some("old preview".into()),
                last_message_at: Some(now),
                created_at: now,
                harness_session_id: Some("hs-9".into()),
                room_gen: None,
                parent_chat_id: None,
                child_kind: None,
                harness_session_cwd: Some("/tmp/legacy".into()),
                harness_session_harness: None,
                space_id: Some("space-legacy".into()),
                last_seen_at: Some(now),
                sleep: None,
            })
            .unwrap();
        legacy
            .upsert_session(&Session {
                last_completed_turn: None,
                last_turn_outcome: None,
                terminal_activity: None,
                running_subagents: 0,
                background_tasks: Vec::new(),
                chat_id: "chat-legacy".into(),
                device_id: "dev-a".into(),
                status: SessionStatus::Idle,
                started_at: Some(now),
                updated_at: now,
                waiting: None,
                blocked_on_wait: false,
            })
            .unwrap();
        store
            .save_snapshot("workspace2", &legacy.export_snapshot().unwrap())
            .expect("save legacy snapshot");
    }

    // Boot: migration is instant — the full sidebar state is readable before
    // any server contact.
    let a = assemble(dir_a.path(), "dev-a");
    let chats = a.workspace.read_chats().expect("chats");
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0].title.as_deref(), Some("Migrated chat"));
    assert_eq!(chats[0].harness_session_id.as_deref(), Some("hs-9"));
    assert_eq!(chats[0].space_id.as_deref(), Some("space-legacy"));
    let spaces = a.workspace.read_spaces().expect("spaces");
    assert_eq!(spaces.len(), 1);
    assert!(spaces[0].git_detected);
    // The boot-time device upsert kept the LEGACY user-set name (LWW row
    // exists), not the hostname.
    let devices = a.workspace.read_devices().expect("devices");
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].name, "old laptop");

    // A second (fresh) device converges through the room from the migrated seed.
    let dir_b = tempfile::tempdir().unwrap();
    let b = assemble(dir_b.path(), "dev-b");
    let link = bridge(&a, &b).await;
    wait_for(
        || {
            b.workspace
                .chat("chat-legacy")
                .ok()
                .flatten()
                .is_some_and(|c| c.title.as_deref() == Some("Migrated chat"))
        },
        "migrated chat on B",
    )
    .await;

    // A live rename beats the migrated (historical-HLC) title everywhere.
    b.workspace
        .rename_chat("chat-legacy", "renamed live")
        .expect("rename");
    wait_for(
        || {
            a.workspace
                .chat("chat-legacy")
                .ok()
                .flatten()
                .is_some_and(|c| c.title.as_deref() == Some("renamed live"))
        },
        "live rename beats migration on A",
    )
    .await;

    drop(link);
    a.shutdown().await;
    b.shutdown().await;

    // The registry snapshot now exists; the legacy snapshot is kept for rollback.
    let store = zeron_sync::DocsStore::open(&org_dir).expect("reopen store");
    assert!(
        store
            .load_snapshot(zeron_doc::REGISTRY_DOC_ID)
            .expect("load registry snapshot")
            .is_some(),
        "registry snapshot persisted"
    );
    assert!(
        store
            .load_snapshot("workspace2")
            .expect("load legacy snapshot")
            .is_some(),
        "legacy snapshot retained for rollback"
    );
}

#[tokio::test]
async fn a_cloud_project_names_its_repository() {
    let dir = tempfile::tempdir().unwrap();
    let a = assemble(dir.path(), "dev-a");

    // Only the logical Cloud device takes a repository at create.
    assert!(
        a.workspace
            .create_cloud_space("space-x", "dev-a", "/home/user/app", None, "acme/app")
            .is_err()
    );
    a.workspace
        .create_cloud_space("space-c", "cloud-acct", "/home/user/app", None, "acme/app")
        .expect("create Cloud project");
    // The same repository on Cloud again is the same project.
    a.workspace
        .create_cloud_space(
            "space-d",
            "cloud-acct",
            "/home/user/app-2",
            None,
            "Acme/App",
        )
        .expect("idempotent");
    let spaces = a.workspace.read_spaces().expect("spaces");
    let cloud: Vec<_> = spaces
        .iter()
        .filter(|s| s.device_id == "cloud-acct")
        .collect();
    assert_eq!(cloud.len(), 1);
    assert_eq!(cloud[0].id, "space-c");
    assert_eq!(cloud[0].github_repo.as_deref(), Some("acme/app"));
    assert!(cloud[0].git_detected);
    assert_eq!(
        cloud[0].repository_id.as_deref(),
        Some("github.com/acme/app")
    );

    a.shutdown().await;
}

/// A Cloud project and a full clone of the same repository are one project:
/// the Cloud row takes the clone's commit identity, whether it was created
/// before the clone was known (healed) or after (stamped).
#[tokio::test]
async fn cloud_projects_group_with_a_full_clone_of_their_repository() {
    let dir = tempfile::tempdir().unwrap();
    let a = assemble(dir.path(), "dev-a");
    a.workspace
        .create_cloud_space(
            "cloud-early",
            "cloud-acct",
            "/home/user/app",
            None,
            "acme/app",
        )
        .expect("create Cloud project");
    a.workspace
        .create_space("local", "dev-a", "/src/app", None, true)
        .expect("create local project");
    a.workspace
        .set_space_git("local", true, None, Some("commit:root1"), Some("Acme/App"))
        .expect("stamp the clone");
    let repo_of = |id: &str| {
        a.workspace
            .read_spaces()
            .unwrap()
            .into_iter()
            .find(|s| s.id == id)
            .and_then(|s| s.repository_id)
    };

    // Healed: the clone's identity, never the other way round.
    assert_eq!(
        a.workspace
            .align_cloud_spaces("acme/app", "commit:root1")
            .unwrap(),
        1
    );
    assert_eq!(repo_of("cloud-early").as_deref(), Some("commit:root1"));
    assert_eq!(
        a.workspace
            .align_cloud_spaces("acme/app", "github.com/acme/app")
            .unwrap(),
        0
    );
    assert_eq!(
        a.workspace
            .align_cloud_spaces("acme/app", "commit:other")
            .unwrap(),
        0
    );
    assert_eq!(repo_of("cloud-early").as_deref(), Some("commit:root1"));

    // Stamped: a Cloud project created once the clone is known.
    a.workspace
        .create_cloud_space(
            "cloud-late",
            "cloud-two",
            "/home/user/app",
            None,
            "acme/app",
        )
        .expect("create on another Cloud device");
    assert_eq!(repo_of("cloud-late").as_deref(), Some("commit:root1"));

    a.shutdown().await;
}

fn git(cwd: &std::path::Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@test")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@test")
        .output()
        .expect("git spawns");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

/// What a project shows on `core`: its name, and its icon's emoji.
fn project_look(core: &EngineCore, id: &str) -> Option<(String, Option<String>)> {
    let space = core.workspace.read_spaces().ok()?.into_iter().find(|s| s.id == id)?;
    Some((space.display_name().to_owned(), space.icon.and_then(|icon| icon.emoji)))
}

#[tokio::test]
async fn a_repositorys_name_and_icon_are_the_same_on_every_device() {
    let (dir_a, dir_b, dir_c) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let a = assemble(dir_a.path(), "dev-a");
    let b = assemble(dir_b.path(), "dev-b");
    let link = bridge(&a, &b).await;

    // Real clones, stamped by each engine itself; and beside them, histories
    // with nothing safe to match (`local:`), which stay their own.
    let folders = tempfile::tempdir().unwrap();
    let folder = |name: &str| folders.path().join(name);
    std::fs::create_dir_all(folder("flint")).unwrap();
    git(&folder("flint"), &["init", "-q", "-b", "main"]);
    git(&folder("flint"), &["commit", "-q", "--allow-empty", "-m", "first"]);
    git(folders.path(), &["clone", "-q", "flint", "flint-work"]);
    git(folders.path(), &["clone", "-q", "flint", "flint-three"]);
    for name in ["scratch", "scratch-b/scratch"] {
        std::fs::create_dir_all(folder(name)).unwrap();
        git(&folder(name), &["init", "-q", "-b", "main"]);
    }

    let path = |name: &str| folder(name).to_str().unwrap().to_owned();
    a.workspace.create_space("copy-a", "dev-a", &path("flint"), None, true).unwrap();
    b.workspace.create_space("copy-b", "dev-b", &path("flint-work"), None, true).unwrap();
    a.workspace.create_space("scratch-a", "dev-a", &path("scratch"), None, true).unwrap();
    b.workspace.create_space("scratch-b", "dev-b", &path("scratch-b/scratch"), None, true).unwrap();
    let identity = |core: &EngineCore, id: &str| {
        let spaces = core.workspace.read_spaces().unwrap_or_default();
        spaces.into_iter().find(|s| s.id == id).and_then(|s| s.repository_id)
    };
    wait_for(
        || {
            identity(&a, "copy-a").is_some_and(|i| i.starts_with("commit:"))
                && identity(&a, "copy-b") == identity(&a, "copy-a")
                && identity(&b, "copy-a") == identity(&a, "copy-a")
                && identity(&a, "scratch-a").is_some_and(|i| i.starts_with("local:"))
                && identity(&a, "scratch-b").is_some_and(|i| i.starts_with("local:"))
        },
        "the engines to stamp their copies",
    )
    .await;

    // Renamed on A, over the RPC surface every app uses; icon set on B.
    let client_a = zeron_rpc::memory_client(a.rpc_service());
    let client_b = zeron_rpc::memory_client(b.rpc_service());
    client_a
        .call(methods::MUTATE, serde_json::json!({ "op": "renameSpace", "spaceId": "copy-a", "name": "Flint" }))
        .await
        .expect("rename");
    client_b
        .call(
            methods::MUTATE,
            serde_json::json!({ "op": "setSpaceIcon", "spaceId": "copy-b", "icon": { "emoji": "🚀" } }),
        )
        .await
        .expect("set icon");
    client_a
        .call(methods::MUTATE, serde_json::json!({ "op": "renameSpace", "spaceId": "scratch-a", "name": "Mine" }))
        .await
        .expect("rename local");

    let shared = Some(("Flint".to_owned(), Some("🚀".to_owned())));
    for core in [&a, &b] {
        wait_for(
            || project_look(core, "copy-a") == shared && project_look(core, "copy-b") == shared,
            "the same look on both copies",
        )
        .await;
    }
    wait_for(|| project_look(&b, "scratch-a").is_some_and(|l| l.0 == "Mine"), "the local rename").await;
    assert_eq!(project_look(&a, "scratch-b"), Some(("scratch".to_owned(), None)));

    // A third device, added later, inherits both once it knows what it holds.
    let c = assemble(dir_c.path(), "dev-c");
    c.workspace.connect_registry_url(&link.url());
    c.workspace.create_space("copy-c", "dev-c", &path("flint-three"), None, true).unwrap();
    wait_for(|| project_look(&c, "copy-c") == shared, "the look on the newcomer").await;
    wait_for(|| project_look(&a, "copy-c") == shared, "the newcomer on A").await;
    assert_eq!(project_look(&a, "copy-a"), shared, "its arrival changes nobody");

    a.shutdown().await;
    b.shutdown().await;
    c.shutdown().await;
}

/// A plugin's session-targeted notification is a wake event: the banner is
/// attention, so the sleeping chat comes back with it.
#[tokio::test]
async fn a_targeted_notification_wakes_a_sleeping_chat() {
    let dir = tempfile::tempdir().unwrap();
    let engine = assemble(dir.path(), "dev-a");
    let client = zeron_rpc::memory_client(engine.rpc_service());
    client
        .call(
            methods::MUTATE,
            serde_json::json!({ "op": "createChat", "chatId": "chat-1", "deviceId": "dev-a" }),
        )
        .await
        .expect("create chat");
    client
        .call(
            methods::MUTATE,
            serde_json::json!({
                "op": "setChatSleep",
                "chatId": "chat-1",
                "until": chrono::Utc::now().timestamp_millis() + 3_600_000,
            }),
        )
        .await
        .expect("put the chat to sleep");
    assert!(matches!(
        engine
            .workspace
            .chat("chat-1")
            .expect("read chat")
            .expect("chat row")
            .sleep_state(chrono::Utc::now()),
        SleepState::Asleep { .. }
    ));

    client
        .call(
            methods::POST_NOTIFICATION,
            serde_json::json!({
                "source": "github",
                "title": "CI is failing",
                "body": "tests failed",
                "session": "chat-1",
            }),
        )
        .await
        .expect("post a targeted notification");

    let chat = engine
        .workspace
        .chat("chat-1")
        .expect("read chat")
        .expect("chat row");
    assert!(matches!(
        chat.sleep_state(chrono::Utc::now()),
        SleepState::Woke { .. }
    ));
    assert!(chat.sleep.and_then(|sleep| sleep.woke_at).is_some());

    engine.shutdown().await;
}

/// Settings → Devices' Remove: another device, gone from the account on
/// every device, its chats kept. Never this device (its engine writes the row
/// back at boot), never one of Cloud's, never one online now (its engine is
/// running, maybe with live chats, which would drop out from under it).
#[tokio::test]
async fn remove_device_retires_an_away_device_everywhere_and_refuses_the_rest() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let a = assemble(dir_a.path(), "dev-a");
    let b = assemble(dir_b.path(), "dev-b");
    let device = |id: &str, platform: &str, capabilities: Vec<String>| zeron_proto::Device {
        id: id.into(),
        name: format!("{id} name"),
        platform: platform.into(),
        last_seen_at: None,
        created_at: None,
        version: None,
        cursor_sdk_version: None,
        capabilities,
    };
    // An old computer that hasn't opened Zeron in a long while, with a chat
    // of its own; and a Cloud session's machine.
    b.workspace.upsert_device_row(&device("dev-old", "linux", Vec::new()));
    b.workspace.upsert_device_row(&device(
        "sess-machine",
        "linux",
        vec![zeron_proto::CLOUD_SESSION_CAPABILITY.into()],
    ));
    let link = bridge(&a, &b).await;
    let client_b = zeron_rpc::memory_client(b.rpc_service());
    client_b
        .call(
            methods::MUTATE,
            serde_json::json!({ "op": "createChat", "chatId": "old-chat", "deviceId": "dev-old" }),
        )
        .await
        .expect("a chat hosted on the old computer");
    wait_for(
        || {
            let devices = a.workspace.read_devices().unwrap_or_default();
            devices.iter().any(|d| d.id == "dev-old") && a.workspace.chat("old-chat").ok().flatten().is_some()
        },
        "the old computer and its chat on A",
    )
    .await;

    let remove = |id: &str| {
        let client = &client_b;
        let params = serde_json::json!({ "op": "removeDevice", "deviceId": id });
        async move { client.call(methods::MUTATE, params).await.map_err(|e| e.to_string()) }
    };
    // This device, and Cloud's: refused, nothing written.
    assert!(remove("dev-b").await.unwrap_err().contains("this_device"));
    assert!(remove("sess-machine").await.unwrap_err().contains("cloud_device"));
    assert!(remove("cloud-acct").await.unwrap_err().contains("cloud_device"));
    // A, beating in the room now: online, refused.
    wait_for(
        || b.workspace.peer_liveness("dev-a") == zeron_rpc::PeerLiveness::Live,
        "A's presence on B",
    )
    .await;
    assert!(remove("dev-a").await.unwrap_err().contains("device_online"));
    let ids = |core: &EngineCore| -> Vec<String> {
        let mut ids: Vec<String> = core.workspace.read_devices().unwrap_or_default().into_iter().map(|d| d.id).collect();
        ids.sort();
        ids
    };
    assert!(ids(&b).contains(&"dev-a".to_string()));
    assert!(ids(&b).contains(&"dev-b".to_string()));
    assert!(ids(&b).contains(&"sess-machine".to_string()));

    // The old computer: gone on both, never dialed again, its chat kept.
    remove("dev-old").await.expect("remove the old computer");
    wait_for(|| !ids(&a).contains(&"dev-old".to_string()), "the old computer gone on A").await;
    assert!(!ids(&b).contains(&"dev-old".to_string()));
    for core in [&a, &b] {
        assert_eq!(core.workspace.peer_liveness("dev-old"), zeron_rpc::PeerLiveness::Dark);
        assert!(core.workspace.chat("old-chat").ok().flatten().is_some());
    }
    // Again: already gone, nothing to do.
    remove("dev-old").await.expect("removing it again is a no-op");

    drop(link);
    a.shutdown().await;
    b.shutdown().await;
}
