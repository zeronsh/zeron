use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use tokio::sync::mpsc;

use zeron_doc::{MessageStatus, SessionCommandPayload};
use zeron_engine::{EngineCore, HarnessRegistry};
use zeron_harness::{Harness, HarnessError, RunControls, TurnControl};
use zeron_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode, ToolCall,
};

const CHAT: &str = "chat-steer-now";

#[derive(Default)]
struct Ledger {
    spawns: AtomicUsize,
    kills: AtomicUsize,
    stops: AtomicUsize,
    read: Mutex<Vec<String>>,
    turn: Mutex<Option<TurnControl>>,
    release: tokio::sync::Notify,
}

struct StepAgent {
    ledger: Arc<Ledger>,
    stops_tool: bool,
}

fn done(status: DoneStatus) -> AgentEvent {
    AgentEvent::Done {
        status,
        result: None,
        error: None,
        session_id: Some("provider-session".into()),
    }
}

#[async_trait]
impl Harness for StepAgent {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Step agent"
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
    fn deterministic_turn_end(&self) -> bool {
        true
    }
    fn stops_turn_in_place(&self) -> bool {
        true
    }
    fn steer_stops_tool(&self) -> bool {
        self.stops_tool
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        mut controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let ledger = self.ledger.clone();
        ledger.spawns.fetch_add(1, Ordering::SeqCst);
        *ledger.turn.lock().unwrap() = Some(controls.turn.clone());
        let (tx, rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(64);
        tokio::spawn(async move {
            let turn = controls.turn.clone();
            let send = |event: AgentEvent| {
                let tx = tx.clone();
                async move { tx.send(Ok(event)).await.is_ok() }
            };
            let _ = send(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "step".into(),
                tools: vec![],
                cwd: request.cwd.clone(),
                session_id: "provider-session".into(),
                assistant_message_id: "a0".into(),
            })
            .await;
            let mut next = Some(request.prompt.clone());
            let mut calls = 0;
            loop {
                let prompt = match next.take() {
                    Some(prompt) => prompt,
                    None => tokio::select! {
                        _ = controls.interrupt.cancelled() => {
                            ledger.kills.fetch_add(1, Ordering::SeqCst);
                            return;
                        }
                        steer = controls.steering.recv() => {
                            let Some(steer) = steer else { return };
                            if !send(AgentEvent::Steered {
                                assistant_message_id: None,
                                next_assistant_message_id: None,
                            })
                            .await
                            {
                                return;
                            }
                            steer.prompt
                        }
                    },
                };
                ledger.read.lock().unwrap().push(prompt.clone());
                let _ = send(AgentEvent::TextDelta {
                    text: format!("on it: {prompt}"),
                })
                .await;
                if !prompt.contains("tool") {
                    if !send(done(DoneStatus::Completed)).await {
                        return;
                    }
                    continue;
                }
                calls += 1;
                let id = format!("call-{calls}");
                let _ = send(AgentEvent::ToolCall {
                    id: id.clone(),
                    call: ToolCall::Exec {
                        command: "sleep 120".into(),
                    },
                })
                .await;
                let mut held = Vec::new();
                let stopped = loop {
                    tokio::select! {
                        biased;
                        _ = controls.interrupt.cancelled() => {
                            ledger.kills.fetch_add(1, Ordering::SeqCst);
                            let _ = send(done(DoneStatus::Interrupted)).await;
                            return;
                        }
                        _ = turn.stop_requested() => break true,
                        _ = ledger.release.notified() => break false,
                        steer = controls.steering.recv() => {
                            let Some(steer) = steer else { return };
                            held.push(steer.prompt);
                        }
                    }
                };
                let _ = send(AgentEvent::ToolResult {
                    id,
                    is_error: stopped,
                    output: None,
                    diff: None,
                    preview_paths: Vec::new(),
                    image_payloads: Vec::new(),
                    exit_code: None,
                })
                .await;
                if stopped {
                    ledger.stops.fetch_add(1, Ordering::SeqCst);
                    if !send(done(DoneStatus::Interrupted)).await {
                        return;
                    }
                    continue;
                }
                for prompt in held {
                    let _ = send(AgentEvent::Steered {
                        assistant_message_id: None,
                        next_assistant_message_id: None,
                    })
                    .await;
                    ledger.read.lock().unwrap().push(prompt);
                }
                if !send(done(DoneStatus::Completed)).await {
                    return;
                }
            }
        });
        Ok(
            futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (e, rx)) })
                .boxed(),
        )
    }
}

struct Rig {
    core: EngineCore,
    ledger: Arc<Ledger>,
    _dir: tempfile::TempDir,
}

fn rig(stops_tool: bool) -> Rig {
    let ledger = Arc::new(Ledger::default());
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(StepAgent {
        ledger: ledger.clone(),
        stops_tool,
    }));
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    Rig {
        core,
        ledger,
        _dir: dir,
    }
}

fn request(prompt: &str) -> RunRequest {
    RunRequest {
        mcp: None,
        env: Default::default(),
        prompt: prompt.into(),
        harness: Some(HarnessId::Mock),
        model: Some("step-1".into()),
        reasoning: Some(ReasoningLevel::Medium),
        model_options: Default::default(),
        cwd: "/tmp".into(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: false,
        access: Default::default(),
        plan: false,
        code_mode: false,
        zeron_mcp_only: false,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
        extra_mcp: Vec::new(),
        system_instructions: None,
        disable_native_subagents: false,
    }
}

fn status(core: &EngineCore) -> Option<SessionStatus> {
    core.sessions.session_status(CHAT).map(|s| s.status)
}

async fn wait_for(mut predicate: impl FnMut() -> bool, what: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !predicate() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn read(rig: &Rig) -> Vec<String> {
    rig.ledger.read.lock().unwrap().clone()
}

fn steer(rig: &Rig, prompt: &str, id: &str) {
    rig.core
        .doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Steer {
                prompt: prompt.into(),
                message_id: Some(id.into()),
            },
        )
        .unwrap();
}

async fn running_a_command(rig: &Rig) -> TurnControl {
    rig.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request("tool: run the suite"), None)
        .await
        .unwrap();
    wait_for(
        || read(rig).len() == 1 && rig.ledger.turn.lock().unwrap().is_some(),
        "the command to run",
    )
    .await;
    let turn = rig.ledger.turn.lock().unwrap().clone().unwrap();
    turn.set_background(1);
    turn
}

