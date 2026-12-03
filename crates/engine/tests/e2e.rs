//! M2 end-to-end tests: doc-queued commands → host executor → harness stream →
//! journal + broadcast + folded doc entries, plus interrupt/recovery/idempotence
//! and the RPC surface over the in-memory transport.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use zeron_doc::{
    MessagePart, MessageRole, MessageStatus, SegmentWriter, SessionCommandEntry,
    SessionCommandPayload, SessionCommandStatus, SessionDoc, SessionMessageEntry, SubagentStatus,
};
use zeron_engine::{EngineCore, EngineRpc, HarnessRegistry, RunJournal};
use zeron_harness::mock::MockHarness;
use zeron_harness::{Harness, HarnessError, RunControls};
use zeron_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode, ToolCall,
};
use zeron_sync::DocsStore;

const CHAT: &str = "chat-e2e";
const VIEWER: &str = "viewer-device";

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

fn done(status: DoneStatus) -> AgentEvent {
    AgentEvent::Done {
        status,
        result: None,
        error: None,
        session_id: Some("hs-1".into()),
    }
}

fn mock_script() -> Vec<AgentEvent> {
    vec![
        AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: "/tmp".into(),
            session_id: "hs-1".into(),
            assistant_message_id: "a-1".into(),
        },
        AgentEvent::TextDelta { text: "Hel".into() },
        AgentEvent::TextDelta { text: "lo".into() },
        AgentEvent::ToolCall {
            id: "tool-1".into(),
            call: ToolCall::WriteFile {
                path: "/tmp/x".into(),
                content: Some("SECRET".into()),
            },
        },
        AgentEvent::ToolResult {
            id: "tool-1".into(),
            is_error: false,
            output: None,
            diff: None,
            preview_paths: Vec::new(),
            image_payloads: Vec::new(),
            exit_code: None,
        },
        done(DoneStatus::Completed),
    ]
}

/// Scripted harness with a per-event delay; optionally hangs after the script until its
/// interrupt token cancels, then ends with `Done{interrupted}`.
struct ScriptedHarness {
    script: Vec<AgentEvent>,
    step_delay: Duration,
    hang_until_interrupt: bool,
}

#[async_trait]
impl Harness for ScriptedHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Scripted"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        _request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
        let script = self.script.clone();
        let delay = self.step_delay;
        let hang = self.hang_until_interrupt;
        let token = controls.interrupt.clone();
        tokio::spawn(async move {
            for event in script {
                if tx.send(Ok(event)).await.is_err() {
                    return;
                }
                tokio::time::sleep(delay).await;
            }
            if hang {
                token.cancelled().await;
                let _ = tx.send(Ok(done(DoneStatus::Interrupted))).await;
            }
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

/// Two-run harness for interrupt isolation. Run B stays parked until the test
/// releases it, then records whether its own token was cancelled before it
/// completes. This makes a cross-chat cancellation observable even if B has
/// not yet had a chance to publish `Done` when A's interrupt returns.
struct InterruptIsolationHarness {
    release_b: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl Harness for InterruptIsolationHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Interrupt isolation"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(8);
        let release_b = self.release_b.clone();
        let token = controls.interrupt.clone();
        tokio::spawn(async move {
            if tx
                .send(Ok(AgentEvent::TextDelta {
                    text: format!("{} started", request.prompt),
                }))
                .await
                .is_err()
            {
                return;
            }

            if request.prompt == "run-b" {
                release_b.notified().await;
                if token.is_cancelled() {
                    let _ = tx.send(Ok(done(DoneStatus::Interrupted))).await;
                } else {
                    let _ = tx
                        .send(Ok(AgentEvent::TextDelta {
                            text: "; completed independently".into(),
                        }))
                        .await;
                    let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
                }
            } else {
                token.cancelled().await;
                let _ = tx.send(Ok(done(DoneStatus::Interrupted))).await;
            }
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

fn registry_with(harness: Arc<dyn Harness>) -> Arc<HarnessRegistry> {
    let registry = HarnessRegistry::new();
    registry.register(harness);
    Arc::new(registry)
}

fn assemble(dir: &std::path::Path, harness: Arc<dyn Harness>) -> EngineCore {
    EngineCore::assemble(dir, registry_with(harness), HarnessId::Mock, None)
        .expect("engine core assembles")
}

#[tokio::test]
async fn update_deferred_steering_preserves_the_active_turn_and_queued_prompt() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct HoldsTurn {
        events: std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<AgentEvent>>>,
        starts: AtomicUsize,
    }
    #[async_trait]
    impl Harness for HoldsTurn {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Step-boundary fixture"
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::StepBoundary
        }
        fn reasoning_levels(&self) -> &[ReasoningLevel] {
            &[]
        }
        async fn models(&self) -> Result<Vec<Model>, HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            request: RunRequest,
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            let events = self.events.lock().unwrap().take();
            if let Some(events) = events {
                Ok(
                    futures::stream::unfold((events, controls), |(mut rx, controls)| async move {
                        rx.recv().await.map(|event| (Ok(event), (rx, controls)))
                    })
                    .boxed(),
                )
            } else {
                MockHarness {
                    script: mock_script(),
                }
                .run(request, controls)
                .await
            }
        }
    }
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let harness = Arc::new(HoldsTurn {
        events: std::sync::Mutex::new(Some(rx)),
        starts: AtomicUsize::new(0),
    });
    let registry = registry_with(harness.clone());
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(dir.path(), registry.clone(), HarnessId::Mock, None).unwrap();
    let handle = core.doc_host.open(CHAT).unwrap();
    core.sessions
        .dispatch(
            CHAT,
            HarnessId::Mock,
            run_request("opening"),
            Some("opening".into()),
        )
        .await
        .unwrap();
    tx.send(mock_script()[0].clone()).unwrap();
    wait_for(
        || harness.starts.load(Ordering::SeqCst) == 1,
        "first turn starts",
    )
    .await;
    registry.begin_update(HarnessId::Mock);
    queue_as_viewer(
        handle.doc(),
        "deferred-steer",
        SessionCommandPayload::Steer { injected: None,
            prompt: "follow up".into(),
            message_id: Some("follow-up".into()),
        },
    );
    wait_for(
        || {
            matches!(
                command_status(&core, "deferred-steer"),
                Some((SessionCommandStatus::Applied, _))
            )
        },
        "steer retained",
    )
    .await;
    assert_eq!(harness.starts.load(Ordering::SeqCst), 1);
    assert!(core.sessions.turn_in_flight(CHAT));
    assert!(
        handle
            .doc()
            .read_queue()
            .unwrap()
            .iter()
            .any(|row| row.id == "follow-up")
    );
    assert!(
        !handle
            .doc()
            .read_entries()
            .unwrap()
            .iter()
            .any(|row| row.id == "follow-up")
    );
    // Explicit queued-row steering must also preserve the row and active turn.
    assert!(
        core.doc_host
            .steer_queued_now(CHAT, "follow-up")
            .await
            .is_err()
    );
    assert!(
        handle
            .doc()
            .read_queue()
            .unwrap()
            .iter()
            .any(|row| row.id == "follow-up")
    );
    tx.send(done(DoneStatus::Completed)).unwrap();
    let installing = tokio::time::timeout(
        Duration::from_secs(2),
        registry.update_lease(HarnessId::Mock),
    )
    .await
    .unwrap();
    assert_eq!(harness.starts.load(Ordering::SeqCst), 1);
    drop(installing);
    registry.end_update(HarnessId::Mock);
    wait_for(
        || harness.starts.load(Ordering::SeqCst) == 2,
        "queued prompt runs after update",
    )
    .await;
    assert!(handle.doc().read_queue().unwrap().is_empty());
    core.shutdown().await;
}

#[tokio::test]
async fn pending_update_does_not_block_dispatch_or_other_harnesses() {
    struct RecordingHarness(HarnessId, Arc<std::sync::Mutex<Vec<String>>>);
    #[async_trait]
    impl Harness for RecordingHarness {
        fn id(&self) -> HarnessId {
            self.0
        }
        fn display_name(&self) -> &str {
            "Recording"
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
            request: RunRequest,
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            assert!(controls.execution_lease.is_some());
            self.1.lock().unwrap().push(request.prompt.clone());
            MockHarness {
                script: mock_script(),
            }
            .run(request, controls)
            .await
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let started = Arc::new(std::sync::Mutex::new(Vec::new()));
    let registry = Arc::new(HarnessRegistry::new());
    for id in [HarnessId::ClaudeCode, HarnessId::Codex] {
        registry.register(Arc::new(RecordingHarness(id, started.clone())));
    }
    let core =
        EngineCore::assemble(dir.path(), registry.clone(), HarnessId::ClaudeCode, None).unwrap();
    let active_turn = registry.execution_lease(HarnessId::ClaudeCode).await;
    registry.begin_update(HarnessId::ClaudeCode);
    // These awaits model the shared queue watcher's serial dispatch calls.
    // Neither a waiting writer nor an active installation may block dispatch.
    tokio::time::timeout(
        Duration::from_secs(1),
        core.sessions.dispatch(
            "waiting",
            HarnessId::ClaudeCode,
            run_request("waiting"),
            None,
        ),
    )
    .await
    .expect("dispatch must not wait for the update")
    .unwrap();
    drop(active_turn);
    let installing = registry.update_lease(HarnessId::ClaudeCode).await;
    tokio::time::timeout(
        Duration::from_secs(1),
        core.sessions.dispatch(
            "cancelled",
            HarnessId::ClaudeCode,
            run_request("cancelled"),
            None,
        ),
    )
    .await
    .expect("dispatch must not wait for installation")
    .unwrap();
    core.sessions
        .dispatch("other", HarnessId::Codex, run_request("other"), None)
        .await
        .unwrap();
    wait_for(
        || started.lock().unwrap().contains(&"other".to_string()),
        "unrelated harness starts",
    )
    .await;
    tokio::time::timeout(Duration::from_secs(1), core.sessions.interrupt("cancelled"))
        .await
        .expect("a run waiting for an update remains interruptible")
        .unwrap();
    assert_eq!(*started.lock().unwrap(), ["other"]);
    drop(installing);
    registry.end_update(HarnessId::ClaudeCode);
    wait_for(
        || started.lock().unwrap().contains(&"waiting".to_string()),
        "deferred run starts after update",
    )
    .await;
    assert!(!started.lock().unwrap().contains(&"cancelled".to_string()));
    core.shutdown().await;
}

/// Queue a command into the chat doc the way a REMOTE viewer device would: an immutable
/// pending entry appended under the viewer's device id (ledger rule 1).
fn queue_as_viewer(doc: &SessionDoc, id: &str, payload: SessionCommandPayload) {
    let now = chrono::Utc::now().timestamp_millis();
    let based_on =
        doc.read_entries()
            .expect("read entries")
            .last()
            .map(|m| zeron_doc::CommandBasedOn {
                turn_id: Some(m.id.clone()),
                frontier: None,
            });
    doc.queue_command(&SessionCommandEntry {
        id: id.into(),
        payload,
        issued_by: VIEWER.into(),
        issued_at: now,
        based_on,
        expires_at: None,
        status: SessionCommandStatus::Pending,
        resolution: None,
    })
    .expect("queue command");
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
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

fn entries(core: &EngineCore) -> Vec<SessionMessageEntry> {
    entries_for(core, CHAT)
}

fn entries_for(core: &EngineCore, chat_id: &str) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(chat_id)
        .expect("open chat")
        .doc()
        .read_entries()
        .expect("read entries")
}

/// Tolerant read for hot-polling predicates: a snapshot taken between a
/// segment writer's `push_container` and its field writes deserializes with
/// fields missing — treat that instant as "not yet" instead of panicking.
fn entries_now(core: &EngineCore) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(CHAT)
        .ok()
        .and_then(|h| h.doc().read_entries().ok())
        .unwrap_or_default()
}

fn command_status(core: &EngineCore, id: &str) -> Option<(SessionCommandStatus, Option<String>)> {
    core.doc_host
        .open(CHAT)
        .expect("open chat")
        .doc()
        .read_commands()
        .expect("read commands")
        .into_iter()
        .find(|c| c.id == id)
        .map(|c| (c.status, c.resolution))
}

#[tokio::test]
async fn queued_run_command_executes_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(MockHarness {
            script: mock_script(),
        }),
    );
    let handle = core.doc_host.open(CHAT).unwrap();

    // Live event subscription (journal replay + broadcast) before anything runs.
    let (replayed, mut live) = core.sessions.subscribe(CHAT, 0).unwrap();
    assert!(replayed.is_empty());

    // A viewer device queues the run command into the doc.
    queue_as_viewer(
        handle.doc(),
        "cmd-run-1",
        SessionCommandPayload::Run { injected: None,
            request: run_request("do the thing"),
            message_id: "msg-user-1".into(),
        },
    );

    // The host executor picks it up, runs the harness, and the doc settles.
    wait_for(
        || {
            entries(&core).iter().any(|e| {
                e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete)
            })
        },
        "assistant entry to complete",
    )
    .await;

    let all = entries(&core);
    assert_eq!(all.len(), 2, "user + assistant entries, got {all:#?}");
    // User entry carries the command's client-minted message id.
    assert_eq!(all[0].id, "msg-user-1");
    assert_eq!(all[0].role, MessageRole::User);
    assert_eq!(
        all[0].parts,
        vec![MessagePart::Text {
            id: "t0".into(),
            text: "do the thing".into()
        }]
    );
    // Assistant entry: folded parts — merged text, then the resolved tool call with the
    // render-parts privacy policy applied (WriteFile content stripped).
    let assistant = &all[1];
    assert_eq!(assistant.status, Some(MessageStatus::Complete));
    assert_eq!(assistant.parts.len(), 2);
    match &assistant.parts[0] {
        MessagePart::Text { text, .. } => assert_eq!(text, "Hello"),
        other => panic!("unexpected first part {other:?}"),
    }
    match &assistant.parts[1] {
        MessagePart::Tool {
            call,
            resolved,
            is_error,
            ..
        } => {
            assert!(*resolved);
            assert!(!*is_error);
            assert_eq!(
                call,
                &ToolCall::WriteFile {
                    path: "/tmp/x".into(),
                    content: None
                }
            );
        }
        other => panic!("unexpected second part {other:?}"),
    }

    // Command outcome written by the host (sole outcome writer).
    assert_eq!(
        command_status(&core, "cmd-run-1"),
        Some((SessionCommandStatus::Applied, None))
    );

    // Journal replay: the full script in order, terminal Done last.
    let replay = core.sessions.subscribe(CHAT, 0).unwrap().0;
    assert_eq!(replay.len(), mock_script().len());
    assert!(matches!(
        replay.last().map(|j| &j.event),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
    let seqs: Vec<u64> = replay.iter().map(|j| j.seq).collect();
    assert_eq!(seqs, (1..=mock_script().len() as u64).collect::<Vec<_>>());

    // The live broadcast delivered the same events.
    let mut broadcast_count = 0usize;
    while let Ok(event) = live.try_recv() {
        assert!(event.seq >= 1);
        broadcast_count += 1;
    }
    assert_eq!(broadcast_count, mock_script().len());

    // Final session status: Idle.
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Idle)
    );
}

