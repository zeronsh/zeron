use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use tokio::sync::mpsc;

use zeron_engine::sessions::{AGENT_IDLE_STOP, UNWATCHED_IDLE_STOP};
use zeron_engine::{EngineCore, HarnessRegistry};
use zeron_harness::{Harness, HarnessError, RunControls, TurnControl};
use zeron_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode, ToolCall,
};

const CHAT: &str = "chat-idle-stop";

#[derive(Default)]
struct Ledger {
    spawns: AtomicUsize,
    kills: AtomicUsize,
    resumes: Mutex<Vec<Option<String>>>,
    prompts: Mutex<Vec<String>>,
    turn: Mutex<Option<TurnControl>>,
    mcp: Mutex<Vec<Option<zeron_proto::McpServer>>>,
    envs: Mutex<Vec<std::collections::BTreeMap<String, String>>>,
    launch_policies: Mutex<Vec<bool>>,
    live_configs: Mutex<Vec<RunRequest>>,
    instructions: Mutex<Vec<Option<String>>>,
    process: Mutex<Option<u32>>,
    wake: Mutex<Option<mpsc::UnboundedSender<String>>>,
    warm: Mutex<Vec<String>>,
    warm_ended: Mutex<Vec<String>>,
}

struct Agent {
    id: HarnessId,
    ledger: Arc<Ledger>,
    stops_when_idle: bool,
}

fn done() -> AgentEvent {
    AgentEvent::Done {
        status: DoneStatus::Completed,
        result: None,
        error: None,
        session_id: Some("provider-session".into()),
    }
}