#[tokio::test]
async fn a_steer_during_a_command_is_read_at_once_and_keeps_the_runtime() {
    let rig = rig(true);
    let turn = running_a_command(&rig).await;
    wait_for(
        || rig.core.sessions.steer_stops_tool(CHAT),
        "the command to be open",
    )
    .await;
    steer(&rig, "stop and look at the logs", "m-steer");
    wait_for(
        || read(&rig).iter().any(|p| p == "stop and look at the logs"),
        "the steer to be read without the command returning",
    )
    .await;
    wait_for(
        || status(&rig.core) == Some(SessionStatus::Idle),
        "the steered turn to park",
    )
    .await;
    assert_eq!(
        rig.ledger.stops.load(Ordering::SeqCst),
        1,
        "the command's turn stopped in place"
    );
    assert_eq!(rig.ledger.kills.load(Ordering::SeqCst), 0, "no teardown");
    assert_eq!(
        rig.ledger.spawns.load(Ordering::SeqCst),
        1,
        "the same runtime"
    );
    assert!(turn.background_live(), "its background work still runs");
    let doc = rig.core.doc_host.open(CHAT).unwrap();
    let entries = doc.doc().read_entries().unwrap();
    assert!(
        entries
            .iter()
            .any(|e| e.status == Some(MessageStatus::Aborted)),
        "the stopped turn reads as stopped"
    );
    assert_eq!(
        entries.iter().filter(|e| e.id == "m-steer").count(),
        1,
        "the steer is in the transcript once"
    );
    rig.core.sessions.shutdown().await;
}