#[tokio::test]
async fn session_status_transitions_idle_working_idle() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(ScriptedHarness {
            script: mock_script(),
            step_delay: Duration::from_millis(40),
            hang_until_interrupt: false,
        }),
    );
    let mut watch = core.sessions.watch_sessions();
    assert!(watch.borrow().is_empty(), "no sessions before dispatch");

    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-status",
        SessionCommandPayload::Run { injected: None,
            request: run_request("go"),
            message_id: "m-1".into(),
        },
    );

    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let status = tokio::time::timeout_at(deadline, watch.changed())
            .await
            .expect("status change before timeout")
            .map(|_| watch.borrow().first().map(|s| s.status))
            .expect("watch alive");
        if let Some(status) = status {
            if seen.last() != Some(&status) {
                seen.push(status);
            }
            if status == SessionStatus::Idle {
                break;
            }
        }
    }
    assert_eq!(seen, vec![SessionStatus::Working, SessionStatus::Idle]);
}

#[tokio::test]
async fn interrupt_stamps_streaming_entry_aborted() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(ScriptedHarness {
            script: vec![AgentEvent::TextDelta {
                text: "partial output".into(),
            }],
            step_delay: Duration::from_millis(5),
            hang_until_interrupt: true,
        }),
    );
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-hang",
        SessionCommandPayload::Run { injected: None,
            request: run_request("hang"),
            message_id: "m-1".into(),
        },
    );

    // Wait until the streaming entry is visibly in the doc, then interrupt via a
    // viewer-queued durable command (based_on = the streaming entry = current turn).
    wait_for(
        || {
            entries(&core)
                .iter()
                .any(|e| e.status == Some(MessageStatus::Streaming))
        },
        "streaming entry",
    )
    .await;
    queue_as_viewer(
        handle.doc(),
        "cmd-int-1",
        SessionCommandPayload::Interrupt {},
    );

    wait_for(
        || {
            entries(&core)
                .iter()
                .any(|e| e.status == Some(MessageStatus::Aborted))
        },
        "aborted stamp",
    )
    .await;

    let all = entries(&core);
    let assistant = all
        .iter()
        .find(|e| e.role == MessageRole::Assistant)
        .unwrap();
    assert_eq!(assistant.status, Some(MessageStatus::Aborted));
    match &assistant.parts[0] {
        MessagePart::Text { text, .. } => assert_eq!(text, "partial output"),
        other => panic!("unexpected part {other:?}"),
    }
    assert_eq!(
        command_status(&core, "cmd-int-1"),
        Some((SessionCommandStatus::Applied, None))
    );
    // Journal closed with a Done — nothing left to recover.
    let journal = RunJournal::open(dir.path().join("orgs/dev-org/dev-user/journals")).unwrap();
    assert!(journal.stale_sessions().unwrap().is_empty());
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Idle)
    );
    assert_eq!(
        core.sessions
            .session_status(CHAT)
            .unwrap()
            .last_turn_outcome.map(|o| o.status),
        Some(DoneStatus::Interrupted)
    );
    wait_for(
        || {
            core.sessions
                .watch_sessions()
                .borrow()
                .iter()
                .any(|s| s.chat_id == CHAT && s.last_turn_outcome.is_some_and(|o| o.status == DoneStatus::Interrupted))
        },
        "interrupted activity projection",
    )
    .await;
    let tools = zeron_mcp::Tools::new(Arc::new(zeron_mcp::Zeron::with_client(
        zeron_rpc::memory_client(core.rpc_service()),
        zeron_mcp::Origin::default(),
    )));
    let waited = tools
        .call(
            "wait_for_turn",
            serde_json::json!({"chat":CHAT,"timeout_secs":1}),
        )
        .await
        .unwrap();
    assert_eq!(waited["turn"]["outcome"], "interrupted");
    assert_eq!(waited["turn"]["status"], "idle");
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn interrupt_is_scoped_to_the_target_chat() {
    const CHAT_A: &str = "chat-interrupt-a";
    const CHAT_B: &str = "chat-interrupt-b";

    let dir = tempfile::tempdir().unwrap();
    let release_b = Arc::new(tokio::sync::Notify::new());
    let core = assemble(
        dir.path(),
        Arc::new(InterruptIsolationHarness {
            release_b: release_b.clone(),
        }),
    );

    for (chat_id, command_id, message_id, prompt) in [
        (CHAT_A, "cmd-run-a", "message-a", "run-a"),
        (CHAT_B, "cmd-run-b", "message-b", "run-b"),
    ] {
        let handle = core.doc_host.open(chat_id).unwrap();
        queue_as_viewer(
            handle.doc(),
            command_id,
            SessionCommandPayload::Run { injected: None,
                request: run_request(prompt),
                message_id: message_id.into(),
            },
        );
    }

    wait_for(
        || {
            [CHAT_A, CHAT_B].into_iter().all(|chat_id| {
                core.sessions.session_status(chat_id).map(|s| s.status)
                    == Some(SessionStatus::Working)
                    && entries_for(&core, chat_id)
                        .iter()
                        .any(|entry| entry.status == Some(MessageStatus::Streaming))
            })
        },
        "both chats to be streaming",
    )
    .await;

    assert!(core.sessions.interrupt(CHAT_A).await.unwrap());
    assert_eq!(
        core.sessions.session_status(CHAT_A).map(|s| s.status),
        Some(SessionStatus::Idle)
    );
    assert!(
        entries_for(&core, CHAT_A)
            .iter()
            .any(|entry| entry.status == Some(MessageStatus::Aborted))
    );
    assert!(
        !core.sessions.interrupt(CHAT_A).await.unwrap(),
        "a settled chat must report that there is no live run to interrupt"
    );

    // B has not observed any completion signal yet. Release it through its
    // independent test control; it checks its own token before completing, so
    // a cancellation leaked from A cannot hide behind an early status read.
    assert_eq!(
        core.sessions.session_status(CHAT_B).map(|s| s.status),
        Some(SessionStatus::Working),
        "interrupting chat A must leave chat B running"
    );
    assert!(
        entries_for(&core, CHAT_B)
            .iter()
            .any(|entry| entry.status == Some(MessageStatus::Streaming))
    );
    release_b.notify_one();

    wait_for(
        || core.sessions.session_status(CHAT_B).map(|s| s.status) == Some(SessionStatus::Idle),
        "chat B to complete independently",
    )
    .await;

    let assistant_b = entries_for(&core, CHAT_B)
        .into_iter()
        .find(|entry| entry.role == MessageRole::Assistant)
        .expect("chat B assistant entry");
    assert_eq!(assistant_b.status, Some(MessageStatus::Complete));
    assert!(assistant_b.parts.iter().any(|part| {
        matches!(part, MessagePart::Text { text, .. } if text.contains("completed independently"))
    }));
}

#[tokio::test]
async fn steer_with_no_live_run_falls_back_to_new_turn() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(MockHarness {
            script: mock_script(),
        }),
    );
    let handle = core.doc_host.open(CHAT).unwrap();

    queue_as_viewer(
        handle.doc(),
        "cmd-run-1",
        SessionCommandPayload::Run { injected: None,
            request: run_request("first"),
            message_id: "m-1".into(),
        },
    );
    wait_for(
        || {
            matches!(
                command_status(&core, "cmd-run-1"),
                Some((SessionCommandStatus::Applied, _))
            )
        },
        "first run applied",
    )
    .await;
    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle),
        "first run settled",
    )
    .await;

    // No live run anymore (mock finishes instantly): a steer command must fall back to
    // dispatch-as-next-turn, per zeron's executor.
    queue_as_viewer(
        handle.doc(),
        "cmd-steer-1",
        SessionCommandPayload::Steer { injected: None,
            prompt: "also do this".into(),
            message_id: Some("m-2".into()),
        },
    );
    wait_for(
        || {
            matches!(
                command_status(&core, "cmd-steer-1"),
                Some((SessionCommandStatus::Applied, Some(_)))
            )
        },
        "steer fallback applied",
    )
    .await;
    let (status, resolution) = command_status(&core, "cmd-steer-1").unwrap();
    assert_eq!(status, SessionCommandStatus::Applied);
    assert_eq!(resolution.as_deref(), Some("queued as new turn"));

    wait_for(
        || {
            entries(&core)
                .iter()
                .filter(|e| {
                    e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete)
                })
                .count()
                == 2
        },
        "second assistant entry",
    )
    .await;
    // The steer prompt became a user entry with its client-minted id.
    assert!(
        entries(&core)
            .iter()
            .any(|e| e.id == "m-2" && e.role == MessageRole::User)
    );
}

/// A live turn with no steering mailbox. Hangs until interrupted, recording
/// whether that ever happened.
struct UnsteerableHarness {
    interrupted: Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait]
impl Harness for UnsteerableHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Unsteerable"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        _request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(8);
        let token = controls.interrupt.clone();
        let interrupted = self.interrupted.clone();
        tokio::spawn(async move {
            let _ = tx
                .send(Ok(AgentEvent::TextDelta {
                    text: "working".into(),
                }))
                .await;
            token.cancelled().await;
            interrupted.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = tx.send(Ok(done(DoneStatus::Interrupted))).await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

/// Steering must never kill the turn it steers (a mobile steer used to reach
/// an interrupting dispatch — a Codex app-server takes its subagents down
/// with it). A live turn with no mailbox holds the steer for the boundary.
#[tokio::test]
async fn steer_into_unsteerable_live_turn_holds_instead_of_interrupting() {
    let dir = tempfile::tempdir().unwrap();
    let interrupted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let core = assemble(
        dir.path(),
        Arc::new(UnsteerableHarness {
            interrupted: interrupted.clone(),
        }),
    );
    let handle = core.doc_host.open(CHAT).unwrap();

    queue_as_viewer(
        handle.doc(),
        "cmd-run-1",
        SessionCommandPayload::Run { injected: None,
            request: run_request("first"),
            message_id: "m-1".into(),
        },
    );
    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Working),
        "turn running",
    )
    .await;

    queue_as_viewer(
        handle.doc(),
        "cmd-steer-1",
        SessionCommandPayload::Steer { injected: None,
            prompt: "also do this".into(),
            message_id: Some("m-2".into()),
        },
    );
    wait_for(
        || {
            command_status(&core, "cmd-steer-1")
                .is_some_and(|(s, _)| s != SessionCommandStatus::Pending)
        },
        "steer resolved",
    )
    .await;
    let (status, resolution) = command_status(&core, "cmd-steer-1").unwrap();
    assert_eq!(status, SessionCommandStatus::Applied);
    assert_eq!(resolution.as_deref(), Some("held until the turn ends"));
    assert!(!interrupted.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Working)
    );
    let queue = handle.doc().read_queue().unwrap();
    assert!(queue.iter().any(|q| q.id == "m-2"), "held on the queue");
    assert!(
        !entries(&core).iter().any(|e| e.id == "m-2"),
        "not in the transcript until delivered"
    );
}