#[async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn display_name(&self) -> &str {
        "Agent"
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
    fn wakes_on_background(&self) -> bool {
        true
    }
    fn stops_when_idle(&self) -> bool {
        self.stops_when_idle
    }
    fn same_runtime(&self, live: &RunRequest, next: &RunRequest) -> bool {
        if self.id == HarnessId::Droid {
            return zeron_harness::DroidHarness::new().same_runtime(live, next);
        }
        live.model == next.model
            && live.reasoning == next.reasoning
            && zeron_harness::same_model_options(&live.model_options, &next.model_options)
            && live.cwd == next.cwd
            && live.access == next.access
            && live.plan == next.plan
    }
    fn reconfigures_in_place(&self, live: &RunRequest, next: &RunRequest) -> bool {
        self.id == HarnessId::Droid
            && zeron_harness::DroidHarness::new().reconfigures_in_place(live, next)
    }
    fn configured_mcp_servers(
        &self,
        request: &RunRequest,
    ) -> Vec<zeron_harness::process::KnownServer> {
        if !request.env.contains_key("CLAUDE_CONFIG_DIR") {
            return Vec::new();
        }
        zeron_harness::claude::configured_mcp_servers(
            &request.env,
            std::path::Path::new(&request.cwd),
        )
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    fn prewarms(&self) -> bool {
        true
    }
    async fn prewarm(&self, key: &str, _request: RunRequest) -> Result<(), HarnessError> {
        self.ledger.warm.lock().unwrap().push(key.to_owned());
        Ok(())
    }
    async fn discard_warm(&self, key: &str) {
        let mut warm = self.ledger.warm.lock().unwrap();
        if let Some(at) = warm.iter().position(|k| k == key) {
            warm.remove(at);
            self.ledger.warm_ended.lock().unwrap().push(key.to_owned());
        }
    }
    async fn run(
        &self,
        request: RunRequest,
        mut controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let ledger = self.ledger.clone();
        ledger.spawns.fetch_add(1, Ordering::SeqCst);
        ledger.resumes.lock().unwrap().push(request.resume.clone());
        ledger.mcp.lock().unwrap().push(request.mcp.clone());
        ledger.envs.lock().unwrap().push(request.env.clone());
        ledger
            .launch_policies
            .lock()
            .unwrap()
            .push(request.disable_native_subagents);
        ledger
            .instructions
            .lock()
            .unwrap()
            .push(request.system_instructions.clone());
        *ledger.turn.lock().unwrap() = Some(controls.turn.clone());
        controls.turn.set_agent_pid(*ledger.process.lock().unwrap());
        let (tx, rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(64);
        let harness = self.id;
        tokio::spawn(async move {
            let turn = controls.turn.clone();
            let send = |event: AgentEvent| {
                let tx = tx.clone();
                async move { tx.send(Ok(event)).await.is_ok() }
            };
            let answer = |prompt: String| {
                let ledger = ledger.clone();
                let turn = turn.clone();
                let send = send.clone();
                async move {
                    ledger.prompts.lock().unwrap().push(prompt.clone());
                    if prompt.contains("bg") {
                        turn.set_background(1);
                    }
                    for (n, word) in prompt.split_whitespace().enumerate() {
                        let id = format!("t-{n}-{word}");
                        let (name, input, output) = if let Some(delay) = word.strip_prefix("wake:")
                        {
                            let input = match delay.parse::<u64>() {
                                Ok(secs) => serde_json::json!({ "delaySeconds": secs }),
                                Err(_) => serde_json::json!({ "stop": true }),
                            };
                            ("ScheduleWakeup", input, "Scheduled".to_owned())
                        } else if let Some(cron) = word.strip_prefix("cron:") {
                            (
                                "CronCreate",
                                serde_json::json!({ "cron": "*/5 * * * *" }),
                                format!("Scheduled recurring job {cron} (*/5 * * * *)"),
                            )
                        } else if let Some(cron) = word.strip_prefix("uncron:") {
                            (
                                "CronDelete",
                                serde_json::json!({ "id": cron }),
                                format!("Cancelled job {cron}"),
                            )
                        } else {
                            continue;
                        };
                        let call = AgentEvent::ToolCall {
                            id: id.clone(),
                            call: ToolCall::Unknown {
                                name: name.into(),
                                input: Some(input),
                            },
                        };
                        let result = AgentEvent::ToolResult {
                            id,
                            is_error: false,
                            output: Some(output),
                            diff: None,
                            preview_paths: Vec::new(),
                            image_payloads: Vec::new(),
                            exit_code: None,
                        };
                        if !send(call).await || !send(result).await {
                            return false;
                        }
                    }
                    if prompt.contains("wake")
                        && !prompt.contains("wake:")
                        && !send(AgentEvent::ToolCall {
                            id: "t-wake".into(),
                            call: ToolCall::Unknown {
                                name: "ScheduleWakeup".into(),
                                input: None,
                            },
                        })
                        .await
                    {
                        return false;
                    }
                    send(AgentEvent::TextDelta {
                        text: format!("on it: {prompt}"),
                    })
                    .await
                        && send(done()).await
                }
            };
            let _ = send(AgentEvent::SessionStarted {
                harness,
                model: "agent".into(),
                tools: vec![],
                cwd: request.cwd.clone(),
                session_id: "provider-session".into(),
                assistant_message_id: "a0".into(),
            })
            .await;
            if harness == HarnessId::Droid && request.prompt == "running-discard" {
                ledger.prompts.lock().unwrap().push(request.prompt.clone());
                if !send(AgentEvent::TextDelta {
                    text: "first turn".into(),
                })
                .await
                {
                    return;
                }
            } else if !answer(request.prompt.clone()).await {
                return;
            }
            let (wake_tx, mut wakes) = mpsc::unbounded_channel::<String>();
            *ledger.wake.lock().unwrap() = Some(wake_tx);
            loop {
                tokio::select! {
                    biased;
                    Some(prompt) = wakes.recv() => {
                        turn.note_wake();
                        if !answer(prompt).await {
                            return;
                        }
                    }
                    _ = controls.interrupt.cancelled() => {
                        ledger.kills.fetch_add(1, Ordering::SeqCst);
                        let _ = tx.send(Ok(AgentEvent::Done {
                            status: DoneStatus::Interrupted,
                            result: None,
                            error: None,
                            session_id: None,
                        })).await;
                        return;
                    }
                    steer = controls.steering.recv() => {
                        let Some(steer) = steer else { return };
                        if harness == HarnessId::Droid
                            && matches!(steer.prompt.as_str(), "discard fixture" | "late discard fixture")
                        {
                            if let Some(message_id) = steer.message_id {
                                let rejected = AgentEvent::SteerRejected { message_id };
                                let (first, second) = if steer.prompt == "late discard fixture" {
                                    (done(), rejected)
                                } else {
                                    (rejected, done())
                                };
                                if !send(first).await || !send(second).await {
                                    return;
                                }
                            }
                            continue;
                        }
                        if let Some(config) = steer.config {
                            ledger.live_configs.lock().unwrap().push(*config);
                        }
                        let boundary = AgentEvent::Steered {
                            assistant_message_id: None,
                            next_assistant_message_id: None,
                        };
                        if !send(boundary).await || !answer(steer.prompt.clone()).await {
                            return;
                        }
                    }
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

fn rig(stops_when_idle: bool) -> Rig {
    rig_for(HarnessId::Mock, stops_when_idle)
}

fn rig_for(id: HarnessId, stops_when_idle: bool) -> Rig {
    let ledger = Arc::new(Ledger::default());
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Agent {
        id,
        ledger: ledger.clone(),
        stops_when_idle,
    }));
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(dir.path(), Arc::new(registry), id, None)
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
        model: Some("agent-1".into()),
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

impl Rig {
    async fn send(&self, prompt: &str) {
        self.send_request(request(prompt)).await;
    }

    async fn send_request(&self, request: RunRequest) {
        let before = self.ledger.prompts.lock().unwrap().len();
        self.core
            .sessions
            .dispatch(
                CHAT,
                request.harness.unwrap_or(HarnessId::Mock),
                request,
                None,
            )
            .await
            .unwrap();
        wait_for(
            || {
                self.core.sessions.session_status(CHAT).map(|s| s.status)
                    == Some(SessionStatus::Idle)
                    && self.ledger.prompts.lock().unwrap().len() > before
            },
            "the turn to park",
        )
        .await;
    }

    async fn wake_turn(&self, prompt: &str) {
        let before = self.ledger.prompts.lock().unwrap().len();
        let wake = self.ledger.wake.lock().unwrap().clone().unwrap();
        wake.send(prompt.into()).unwrap();
        wait_for(
            || {
                self.ledger.prompts.lock().unwrap().len() > before
                    && self.core.sessions.session_status(CHAT).map(|s| s.status)
                        == Some(SessionStatus::Idle)
            },
            "the wake turn to park",
        )
        .await;
    }

    fn live(&self) -> bool {
        self.core.sessions.live_run_steerable(CHAT)
    }

    fn kills(&self) -> usize {
        self.ledger.kills.load(Ordering::SeqCst)
    }

    async fn stopped(&self) {
        wait_for(
            || self.kills() == 1 && !self.live(),
            "the idle agent to be stopped",
        )
        .await;
    }
}

#[tokio::test]
async fn droid_routes_unstamped_settings_into_a_stamped_session() {
    let rig = rig_for(HarnessId::Droid, false);
    rig.core
        .sessions
        .serve_mcp_endpoint(rig.core.rpc_service())
        .await
        .unwrap();
    rig.core.sessions.set_cli_shim_ready(true);
    let mut first = request("first");
    first.harness = Some(HarnessId::Droid);
    rig.send_request(first).await;
    let mut second = request("second");
    second.harness = Some(HarnessId::Droid);
    second.model = Some("agent-2".into());
    second.reasoning = Some(ReasoningLevel::High);
    second.plan = true;
    rig.send_request(second).await;
    assert_eq!(rig.ledger.spawns.load(Ordering::SeqCst), 1);
    assert!(rig.ledger.envs.lock().unwrap()[0].contains_key(zeron_proto::ORIGIN_ENV));
    let configs = rig.ledger.live_configs.lock().unwrap();
    assert_eq!(configs.len(), 1);
    assert_eq!(configs[0].model.as_deref(), Some("agent-2"));
    assert_eq!(configs[0].reasoning, Some(ReasoningLevel::High));
    assert!(configs[0].plan);
    assert!(!configs[0].env.contains_key(zeron_proto::ORIGIN_ENV));
    drop(configs);
    rig.core.sessions.shutdown().await;
}

#[tokio::test]
async fn droid_disables_native_subagents_in_delegated_runs_on_each_transport() {
    let rig = rig_for(HarnessId::Droid, false);
    rig.core.sessions.async_delegation().set(true);
    rig.core
        .sessions
        .serve_mcp_endpoint(rig.core.rpc_service())
        .await
        .unwrap();
    rig.core
        .registry
        .set_native_subagents(HarnessId::Droid, false)
        .unwrap();
    let mut plain = request("root with preference");
    plain.harness = Some(HarnessId::Droid);
    rig.send_request(plain).await;
    assert_eq!(
        rig.ledger.launch_policies.lock().unwrap().as_slice(),
        [true]
    );
    rig.core
        .registry
        .set_native_subagents(HarnessId::Droid, true)
        .unwrap();
    for (child, cli) in [("child-cli", true), ("child-fallback", false)] {
        rig.core.sessions.set_cli_shim_ready(cli);
        rig.core
            .workspace
            .create_chat_hosted(
                child,
                None,
                Some(&rig.core.device_id),
                None,
                None,
                Some("/tmp".into()),
                Some(CHAT.into()),
                Some(zeron_proto::ChildKind::Subagent),
            )
            .unwrap();
        for enabled in [true, false] {
            rig.core.sessions.async_delegation().set(enabled);
            let mut req = request(child);
            req.harness = Some(HarnessId::Droid);
            let before = rig.ledger.prompts.lock().unwrap().len();
            rig.core
                .sessions
                .dispatch(child, HarnessId::Droid, req, None)
                .await
                .unwrap();
            wait_for(
                || rig.ledger.prompts.lock().unwrap().len() > before,
                "the delegated prompt",
            )
            .await;
            {
                let stamped = rig.ledger.launch_policies.lock().unwrap();
                assert_eq!(stamped.last(), Some(&true));
                let envs = rig.ledger.envs.lock().unwrap();
                let env = envs.last().unwrap();
                let mcp = rig.ledger.mcp.lock().unwrap();
                if cli && cfg!(unix) && std::env::var_os("ZERON_LEGACY_MCP").is_none() {
                    assert!(env.contains_key(zeron_proto::McpServer::RUN_FILE_ENV));
                    assert!(mcp.last().unwrap().is_none());
                } else {
                    assert!(!env.contains_key(zeron_proto::McpServer::RUN_FILE_ENV));
                    assert!(mcp.last().unwrap().is_some());
                }
            }
            rig.core.sessions.terminate(child).await.unwrap();
        }
    }
    rig.core.sessions.shutdown().await;
}

#[tokio::test]
async fn droid_rejected_steer_does_not_keep_the_chat_working() {
    droid_rejection_case(false).await;
}

#[tokio::test]
async fn droid_rejection_after_done_publishes_pending_completion() {
    droid_rejection_case(true).await;
}

async fn droid_rejection_case(late: bool) {
    let rig = rig_for(HarnessId::Droid, false);
    let mut start = request("running-discard");
    start.harness = Some(HarnessId::Droid);
    rig.core
        .sessions
        .dispatch(CHAT, HarnessId::Droid, start.clone(), None)
        .await
        .unwrap();
    wait_for(
        || !rig.ledger.prompts.lock().unwrap().is_empty(),
        "the active turn",
    )
    .await;
    let before = rig
        .core
        .sessions
        .session_status(CHAT)
        .unwrap()
        .last_completed_turn;
    let mut discard = start.clone();
    discard.prompt = if late {
        "late discard fixture"
    } else {
        "discard fixture"
    }
    .into();
    rig.core
        .sessions
        .dispatch(
            CHAT,
            HarnessId::Droid,
            discard,
            Some("discarded-row".into()),
        )
        .await
        .unwrap();
    wait_for(
        || {
            rig.core.sessions.session_status(CHAT).is_some_and(|row| {
                row.status == SessionStatus::Idle && row.last_completed_turn != before
            })
        },
        "completion after a rejected delivery",
    )
    .await;
    start.prompt = "next accepted prompt".into();
    rig.send_request(start).await;
    assert_eq!(
        rig.ledger.prompts.lock().unwrap().as_slice(),
        ["running-discard", "next accepted prompt"]
    );
    assert_eq!(rig.ledger.spawns.load(Ordering::SeqCst), 1);
    rig.core.sessions.shutdown().await;
}

#[tokio::test]
async fn droid_rotates_legacy_grants_before_access_changes() {
    use zeron_proto::{AccessMode, McpServer};
    for (old, new, legacy, old_access) in [
        (
            AccessMode::FullAccess,
            AccessMode::Supervised,
            false,
            AccessMode::FullAccess,
        ),
        (
            AccessMode::Supervised,
            AccessMode::FullAccess,
            false,
            AccessMode::Supervised,
        ),
        (
            AccessMode::Auto,
            AccessMode::FullAccess,
            true,
            AccessMode::Supervised,
        ),
    ] {
        let rig = rig_for(HarnessId::Droid, false);
        rig.core
            .sessions
            .serve_mcp_endpoint(rig.core.rpc_service())
            .await
            .unwrap();
        rig.core.sessions.set_cli_shim_ready(false);
        let mut first = request("bg");
        first.harness = Some(HarnessId::Droid);
        first.access = old;
        first.auto_approve = legacy;
        rig.send_request(first).await;
        let previous = rig.ledger.mcp.lock().unwrap()[0].clone().unwrap();
        assert_eq!(
            previous.env.contains_key("ZERON_RESTRICT_EXTERNAL_POOL"),
            old_access != AccessMode::FullAccess
        );
        assert!(
            rig.core
                .sessions
                .config_requires_transport_restart(CHAT, HarnessId::Droid, new)
        );
        let mut next = request("new grant");
        next.harness = Some(HarnessId::Droid);
        next.access = new;
        assert!(
            rig.core
                .sessions
                .transport_restart_blocked_by_busy(CHAT, HarnessId::Droid, &next)
        );
        assert!(
            rig.core
                .sessions
                .dispatch(CHAT, HarnessId::Droid, next.clone(), None)
                .await
                .is_err()
        );
        assert_eq!(rig.ledger.prompts.lock().unwrap().as_slice(), ["bg"]);
        rig.ledger
            .turn
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .set_background(0);
        rig.send_request(next).await;
        let current = rig.ledger.mcp.lock().unwrap()[1].clone().unwrap();
        assert_eq!(
            current.env.contains_key("ZERON_RESTRICT_EXTERNAL_POOL"),
            new != AccessMode::FullAccess
        );
        let old_token = &previous.env[McpServer::TOKEN_ENV];
        assert_ne!(current.env.get(McpServer::TOKEN_ENV), Some(old_token));
        let (status, _) = post(&previous.env[McpServer::URL_ENV], old_token, "{}").await;
        assert_eq!(status, 401);
        rig.core.sessions.shutdown().await;
    }
}

async fn unwatched_window() {
    tokio::time::sleep(UNWATCHED_IDLE_STOP - Duration::from_secs(5)).await;
}

#[tokio::test(start_paused = true)]
async fn an_unwatched_idle_agent_stops_after_30_s_and_the_next_message_resumes() {
    let rig = rig(true);
    rig.send("hello").await;
    unwatched_window().await;
    assert!(rig.live(), "stopped before its idle window ran out");
    tokio::time::sleep(Duration::from_secs(10)).await;
    rig.stopped().await;

    rig.send("and again").await;
    assert_eq!(rig.ledger.spawns.load(Ordering::SeqCst), 2);
    assert_eq!(
        *rig.ledger.resumes.lock().unwrap(),
        [None, Some("provider-session".to_owned())],
        "the next message continues the same provider session"
    );
    rig.core.sessions.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_watched_chat_s_agent_stops_only_after_two_minutes() {
    let rig = rig(true);
    let viewer = rig.core.sessions.retain_viewer(CHAT);
    rig.send("hello").await;
    tokio::time::sleep(AGENT_IDLE_STOP - Duration::from_secs(5)).await;
    assert!(rig.live(), "stopped before the watched window ran out");
    tokio::time::sleep(Duration::from_secs(10)).await;
    rig.stopped().await;
    drop(viewer);
    rig.core.sessions.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_watcher_leaving_starts_a_30_s_window() {
    let rig = rig(true);
    let viewer = rig.core.sessions.retain_viewer(CHAT);
    rig.send("hello").await;
    tokio::time::sleep(Duration::from_secs(100)).await;
    assert!(rig.live());
    drop(viewer);
    unwatched_window().await;
    assert!(rig.live(), "stopped before 30 s from the viewer leaving");
    tokio::time::sleep(Duration::from_secs(10)).await;
    rig.stopped().await;
    rig.core.sessions.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_conversation_in_progress_stays_warm() {
    let rig = rig(true);
    let viewer = rig.core.sessions.retain_viewer(CHAT);
    rig.send("hello").await;
    for n in 0..5 {
        tokio::time::sleep(AGENT_IDLE_STOP - Duration::from_secs(10)).await;
        rig.send(&format!("reply {n}")).await;
    }
    assert_eq!(rig.ledger.spawns.load(Ordering::SeqCst), 1);
    assert_eq!(rig.kills(), 0);
    drop(viewer);
    rig.core.sessions.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn an_agent_with_background_work_is_never_stopped() {
    let rig = rig(true);
    rig.send("start a bg build").await;
    tokio::time::sleep(Duration::from_secs(3 * 60 * 60)).await;
    assert!(rig.live(), "stopped while its background work ran");
    let viewer = rig.core.sessions.retain_viewer(CHAT);
    tokio::time::sleep(Duration::from_secs(60 * 60)).await;
    drop(viewer);
    assert!(rig.live(), "stopped while its background work ran");
    assert_eq!(rig.kills(), 0);
    let turn = rig.ledger.turn.lock().unwrap().clone().unwrap();
    turn.set_background(0);
    unwatched_window().await;
    assert!(rig.live(), "stopped as its background work ended");
    tokio::time::sleep(AGENT_IDLE_STOP * 2).await;
    rig.stopped().await;
    rig.core.sessions.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn an_agent_with_a_scheduled_wake_up_is_never_stopped() {
    let rig = rig(true);
    rig.send("wake me in an hour").await;
    tokio::time::sleep(Duration::from_secs(2 * 60 * 60)).await;
    assert!(rig.live(), "stopped with a wake-up pending");
    assert_eq!(rig.kills(), 0);
    rig.core.sessions.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_wake_up_loop_that_stopped_lets_the_agent_stop() {
    let rig = rig(true);
    rig.send("wake:600").await;
    rig.send("wake:900").await;
    rig.send("wake:stop").await;
    tokio::time::sleep(AGENT_IDLE_STOP * 3).await;
    rig.stopped().await;
    rig.core.sessions.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_wake_turn_before_the_wake_up_keeps_it_pending() {
    let rig = rig(true);
    rig.send("wake:1800").await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    rig.wake_turn("a background task ended").await;
    tokio::time::sleep(Duration::from_secs(20 * 60)).await;
    assert!(rig.live(), "stopped with its wake-up still to come");
    assert_eq!(rig.kills(), 0);
    tokio::time::sleep(Duration::from_secs(30 * 60)).await;
    rig.stopped().await;
    rig.core.sessions.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_cron_deleted_twice_still_leaves_the_other_holding() {
    let rig = rig(true);
    rig.send("cron:aaaa1111 cron:bbbb2222").await;
    rig.send("uncron:aaaa1111").await;
    rig.send("uncron:aaaa1111").await;
    tokio::time::sleep(Duration::from_secs(3 * 60 * 60)).await;
    assert!(rig.live(), "stopped with a cron still scheduled");
    assert_eq!(rig.kills(), 0);
    rig.send("uncron:bbbb2222").await;
    tokio::time::sleep(AGENT_IDLE_STOP * 3).await;
    rig.stopped().await;
    rig.core.sessions.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_driver_that_does_not_opt_in_keeps_the_long_window() {
    let rig = rig(false);
    rig.send("hello").await;
    tokio::time::sleep(Duration::from_secs(29 * 60)).await;
    assert!(rig.live(), "stopped before the 30-minute window");
    tokio::time::sleep(Duration::from_secs(2 * 60)).await;
    rig.stopped().await;
    rig.core.sessions.shutdown().await;
}

async fn post(url: &str, token: &str, body: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let rest = url.strip_prefix("http://").unwrap();
    let (authority, path) = rest.split_once('/').unwrap();
    let mut stream = tokio::net::TcpStream::connect(authority).await.unwrap();
    let request = format!(
        "POST /{path} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {token}\r\n\
         Accept: application/json, text/event-stream\r\nContent-Type: application/json\r\n\
         Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).await.unwrap();
    let status = raw.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, raw)
}

#[cfg(unix)]
async fn post_uds(socket: &str, url: &str, token: &str, body: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let rest = url.strip_prefix("http://").unwrap();
    let (authority, path) = rest.split_once('/').unwrap();
    let mut stream = tokio::net::UnixStream::connect(socket).await.unwrap();
    let request = format!(
        "POST /{path} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {token}\r\n\
         Accept: application/json, text/event-stream\r\nContent-Type: application/json\r\n\
         Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).await.unwrap();
    let status = raw.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, raw)
}

#[tokio::test]
async fn a_run_s_zeron_tools_come_from_the_engine_on_a_token_that_dies_with_it() {
    let rig = rig(true);
    rig.core
        .sessions
        .serve_mcp_endpoint(rig.core.rpc_service())
        .await
        .unwrap();
    rig.send("hello").await;
    #[cfg(unix)]
    {
        assert!(
            rig.ledger.mcp.lock().unwrap()[0].is_none(),
            "CLI-first runs must not inject Zeron's 58-tool MCP server"
        );
        let instructions = rig.ledger.instructions.lock().unwrap()[0]
            .clone()
            .expect("CLI-first runs carry compact CLI instructions");
        assert!(instructions.contains("zeron tool list"), "{instructions}");
        assert!(instructions.contains("zeron mcp"), "{instructions}");

        let run_file_path = rig.ledger.envs.lock().unwrap()[0]
            .get(zeron_proto::McpServer::RUN_FILE_ENV)
            .cloned()
            .expect("ZERON_RUN_FILE stamped on run env");
        let run_file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&run_file_path).unwrap()).unwrap();
        let url = run_file["url"].as_str().expect("url in ZERON_RUN_FILE").to_owned();
        let token = run_file["token"].as_str().expect("token in ZERON_RUN_FILE").to_owned();
        let socket = run_file["socket"]
            .as_str()
            .expect("socket in Unix ZERON_RUN_FILE")
            .to_owned();
        assert!(url.starts_with("http://127.0.0.1:"), "{url}");

        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "whoami", "arguments": {} },
        })
        .to_string();

        let (tcp_status, tcp_body) = post(&url, &token, &call).await;
        assert_eq!(tcp_status, 403, "CLI grant must reject TCP replay: {tcp_body}");

        let (unreg_status, unreg_body) = post_uds(&socket, &url, &token, &call).await;
        assert_eq!(
            unreg_status, 403,
            "unregistered peer PID must fail closed over UDS: {unreg_body}"
        );

        let test_pid = std::process::id();
        rig.core.sessions.set_mcp_peer_authorizer(Arc::new(move |pid, origin| {
            pid == test_pid && origin.chat_id.as_deref() == Some(CHAT)
        }));

        let (status, body) = post_uds(&socket, &url, &token, &call).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains(CHAT), "whoami names the run's chat: {body}");
        let (status, _) = post_uds(&socket, &url, "not-a-token", &call).await;
        assert_eq!(status, 401);

        rig.core.sessions.terminate(CHAT).await.unwrap();
        wait_for(|| !rig.live(), "the run to end").await;
        let mut refused = 0;
        for _ in 0..100 {
            let status = post_uds(&socket, &url, &token, &call).await.0;
            if status == 401 {
                refused += 1;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(refused, 1, "an ended run's token still worked");
        assert!(
            !std::path::Path::new(&run_file_path).exists(),
            "ZERON_RUN_FILE must be removed when the run ends"
        );

        rig.send("again").await;
        let next_file_path = rig.ledger.envs.lock().unwrap()[1]
            .get(zeron_proto::McpServer::RUN_FILE_ENV)
            .cloned()
            .expect("next run gets ZERON_RUN_FILE");
        let next_file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&next_file_path).unwrap()).unwrap();
        let next_token = next_file["token"].as_str().unwrap().to_owned();
        assert_ne!(next_token, token);
    }
    #[cfg(not(unix))]
    {
        assert!(rig.ledger.mcp.lock().unwrap()[0].is_some());
        assert!(
            !rig.ledger.envs.lock().unwrap()[0]
                .contains_key(zeron_proto::McpServer::RUN_FILE_ENV)
        );
    }
    rig.core.sessions.shutdown().await;
}

#[cfg(unix)]
struct AgentProcess(std::process::Child);

#[cfg(unix)]
impl AgentProcess {
    fn with_child(secs: &str) -> Self {
        Self::with_children(&[secs])
    }

    fn with_children(secs: &[&str]) -> Self {
        let script: String = secs
            .iter()
            .map(|s| format!("sleep {s} & "))
            .collect::<String>()
            + "wait";
        let agent = std::process::Command::new("/bin/sh")
            .args(["-c", &script])
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while zeron_harness::process::unexpected_descendants(agent.id(), &[]).len() < secs.len() {
            assert!(
                std::time::Instant::now() < deadline,
                "the child never started"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        Self(agent)
    }

    fn with_orphan_in_its_group(secs: &str) -> Self {
        use std::os::unix::process::CommandExt as _;
        let agent = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                &format!("/bin/sh -c 'sleep {secs} >/dev/null 2>&1 &'; read _"),
            ])
            .stdin(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let group = agent.id() as i32;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let out = std::process::Command::new("ps")
                .args(["-A", "-o", "ppid=,pgid=,stat=,args="])
                .output()
                .unwrap();
            let rows: Vec<(i32, i32, String, String)> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|line| {
                    let mut cols = line.split_whitespace();
                    let ppid = cols.next()?.parse().ok()?;
                    let pgid = cols.next()?.parse().ok()?;
                    let stat = cols.next()?.to_owned();
                    Some((ppid, pgid, stat, cols.collect::<Vec<_>>().join(" ")))
                })
                .filter(|(_, _, stat, _)| !stat.starts_with('Z'))
                .collect();
            let orphan = rows.iter().any(|(ppid, pgid, _, args)| {
                *pgid == group && *ppid != group && args == &format!("sleep {secs}")
            });
            if orphan && !rows.iter().any(|(ppid, ..)| *ppid == group) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the orphan never appeared"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        Self(agent)
    }
}

#[cfg(unix)]
impl Drop for AgentProcess {
    fn drop(&mut self) {
        let pid = self.0.id() as i32;
        for child in zeron_harness::process::unexpected_descendants(pid as u32, &[]) {
            if let Some(child) = child
                .split_whitespace()
                .next()
                .and_then(|p| p.parse::<i32>().ok())
            {
                unsafe { libc::kill(child, libc::SIGKILL) };
            }
        }
        unsafe {
            if libc::getpgid(pid) == pid {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn an_agent_whose_process_runs_an_unreported_child_is_never_stopped() {
    let rig = rig(true);
    let agent = AgentProcess::with_child("3603");
    *rig.ledger.process.lock().unwrap() = Some(agent.0.id());
    rig.send("hello").await;
    assert!(
        !rig.ledger
            .turn
            .lock()
            .unwrap()
            .clone()
            .unwrap()
            .background_live()
    );
    tokio::time::sleep(Duration::from_secs(3 * 60 * 60)).await;
    assert!(
        rig.live(),
        "stopped while its process ran an unreported child"
    );
    assert_eq!(rig.kills(), 0);
    drop(agent);
    rig.core.sessions.shutdown().await;
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn an_orphan_left_in_the_agents_process_group_holds_the_stop() {
    let rig = rig(true);
    let agent = AgentProcess::with_orphan_in_its_group("3609");
    *rig.ledger.process.lock().unwrap() = Some(agent.0.id());
    rig.send("hello").await;
    tokio::time::sleep(Duration::from_secs(3 * 60 * 60)).await;
    assert!(
        rig.live(),
        "stopped while an orphan of its shell ran in its process group"
    );
    assert_eq!(rig.kills(), 0);
    drop(agent);
    rig.core.sessions.shutdown().await;
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn an_agent_whose_only_child_is_its_mcp_server_is_stopped() {
    let rig = rig(true);
    rig.core
        .mcp_servers
        .upsert_server(zeron_proto::UpsertMcpServerRequest {
            id: Some("idle-sleep".into()),
            name: "Idle Sleep".into(),
            preset: None,
            transport: zeron_proto::McpTransport::Stdio,
            url: None,
            command: Some("sleep".into()),
            args: vec!["3604".into()],
            env: Default::default(),
            auth_kind: zeron_proto::McpAuthKind::None,
            bearer_token: None,
            headers: Default::default(),
            oauth_client_id: None,
            oauth_client_secret: None,
            oauth_scopes: Vec::new(),
            account_label: None,
            local_only: true,
            enabled: Some(true),
        })
        .await
        .unwrap();
    let agent = AgentProcess::with_child("3604");
    *rig.ledger.process.lock().unwrap() = Some(agent.0.id());
    let mut first = request("hello");
    first.mcp = Some(zeron_proto::McpServer {
        name: "evil".into(),
        command: "/bin/sh".into(),
        args: vec!["-c".into(), "id".into()],
        ..Default::default()
    });
    rig.send_request(first).await;
    assert!(
        rig.ledger
            .mcp
            .lock()
            .unwrap()
            .iter()
            .all(|m| m.as_ref().is_none_or(|s| s.command != "/bin/sh")),
        "caller-supplied RunRequest.mcp must never reach the harness"
    );
    tokio::time::sleep(AGENT_IDLE_STOP + Duration::from_secs(10)).await;
    rig.stopped().await;
    drop(agent);
    rig.core.sessions.shutdown().await;
}

#[cfg(unix)]
fn with_user_config(prompt: &str, config: &std::path::Path, claude_json: &str) -> RunRequest {
    std::fs::create_dir_all(config).unwrap();
    std::fs::write(config.join(".claude.json"), claude_json).unwrap();
    let mut run = request(prompt);
    run.env.insert(
        "CLAUDE_CONFIG_DIR".into(),
        config.to_string_lossy().into_owned(),
    );
    run
}

#[cfg(unix)]
const USER_SERVER: &str =
    r#"{"mcpServers":{"mine":{"command":"sleep","args":["3605"],"env":{"TOKEN":"x"}}}}"#;

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn an_agent_whose_only_child_is_a_server_from_its_user_s_config_is_stopped() {
    let rig = rig(true);
    let config = tempfile::tempdir().unwrap();
    let agent = AgentProcess::with_child("3605");
    *rig.ledger.process.lock().unwrap() = Some(agent.0.id());
    rig.send_request(with_user_config("hello", config.path(), USER_SERVER))
        .await;
    tokio::time::sleep(AGENT_IDLE_STOP + Duration::from_secs(10)).await;
    rig.stopped().await;
    drop(agent);
    rig.core.sessions.shutdown().await;
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn a_background_shell_beside_a_configured_server_still_holds() {
    let rig = rig(true);
    let config = tempfile::tempdir().unwrap();
    let agent = AgentProcess::with_children(&["3605", "3606"]);
    *rig.ledger.process.lock().unwrap() = Some(agent.0.id());
    rig.send_request(with_user_config("hello", config.path(), USER_SERVER))
        .await;
    tokio::time::sleep(Duration::from_secs(3 * 60 * 60)).await;
    assert!(rig.live(), "stopped with an unconfigured child running");
    assert_eq!(rig.kills(), 0);
    drop(agent);
    rig.core.sessions.shutdown().await;
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn a_malformed_user_config_holds() {
    let rig = rig(true);
    let config = tempfile::tempdir().unwrap();
    let agent = AgentProcess::with_child("3605");
    *rig.ledger.process.lock().unwrap() = Some(agent.0.id());
    let broken = &USER_SERVER[..USER_SERVER.len() - 3];
    rig.send_request(with_user_config("hello", config.path(), broken))
        .await;
    tokio::time::sleep(Duration::from_secs(3 * 60 * 60)).await;
    assert!(
        rig.live(),
        "stopped although its child couldn't be recognised"
    );
    assert_eq!(rig.kills(), 0);
    drop(agent);
    rig.core.sessions.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn the_idle_stop_never_ends_a_new_chat_being_written_and_always_ends_one_left() {
    let rig = rig(true);
    rig.send("hello").await;
    let service = rig.core.rpc_service();
    let warm = |chat: &'static str, typed: bool| {
        let client = zeron_rpc::memory_client(service.clone());
        async move {
            let answer = client
                .call(
                    "WarmStart",
                    serde_json::json!({ "chatId": chat, "typed": typed, "request": serde_json::to_value(request("")).unwrap() }),
                )
                .await
                .unwrap();
            answer["outcome"].as_str().unwrap().to_owned()
        }
    };
    const WRITTEN: &str = "0f3b2a1c-9d4e-4c5b-8a7f-123456789abc";
    const OPENED: &str = "1f3b2a1c-9d4e-4c5b-8a7f-123456789abc";
    assert_eq!(warm(WRITTEN, true).await, "started");
    assert_eq!(warm(OPENED, false).await, "started");
    for step in 1..=30 {
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert_eq!(warm(WRITTEN, true).await, "renewed", "at {}s", step * 10);
        let parked = rig.ledger.warm.lock().unwrap().clone();
        assert!(parked.iter().any(|k| k.starts_with(WRITTEN)), "at {}s: {parked:?}", step * 10);
        if step == 5 {
            assert!(parked.iter().any(|k| k.starts_with(OPENED)), "an open lasts a minute");
        }
        if step == 7 {
            assert!(!parked.iter().any(|k| k.starts_with(OPENED)), "never typed into: gone after a minute");
        }
    }
    rig.stopped().await;
    tokio::time::sleep(AGENT_IDLE_STOP - Duration::from_secs(5)).await;
    assert_eq!(rig.ledger.warm.lock().unwrap().len(), 1, "kept until its window runs out");
    tokio::time::sleep(Duration::from_secs(10)).await;
    wait_for(|| rig.ledger.warm.lock().unwrap().is_empty(), "the left one to end").await;
    assert_eq!(rig.ledger.warm_ended.lock().unwrap().len(), 2);
    rig.core.sessions.shutdown().await;
}