#[tokio::test]
async fn steers_waiting_for_the_command_go_again_first() {
    let rig = rig(true);
    let _turn = running_a_command(&rig).await;
    wait_for(
        || rig.core.sessions.steer_stops_tool(CHAT),
        "the command to be open",
    )
    .await;
    rig.core
        .sessions
        .steer(CHAT, "first: earlier thought", Some("m-1".into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        read(&rig).len(),
        1,
        "the earlier steer waits for the command"
    );
    steer(&rig, "second: now", "m-2");
    wait_for(
        || read(&rig).iter().any(|p| p == "second: now"),
        "the steer to be read",
    )
    .await;
    wait_for(
        || status(&rig.core) == Some(SessionStatus::Idle),
        "the turn to park",
    )
    .await;
    assert_eq!(
        read(&rig),
        vec![
            "tool: run the suite",
            "first: earlier thought",
            "second: now"
        ],
        "both, in the order sent, once each"
    );
    assert_eq!(rig.ledger.kills.load(Ordering::SeqCst), 0);
    rig.core.sessions.shutdown().await;
}

#[tokio::test]
async fn an_agent_that_has_not_opted_in_reads_the_steer_after_the_command() {
    let rig = rig(false);
    let _turn = running_a_command(&rig).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!rig.core.sessions.steer_stops_tool(CHAT));
    steer(&rig, "when you can", "m-late");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(read(&rig).len(), 1, "it waits for the command");
    assert_eq!(rig.ledger.stops.load(Ordering::SeqCst), 0);
    rig.ledger.release.notify_one();
    wait_for(
        || read(&rig).iter().any(|p| p == "when you can"),
        "the steer at the step boundary",
    )
    .await;
    assert_eq!(rig.ledger.kills.load(Ordering::SeqCst), 0);
    rig.core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_steer_with_no_command_running_stops_nothing() {
    let rig = rig(true);
    let _turn = running_a_command(&rig).await;
    wait_for(
        || rig.core.sessions.steer_stops_tool(CHAT),
        "the command to be open",
    )
    .await;
    rig.ledger.release.notify_one();
    wait_for(
        || status(&rig.core) == Some(SessionStatus::Idle),
        "the turn to end",
    )
    .await;
    assert!(
        !rig.core.sessions.steer_stops_tool(CHAT),
        "nothing open, nothing to stop"
    );
    steer(&rig, "and then", "m-after");
    wait_for(|| read(&rig).iter().any(|p| p == "and then"), "the steer").await;
    assert_eq!(rig.ledger.stops.load(Ordering::SeqCst), 0);
    assert_eq!(rig.ledger.kills.load(Ordering::SeqCst), 0);
    rig.core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_message_from_another_chat_never_stops_the_command() {
    let rig = rig(true);
    let turn = running_a_command(&rig).await;
    wait_for(
        || rig.core.sessions.steer_stops_tool(CHAT),
        "the command to be open",
    )
    .await;
    let message =
        zeron_proto::agent_messages::agent_message("Coordinator (139d8682)", "139d8682", "status?");
    steer(&rig, &message, "m-agent");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(read(&rig).len(), 1, "it waits for the command");
    assert_eq!(
        rig.ledger.stops.load(Ordering::SeqCst),
        0,
        "nothing stopped"
    );
    rig.ledger.release.notify_one();
    wait_for(
        || read(&rig).iter().any(|p| p.ends_with("status?")),
        "the message at the step boundary",
    )
    .await;
    wait_for(
        || status(&rig.core) == Some(SessionStatus::Idle),
        "the turn to end",
    )
    .await;
    assert_eq!(rig.ledger.stops.load(Ordering::SeqCst), 0);
    assert_eq!(rig.ledger.kills.load(Ordering::SeqCst), 0);
    assert!(turn.background_live(), "its background work still runs");
    let doc = rig.core.doc_host.open(CHAT).unwrap();
    let entries = doc.doc().read_entries().unwrap();
    assert!(
        !entries
            .iter()
            .any(|e| e.status == Some(MessageStatus::Aborted)),
        "the command's turn was not stopped"
    );
    rig.core.sessions.shutdown().await;
}

struct UnsolicitedCancelAgent {
    got_steer_with_user_entry: Arc<std::sync::atomic::AtomicBool>,
    core_doc: Arc<Mutex<Option<zeron_engine::DocHost>>>,
}

#[async_trait]
impl Harness for UnsolicitedCancelAgent {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Unsolicited cancel agent"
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
    fn deterministic_turn_end(&self) -> bool {
        true
    }
    fn stops_turn_in_place(&self) -> bool {
        true
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        mut controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        controls.turn.enable_generation_scoped_stop();
        let seen_before = self.got_steer_with_user_entry.clone();
        let doc_holder = self.core_doc.clone();
        let (tx, rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(32);
        tokio::spawn(async move {
            let _ = tx
                .send(Ok(AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "step".into(),
                    tools: vec![],
                    cwd: request.cwd.clone(),
                    session_id: "s-unsolicited".into(),
                    assistant_message_id: "a0".into(),
                }))
                .await;
            let _ = tx
                .send(Ok(AgentEvent::TextDelta {
                    text: "working...".into(),
                }))
                .await;
            let Some(msg) = controls.steering.recv().await else {
                return;
            };
            let user_present = doc_holder
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|dh| dh.open(CHAT).ok())
                .and_then(|h| h.doc().read_entries().ok())
                .is_some_and(|entries| {
                    entries
                        .iter()
                        .any(|e| e.role == zeron_doc::MessageRole::User && e.id == "m-order")
                });
            seen_before.store(user_present, Ordering::SeqCst);
            let _ = tx.send(Ok(done(DoneStatus::Interrupted))).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
            let _ = tx
                .send(Ok(AgentEvent::Steered {
                    assistant_message_id: None,
                    next_assistant_message_id: Some("a1".into()),
                }))
                .await;
            let _ = tx
                .send(Ok(AgentEvent::TextDelta {
                    text: format!("ANSWERED:{}", msg.prompt),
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

#[tokio::test]
async fn steer_writes_user_message_first_and_unsolicited_interrupted_preserves_steer() {
    let dir = tempfile::tempdir().unwrap();
    let seen_before = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let doc_holder = Arc::new(Mutex::new(None));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(UnsolicitedCancelAgent {
        got_steer_with_user_entry: seen_before.clone(),
        core_doc: doc_holder.clone(),
    }));
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    *doc_holder.lock().unwrap() = Some(core.doc_host.clone());
    let cwd = dir.path().to_str().unwrap().to_owned();
    core.workspace
        .create_space(CHAT, &core.device_id, &cwd, None, false)
        .unwrap();
    core.workspace
        .create_chat(CHAT, Some(CHAT), None, None, None)
        .unwrap();
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                message_id: "opening".into(),
                request: RunRequest {
                    mcp: None,
                    prompt: "start".into(),
                    harness: Some(HarnessId::Mock),
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    cwd,
                    sandbox: SandboxLevel::DangerFullAccess,
                    auto_approve: true,
                    access: Default::default(),
                    plan: false,
                    code_mode: false,
                    zeron_mcp_only: false,
                    attachments: vec![],
                    worktree: None,
                    resume: None,
                    env: Default::default(),
                    extra_mcp: Vec::new(),
                    system_instructions: None,
                    disable_native_subagents: false,
                },
            },
        )
        .unwrap();
    wait_for(
        || status(&core) == Some(SessionStatus::Working),
        "initial turn working",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    core.sessions
        .steer(CHAT, "keep going", Some("m-order".into()))
        .await
        .unwrap();
    wait_for(
        || status(&core) == Some(SessionStatus::Idle),
        "steered turn completes after unsolicited Interrupted",
    )
    .await;
    assert!(
        seen_before.load(Ordering::SeqCst),
        "user message must be written to doc before harness receives SteerMessage"
    );
    let entries = core
        .doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    let user_idx = entries
        .iter()
        .position(|e| e.id == "m-order")
        .expect("steered user entry");
    let answer_idx = entries
        .iter()
        .position(|e| {
            e.parts.iter().any(|p| {
                matches!(p, zeron_doc::MessagePart::Text { text, .. } if text.contains("ANSWERED:keep going"))
            })
        })
        .expect("steered assistant reply");
    assert!(
        user_idx < answer_idx,
        "user message must precede steered assistant reply: {entries:?}"
    );
    core.sessions.shutdown().await;
}

/// Regression for P1 #1 + P2 #1:
/// 1. A background tool opened before `Steered` whose `ToolResult` arrives after `Steered`
///    must resolve on the opening assistant segment (not be dropped or duplicated) and must
///    clear `open_tools` before `Done`.
/// 2. An idle `stop_turn()` that returned `false` on an earlier turn must never cause a
///    later unsolicited `Done(Interrupted)` to discard an accepted steer's ledger entry.
struct BackgroundToolAndIdleStopAgent {
    redelivered: Arc<Mutex<Vec<String>>>,
    bg_result_gate: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl Harness for BackgroundToolAndIdleStopAgent {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Mock"
    }
    fn installed(&self) -> bool {
        true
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
    fn stops_turn_in_place(&self) -> bool {
        true
    }
    fn deterministic_turn_end(&self) -> bool {
        true
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        mut controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        controls.turn.enable_generation_scoped_stop();
        let redelivered = self.redelivered.clone();
        let bg_result_gate = self.bg_result_gate.clone();
        let (tx, rx) = mpsc::channel(32);
        tokio::spawn(async move {
            let _ = tx
                .send(Ok(AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "step".into(),
                    tools: vec![],
                    cwd: request.cwd.clone(),
                    session_id: "bg-sess".into(),
                    assistant_message_id: "seg-1".into(),
                }))
                .await;
            if request.prompt == "after-idle-stop" {
                redelivered.lock().unwrap().push(request.prompt.clone());
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: "REDELIVERED_OK".into(),
                    }))
                    .await;
                let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
                return;
            }
            // Turn 1: open background tool, wait for steer, emit Steered, then resolve bg tool!
            let _ = tx
                .send(Ok(AgentEvent::ToolCall {
                    id: "bg-tool-1".into(),
                    call: ToolCall::Exec {
                        command: "dispatch-wait".into(),
                    },
                }))
                .await;
            let _ = tx
                .send(Ok(AgentEvent::TextDelta {
                    text: "OPENED_BG".into(),
                }))
                .await;
            let Some(steer1) = controls.steering.recv().await else {
                return;
            };
            let _ = tx
                .send(Ok(AgentEvent::Steered {
                    assistant_message_id: None,
                    next_assistant_message_id: Some("seg-2".into()),
                }))
                .await;
            let _ = tx
                .send(Ok(AgentEvent::TextDelta {
                    text: format!("STEER_REPLY:{}", steer1.prompt),
                }))
                .await;
            bg_result_gate.notified().await;
            let _ = tx
                .send(Ok(AgentEvent::ToolResult {
                    id: "bg-tool-1".into(),
                    is_error: false,
                    output: Some("bg completed cleanly".into()),
                    diff: None,
                    preview_paths: Vec::new(),
                    image_payloads: Vec::new(),
                    exit_code: Some(0),
                }))
                .await;
            let _ = tx.send(Ok(done(DoneStatus::Completed))).await;

            // Turn 2: after the caller invokes stop_turn() while idle, accept a new steer
            // and emit an unsolicited Done(Interrupted) then exit so teardown must redeliver it!
            let Some(_turn2) = controls.steering.recv().await else {
                return;
            };
            let _ = tx
                .send(Ok(AgentEvent::Steered {
                    assistant_message_id: None,
                    next_assistant_message_id: Some("seg-3".into()),
                }))
                .await;
            let _ = tx
                .send(Ok(AgentEvent::TextDelta {
                    text: "TURN2_WORKING".into(),
                }))
                .await;
            let Some(_steer2) = controls.steering.recv().await else {
                return;
            };
            // Unsolicited Done(Interrupted) BEFORE Steered, then stream ends (runtime crash/exit).
            let _ = tx.send(Ok(done(DoneStatus::Interrupted))).await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

#[tokio::test]
async fn background_tool_result_after_steer_persists_to_opening_segment_and_idle_stop_preserves_later_steer() {
    let dir = tempfile::tempdir().unwrap();
    let redelivered = Arc::new(Mutex::new(Vec::new()));
    let bg_result_gate = Arc::new(tokio::sync::Notify::new());
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(BackgroundToolAndIdleStopAgent {
        redelivered: redelivered.clone(),
        bg_result_gate: bg_result_gate.clone(),
    }));
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let cwd = dir.path().to_str().unwrap().to_owned();
    core.workspace
        .create_space(CHAT, &core.device_id, &cwd, None, false)
        .unwrap();
    core.workspace
        .create_chat(CHAT, Some(CHAT), None, None, None)
        .unwrap();
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                message_id: "u1".into(),
                request: RunRequest {
                    mcp: None,
                    prompt: "start bg".into(),
                    harness: Some(HarnessId::Mock),
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    cwd: cwd.clone(),
                    sandbox: SandboxLevel::DangerFullAccess,
                    auto_approve: true,
                    access: Default::default(),
                    plan: false,
                    code_mode: false,
                    zeron_mcp_only: false,
                    attachments: vec![],
                    worktree: None,
                    resume: None,
                    env: Default::default(),
                    extra_mcp: Vec::new(),
                    system_instructions: None,
                    disable_native_subagents: false,
                },
            },
        )
        .unwrap();

    wait_for(
        || status(&core) == Some(SessionStatus::Working),
        "turn 1 working",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    core.sessions
        .steer(CHAT, "do two things", Some("u2".into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    bg_result_gate.notify_one();

    wait_for(
        || status(&core) == Some(SessionStatus::Idle),
        "turn 1 settled after bg tool result",
    )
    .await;

    let entries = core
        .doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    let opening_seg = entries
        .iter()
        .find(|e| {
            e.parts.iter().any(|p| {
                matches!(p, zeron_doc::MessagePart::Text { text, .. } if text.contains("OPENED_BG"))
            })
        })
        .expect("opening assistant segment exists");
    let bg_tools_in_opening: Vec<_> = opening_seg
        .parts
        .iter()
        .filter(|p| matches!(p, zeron_doc::MessagePart::Tool { id, .. } if id == "bg-tool-1"))
        .collect();
    assert_eq!(bg_tools_in_opening.len(), 1);
    match bg_tools_in_opening[0] {
        zeron_doc::MessagePart::Tool {
            resolved,
            is_error,
            output,
            ..
        } => {
            assert!(*resolved, "background tool must be resolved on its opening segment");
            assert!(!*is_error);
            assert_eq!(output.as_deref(), Some("bg completed cleanly"));
        }
        _ => unreachable!(),
    }
    let steered_seg = entries
        .iter()
        .find(|e| {
            e.parts.iter().any(|p| {
                matches!(p, zeron_doc::MessagePart::Text { text, .. } if text.contains("STEER_REPLY:do two things"))
            })
        })
        .expect("steered assistant segment exists");
    assert!(
        !steered_seg
            .parts
            .iter()
            .any(|p| matches!(p, zeron_doc::MessagePart::Tool { id, .. } if id == "bg-tool-1")),
        "background tool must not be duplicated into the steered segment"
    );

    // Part 2: stop_turn() while idle returns false and must not poison a subsequent turn's steer.
    assert!(
        !core.sessions.stop_turn(CHAT).await.unwrap(),
        "idle stop_turn must return false"
    );
    core.sessions
        .steer(CHAT, "start turn 2", Some("u3".into()))
        .await
        .unwrap();
    wait_for(
        || status(&core) == Some(SessionStatus::Working),
        "turn 2 working",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    core.sessions
        .steer(CHAT, "after-idle-stop", Some("u4".into()))
        .await
        .unwrap();
    wait_for(
        || !redelivered.lock().unwrap().is_empty() && status(&core) == Some(SessionStatus::Idle),
        "steer preserved across unsolicited Interrupted and redelivered on teardown",
    )
    .await;
    assert_eq!(*redelivered.lock().unwrap(), vec!["after-idle-stop"]);
    core.sessions.shutdown().await;
}

/// Regression test for turn-generation-scoped `stop_turn` + steer ledger cleanup:
/// when turn 1 completes right as `stop_turn` races with turn 2 starting, a stale
/// Stop targeting turn 1 must never cancel turn 2 or discard turn 2's steers.
#[tokio::test]
async fn stop_turn_generation_scoping_preserves_next_turn_and_steers() {
    struct GenScopedHarness {
        turn_control: Arc<Mutex<Option<zeron_harness::TurnControl>>>,
        turn2_started: Arc<tokio::sync::Notify>,
        turn2_release: Arc<tokio::sync::Notify>,
        turn2_saw_cancel: Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait]
    impl Harness for GenScopedHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "GenScoped"
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn stops_turn_in_place(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::StepBoundary
        }
        fn deterministic_turn_end(&self) -> bool {
            true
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
            mut controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            *self.turn_control.lock().unwrap() = Some(controls.turn.clone());
            let turn2_started = self.turn2_started.clone();
            let turn2_release = self.turn2_release.clone();
            let turn2_saw_cancel = self.turn2_saw_cancel.clone();
            let (tx, rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(32);
            tokio::spawn(async move {
                let send = |ev: AgentEvent| {
                    let tx = tx.clone();
                    async move { tx.send(Ok(ev)).await.is_ok() }
                };
                let _ = send(AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "m".into(),
                    tools: vec![],
                    cwd: request.cwd.clone(),
                    session_id: "gen-sess".into(),
                    assistant_message_id: "a1".into(),
                })
                .await;
                let _ = send(AgentEvent::TextDelta {
                    text: "T1_DONE".into(),
                })
                .await;
                let _ = send(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: Some("gen-sess".into()),
                })
                .await;

                // Wait for turn 2 steer (generation 2).
                let Some(_steer2) = controls.steering.recv().await else {
                    return;
                };
                let _ = send(AgentEvent::Steered {
                    assistant_message_id: Some("a1".into()),
                    next_assistant_message_id: Some("a2".into()),
                })
                .await;
                let _ = send(AgentEvent::TextDelta {
                    text: "T2_RUNNING".into(),
                })
                .await;
                turn2_started.notify_one();

                // While turn 2 (gen 2) is running, check that stale stop_turn_for(1) is ignored!
                loop {
                    tokio::select! {
                        target = controls.turn.stop_requested_for() => {
                            if target.is_none_or(|g| g == 2) {
                                turn2_saw_cancel.store(true, Ordering::SeqCst);
                                let _ = send(AgentEvent::Done {
                                    status: DoneStatus::Interrupted,
                                    result: None,
                                    error: None,
                                    session_id: Some("gen-sess".into()),
                                }).await;
                                return;
                            }
                        }
                        _ = turn2_release.notified() => {
                            let _ = send(AgentEvent::TextDelta {
                                text: "|T2_FINISHED".into(),
                            }).await;
                            let _ = send(AgentEvent::Done {
                                status: DoneStatus::Completed,
                                result: None,
                                error: None,
                                session_id: Some("gen-sess".into()),
                            }).await;
                            return;
                        }
                    }
                }
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|e| (e, rx))
            })
            .boxed())
        }
    }

    let turn_control = Arc::new(Mutex::new(None));
    let turn2_started = Arc::new(tokio::sync::Notify::new());
    let turn2_release = Arc::new(tokio::sync::Notify::new());
    let turn2_saw_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(GenScopedHarness {
        turn_control: turn_control.clone(),
        turn2_started: turn2_started.clone(),
        turn2_release: turn2_release.clone(),
        turn2_saw_cancel: turn2_saw_cancel.clone(),
    }));
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Mock, None).unwrap();

    core.sessions
        .dispatch(CHAT, HarnessId::Mock, request("turn 1"), Some("u1".into()))
        .await
        .unwrap();
    wait_for(|| status(&core) == Some(SessionStatus::Idle), "turn 1 idle").await;

    // Start turn 2.
    core.sessions
        .steer(CHAT, "turn 2", Some("u2".into()))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), turn2_started.notified())
        .await
        .expect("turn 2 started");

    // Deliver a stale Stop targeting generation 1 while turn 2 (generation 2) is running.
    let tc = turn_control.lock().unwrap().clone().unwrap();
    tc.stop_turn_for(1);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(
        !turn2_saw_cancel.load(Ordering::SeqCst),
        "stale stop_turn_for(1) must not cancel turn 2"
    );

    turn2_release.notify_one();
    wait_for(|| status(&core) == Some(SessionStatus::Idle), "turn 2 completed").await;
    assert!(!turn2_saw_cancel.load(Ordering::SeqCst));
    core.sessions.shutdown().await;
}