#[tokio::test]
async fn processed_commands_are_skipped_on_redelivery() {
    let dir = tempfile::tempdir().unwrap();

    // Simulate a crash AFTER mark-processed but BEFORE execute/outcome: the ledger has
    // the id, the doc still says pending.
    {
        let store = DocsStore::open(dir.path().join("orgs/dev-org/dev-user")).unwrap();
        assert!(store.mark_processed("cmd-crashed").unwrap());
    }

    let core = assemble(
        dir.path(),
        Arc::new(MockHarness {
            script: mock_script(),
        }),
    );
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-crashed",
        SessionCommandPayload::Run { injected: None,
            request: run_request("never again"),
            message_id: "m-x".into(),
        },
    );

    // Give the drain a moment: the command must not EXECUTE — no user entry,
    // no run. But it must not stay a forever-Pending ghost either (v0.2.12
    // swallowed-send: "Sending…" forever, retry a no-op): the dead-command
    // sweep terminalizes it as Rejected so the doc tells the truth and a
    // retry can mint a fresh attempt.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        entries(&core).is_empty(),
        "skipped command must not execute"
    );
    wait_for(
        || {
            matches!(
                command_status(&core, "cmd-crashed"),
                Some((SessionCommandStatus::Rejected, _))
            )
        },
        "crash-window command terminalized as Rejected",
    )
    .await;
    assert!(core.sessions.session_status(CHAT).is_none());

    // Direct ledger-evaluation check: re-evaluating a processed command = Skip.
    let store = DocsStore::open(dir.path().join("orgs/dev-org/dev-user")).unwrap();
    let commands = handle.doc().read_commands().unwrap();
    let entry = commands.iter().find(|c| c.id == "cmd-crashed").unwrap();
    let is_processed = |id: &str| store.is_processed(id).unwrap_or(false);
    let never_past = |_: &str| false;
    let verdict = zeron_doc::evaluate_command(
        entry,
        &zeron_doc::EvaluationContext {
            is_processed: &is_processed,
            now_ms: chrono::Utc::now().timestamp_millis(),
            entries: &commands,
            current_turn_id: None,
            turn_is_past: &never_past,
        },
    );
    assert_eq!(verdict, zeron_doc::CommandDisposition::Skip);
}

/// The v0.2.12 field report: a send whose command was consumed by the ledger
/// but never executed (crash between mark and resolve) was invisible to
/// every retry — the drain filters processed ids, so the session was dead
/// forever while new sessions worked. Retry must mint a FRESH attempt.
#[tokio::test]
async fn retry_reissues_a_swallowed_send() {
    let dir = tempfile::tempdir().unwrap();
    {
        let store = DocsStore::open(dir.path().join("orgs/dev-org/dev-user")).unwrap();
        assert!(store.mark_processed("cmd-dead").unwrap());
    }
    let core = assemble(
        dir.path(),
        Arc::new(MockHarness {
            script: mock_script(),
        }),
    );
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-dead",
        SessionCommandPayload::Run { injected: None,
            request: run_request("try again"),
            message_id: "m-retry".into(),
        },
    );
    // The sweep terminalizes the dead attempt without executing it…
    wait_for(
        || {
            matches!(
                command_status(&core, "cmd-dead"),
                Some((SessionCommandStatus::Rejected, _))
            )
        },
        "dead attempt rejected",
    )
    .await;
    assert!(entries(&core).is_empty(), "dead attempt must not execute");

    // …and the user's retry mints a fresh attempt that actually runs.
    core.doc_host.retry_delivery(CHAT).unwrap();
    wait_for(
        || {
            entries_now(&core)
                .iter()
                .any(|e| e.id == "m-retry" && e.role == MessageRole::User)
        },
        "re-issued send writes the user entry",
    )
    .await;
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete)
            })
        },
        "re-issued send runs to completion",
    )
    .await;
    let run_attempts = |cmds: &[SessionCommandEntry]| {
        cmds.iter()
            .filter(|c| {
                matches!(&c.payload,
                    SessionCommandPayload::Run { message_id, .. } if message_id == "m-retry")
            })
            .count()
    };
    assert_eq!(
        run_attempts(&handle.doc().read_commands().unwrap()),
        2,
        "original + exactly one re-issue"
    );
    // A delivered message must never re-issue: retry while healthy is a no-op.
    core.doc_host.retry_delivery(CHAT).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        run_attempts(&handle.doc().read_commands().unwrap()),
        2,
        "retry after delivery must not duplicate the send"
    );
}

#[tokio::test]
async fn recover_stale_journal_stamps_aborted_on_boot() {
    let dir = tempfile::tempdir().unwrap();
    let device_id = "dev-host-fixed";
    std::fs::create_dir_all(dir.path()).unwrap();
    std::fs::write(dir.path().join("device-id"), device_id).unwrap();

    // Craft the crash state: a journal without a terminal Done + a doc snapshot whose
    // assistant entry is still `streaming`.
    {
        let journal = RunJournal::open(dir.path().join("orgs/dev-org/dev-user/journals")).unwrap();
        journal
            .append(
                CHAT,
                &AgentEvent::TextDelta {
                    text: "doomed".into(),
                },
            )
            .unwrap();

        let doc = SessionDoc::init(CHAT).unwrap();
        doc.push_message(&SessionMessageEntry {
            id: "m-user".into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text {
                id: "t0".into(),
                text: "hi".into(),
            }],
            created_at: 1,
            device_id: device_id.into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
        let mut writer = SegmentWriter::begin(&doc, "m-assist", device_id, 2).unwrap();
        writer
            .sync(&[MessagePart::Text {
                id: "t0".into(),
                text: "doomed".into(),
            }])
            .unwrap();
        // No finish — the "process" dies here with the entry still streaming.
        let store = DocsStore::open(dir.path().join("orgs/dev-org/dev-user")).unwrap();
        store
            .save_snapshot(CHAT, &doc.export_snapshot().unwrap())
            .unwrap();
    }

    // Boot: EngineCore::assemble runs recover_stale.
    let core = assemble(
        dir.path(),
        Arc::new(MockHarness {
            script: mock_script(),
        }),
    );
    assert_eq!(core.device_id, device_id);

    let all = entries(&core);
    let assistant = all.iter().find(|e| e.id == "m-assist").unwrap();
    assert_eq!(assistant.status, Some(MessageStatus::Aborted));
    match &assistant.parts[0] {
        MessagePart::Text { text, .. } => assert_eq!(text, "doomed"),
        other => panic!("unexpected part {other:?}"),
    }

    // Journal closed with a synthetic Done{interrupted}; no longer stale.
    let journal = RunJournal::open(dir.path().join("orgs/dev-org/dev-user/journals")).unwrap();
    assert!(journal.stale_sessions().unwrap().is_empty());
    let (_, last) = journal.last_event(CHAT).unwrap().unwrap();
    assert!(matches!(
        last,
        AgentEvent::Done {
            status: DoneStatus::Interrupted,
            ..
        }
    ));
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Idle)
    );
}

fn spawn_chip(id: &str, status: SubagentStatus) -> MessagePart {
    MessagePart::Tool {
        id: id.into(),
        call: ToolCall::Unknown {
            name: "Agent: scout".into(),
            input: None,
        },
        output: None,
        diff: None,
        is_error: false,
        resolved: true,
        output_ref: None,
        output_bytes: None,
        diff_ref: None,
        diff_stats: None,
        subagent_ref: Some(format!("{CHAT}--sub--{id}")),
        subagent_status: Some(status),
        subagent_tail: None,
        preview_paths: Vec::new(),
        exit_code: None,
        output_truncated: false,
        output_lines: None,
        review: None,
        chats: Vec::new(),
        privacy_suppressed: false,
        execution_key: None,
    }
}

#[tokio::test]
async fn recover_stale_journal_settles_chips_in_completed_local_entries() {
    let dir = tempfile::tempdir().unwrap();
    let device_id = "dev-host-fixed";
    std::fs::write(dir.path().join("device-id"), device_id).unwrap();
    let journal = RunJournal::open(dir.path().join("orgs/dev-org/dev-user/journals")).unwrap();
    journal
        .append(
            CHAT,
            &AgentEvent::Subagent {
                parent_tool_use_id: "spawn-running".into(),
                event: Box::new(AgentEvent::TextDelta {
                    text: "working".into(),
                }),
            },
        )
        .unwrap();
    drop(journal);
    let doc = SessionDoc::init(CHAT).unwrap();
    for (id, device) in [("local", device_id), ("remote", "other-device")] {
        doc.push_message(&SessionMessageEntry {
            id: id.into(),
            role: MessageRole::Assistant,
            parts: vec![
                spawn_chip(&format!("{id}-running"), SubagentStatus::Running),
                spawn_chip(&format!("{id}-done"), SubagentStatus::Done),
            ],
            created_at: 1,
            device_id: device.into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
    }
    let store = DocsStore::open(dir.path().join("orgs/dev-org/dev-user")).unwrap();
    store
        .save_snapshot(CHAT, &doc.export_snapshot().unwrap())
        .unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(MockHarness {
            script: mock_script(),
        }),
    );
    let all = entries(&core);
    let statuses: Vec<_> = all
        .iter()
        .flat_map(|e| &e.parts)
        .filter_map(|p| match p {
            MessagePart::Tool {
                subagent_status, ..
            } => *subagent_status,
            _ => None,
        })
        .collect();
    assert_eq!(
        statuses,
        [
            SubagentStatus::Failed,
            SubagentStatus::Done,
            SubagentStatus::Running,
            SubagentStatus::Done
        ]
    );
    assert!(
        all.iter()
            .all(|e| e.status == Some(MessageStatus::Complete))
    );
    core.shutdown().await;
}

#[tokio::test]
async fn subagent_done_without_a_live_sink_updates_a_persisted_chip() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(MockHarness {
            script: vec![
                AgentEvent::Subagent {
                    parent_tool_use_id: "old-spawn".into(),
                    event: Box::new(done(DoneStatus::Completed)),
                },
                done(DoneStatus::Completed),
            ],
        }),
    );
    core.doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .push_message(&SessionMessageEntry {
            id: "old-assistant".into(),
            role: MessageRole::Assistant,
            parts: vec![spawn_chip("old-spawn", SubagentStatus::Running)],
            created_at: 1,
            device_id: core.device_id.clone(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
    core.sessions
        .dispatch(CHAT, HarnessId::Mock, run_request("resume"), None)
        .await
        .unwrap();
    wait_for(
        || {
            core.sessions
                .session_status(CHAT)
                .is_some_and(|s| s.status == SessionStatus::Idle)
        },
        "resumed turn completes",
    )
    .await;
    let all = entries(&core);
    let chip = all
        .iter()
        .flat_map(|e| &e.parts)
        .find(|p| matches!(p, MessagePart::Tool { id, .. } if id == "old-spawn"))
        .unwrap();
    assert!(
        matches!(
            chip,
            MessagePart::Tool {
                subagent_status: Some(SubagentStatus::Done),
                ..
            }
        ),
        "{chip:?}"
    );
    core.shutdown().await;
}

#[tokio::test]
async fn rpc_surface_over_in_memory_transport() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(MockHarness {
            script: mock_script(),
        }),
    );
    let client = zeron_rpc::memory_client(core.rpc_service());

    // ListHarnesses + ListModels.
    let harnesses = client
        .call(zeron_rpc::methods::LIST_HARNESSES, serde_json::Value::Null)
        .await
        .unwrap();
    assert_eq!(harnesses[0]["id"], "mock");
    let models = client
        .call(
            zeron_rpc::methods::LIST_MODELS,
            serde_json::json!({"harness": "mock"}),
        )
        .await
        .unwrap();
    assert_eq!(models[0]["id"], "mock-1");

    // WatchSessions + WatchDocMessages streams.
    let mut sessions_stream = client
        .subscribe(zeron_rpc::methods::WATCH_SESSIONS, serde_json::Value::Null)
        .await
        .unwrap();
    let first_sessions = tokio::time::timeout(Duration::from_secs(5), sessions_stream.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first_sessions, serde_json::json!([]));

    let mut messages_stream = client
        .subscribe(
            zeron_rpc::methods::WATCH_DOC_MESSAGES,
            serde_json::json!({"chatId": CHAT}),
        )
        .await
        .unwrap();
    let initial = tokio::time::timeout(Duration::from_secs(5), messages_stream.recv())
        .await
        .unwrap()
        .unwrap();
    // Delta protocol: the stream opens with a full reset frame.
    assert_eq!(
        initial,
        serde_json::json!({ "reset": [], "contextUsage": null, "replayBaseline": {"entries": {}} })
    );

    // QueueCommand (as this device's composer would over IPC).
    let command = serde_json::to_value(SessionCommandPayload::Run { injected: None,
        request: run_request("via rpc"),
        message_id: "m-rpc-1".into(),
    })
    .unwrap();
    let queued = client
        .call(
            zeron_rpc::methods::QUEUE_COMMAND,
            serde_json::json!({"chatId": CHAT, "command": command}),
        )
        .await
        .unwrap();
    assert!(queued["commandId"].is_string());

    // The doc-messages stream emits delta frames until the transcript settles:
    // user entry + completed assistant entry with the folded parts. Applying
    // each frame client-side mirrors what both viewports do.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut materialized: Vec<SessionMessageEntry> = vec![];
    let settled = loop {
        let item = tokio::time::timeout_at(deadline, messages_stream.recv())
            .await
            .expect("doc messages before timeout")
            .expect("stream alive");
        let frame: zeron_doc::TranscriptFrame = serde_json::from_value(item).unwrap();
        zeron_doc::apply_transcript_frame(&mut materialized, frame).unwrap();
        if materialized.len() == 2 && materialized[1].status == Some(MessageStatus::Complete) {
            break materialized;
        }
    };
    assert_eq!(settled[0].id, "m-rpc-1");
    assert_eq!(settled[0].role, MessageRole::User);
    match &settled[1].parts[0] {
        MessagePart::Text { text, .. } => assert_eq!(text, "Hello"),
        other => panic!("unexpected part {other:?}"),
    }

    // WatchSessions eventually reports the settled Idle session.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let item = tokio::time::timeout_at(deadline, sessions_stream.recv())
            .await
            .expect("session update before timeout")
            .expect("stream alive");
        let list: Vec<serde_json::Value> = serde_json::from_value(item).unwrap();
        if list.first().and_then(|s| s["status"].as_str()) == Some("idle") {
            break;
        }
    }
}