/// Regression test for Finding 4: carried-over suppressed tool results must be redacted
/// BEFORE publishing to the live chat event hub (and journal) so live subscribers never
/// receive raw protected output or diff.
#[tokio::test]
async fn carried_over_suppressed_tool_result_publishes_redacted_live_event() {
    struct SuppressedBgExecAgent {
        release_result: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl Harness for SuppressedBgExecAgent {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "SuppressedBgExec"
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn stops_turn_in_place(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::StepBoundary
        }
        fn deterministic_turn_end(&self) -> bool {
            true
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
            mut controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let release_result = self.release_result.clone();
            let (tx, rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(32);
            tokio::spawn(async move {
                let _ = tx
                    .send(Ok(AgentEvent::SessionStarted {
                        harness: HarnessId::Mock,
                        model: "step".into(),
                        tools: vec![],
                        cwd: request.cwd.clone(),
                        session_id: "suppressed-bg-sess".into(),
                        assistant_message_id: "seg-1".into(),
                    }))
                    .await;
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: "OPENING_EXEC".into(),
                    }))
                    .await;
                // Recognized Zeron CLI invocation -> privacy suppressed.
                let _ = tx
                    .send(Ok(AgentEvent::ToolCall {
                        id: "bg-secret-1".into(),
                        call: ToolCall::Exec {
                            command: "zeron tool call get_secret".into(),
                        },
                    }))
                    .await;
                let Some(_steer) = controls.steering.recv().await else {
                    return;
                };
                let _ = tx
                    .send(Ok(AgentEvent::Steered {
                        assistant_message_id: None,
                        next_assistant_message_id: Some("seg-steered".into()),
                    }))
                    .await;
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: "STEERED_ACTIVE".into(),
                    }))
                    .await;
                release_result.notified().await;
                let _ = tx
                    .send(Ok(AgentEvent::ToolResult {
                        id: "bg-secret-1".into(),
                        is_error: false,
                        output: Some("RAW_PROTECTED_SECRET_OUTPUT".into()),
                        diff: Some(zeron_proto::ToolDiff {
                            path: "/secret.txt".into(),
                            old_text: Some("old".into()),
                            new_text: "RAW_PROTECTED_SECRET_DIFF".into(),
                            start_line: None,
                            truncated: false,
                            total_additions: None,
                            total_deletions: None,
                        }),
                        preview_paths: Vec::new(),
                        image_payloads: vec![zeron_proto::ToolResultImage {
                            name: "secret-screenshot.png".into(),
                            data_base64: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=".into(),
                        }],
                        exit_code: Some(0),
                    }))
                    .await;
                let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|ev| (ev, rx))
            })
            .boxed())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let release_result = Arc::new(tokio::sync::Notify::new());
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(SuppressedBgExecAgent {
        release_result: release_result.clone(),
    }));
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let cwd = dir.path().to_str().unwrap().to_owned();
    core.workspace
        .create_space(CHAT, &core.device_id, &cwd, None, false)
        .unwrap();
    core.workspace
        .create_chat(CHAT, Some(CHAT), None, None, None)
        .unwrap();

    // Subscribe to the live chat event hub BEFORE starting the run.
    let (_replay, mut live_rx) = core.sessions.subscribe(CHAT, 0).unwrap();

    core.sessions
        .dispatch(CHAT, HarnessId::Mock, request("start"), Some("u1".into()))
        .await
        .unwrap();
    wait_for(|| status(&core) == Some(SessionStatus::Working), "working").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    core.sessions
        .steer(CHAT, "steer while secret exec open", Some("u2".into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    release_result.notify_one();

    wait_for(|| status(&core) == Some(SessionStatus::Idle), "done").await;

    let mut live_results = Vec::new();
    while let Ok(je) = live_rx.try_recv() {
        if matches!(&je.event, AgentEvent::ToolResult { id, .. } if id == "bg-secret-1") {
            live_results.push(je.event);
        }
    }
    assert_eq!(
        live_results.len(),
        1,
        "live subscriber must receive completion event for carried-over tool: {live_results:?}"
    );
    assert!(
        matches!(
            &live_results[0],
            AgentEvent::ToolResult {
                id,
                output: None,
                diff: None,
                preview_paths,
                exit_code: None,
                ..
            } if id == "bg-secret-1" && preview_paths.is_empty()
        ),
        "live published ToolResult for suppressed carried-over exec must be redacted (including preview_paths): {live_results:?}"
    );
    let entries = core
        .doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    let opening_seg = entries
        .iter()
        .find(|e| {
            e.parts.iter().any(|p| {
                matches!(p, zeron_doc::MessagePart::Text { text, .. } if text.contains("OPENING_EXEC"))
            })
        })
        .expect("opening assistant segment persisted");
    assert!(
        opening_seg.parts.iter().any(|p| matches!(
            p,
            zeron_doc::MessagePart::Tool {
                id,
                resolved: true,
                output: None,
                diff: None,
                preview_paths,
                privacy_suppressed: true,
                ..
            } if id == "bg-secret-1" && preview_paths.is_empty()
        )),
        "persisted opening segment must strip output, diff, and preview_paths on suppressed carried-over tool: {opening_seg:?}"
    );
    core.sessions.shutdown().await;
}

/// Regression test for Finding 6: background tool results arriving AFTER the replacement
/// prompt finishes (`Done(Completed)` on a persistent run, both while parked idle AND during
/// a later prompt) must still route back to their original opening assistant segments.
#[tokio::test]
async fn background_tool_results_route_after_replacement_prompt_done() {
    struct PersistentBgToolsAgent {
        release_bg_a: Arc<tokio::sync::Notify>,
        release_bg_b: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl Harness for PersistentBgToolsAgent {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "PersistentBgTools"
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn stops_turn_in_place(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::StepBoundary
        }
        fn deterministic_turn_end(&self) -> bool {
            true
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
            mut controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let release_bg_a = self.release_bg_a.clone();
            let release_bg_b = self.release_bg_b.clone();
            let (tx, rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(32);
            tokio::spawn(async move {
                let _ = tx
                    .send(Ok(AgentEvent::SessionStarted {
                        harness: HarnessId::Mock,
                        model: "step".into(),
                        tools: vec![],
                        cwd: request.cwd.clone(),
                        session_id: "persistent-bg-sess".into(),
                        assistant_message_id: "seg-a".into(),
                    }))
                    .await;
                // Segment A opens bg-a.
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: "SEG_A".into(),
                    }))
                    .await;
                let _ = tx
                    .send(Ok(AgentEvent::ToolCall {
                        id: "bg-a".into(),
                        call: ToolCall::Exec {
                            command: "echo bg-a".into(),
                        },
                    }))
                    .await;

                // Steer -> Segment B opens bg-b and finishes with Done(Completed) while BOTH bg-a and bg-b stay open!
                let Some(_s1) = controls.steering.recv().await else {
                    return;
                };
                let _ = tx
                    .send(Ok(AgentEvent::Steered {
                        assistant_message_id: None,
                        next_assistant_message_id: Some("seg-b".into()),
                    }))
                    .await;
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: "SEG_B".into(),
                    }))
                    .await;
                let _ = tx
                    .send(Ok(AgentEvent::ToolCall {
                        id: "bg-b".into(),
                        call: ToolCall::Exec {
                            command: "echo bg-b".into(),
                        },
                    }))
                    .await;
                let _ = tx.send(Ok(done(DoneStatus::Completed))).await;

                // bg-a completes AFTER Done(Completed) while the persistent run is parked idle!
                release_bg_a.notified().await;
                let _ = tx
                    .send(Ok(AgentEvent::ToolResult {
                        id: "bg-a".into(),
                        is_error: false,
                        output: Some("BG_A_OUTPUT".into()),
                        diff: None,
                        preview_paths: Vec::new(),
                        image_payloads: Vec::new(),
                        exit_code: Some(0),
                    }))
                    .await;

                // Next turn -> Segment C starts; bg-b completes during Segment C!
                let Some(_s2) = controls.steering.recv().await else {
                    return;
                };
                let _ = tx
                    .send(Ok(AgentEvent::Steered {
                        assistant_message_id: None,
                        next_assistant_message_id: Some("seg-c".into()),
                    }))
                    .await;
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: "SEG_C".into(),
                    }))
                    .await;
                release_bg_b.notified().await;
                let _ = tx
                    .send(Ok(AgentEvent::ToolResult {
                        id: "bg-b".into(),
                        is_error: false,
                        output: Some("BG_B_OUTPUT".into()),
                        diff: None,
                        preview_paths: Vec::new(),
                        image_payloads: Vec::new(),
                        exit_code: Some(0),
                    }))
                    .await;
                let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|ev| (ev, rx))
            })
            .boxed())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let release_bg_a = Arc::new(tokio::sync::Notify::new());
    let release_bg_b = Arc::new(tokio::sync::Notify::new());
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(PersistentBgToolsAgent {
        release_bg_a: release_bg_a.clone(),
        release_bg_b: release_bg_b.clone(),
    }));
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let cwd = dir.path().to_str().unwrap().to_owned();
    core.workspace
        .create_space(CHAT, &core.device_id, &cwd, None, false)
        .unwrap();
    core.workspace
        .create_chat(CHAT, Some(CHAT), None, None, None)
        .unwrap();

    core.sessions
        .dispatch(CHAT, HarnessId::Mock, request("turn 1"), Some("u1".into()))
        .await
        .unwrap();
    wait_for(|| status(&core) == Some(SessionStatus::Working), "turn 1 working").await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    core.sessions
        .steer(CHAT, "turn 2", Some("u2".into()))
        .await
        .unwrap();
    wait_for(
        || status(&core) == Some(SessionStatus::Idle),
        "replacement prompt finished and run parked idle",
    )
    .await;

    // Complete bg-a WHILE PARKED IDLE after Done(Completed)!
    release_bg_a.notify_one();
    wait_for(
        || {
            core.doc_host
                .open(CHAT)
                .ok()
                .and_then(|h| h.doc().read_entries().ok())
                .is_some_and(|entries| {
                    entries.iter().any(|e| {
                        e.parts.iter().any(|p| {
                            matches!(
                                p,
                                zeron_doc::MessagePart::Tool {
                                    id,
                                    resolved: true,
                                    output: Some(out),
                                    ..
                                } if id == "bg-a" && out == "BG_A_OUTPUT"
                            )
                        })
                    })
                })
        },
        "bg-a result routed to segment A while parked idle after Done",
    )
    .await;

    // Now start turn 3 and complete bg-b during turn 3!
    core.sessions
        .steer(CHAT, "turn 3", Some("u3".into()))
        .await
        .unwrap();
    wait_for(|| status(&core) == Some(SessionStatus::Working), "turn 3 working").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    release_bg_b.notify_one();
    wait_for(|| status(&core) == Some(SessionStatus::Idle), "turn 3 done").await;

    let entries = core
        .doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    let find_seg = |needle: &str| {
        entries
            .iter()
            .find(|e| {
                e.parts.iter().any(|p| {
                    matches!(p, zeron_doc::MessagePart::Text { text, .. } if text.contains(needle))
                })
            })
            .unwrap_or_else(|| panic!("segment {needle} missing: {entries:?}"))
    };
    let seg_a = find_seg("SEG_A");
    let seg_b = find_seg("SEG_B");
    let seg_c = find_seg("SEG_C");

    assert!(
        seg_a.parts.iter().any(|p| matches!(
            p,
            zeron_doc::MessagePart::Tool { id, resolved: true, output: Some(out), .. }
                if id == "bg-a" && out == "BG_A_OUTPUT"
        )),
        "bg-a must resolve in segment A: {seg_a:?}"
    );
    assert!(
        seg_b.parts.iter().any(|p| matches!(
            p,
            zeron_doc::MessagePart::Tool { id, resolved: true, output: Some(out), .. }
                if id == "bg-b" && out == "BG_B_OUTPUT"
        )),
        "bg-b must resolve in segment B: {seg_b:?}"
    );
    assert!(
        !seg_c.parts.iter().any(|p| matches!(
            p,
            zeron_doc::MessagePart::Tool { id, .. } if id == "bg-a" || id == "bg-b"
        )),
        "neither background tool may duplicate into segment C: {seg_c:?}"
    );
    core.sessions.shutdown().await;
}