/// Harness that asks one question through RunControls and echoes the answer —
/// "picked none" when the question closed without one.
struct EchoAnswerHarness;
#[async_trait]
impl Harness for EchoAnswerHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Asking"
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
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
        tokio::spawn(async move {
            let answers = (controls.request_input)(vec![zeron_proto::UserInputQuestion {
                note: None,
                id: "q1".into(),
                header: "Pick".into(),
                question: "Which one?".into(),
                options: vec!["a".into(), "b".into()],
                prefill: None,
                multiline: false,
                multi_select: false,
            }])
            .await
            .unwrap_or_default();
            let picked = answers
                .first()
                .and_then(|a| a.labels.first().cloned())
                .unwrap_or_else(|| "none".into());
            let _ = tx
                .send(Ok(AgentEvent::TextDelta {
                    text: format!("picked {picked}"),
                }))
                .await;
            let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

/// The input part a settled transcript records for [`EchoAnswerHarness`]'s
/// question.
fn recorded_answers(core: &EngineCore) -> Option<Vec<zeron_proto::UserInputAnswer>> {
    entries(core).iter().find_map(|e| {
        e.parts.iter().find_map(|p| match p {
            MessagePart::Input {
                resolved: true,
                answers,
                ..
            } => answers.clone(),
            _ => None,
        })
    })
}

#[tokio::test]
async fn closing_a_question_unanswered_declines_and_records_it() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(EchoAnswerHarness));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-close",
        SessionCommandPayload::Run { injected: None,
            request: run_request("ask me"),
            message_id: "m-1".into(),
        },
    );
    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status)
                == Some(SessionStatus::AwaitingInput)
        },
        "awaiting input",
    )
    .await;
    let request_id = loop {
        let open = entries_now(&core).iter().find_map(|e| {
            e.parts.iter().find_map(|p| match p {
                MessagePart::Input {
                    request_id,
                    resolved: false,
                    ..
                } => Some(request_id.clone()),
                _ => None,
            })
        });
        if let Some(id) = open {
            break id;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    // Closing the panel sends no answers: the run unblocks with nothing
    // picked, and the chip records the question closed, not pending.
    queue_as_viewer(
        handle.doc(),
        "cmd-close",
        SessionCommandPayload::RespondInput {
            request_id,
            answers: vec![],
        },
    );
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.status == Some(MessageStatus::Complete)
                    && e.parts.iter().any(
                        |p| matches!(p, MessagePart::Text { text, .. } if text == "picked none"),
                    )
            })
        },
        "turn to continue without an answer",
    )
    .await;
    assert_eq!(
        command_status(&core, "cmd-close"),
        Some((SessionCommandStatus::Applied, None))
    );
    assert_eq!(recorded_answers(&core), Some(vec![]));
    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle),
        "session to settle idle",
    )
    .await;
}

/// A question whose run already died, closed without an answer: the chip
/// records it closed, and no turn starts just to say so.
#[tokio::test]
async fn closing_a_dead_runs_question_records_it_without_a_new_turn() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(MockHarness {
            script: mock_script(),
        }),
    );
    let handle = core.doc_host.open(CHAT).unwrap();
    // The orphan: a settled entry still holding an open question, with no
    // live resolver behind it.
    handle
        .doc()
        .push_message(&SessionMessageEntry {
            id: "old-assistant".into(),
            role: MessageRole::Assistant,
            parts: vec![MessagePart::Input {
                id: "req-dead".into(),
                request_id: "req-dead".into(),
                questions: vec![zeron_proto::UserInputQuestion {
                    note: None,
                    id: "q1".into(),
                    header: "Pick".into(),
                    question: "Which one?".into(),
                    options: vec!["a".into(), "b".into()],
                    prefill: None,
                    multiline: false,
                    multi_select: false,
                }],
                resolved: false,
                answers: None,
            }],
            created_at: 1,
            device_id: core.device_id.clone(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-close-dead",
        SessionCommandPayload::RespondInput {
            request_id: "req-dead".into(),
            answers: vec![],
        },
    );
    wait_for(
        || {
            command_status(&core, "cmd-close-dead")
                .is_some_and(|(status, _)| status != SessionCommandStatus::Pending)
        },
        "the close to apply",
    )
    .await;
    assert_eq!(
        command_status(&core, "cmd-close-dead"),
        Some((
            SessionCommandStatus::Applied,
            Some("closed unanswered".into())
        ))
    );
    assert_eq!(recorded_answers(&core), Some(vec![]));
    // Nothing was dispatched: no turn follows the old entry.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(entries(&core).len(), 1);
    core.shutdown().await;
}

#[tokio::test]
async fn respond_input_resolves_pending_question() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(EchoAnswerHarness));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-ask",
        SessionCommandPayload::Run { injected: None,
            request: run_request("ask me"),
            message_id: "m-1".into(),
        },
    );

    // The input request surfaces: status AwaitingInput + an unresolved input part.
    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status)
                == Some(SessionStatus::AwaitingInput)
        },
        "awaiting input",
    )
    .await;
    wait_for(
        || {
            entries(&core).iter().any(|e| {
                e.parts.iter().any(|p| {
                    matches!(
                        p,
                        MessagePart::Input {
                            resolved: false,
                            ..
                        }
                    )
                })
            })
        },
        "input part in doc",
    )
    .await;

    // A viewer answers through the durable command queue.
    let request_id = entries(&core)
        .iter()
        .find_map(|e| {
            e.parts.iter().find_map(|p| match p {
                MessagePart::Input { request_id, .. } => Some(request_id.clone()),
                _ => None,
            })
        })
        .unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-answer-1",
        SessionCommandPayload::RespondInput {
            request_id,
            answers: vec![zeron_proto::UserInputAnswer {
                question_id: "q1".into(),
                labels: vec!["b".into()],
            }],
        },
    );

    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.status == Some(MessageStatus::Complete)
                    && e.parts
                        .iter()
                        .any(|p| matches!(p, MessagePart::Text { text, .. } if text == "picked b"))
            })
        },
        "answered turn to complete",
    )
    .await;
    assert_eq!(
        command_status(&core, "cmd-answer-1"),
        Some((SessionCommandStatus::Applied, None))
    );
    // The input part is marked resolved and records what the run received.
    assert_eq!(
        recorded_answers(&core),
        Some(vec![zeron_proto::UserInputAnswer {
            question_id: "q1".into(),
            labels: vec!["b".into()],
        }])
    );
    // The run task writes the Complete entry BEFORE settling the status row —
    // wait for the transition instead of asserting the instant in between.
    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle),
        "session to settle idle",
    )
    .await;
}

/// Resilience: a RespondInput whose id matches no pending request is REJECTED
/// with a resolution (never silently dropped), the question stays live (the
/// panel persists), and a subsequent correct answer still resumes the run —
/// a wrong answer can never brick the session.
#[tokio::test(flavor = "multi_thread")]
async fn wrong_id_respond_is_rejected_and_correct_answer_still_resumes() {
    struct AskingHarness;
    #[async_trait]
    impl Harness for AskingHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Asking"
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
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
            tokio::spawn(async move {
                let answers = (controls.request_input)(vec![zeron_proto::UserInputQuestion {
                    note: None,
                    id: "q1".into(),
                    header: "Pick".into(),
                    question: "Which one?".into(),
                    options: vec!["a".into(), "b".into()],
                    prefill: None,
                    multiline: false,
                    multi_select: false,
                }])
                .await
                .unwrap_or_default();
                let picked = answers
                    .first()
                    .and_then(|a| a.labels.first().cloned())
                    .unwrap_or_else(|| "none".into());
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: format!("picked {picked}"),
                    }))
                    .await;
                let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            })
            .boxed())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(AskingHarness));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-wrong",
        SessionCommandPayload::Run { injected: None,
            request: run_request("ask me"),
            message_id: "m-1".into(),
        },
    );
    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status)
                == Some(SessionStatus::AwaitingInput)
        },
        "awaiting input",
    )
    .await;
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.parts.iter().any(|p| {
                    matches!(
                        p,
                        MessagePart::Input {
                            resolved: false,
                            ..
                        }
                    )
                })
            })
        },
        "input part in doc",
    )
    .await;

    // A wrong-id answer: rejected with a resolution, question still live.
    queue_as_viewer(
        handle.doc(),
        "cmd-answer-bogus",
        SessionCommandPayload::RespondInput {
            request_id: "bogus-id".into(),
            answers: vec![zeron_proto::UserInputAnswer {
                question_id: "q1".into(),
                labels: vec!["a".into()],
            }],
        },
    );
    wait_for(
        || {
            command_status(&core, "cmd-answer-bogus")
                .is_some_and(|(s, _)| s != SessionCommandStatus::Pending)
        },
        "bogus answer processed",
    )
    .await;
    assert_eq!(
        command_status(&core, "cmd-answer-bogus"),
        Some((
            SessionCommandStatus::Rejected,
            Some("no pending input request".into())
        ))
    );
    // The run is still waiting and the part is still unresolved — the
    // QuestionPanel keeps presenting the real request.
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::AwaitingInput)
    );
    let request_id = entries(&core)
        .iter()
        .find_map(|e| {
            e.parts.iter().find_map(|p| match p {
                MessagePart::Input {
                    request_id,
                    resolved: false,
                    ..
                } => Some(request_id.clone()),
                _ => None,
            })
        })
        .expect("question still live after rejected answer");

    // The correct answer still resumes and completes the run.
    queue_as_viewer(
        handle.doc(),
        "cmd-answer-right",
        SessionCommandPayload::RespondInput {
            request_id,
            answers: vec![zeron_proto::UserInputAnswer {
                question_id: "q1".into(),
                labels: vec!["b".into()],
            }],
        },
    );
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.status == Some(MessageStatus::Complete)
                    && e.parts
                        .iter()
                        .any(|p| matches!(p, MessagePart::Text { text, .. } if text == "picked b"))
            })
        },
        "answered turn to complete",
    )
    .await;
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Idle)
    );
}