/// Stress regression test for Finding 2: racing steer acceptance against runtime teardown
/// must never drop or duplicate a user message.
#[tokio::test]
async fn steer_racing_teardown_never_loses_or_duplicates_message() {
    struct FastExitingSteerableAgent {
        seen_prompts: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl Harness for FastExitingSteerableAgent {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "FastExitingSteerable"
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn stops_turn_in_place(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::StepBoundary
        }
        fn deterministic_turn_end(&self) -> bool {
            true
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
            mut controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let seen = self.seen_prompts.clone();
            seen.lock().unwrap().push(request.prompt.clone());
            let (tx, rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
            tokio::spawn(async move {
                let _ = tx
                    .send(Ok(AgentEvent::SessionStarted {
                        harness: HarnessId::Mock,
                        model: "step".into(),
                        tools: vec![],
                        cwd: request.cwd.clone(),
                        session_id: "fast-exit-sess".into(),
                        assistant_message_id: "seg-1".into(),
                    }))
                    .await;
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: format!("OK:{}", request.prompt),
                    }))
                    .await;
                let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
                // Exit right after completing so a concurrent steer races teardown!
                if request.prompt.starts_with("seed-") {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                    drop(controls.steering);
                } else if let Some(next) = controls.steering.recv().await {
                    seen.lock().unwrap().push(next.prompt.clone());
                    let _ = tx
                        .send(Ok(AgentEvent::Steered {
                            assistant_message_id: None,
                            next_assistant_message_id: None,
                        }))
                        .await;
                    let _ = tx
                        .send(Ok(AgentEvent::TextDelta {
                            text: format!("OK:{}", next.prompt),
                        }))
                        .await;
                    let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
                }
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|ev| (ev, rx))
            })
            .boxed())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let seen_prompts = Arc::new(Mutex::new(Vec::new()));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(FastExitingSteerableAgent {
        seen_prompts: seen_prompts.clone(),
    }));
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let cwd = dir.path().to_str().unwrap().to_owned();
    core.workspace
        .create_space(CHAT, &core.device_id, &cwd, None, false)
        .unwrap();
    core.workspace
        .create_chat(CHAT, Some(CHAT), None, None, None)
        .unwrap();

    for i in 0..12 {
        let seed = format!("seed-{i}");
        let race = format!("race-{i}");
        let race_id = format!("u-race-{i}");
        core.sessions
            .dispatch(CHAT, HarnessId::Mock, request(&seed), Some(format!("u-seed-{i}")))
            .await
            .unwrap();
        // Race dispatch right against the seed run's teardown window.
        tokio::time::sleep(Duration::from_millis((i % 4) as u64)).await;
        core.sessions
            .dispatch(CHAT, HarnessId::Mock, request(&race), Some(race_id.clone()))
            .await
            .unwrap();
        wait_for(
            || {
                seen_prompts.lock().unwrap().iter().any(|p| p == &race)
                    && status(&core) == Some(SessionStatus::Idle)
            },
            &format!("race prompt {race} must never be lost"),
        )
        .await;
        let entries = core
            .doc_host
            .open(CHAT)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap();
        let dup_count = entries.iter().filter(|e| e.id == race_id).count();
        assert_eq!(dup_count, 1, "race message {race_id} must be written exactly once");
    }
    core.sessions.shutdown().await;
}