/// Resilience: interrupting a run that is BLOCKED on a question unparks the
/// harness immediately (the pending resolver is failed with empty answers),
/// the entry settles `aborted`, the chip flips terminal (never dangles
/// unresolved), and the next run works — a blocked question can never brick
/// the session.
#[tokio::test(flavor = "multi_thread")]
async fn interrupt_unblocks_a_run_awaiting_input() {
    struct BlockingHarness;
    #[async_trait]
    impl Harness for BlockingHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Blocking"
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
            request: RunRequest,
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
            if request.prompt == "second run" {
                // The post-interrupt turn: completes immediately.
                tokio::spawn(async move {
                    let _ = tx
                        .send(Ok(AgentEvent::TextDelta {
                            text: "second done".into(),
                        }))
                        .await;
                    let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
                });
            } else {
                let interrupt = controls.interrupt.clone();
                tokio::spawn(async move {
                    // Blocks on the question; an interrupt fails the resolver
                    // (empty answers) and cancels the token — like a real CLI
                    // being torn down, the stream then ends WITHOUT a Done.
                    let _ = (controls.request_input)(vec![zeron_proto::UserInputQuestion {
                        note: None,
                        id: "q1".into(),
                        header: "Pick".into(),
                        question: "Which one?".into(),
                        options: vec!["a".into(), "b".into()],
                        prefill: None,
                        multiline: false,
                        multi_select: false,
                    }])
                    .await;
                    interrupt.cancelled().await;
                    drop(tx);
                });
            }
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            })
            .boxed())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(BlockingHarness));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-block",
        SessionCommandPayload::Run { injected: None,
            request: run_request("ask and block"),
            message_id: "m-1".into(),
        },
    );
    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status)
                == Some(SessionStatus::AwaitingInput)
        },
        "awaiting input",
    )
    .await;
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.parts.iter().any(|p| {
                    matches!(
                        p,
                        MessagePart::Input {
                            resolved: false,
                            ..
                        }
                    )
                })
            })
        },
        "input part in doc",
    )
    .await;

    // Interrupt while blocked: settles promptly (well under the 3s grace —
    // the unparked resolver lets the harness wind down on its own).
    let start = std::time::Instant::now();
    core.sessions.interrupt(CHAT).await.unwrap();
    assert!(
        start.elapsed() < std::time::Duration::from_secs(3),
        "interrupt settled via the unparked resolver, not the grace timeout"
    );
    wait_for(
        || {
            entries_now(&core)
                .iter()
                .any(|e| e.status == Some(MessageStatus::Aborted))
        },
        "entry stamped aborted",
    )
    .await;
    // The chip is terminal — no dangling unresolved question survives the run.
    assert!(entries(&core).iter().all(|e| {
        e.parts.iter().all(|p| {
            !matches!(
                p,
                MessagePart::Input {
                    resolved: false,
                    ..
                }
            )
        })
    }));

    // And the session is usable: the next run completes.
    queue_as_viewer(
        handle.doc(),
        "cmd-run-second",
        SessionCommandPayload::Run { injected: None,
            request: run_request("second run"),
            message_id: "m-2".into(),
        },
    );
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.status == Some(MessageStatus::Complete)
                    && e.parts.iter().any(
                        |p| matches!(p, MessagePart::Text { text, .. } if text == "second done"),
                    )
            })
        },
        "second run to complete",
    )
    .await;
}

/// Regression (the "nothing happened after I answered" bug): a harness that
/// emits its OWN `InputRequested` (keyed by its internal id — Claude's
/// control-request id) *and* asks through `RunControls::request_input` used to
/// fold TWO input parts into the doc. The UI answers the LAST unresolved part;
/// the harness-emitted twin's id was unknown to `respond_input`'s pending map,
/// so the RespondInput doc command was rejected and the run never resumed.
/// The engine now drops harness-emitted `InputRequested` events (the input
/// bridge is the sole authority), so exactly one — answerable — part folds.
#[tokio::test(flavor = "multi_thread")]
async fn harness_emitted_input_twin_is_dropped_and_answer_resumes() {
    struct DoubleEmitHarness;
    #[async_trait]
    impl Harness for DoubleEmitHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "DoubleEmit"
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
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
            tokio::spawn(async move {
                let question = zeron_proto::UserInputQuestion {
                    note: None,
                    id: "q1".into(),
                    header: "Pick".into(),
                    question: "Which one?".into(),
                    options: vec!["a".into(), "b".into()],
                    prefill: None,
                    multiline: false,
                    multi_select: false,
                };
                // The pre-fix Claude/Codex shape: surface the question under
                // the harness's own id BEFORE asking through the bridge.
                let _ = tx
                    .send(Ok(AgentEvent::InputRequested {
                        request_id: "claude-ctrl-1".into(),
                        questions: vec![question.clone()],
                    }))
                    .await;
                let answers = (controls.request_input)(vec![question])
                    .await
                    .unwrap_or_default();
                let picked = answers
                    .first()
                    .and_then(|a| a.labels.first().cloned())
                    .unwrap_or_else(|| "none".into());
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: format!("picked {picked}"),
                    }))
                    .await;
                let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            })
            .boxed())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(DoubleEmitHarness));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-twin",
        SessionCommandPayload::Run { injected: None,
            request: run_request("ask me twice"),
            message_id: "m-1".into(),
        },
    );

    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status)
                == Some(SessionStatus::AwaitingInput)
        },
        "awaiting input",
    )
    .await;
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.parts.iter().any(|p| {
                    matches!(
                        p,
                        MessagePart::Input {
                            resolved: false,
                            ..
                        }
                    )
                })
            })
        },
        "input part in doc",
    )
    .await;

    // Exactly ONE input part folded, and not under the harness's own id.
    let input_ids: Vec<String> = entries(&core)
        .iter()
        .flat_map(|e| {
            e.parts.iter().filter_map(|p| match p {
                MessagePart::Input { request_id, .. } => Some(request_id.clone()),
                _ => None,
            })
        })
        .collect();
    assert_eq!(input_ids.len(), 1, "one chip, not a twin: {input_ids:?}");
    assert_ne!(input_ids[0], "claude-ctrl-1");

    // Answer the LAST unresolved part — exactly what the QuestionPanel does.
    let request_id = entries(&core)
        .iter()
        .rev()
        .find_map(|e| {
            e.parts.iter().rev().find_map(|p| match p {
                MessagePart::Input {
                    request_id,
                    resolved: false,
                    ..
                } => Some(request_id.clone()),
                _ => None,
            })
        })
        .unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-answer-twin",
        SessionCommandPayload::RespondInput {
            request_id,
            answers: vec![zeron_proto::UserInputAnswer {
                question_id: "q1".into(),
                labels: vec!["a".into()],
            }],
        },
    );

    // The run resumes and completes; the chip flips to resolved.
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.status == Some(MessageStatus::Complete)
                    && e.parts
                        .iter()
                        .any(|p| matches!(p, MessagePart::Text { text, .. } if text == "picked a"))
            })
        },
        "answered turn to complete",
    )
    .await;
    assert_eq!(
        command_status(&core, "cmd-answer-twin"),
        Some((SessionCommandStatus::Applied, None))
    );
    assert!(entries(&core).iter().any(|e| {
        e.parts
            .iter()
            .any(|p| matches!(p, MessagePart::Input { resolved: true, .. }))
    }));
    // The run task writes the Complete entry BEFORE settling the status row —
    // wait for the transition instead of asserting the instant in between.
    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle),
        "session to settle idle",
    )
    .await;
}

// ---------------------------------------------------------------------------
// Attachments (round 17): chunked upload → durable path → Run carrying both
// the prompt-embedded refs (the persisted transport) and the staged paths.
// ---------------------------------------------------------------------------

/// Delegates to a scripted mock but records every RunRequest the engine hands
/// over (the chat run AND the auto-title run share the harness) — proves
/// `attachments` survives doc-queue → executor → harness.
struct CapturingHarness {
    script: Vec<AgentEvent>,
    seen: Arc<std::sync::Mutex<Vec<RunRequest>>>,
}

#[async_trait]
impl Harness for CapturingHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Capturing"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.seen.lock().unwrap().push(request.clone());
        MockHarness {
            script: self.script.clone(),
        }
        .run(request, controls)
        .await
    }
}

#[tokio::test]
async fn attachment_upload_then_run_threads_refs_and_paths() {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    let dir = tempfile::tempdir().unwrap();
    let seen: Arc<std::sync::Mutex<Vec<RunRequest>>> = Default::default();
    let core = assemble(
        dir.path(),
        Arc::new(CapturingHarness {
            script: mock_script(),
            seen: seen.clone(),
        }),
    );
    let client = zeron_rpc::memory_client(core.rpc_service());

    // Chunked upload exactly as the composer sends it: base64 split across
    // positional UploadChunk slots, then UploadCommit → the durable path.
    let payload: Vec<u8> = (0..=255u8).cycle().take(9_001).collect();
    let encoded = b64.encode(&payload);
    let (first, second) = encoded.split_at(encoded.len() / 2);
    for (seq, data) in [(0, first), (1, second)] {
        client
            .call(
                zeron_rpc::methods::UPLOAD_CHUNK,
                serde_json::json!({ "uploadId": "e2e-att", "seq": seq, "data": data }),
            )
            .await
            .expect("UploadChunk");
    }
    let committed = client
        .call(
            zeron_rpc::methods::UPLOAD_COMMIT,
            serde_json::json!({ "uploadId": "e2e-att", "fileName": "red.png" }),
        )
        .await
        .expect("UploadCommit");
    let path = committed["path"].as_str().expect("path").to_string();
    assert_eq!(
        std::fs::read(&path).expect("durable upload file"),
        payload,
        "committed file holds the exact reassembled bytes"
    );

    // Run with the zeron `withAttachments` transport: refs embedded in the
    // prompt text (this is what persists), paths on the additive field.
    let prompt = format!(
        "what color is this?\n\nAttached images (local files — open them to view):\n- {path}"
    );
    let mut request = run_request(&prompt);
    request.attachments = vec![path.clone()];
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-att-1",
        SessionCommandPayload::Run { injected: None,
            request,
            message_id: "msg-att-1".into(),
        },
    );
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete)
            })
        },
        "assistant entry to complete",
    )
    .await;

    // Doc user entry: the message text carries the refs verbatim (render-back
    // parses them into thumbnails).
    let all = entries(&core);
    assert_eq!(all[0].id, "msg-att-1");
    assert_eq!(all[0].role, MessageRole::User);
    match &all[0].parts[0] {
        MessagePart::Text { text, .. } => {
            assert!(text.contains("Attached images (local files"));
            assert!(text.contains(&path));
        }
        other => panic!("unexpected user part {other:?}"),
    }

    // The harness saw the staged paths on the request itself (the chat run —
    // NOT the auto-title run, which fires at dispatch now, embeds the user
    // prompt in its wrapper, and legitimately carries no attachments).
    let requests = seen.lock().unwrap().clone();
    let chat_run = requests
        .iter()
        .find(|r| r.prompt.contains("what color is this?") && !r.prompt.contains("word title"))
        .expect("chat run reached the harness");
    assert_eq!(chat_run.attachments, vec![path.clone()]);
    assert!(chat_run.prompt.contains(&path));

    // Read-back over the same RPC surface the transcript uses.
    let chunk = client
        .call(
            zeron_rpc::methods::READ_ATTACHMENT_CHUNK,
            serde_json::json!({ "path": path, "offset": 0 }),
        )
        .await
        .expect("ReadAttachmentChunk");
    assert_eq!(chunk["mimeType"], "image/png");
    assert_eq!(chunk["name"], "e2e-att-red.png");
}