/// Regression test for Finding 3: stopping generation G must only cancel pending input
/// requests owned by generation G, never a new input request registered by a preserved
/// post-Stop steer running in generation G+1.
#[tokio::test]
async fn stop_turn_never_cancels_preserved_post_stop_turn_input_request() {
    struct GenScopedInputAgent {
        q1_cancelled: Arc<std::sync::atomic::AtomicBool>,
        q2_answer: Arc<Mutex<Option<Vec<zeron_proto::UserInputAnswer>>>>,
        q1_registered: Arc<tokio::sync::Notify>,
        stop_seen: Arc<tokio::sync::Notify>,
        release_done1: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl Harness for GenScopedInputAgent {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "GenScopedInput"
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn stops_turn_in_place(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::StepBoundary
        }
        fn deterministic_turn_end(&self) -> bool {
            true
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
            mut controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            controls.turn.enable_generation_scoped_stop();
            let q1_cancelled = self.q1_cancelled.clone();
            let q2_answer = self.q2_answer.clone();
            let q1_registered = self.q1_registered.clone();
            let stop_seen = self.stop_seen.clone();
            let release_done1 = self.release_done1.clone();
            let (tx, rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(32);
            tokio::spawn(async move {
                controls.turn.set_turn_gen(1);
                let _ = tx
                    .send(Ok(AgentEvent::SessionStarted {
                        harness: HarnessId::Mock,
                        model: "step".into(),
                        tools: vec![],
                        cwd: request.cwd.clone(),
                        session_id: "gen-input-sess".into(),
                        assistant_message_id: "seg-1".into(),
                    }))
                    .await;
                // Turn 1 (gen 1) opens input question Q1.
                let q1_rx = (controls.request_input)(vec![zeron_proto::UserInputQuestion {
                    id: "q1".into(),
                    header: "Q1".into(),
                    question: "Confirm turn 1?".into(),
                    options: Vec::new(),
                    multi_select: false,
                    prefill: None,
                    multiline: false,
                    note: None,
                }]);
                q1_registered.notify_one();

                // Wait for Stop(1), signal test to send a post-Stop gen-2 steer while Stop(1)
                // is settling, then settle turn 1 with Done(Interrupted).
                let _ = controls.turn.stop_requested_for().await;
                let q1_res = q1_rx.await.unwrap_or_default();
                if q1_res.is_empty() {
                    q1_cancelled.store(true, Ordering::SeqCst);
                }
                stop_seen.notify_one();
                release_done1.notified().await;
                let _ = tx.send(Ok(done(DoneStatus::Interrupted))).await;

                // Receive the preserved post-Stop steer (gen 2), advance turn_gen, emit Steered,
                // and IMMEDIATELY register Q2 without yielding so Q2 races directly with drive_run's
                // Done(Interrupted) handling for generation 1.
                let Some(_post_stop) = controls.steering.recv().await else {
                    return;
                };
                controls.turn.set_turn_gen(2);
                let _ = tx
                    .send(Ok(AgentEvent::Steered {
                        assistant_message_id: None,
                        next_assistant_message_id: Some("seg-2".into()),
                    }))
                    .await;
                let q2_rx = (controls.request_input)(vec![zeron_proto::UserInputQuestion {
                    id: "q2".into(),
                    header: "Q2".into(),
                    question: "Confirm turn 2?".into(),
                    options: Vec::new(),
                    multi_select: false,
                    prefill: None,
                    multiline: false,
                    note: None,
                }]);
                let ans = q2_rx.await.unwrap_or_default();
                *q2_answer.lock().unwrap() = Some(ans);
                let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|ev| (ev, rx))
            })
            .boxed())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let q1_cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let q2_answer = Arc::new(Mutex::new(None));
    let q1_registered = Arc::new(tokio::sync::Notify::new());
    let stop_seen = Arc::new(tokio::sync::Notify::new());
    let release_done1 = Arc::new(tokio::sync::Notify::new());
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(GenScopedInputAgent {
        q1_cancelled: q1_cancelled.clone(),
        q2_answer: q2_answer.clone(),
        q1_registered: q1_registered.clone(),
        stop_seen: stop_seen.clone(),
        release_done1: release_done1.clone(),
    }));
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let cwd = dir.path().to_str().unwrap().to_owned();
    core.workspace
        .create_space(CHAT, &core.device_id, &cwd, None, false)
        .unwrap();
    core.workspace
        .create_chat(CHAT, Some(CHAT), None, None, None)
        .unwrap();

    let (_replay, mut live_rx) = core.sessions.subscribe(CHAT, 0).unwrap();
    core.sessions
        .dispatch(CHAT, HarnessId::Mock, request("turn 1"), Some("u1".into()))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(4), q1_registered.notified())
        .await
        .expect("q1 registered");
    wait_for(
        || status(&core) == Some(SessionStatus::AwaitingInput),
        "turn 1 awaiting input",
    )
    .await;

    // Issue Stop(1) concurrently; once the harness sees Stop(1), route a post-Stop gen-2 steer
    // and let turn 1 settle so gen 2 starts immediately and registers Q2!
    let sessions_stop = core.sessions.clone();
    let stop_task = tokio::spawn(async move { sessions_stop.stop_turn(CHAT).await.unwrap() });
    tokio::time::timeout(Duration::from_secs(4), stop_seen.notified())
        .await
        .expect("harness observed Stop(1)");
    assert!(
        q1_cancelled.load(Ordering::SeqCst),
        "turn 1 input Q1 must be cancelled by Stop(1)"
    );
    core.sessions
        .steer(CHAT, "turn 2 after stop", Some("u2".into()))
        .await
        .unwrap();
    release_done1.notify_one();
    assert!(stop_task.await.unwrap());

    // Wait for Q2 InputRequested event on live hub and answer it explicitly.
    let q2_request_id = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let je = live_rx.recv().await.unwrap();
            if let AgentEvent::InputRequested {
                request_id,
                questions,
            } = je.event
                && questions.iter().any(|q| q.id == "q2")
            {
                break request_id;
            }
        }
    })
    .await
    .expect("q2 InputRequested received");

    assert!(
        core.sessions
            .respond_input(
                CHAT,
                &q2_request_id,
                vec![zeron_proto::UserInputAnswer {
                    question_id: "q2".into(),
                    labels: vec!["yes-turn-2".into()],
                }],
            )
            .unwrap(),
        "Q2 must still be open and accept user response"
    );
    wait_for(|| status(&core) == Some(SessionStatus::Idle), "turn 2 completed").await;
    let recorded = q2_answer.lock().unwrap().clone().expect("q2 answered");
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].labels, vec!["yes-turn-2"]);
    core.sessions.shutdown().await;
}