/// Real-CLI proof of the image pipeline: upload a tiny solid-red PNG through
/// the chunked RPC path, run claude (haiku) with the staged path on
/// `attachments` + the refs in the prompt, and check the reply names the
/// color — it can only know it by SEEING the inline image block (the sandbox
/// prompt forbids opening the file). Ignored by default: needs an installed,
/// authenticated `claude` CLI and spends real tokens.
/// Run with: `cargo test -p zeron-engine --test e2e -- --ignored`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires installed+authenticated claude CLI; spends tokens"]
async fn real_claude_sees_uploaded_image_inline() {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("data");
    let cwd = tmp.path().join("project");
    std::fs::create_dir_all(&cwd).unwrap();

    let core = EngineCore::assemble(
        &dir,
        Arc::new(zeron_engine::default_registry()),
        HarnessId::ClaudeCode,
        None,
    )
    .expect("engine core assembles");
    // Pre-title the chat so the auto-titler doesn't spend a second model call.
    core.workspace
        .create_chat(CHAT, None, Some(&core.device_id), None, Some("/tmp".into()))
        .expect("create chat row");
    core.workspace
        .rename_chat(CHAT, "Pre-titled")
        .expect("rename chat");

    // 8×8 solid-red PNG, uploaded exactly as the composer does.
    const RED_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEklEQVR4nGP4z8CAB+GTG2wAAJP0GeGuMDBnAAAAAElFTkSuQmCC";
    let client = zeron_rpc::memory_client(core.rpc_service());
    client
        .call(
            zeron_rpc::methods::UPLOAD_CHUNK,
            serde_json::json!({ "uploadId": "real-img", "seq": 0, "data": RED_PNG_B64 }),
        )
        .await
        .expect("UploadChunk");
    let committed = client
        .call(
            zeron_rpc::methods::UPLOAD_COMMIT,
            serde_json::json!({ "uploadId": "real-img", "fileName": "swatch.png" }),
        )
        .await
        .expect("UploadCommit");
    let path = committed["path"].as_str().expect("path").to_string();
    assert_eq!(
        std::fs::read(&path).expect("committed file"),
        b64.decode(RED_PNG_B64).unwrap()
    );

    let prompt = format!(
        "Without running any tools or opening any files, answer from the attached image alone: \
         what solid color is this image? Reply with exactly one lowercase word.\n\n\
         Attached images (local files — open them to view):\n- {path}"
    );
    let request = RunRequest {
        mcp: None,
        prompt,
        harness: None,
        model: Some("haiku".into()),
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd.to_string_lossy().to_string(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: false,
        access: Default::default(),
        plan: false,
        code_mode: false,
        zeron_mcp_only: false,
        attachments: vec![path],
        resume: None,
        worktree: None,
        env: Default::default(),
        extra_mcp: Vec::new(),
        system_instructions: None,
        disable_native_subagents: false,
    };
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run { injected: None,
                request,
                message_id: "msg-img-1".into(),
            },
        )
        .expect("queue real image run");
    wait_for_within_secs(
        || {
            entries_now(&core).iter().any(|e| {
                e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete)
            })
        },
        "real claude image turn",
        120,
    )
    .await;

    let reply: String = entries(&core)
        .iter()
        .filter(|e| e.role == MessageRole::Assistant)
        .flat_map(|e| e.parts.iter())
        .filter_map(|p| match p {
            MessagePart::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    assert!(
        reply.contains("red"),
        "claude should name the image's color; got: {reply:?}"
    );
    core.shutdown().await;
}

async fn wait_for_within_secs<F>(mut predicate: F, what: &str, secs: u64)
where
    F: FnMut() -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    while !predicate() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

// ---------------------------------------------------------------------------
// Liveness heartbeats: empty reasoning deltas keep the session fresh but
// never reach the journal (redacted thinking + tool-input-generation noise).
// ---------------------------------------------------------------------------

#[tokio::test]
async fn empty_reasoning_deltas_are_heartbeats_not_journal_noise() {
    let mut script = vec![AgentEvent::SessionStarted {
        harness: HarnessId::Mock,
        model: "mock-1".into(),
        tools: vec![],
        cwd: "/tmp".into(),
        session_id: "hs-hb".into(),
        assistant_message_id: "a-hb".into(),
    }];
    // A long "silent" stretch: redacted thinking / input_json_delta windows
    // stream as empty reasoning deltas.
    for _ in 0..40 {
        script.push(AgentEvent::ReasoningDelta {
            text: String::new(),
        });
    }
    script.push(AgentEvent::ReasoningDelta {
        text: "planning".into(),
    });
    script.push(AgentEvent::TextDelta {
        text: "done".into(),
    });
    script.push(AgentEvent::Done {
        status: DoneStatus::Completed,
        result: Some("done".into()),
        error: None,
        session_id: None,
    });
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(MockHarness { script }));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-hb-1",
        SessionCommandPayload::Run { injected: None,
            request: run_request("hb"),
            message_id: "msg-hb-1".into(),
        },
    );
    wait_for(
        || {
            entries(&core).iter().any(|e| {
                e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete)
            })
        },
        "run completes",
    )
    .await;
    // Journal replay: the 40 empties were filtered; real content survived.
    let replay = core.sessions.subscribe(CHAT, 0).unwrap().0;
    let empties = replay
        .iter()
        .filter(|j| matches!(&j.event, AgentEvent::ReasoningDelta { text } if text.is_empty()))
        .count();
    let nonempty = replay
        .iter()
        .filter(|j| matches!(&j.event, AgentEvent::ReasoningDelta { text } if !text.is_empty()))
        .count();
    assert_eq!(empties, 0, "empty reasoning deltas never reach the journal");
    assert_eq!(nonempty, 1, "real reasoning text is preserved");
    assert!(
        replay
            .iter()
            .any(|j| matches!(&j.event, AgentEvent::TextDelta { text } if text == "done")),
        "text deltas unaffected"
    );
}

#[tokio::test]
async fn parked_session_ignores_trailing_frames_and_stays_idle() {
    // ACP children keep forwarding session/update frames after a turn's Done
    // (late tool_call_updates, flushed text). A parked session must treat
    // them as inert: no Working re-arm (the eternally-running-session bug),
    // no phantom assistant entry.
    let mut script = mock_script();
    script.push(AgentEvent::ToolCall {
        id: "tool-1".into(),
        call: ToolCall::Exec {
            command: "echo late-echo".into(),
        },
    });
    script.push(AgentEvent::TextDelta {
        text: "trailing flush".into(),
    });
    // Retiring the parked runtime does not cancel the already completed turn.
    script.push(done(DoneStatus::Interrupted));
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(MockHarness { script }));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-parked",
        SessionCommandPayload::Run { injected: None,
            request: run_request("go"),
            message_id: "m-parked".into(),
        },
    );

    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle),
        "session to complete",
    )
    .await;
    // The trailing frames land right after the park; hold the assertion open
    // past the 120ms flush window to catch a phantom segment or a Working
    // re-arm (both are what the old code did).
    let deadline = tokio::time::Instant::now() + Duration::from_millis(600);
    while tokio::time::Instant::now() < deadline {
        assert_eq!(
            core.sessions.session_status(CHAT).map(|s| s.status),
            Some(SessionStatus::Idle),
            "trailing frames must not re-arm Working"
        );
        assert_eq!(
            core.sessions.session_status(CHAT).unwrap().last_turn_outcome.map(|o| o.status),
            Some(DoneStatus::Completed),
            "parked teardown must preserve the real turn outcome"
        );
        let all = entries_now(&core);
        assert!(
            all.len() <= 2,
            "trailing frames must not open a phantom entry: {all:#?}"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let all = entries(&core);
    assert_eq!(all.len(), 2, "user + one assistant entry");
    assert_eq!(all[1].status, Some(MessageStatus::Complete));
}

#[tokio::test]
async fn stale_tool_echo_after_steer_boundary_does_not_split_text() {
    // Adapters re-emit shape-bearing tool_call_updates as full ToolCall
    // events. Once a steer boundary reset the fold, such an echo for a
    // PRIOR segment's tool must not mint a chip mid-text in the new segment
    // (the mid-word transcript splits).
    let script = vec![
        AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: "/tmp".into(),
            session_id: "hs-steer".into(),
            assistant_message_id: "a-1".into(),
        },
        AgentEvent::TextDelta {
            text: "part one".into(),
        },
        AgentEvent::ToolCall {
            id: "tool-long".into(),
            call: ToolCall::Exec {
                command: "sleep 60".into(),
            },
        },
        AgentEvent::Steered {
            assistant_message_id: Some("a-1".into()),
            next_assistant_message_id: Some("a-2".into()),
        },
        AgentEvent::TextDelta {
            text: "part ".into(),
        },
        // The long-running exec from segment one completes mid-stream of the
        // next segment: a shape-bearing echo plus its result.
        AgentEvent::ToolCall {
            id: "tool-long".into(),
            call: ToolCall::Exec {
                command: "sleep 60".into(),
            },
        },
        AgentEvent::ToolResult {
            id: "tool-long".into(),
            is_error: false,
            output: None,
            diff: None,
            preview_paths: Vec::new(),
            image_payloads: Vec::new(),
            exit_code: None,
        },
        AgentEvent::TextDelta { text: "two".into() },
        done(DoneStatus::Completed),
    ];
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(MockHarness { script }));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-echo",
        SessionCommandPayload::Run { injected: None,
            request: run_request("go"),
            message_id: "m-echo".into(),
        },
    );

    wait_for(
        || {
            entries_now(&core).len() == 3
                && core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle)
        },
        "both segments to land",
    )
    .await;
    let all = entries(&core);
    // Segment one: text + the (unresolved-at-boundary) tool chip.
    assert_eq!(all[1].parts.len(), 2, "{:#?}", all[1].parts);
    // Segment two: ONE contiguous text part, no spliced chip.
    assert_eq!(
        all[2].parts,
        vec![MessagePart::Text {
            id: "t0".into(),
            text: "part two".into()
        }],
        "stale echo must not split the streaming text"
    );
}

/// The elapsed timer's base (`started_at`) is per user message: a settled
/// session drops it (no reader can resurrect the previous turn's elapsed —
/// the "timer opens at 30:00 on send" bug), and a steer into a PARKED
/// persistent session restamps it fresh for the new turn.
#[tokio::test]
async fn parked_steer_restamps_started_at_and_idle_clears_it() {
    // Steerable harness whose stream stays open after the turn's Done — the
    // engine parks the session — and whose steering mailbox drives turn two.
    struct ParkingHarness;
    #[async_trait]
    impl Harness for ParkingHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Parking"
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::StepBoundary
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
            mut controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
            tokio::spawn(async move {
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: "turn one".into(),
                    }))
                    .await;
                let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
                // Parked. The next steer is turn two.
                if let Some(_msg) = controls.steering.recv().await {
                    let _ = tx
                        .send(Ok(AgentEvent::Steered {
                            assistant_message_id: None,
                            next_assistant_message_id: None,
                        }))
                        .await;
                    let _ = tx
                        .send(Ok(AgentEvent::TextDelta {
                            text: "turn two".into(),
                        }))
                        .await;
                    // Hold the turn open so the test's poll observes Working
                    // (the transition is otherwise sub-millisecond).
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
                }
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            })
            .boxed())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(ParkingHarness));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-park-timer",
        SessionCommandPayload::Run { injected: None,
            request: run_request("first"),
            message_id: "m-1".into(),
        },
    );
    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle),
        "turn one to park",
    )
    .await;
    let parked = core.sessions.session_status(CHAT).unwrap();
    assert_eq!(
        parked.started_at, None,
        "a settled session must drop its timer base"
    );

    let before_steer = chrono::Utc::now();
    queue_as_viewer(
        handle.doc(),
        "cmd-steer-park-timer",
        SessionCommandPayload::Steer { injected: None,
            prompt: "next".into(),
            message_id: Some("m-2".into()),
        },
    );
    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Working),
        "turn two working",
    )
    .await;
    let working = core.sessions.session_status(CHAT).unwrap();
    let started = working.started_at.expect("Working carries a timer base");
    assert!(
        started >= before_steer,
        "steer into a parked session must restamp started_at (got {started}, steered at {before_steer})"
    );

    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle),
        "turn two to settle",
    )
    .await;
    assert_eq!(core.sessions.session_status(CHAT).unwrap().started_at, None);
}

#[tokio::test]
async fn context_usage_settles_after_done_without_reopening_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(ScriptedHarness {
            script: vec![
                AgentEvent::TextDelta {
                    text: "Finished".into(),
                },
                AgentEvent::ContextUsage {
                    tokens: Some(64000),
                    window: Some(200000),
                },
                done(DoneStatus::Completed),
                AgentEvent::Subagent {
                    parent_tool_use_id: "child".into(),
                    event: Box::new(AgentEvent::ContextUsage {
                        tokens: Some(999999),
                        window: Some(1000000),
                    }),
                },
                AgentEvent::ContextUsage {
                    tokens: Some(0),
                    window: None,
                },
            ],
            step_delay: Duration::from_millis(20),
            hang_until_interrupt: false,
        }),
    );
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "context-run",
        SessionCommandPayload::Run { injected: None,
            request: run_request("measure context"),
            message_id: "context-user".into(),
        },
    );
    wait_for(
        || {
            handle
                .doc()
                .context_usage()
                .is_some_and(|u| u.tokens == Some(0))
        },
        "post-turn context update",
    )
    .await;
    assert_eq!(
        handle.doc().context_usage(),
        Some(zeron_proto::ContextUsage {
            tokens: Some(0),
            window: Some(200000)
        })
    );
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Idle)
    );
    assert_eq!(
        entries(&core).len(),
        2,
        "usage does not create transcript rows"
    );
}

/// Reproduce a steer accepted just before the old turn's Done. The harness
/// confirms the new boundary later; only its eventual completion may notify.
#[tokio::test]
async fn pending_steer_handoff_does_not_publish_a_completion() {
    struct ControlledHarness(
        std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<AgentEvent>>>,
    );
    #[async_trait]
    impl Harness for ControlledHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Controlled"
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::StepBoundary
        }
        fn reasoning_levels(&self) -> &[ReasoningLevel] {
            &[ReasoningLevel::Medium]
        }
        async fn models(&self) -> Result<Vec<Model>, HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            _: RunRequest,
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let rx = self.0.lock().unwrap().take().unwrap();
            // Keep the mailbox alive but let the test control confirmation.
            Ok(
                futures::stream::unfold((rx, controls), |(mut rx, controls)| async move {
                    rx.recv().await.map(|event| (Ok(event), (rx, controls)))
                })
                .boxed(),
            )
        }
    }
    for routed_dispatch in [false, true] {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let dir = tempfile::tempdir().unwrap();
        let core = assemble(
            dir.path(),
            Arc::new(ControlledHarness(std::sync::Mutex::new(Some(rx)))),
        );
        let handle = core.doc_host.open(CHAT).unwrap();
        queue_as_viewer(
            handle.doc(),
            "cmd-completion",
            SessionCommandPayload::Run { injected: None,
                request: run_request("opening"),
                message_id: "user-opening".into(),
            },
        );
        tx.send(mock_script()[0].clone()).unwrap();
        wait_for(
            || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Working),
            "opening run",
        )
        .await;
        if routed_dispatch {
            core.sessions
                .dispatch(
                    CHAT,
                    HarnessId::Mock,
                    run_request("redirect"),
                    Some("user-steer".into()),
                )
                .await
                .unwrap();
        } else {
            assert_eq!(
                core.sessions
                    .steer(CHAT, "redirect", Some("user-steer".into()))
                    .await
                    .unwrap(),
                zeron_engine::sessions::SteerOutcome::Accepted
            );
        }
        let before_done = core.sessions.session_status(CHAT).unwrap().updated_at;
        tx.send(done(DoneStatus::Completed)).unwrap();
        wait_for(
            || {
                core.sessions
                    .session_status(CHAT)
                    .is_some_and(|s| s.updated_at > before_done)
            },
            "internal handoff",
        )
        .await;
        assert_eq!(
            core.sessions.session_status(CHAT).unwrap().status,
            SessionStatus::Working
        );
        assert_eq!(
            core.sessions
                .session_status(CHAT)
                .unwrap()
                .last_completed_turn,
            None
        );
        tx.send(AgentEvent::Steered {
            assistant_message_id: Some("a-1".into()),
            next_assistant_message_id: Some("a-steered".into()),
        })
        .unwrap();
        tx.send(AgentEvent::TextDelta {
            text: "redirected response".into(),
        })
        .unwrap();
        tx.send(done(DoneStatus::Completed)).unwrap();
        wait_for(
            || {
                core.sessions
                    .session_status(CHAT)
                    .and_then(|s| s.last_completed_turn)
                    .as_deref()
                    == Some("a-steered")
            },
            "real completion",
        )
        .await;
        // A duplicate terminal frame from a parked runtime cannot ring twice.
        let (_, mut events) = core.sessions.subscribe(CHAT, 0).unwrap();
        tx.send(done(DoneStatus::Completed)).unwrap();
        let duplicate = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(duplicate.event, AgentEvent::Done { .. }));
        // drive_run publishes and settles synchronously before polling again.
        tokio::task::yield_now().await;
        drop(tx);
        assert_eq!(
            core.sessions
                .session_status(CHAT)
                .unwrap()
                .last_completed_turn
                .as_deref(),
            Some("a-steered")
        );
        core.shutdown().await;
    }
}

/// Real drive_run + journal + Loro, with an isolated Codex source root.
#[tokio::test]
async fn generated_image_is_materialized_before_publication_and_survives_reopen() {
    use zeron_engine::{DocHost, DocHostConfig, SessionsEngine, Uploads};
    let dir = tempfile::tempdir().unwrap();
    let source_root = dir.path().join("codex/generated_images");
    std::fs::create_dir_all(&source_root).unwrap();
    let source = source_root.join("source.png");
    let bytes = b"\x89PNG\r\n\x1a\nBASE64_SENTINEL_ONLY_IN_FILE";
    std::fs::write(&source, bytes).unwrap();
    let image = AgentEvent::GeneratedImage {
        id: "image-1:image".into(),
        path: source.to_string_lossy().into_owned(),
        name: "untrusted".into(),
        mime_type: "untrusted".into(),
    };
    let script = vec![
        AgentEvent::ToolCall {
            id: "image-1".into(),
            call: ToolCall::Unknown {
                name: "Generate image".into(),
                input: None,
            },
        },
        AgentEvent::ToolResult {
            id: "image-1".into(),
            is_error: false,
            output: None,
            diff: None,
            preview_paths: Vec::new(),
            image_payloads: Vec::new(),
            exit_code: None,
        },
        image.clone(),
        image.clone(),
        done(DoneStatus::Completed),
    ];
    let registry = registry_with(Arc::new(MockHarness { script }));
    let journal = Arc::new(RunJournal::open(dir.path().join("journals")).unwrap());
    let sessions = SessionsEngine::new("host".into(), journal.clone(), registry);
    let uploads = Uploads::from_root(&dir.path().join("profile/uploads"));
    sessions.set_generated_images(uploads.clone(), source_root);
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let host = DocHost::new(
        store,
        DocHostConfig {
            device_id: "host".into(),
            default_harness: HarnessId::Mock,
            edge: None,
        },
    );
    sessions.set_doc_host(host.clone());
    sessions
        .dispatch(CHAT, HarnessId::Mock, run_request("image"), None)
        .await
        .unwrap();
    wait_for(
        || {
            sessions
                .session_status(CHAT)
                .is_some_and(|s| s.status == SessionStatus::Idle)
        },
        "image completion",
    )
    .await;
    let handle = host.open(CHAT).unwrap();
    let entries = handle.doc().read_entries().unwrap();
    let images: Vec<_> = entries
        .iter()
        .flat_map(|e| &e.parts)
        .filter_map(|p| {
            if let MessagePart::Image { path, .. } = p {
                Some(path.clone())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(images.len(), 1);
    // Materialization canonicalizes the uploads dir; macOS temp dirs sit
    // behind the /var -> /private/var symlink.
    assert!(std::path::Path::new(&images[0]).starts_with(uploads.dir().canonicalize().unwrap()));
    let serialized = serde_json::to_string(&journal.replay(CHAT, 0).unwrap()).unwrap();
    assert!(!serialized.contains(source.to_str().unwrap()));
    assert!(!serialized.contains("BASE64_SENTINEL"));
    let doc_json = serde_json::to_string(&entries).unwrap();
    assert!(!doc_json.contains(source.to_str().unwrap()));
    assert!(!doc_json.contains("BASE64_SENTINEL"));
    std::fs::remove_file(&source).unwrap();
    assert_eq!(std::fs::read(&images[0]).unwrap(), bytes);
    let imported = loro::LoroDoc::new();
    imported
        .import(&handle.doc().export_snapshot().unwrap())
        .unwrap();
    assert_eq!(
        SessionDoc::from_doc(imported).read_entries().unwrap(),
        entries
    );
    // Resume echoes the successful completed item after Codex removed its source.
    sessions
        .dispatch(CHAT, HarnessId::Mock, run_request("resume"), None)
        .await
        .unwrap();
    wait_for(
        || {
            sessions
                .session_status(CHAT)
                .is_some_and(|s| s.status == SessionStatus::Idle)
        },
        "resume completion",
    )
    .await;
    assert_eq!(
        handle
            .doc()
            .read_entries()
            .unwrap()
            .iter()
            .flat_map(|e| &e.parts)
            .filter(|p| matches!(p, MessagePart::Image { .. }))
            .count(),
        1
    );
    assert!(
        !handle
            .doc()
            .read_entries()
            .unwrap()
            .iter()
            .flat_map(|e| &e.parts)
            .any(|p| matches!(p, MessagePart::Error { .. }))
    );
    sessions.shutdown().await;
}

/// Real provider + engine smoke, opt-in because it consumes image quota.
#[tokio::test]
#[ignore = "requires authenticated Codex with image generation; consumes quota"]
async fn real_image_generation_profile_smoke() {
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        registry_with(Arc::new(zeron_harness::CodexHarness::new())),
        HarnessId::Codex,
        None,
    )
    .unwrap();
    core.sessions
        .dispatch(
            CHAT,
            HarnessId::Codex,
            run_request("Generate an image of a small green goblin using image generation."),
            None,
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(300), async {
        while !entries_now(&core)
            .iter()
            .any(|e| e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete))
        {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .unwrap();
    let all = entries(&core);
    let image = all
        .iter()
        .flat_map(|e| &e.parts)
        .find_map(|p| {
            if let MessagePart::Image { path, .. } = p {
                Some(path)
            } else {
                None
            }
        })
        .expect("generated image reaches document");
    assert!(std::path::Path::new(image).starts_with(core.uploads.dir()));
    assert!(std::path::Path::new(image).is_file());
    assert!(
        !serde_json::to_string(&all)
            .unwrap()
            .contains("generated_images/")
    );
    core.sessions.shutdown().await;
}

/// A harness that fails before streaming (an OpenCode server that never
/// booted) must leave its reason in the transcript, not only a bare
/// "Run failed" status.
#[tokio::test(flavor = "multi_thread")]
async fn start_failure_lands_in_the_transcript() {
    struct FailsToStart;
    #[async_trait]
    impl Harness for FailsToStart {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "FailsToStart"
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
            Err(HarnessError::Protocol("server never booted".into()))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(FailsToStart));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-fails",
        SessionCommandPayload::Run { injected: None,
            request: run_request("hello"),
            message_id: "m-1".into(),
        },
    );
    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Errored),
        "errored",
    )
    .await;
    let entries = entries_now(&core);
    let assistant = entries
        .iter()
        .find(|e| e.role == MessageRole::Assistant)
        .expect("assistant entry for the failed start");
    assert_eq!(assistant.status, Some(MessageStatus::Complete));
    assert!(matches!(
        assistant.parts.as_slice(),
        [MessagePart::Error { message, .. }] if message.contains("server never booted")
    ));
    core.sessions.shutdown().await;
}

/// The session row carries how many subagents are streaming, so sidebars on
/// every device can badge a chat they have not opened.
#[tokio::test(flavor = "multi_thread")]
async fn session_row_counts_running_subagents_until_the_run_ends() {
    fn spawn(id: &str) -> AgentEvent {
        AgentEvent::ToolCall {
            id: id.into(),
            call: ToolCall::Unknown {
                name: "Agent: probe".into(),
                input: None,
            },
        }
    }
    fn chatter(parent: &str) -> AgentEvent {
        AgentEvent::Subagent {
            parent_tool_use_id: parent.into(),
            event: Box::new(AgentEvent::TextDelta {
                text: "working".into(),
            }),
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(ScriptedHarness {
            script: vec![
                spawn("sub-1"),
                spawn("sub-2"),
                chatter("sub-1"),
                chatter("sub-2"),
                AgentEvent::Subagent {
                    parent_tool_use_id: "sub-1".into(),
                    event: Box::new(done(DoneStatus::Completed)),
                },
            ],
            step_delay: Duration::from_millis(400),
            hang_until_interrupt: true,
        }),
    );
    let running = || {
        core.sessions
            .session_status(CHAT)
            .map(|s| s.running_subagents)
    };
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "subagents-run",
        SessionCommandPayload::Run { injected: None,
            request: run_request("fan out"),
            message_id: "subagents-user".into(),
        },
    );

    wait_for(|| running() == Some(2), "both subagents counted").await;
    wait_for(|| running() == Some(1), "one subagent settled").await;

    queue_as_viewer(
        handle.doc(),
        "subagents-interrupt",
        SessionCommandPayload::Interrupt {},
    );
    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle),
        "run to end",
    )
    .await;
    assert_eq!(
        running(),
        Some(0),
        "an ended run leaves no subagents counted"
    );
}

/// A harness whose first turn streams whatever the test sends, so the turn
/// stays live while the test publishes into it; later turns run the mock.
struct HoldsTurn {
    events: std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<AgentEvent>>>,
}

#[async_trait]
impl Harness for HoldsTurn {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Held turn"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let events = self.events.lock().unwrap().take();
        match events {
            Some(events) => Ok(futures::stream::unfold(events, |mut rx| async move {
                rx.recv().await.map(|event| (Ok(event), rx))
            })
            .boxed()),
            None => {
                MockHarness {
                    script: mock_script(),
                }
                .run(request, controls)
                .await
            }
        }
    }
}

/// `show_visual` end to end below the MCP server: the RPC checks the script,
/// stores it, and folds a visual part into the chat's live turn, after what
/// the harness streamed; a broken script or no live turn is refused and
/// stores nothing.
#[tokio::test]
async fn publish_visual_lands_in_the_live_turn() {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(HoldsTurn {
            events: std::sync::Mutex::new(Some(rx)),
        }),
    );
    let client = zeron_rpc::memory_client(core.rpc_service());
    const SCRIPT: &str = r#"return ui.text { "chart", size = "lg" }"#;
    let publish = |chat: &str, script: &str| {
        client.call(
            zeron_rpc::methods::PUBLISH_VISUAL,
            serde_json::json!({
                "chatId": chat,
                "title": "  Latency  ",
                "script": script,
            }),
        )
    };
    assert!(publish(CHAT, SCRIPT).await.is_err(), "no live turn yet");

    core.sessions
        .dispatch(CHAT, HarnessId::Mock, run_request("chart please"), None)
        .await
        .unwrap();
    tx.send(mock_script()[0].clone()).unwrap();
    tx.send(AgentEvent::TextDelta {
        text: "Building it.".into(),
    })
    .unwrap();
    wait_for(|| core.sessions.turn_in_flight(CHAT), "turn starts").await;
    let broken = publish(CHAT, "return ui.text { 'x', color = '#f00' }")
        .await
        .unwrap_err()
        .to_string();
    assert!(broken.contains("theme tokens"), "{broken}");
    let shown = publish(CHAT, SCRIPT).await.expect("PublishVisual");
    assert_eq!(shown["title"], "Latency");
    tx.send(AgentEvent::TextDelta {
        text: "Uploads dominate.".into(),
    })
    .unwrap();
    tx.send(done(DoneStatus::Completed)).unwrap();
    wait_for(
        || {
            entries(&core).iter().any(|e| {
                e.parts
                    .iter()
                    .any(|p| matches!(p, MessagePart::Visual { .. }))
            }) && !core.sessions.turn_in_flight(CHAT)
        },
        "visual folded",
    )
    .await;
    let parts: Vec<MessagePart> = entries(&core)
        .into_iter()
        .filter(|e| e.role == MessageRole::Assistant)
        .flat_map(|e| e.parts)
        .collect();
    let at = parts
        .iter()
        .position(|p| matches!(p, MessagePart::Visual { .. }))
        .unwrap();
    let MessagePart::Visual { path, title, .. } = &parts[at] else {
        unreachable!()
    };
    assert_eq!(title, "Latency");
    assert_eq!(std::fs::read_to_string(path).unwrap(), SCRIPT);
    assert_eq!(
        parts
            .iter()
            .filter(|p| matches!(p, MessagePart::Visual { .. }))
            .count(),
        1,
        "the broken script left no part"
    );
    assert!(
        matches!(&parts[at - 1], MessagePart::Text { text, .. } if text.ends_with("Building it.")),
        "the page follows what streamed before it: {parts:?}"
    );
    assert!(
        matches!(&parts[at + 1], MessagePart::Text { text, .. } if text == "Uploads dominate."),
        "{parts:?}"
    );
    core.shutdown().await;
}

/// `show_image` end to end below the MCP server: the RPC checks the bytes are
/// an image, stores them in uploads, and folds an image part into the chat's
/// live turn, after what the harness streamed (not through the generated-image
/// intake, whose root the stored copy is outside); a non-image or no live turn
/// is refused and stores nothing.
#[tokio::test]
async fn publish_image_lands_in_the_live_turn() {
    use base64::Engine as _;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(HoldsTurn {
            events: std::sync::Mutex::new(Some(rx)),
        }),
    );
    let client = zeron_rpc::memory_client(core.rpc_service());
    let png = {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(3, 2)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    };
    let publish = |bytes: &[u8]| {
        client.call(
            zeron_rpc::methods::PUBLISH_IMAGE,
            serde_json::json!({
                "chatId": CHAT,
                "name": "before.png",
                "data": base64::engine::general_purpose::STANDARD.encode(bytes),
            }),
        )
    };
    assert!(publish(&png).await.is_err(), "no live turn yet");

    core.sessions
        .dispatch(CHAT, HarnessId::Mock, run_request("show me"), None)
        .await
        .unwrap();
    tx.send(mock_script()[0].clone()).unwrap();
    tx.send(AgentEvent::TextDelta {
        text: "Here it is.".into(),
    })
    .unwrap();
    wait_for(|| core.sessions.turn_in_flight(CHAT), "turn starts").await;
    let refused = publish(b"plain text").await.unwrap_err().to_string();
    assert!(refused.contains("not a PNG"), "{refused}");
    let shown = publish(&png).await.expect("PublishImage");
    assert_eq!(shown["name"], "before.png");
    assert_eq!(shown["mimeType"], "image/png");
    tx.send(AgentEvent::TextDelta {
        text: "Card 4 is clipped.".into(),
    })
    .unwrap();
    tx.send(done(DoneStatus::Completed)).unwrap();
    wait_for(
        || {
            entries(&core).iter().any(|e| {
                e.parts
                    .iter()
                    .any(|p| matches!(p, MessagePart::Image { .. }))
            }) && !core.sessions.turn_in_flight(CHAT)
        },
        "image folded",
    )
    .await;
    let parts: Vec<MessagePart> = entries(&core)
        .into_iter()
        .filter(|e| e.role == MessageRole::Assistant)
        .flat_map(|e| e.parts)
        .collect();
    let at = parts
        .iter()
        .position(|p| matches!(p, MessagePart::Image { .. }))
        .unwrap();
    let MessagePart::Image {
        path,
        name,
        mime_type,
        ..
    } = &parts[at]
    else {
        unreachable!()
    };
    assert_eq!(
        (name.as_str(), mime_type.as_str()),
        ("before.png", "image/png")
    );
    assert!(
        std::path::Path::new(path).starts_with(core.uploads.dir()),
        "stored in uploads: {path}"
    );
    assert_eq!(std::fs::read(path).unwrap(), png);
    assert_eq!(
        parts
            .iter()
            .filter(|p| matches!(p, MessagePart::Image { .. }))
            .count(),
        1,
        "the refused file left no part"
    );
    assert!(
        matches!(&parts[at - 1], MessagePart::Text { text, .. } if text.ends_with("Here it is.")),
        "the image follows what streamed before it: {parts:?}"
    );
    assert!(
        matches!(&parts[at + 1], MessagePart::Text { text, .. } if text == "Card 4 is clipped."),
        "{parts:?}"
    );
    assert!(
        !parts.iter().any(|p| matches!(p, MessagePart::Error { .. })),
        "no intake error: {parts:?}"
    );
    core.shutdown().await;
}

/// An image a reply names in Markdown reads only from inside that one chat's
/// working folder, and never through a folder that would open too much:
/// home or above, Zeron's own data, a chat another device runs.
#[tokio::test]
async fn chat_images_come_only_from_their_chats_own_folder() {
    use base64::Engine as _;
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(HoldsTurn {
            events: std::sync::Mutex::new(None),
        }),
    );
    let client = zeron_rpc::memory_client(core.rpc_service());
    let png = {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(3, 2)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    };
    let (ours, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let before = ours.path().join("before.png");
    let after = theirs.path().join("after.png");
    std::fs::write(&before, &png).unwrap();
    std::fs::write(&after, &png).unwrap();
    let here = core.device_id.clone();
    let folder = |path: &std::path::Path| Some(path.to_string_lossy().into_owned());
    for (chat, device, cwd) in [
        ("ours", here.as_str(), folder(ours.path())),
        ("theirs", here.as_str(), folder(theirs.path())),
        // `/`, or a drive (`C:\`) on Windows, where `/` isn't absolute.
        (
            "root",
            here.as_str(),
            folder(dir.path().ancestors().last().unwrap()),
        ),
        ("data", here.as_str(), folder(dir.path())),
        ("remote", "another-device", folder(ours.path())),
        (
            "scratch",
            here.as_str(),
            Some("~/.zeron/scratch/2026-10-25-a1b2c3d4".into()),
        ),
    ] {
        core.workspace
            .create_chat(chat, None, Some(device), None, cwd)
            .unwrap();
    }
    let read = |chat: &str, path: &std::path::Path| {
        client.call(
            zeron_rpc::methods::READ_CHAT_IMAGE_CHUNK,
            serde_json::json!({ "chatId": chat, "path": path, "offset": 0 }),
        )
    };
    let chunk = read("ours", &before).await.expect("its own folder");
    let data = chunk["data"].as_str().unwrap();
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap(),
        png
    );
    assert_eq!(chunk["mimeType"], "image/png");
    assert!(read("theirs", &after).await.is_ok());
    // A projectless chat's scratch folder is named, never created, by a read.
    let scratch = dir.path().join("scratch").join("2026-10-25-a1b2c3d4");
    let refused = read("scratch", &scratch.join("x.png")).await.unwrap_err();
    assert!(refused.to_string().contains("doesn't exist"), "{refused}");
    assert!(!scratch.exists());
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::write(scratch.join("x.png"), &png).unwrap();
    assert!(read("scratch", &scratch.join("x.png")).await.is_ok());
    for (chat, path, why) in [
        ("ours", after.as_path(), "outside the chat's folder"),
        ("theirs", before.as_path(), "outside the chat's folder"),
        ("root", before.as_path(), "home folder, above it"),
        ("data", before.as_path(), "around Zeron's data"),
        ("remote", before.as_path(), "another device"),
        ("missing", before.as_path(), "chat not found"),
    ] {
        let error = read(chat, path).await.expect_err(chat).to_string();
        assert!(error.contains(why), "{chat}: {error}");
    }
    core.shutdown().await;
}

/// A command's whole output comes from the host's run journal on request
/// (`ReadToolOutput`), redacted as the doc's ten-line tail is; the doc says
/// how many lines there are. Only the chat's host answers, and only for a
/// command.
#[tokio::test]
async fn a_commands_whole_output_is_read_from_its_hosts_journal() {
    let dir = tempfile::tempdir().unwrap();
    let output: String = (1..=300)
        .map(|i| format!("test case_{i} ... ok\n"))
        .collect::<String>()
        + "export GITHUB_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789\n";
    let core = assemble(
        dir.path(),
        Arc::new(ScriptedHarness {
            script: vec![
                AgentEvent::ToolCall {
                    id: "t1".into(),
                    call: ToolCall::Exec {
                        command: "cargo test".into(),
                    },
                },
                AgentEvent::ToolResult {
                    id: "t1".into(),
                    is_error: false,
                    output: Some(output.clone()),
                    diff: None,
                    preview_paths: Vec::new(),
                    image_payloads: Vec::new(),
                    exit_code: Some(0),
                },
                AgentEvent::ToolCall {
                    id: "r1".into(),
                    call: ToolCall::ReadFile {
                        path: "/w/a.rs".into(),
                    },
                },
                AgentEvent::ToolResult {
                    id: "r1".into(),
                    is_error: false,
                    output: Some("fn main() {}".into()),
                    diff: None,
                    preview_paths: Vec::new(),
                    image_payloads: Vec::new(),
                    exit_code: None,
                },
                done(DoneStatus::Completed),
            ],
            step_delay: Duration::from_millis(5),
            hang_until_interrupt: false,
        }),
    );
    let here = core.device_id.clone();
    core.workspace
        .create_chat(CHAT, None, Some(&here), None, None)
        .unwrap();
    core.workspace
        .create_chat("remote", None, Some("another-device"), None, None)
        .unwrap();
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-output",
        SessionCommandPayload::Run { injected: None,
            request: run_request("test"),
            message_id: "m-1".into(),
        },
    );
    wait_for(
        || {
            entries(&core).iter().any(|e| {
                e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete)
            })
        },
        "complete reply",
    )
    .await;
    let all = entries(&core);
    let tool = all
        .iter()
        .flat_map(|e| &e.parts)
        .find(|p| p.id() == "t1")
        .unwrap_or_else(|| panic!("the command's part: {all:#?}"));
    let MessagePart::Tool {
        output: Some(tail),
        output_truncated: true,
        output_lines: Some(lines),
        ..
    } = tool
    else {
        panic!("no tail: {tool:?}");
    };
    assert_eq!(tail.lines().count(), zeron_doc::COMMAND_TAIL_MAX_LINES);
    assert_eq!(*lines, 301);

    let client = zeron_rpc::memory_client(core.rpc_service());
    let read = |chat: &str, tool: &str| {
        client.call(
            zeron_rpc::methods::READ_TOOL_OUTPUT,
            serde_json::json!({ "chatId": chat, "toolId": tool, "offset": 0 }),
        )
    };
    let chunk: zeron_proto::ToolOutputChunk =
        serde_json::from_value(read(CHAT, "t1").await.expect("the whole output")).unwrap();
    assert!(chunk.done && !chunk.trimmed);
    assert_eq!((chunk.lines, chunk.exit_code), (301, Some(0)));
    assert!(chunk.text.starts_with("test case_1 ... ok\n"));
    assert!(chunk.text.contains("test case_300 ... ok"));
    assert!(!chunk.text.contains("ghp_abcdef"), "{}", chunk.text);
    // Its last lines are the doc's tail, word for word.
    assert!(chunk.text.ends_with(tail.as_str()));
    for (chat, tool, why) in [
        (CHAT, "r1", "Only a command's output"),
        (CHAT, "nope", "tool_output.unavailable"),
        ("remote", "t1", "another device"),
        ("missing", "t1", "chat not found"),
    ] {
        let error = read(chat, tool).await.expect_err(tool).to_string();
        assert!(error.contains(why), "{chat}/{tool}: {error}");
    }
    core.shutdown().await;
}
