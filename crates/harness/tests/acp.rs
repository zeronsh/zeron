#![cfg(unix)]

use std::path::PathBuf;
use std::time::Duration;

use futures::StreamExt;
use tokio::sync::{mpsc, oneshot};

use zeron_harness::acp::SignInProgress;
use zeron_harness::{
    AcpHarness, CancellationToken, Harness, HarnessError, RunControls, SteerMessage,
};
use zeron_proto::{
    AccessMode, AgentEvent, DoneStatus, HarnessId, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode, TodoItem, TodoStatus, ToolCall, UserInputAnswer,
};

fn fixture_path() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-acp.sh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    path
}

fn harness() -> AcpHarness {
    AcpHarness::grok().with_executable(fixture_path())
}

fn request(prompt: &str) -> RunRequest {
    RunRequest {
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: Some("grok-4.5".into()),
        reasoning: None,
        model_options: serde_json::Map::new(),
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

fn controls() -> (RunControls, mpsc::Sender<SteerMessage>, CancellationToken) {
    let (steer_tx, steer_rx) = mpsc::channel(8);
    let token = CancellationToken::new();
    let controls = RunControls {
        realtime: None,
        execution_lease: None,
        request_input: Box::new(move |questions| {
            let (tx, rx) = oneshot::channel();
            let answers: Vec<UserInputAnswer> = questions
                .iter()
                .map(|q| UserInputAnswer {
                    question_id: q.id.clone(),
                    labels: vec!["Yes".into()],
                })
                .collect();
            let _ = tx.send(answers);
            rx
        }),
        steering: steer_rx,
        interrupt: token.clone(),
        turn: Default::default(),
    };
    (controls, steer_tx, token)
}

async fn run_to_end(
    harness: &AcpHarness,
    req: RunRequest,
    controls: RunControls,
) -> Vec<AgentEvent> {
    let stream = harness.run(req, controls).await.expect("run starts");
    tokio::time::timeout(
        Duration::from_secs(10),
        stream.map(|r| r.expect("stream event")).collect::<Vec<_>>(),
    )
    .await
    .expect("run finished in time")
}

fn dones(events: &[AgentEvent]) -> Vec<(DoneStatus, Option<String>)> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Done { status, error, .. } => Some((*status, error.clone())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn happy_path_maps_chunks_tools_diffs_plans_and_commands() {
    let (controls, _steer, _token) = controls();
    let events = run_to_end(&harness(), request("scenario:happy"), controls).await;

    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::SessionStarted { harness, session_id, cwd, .. }
                if *harness == HarnessId::Grok && session_id == "s-1" && cwd == "/tmp"
        )),
        "{events:?}"
    );

    let commands: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::AvailableCommands { commands } => Some(commands.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(commands.len(), 2, "{events:?}");
    assert_eq!(commands[0][0].name, "compact");
    assert_eq!(commands[0][1].input_hint.as_deref(), Some("the goal"));
    assert_eq!(commands[1][0].name, "deep-research");

    assert!(events.contains(&AgentEvent::TextDelta {
        text: "Hello".into()
    }));
    assert!(events.contains(&AgentEvent::ReasoningDelta {
        text: "thinking".into()
    }));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta { text } if text.contains("WRONG"))),
        "{events:?}"
    );

    assert!(events.contains(&AgentEvent::ToolCall {
        id: "t1".into(),
        call: ToolCall::Exec {
            command: "cargo test -p zeron-harness".into()
        },
    }));
    let exec_output = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::ToolResult {
                id,
                is_error: false,
                output: Some(output),
                ..
            } if id == "t1" => Some(output.clone()),
            _ => None,
        })
        .expect("exec output present");
    assert!(exec_output.starts_with("   Compiling zeron-harness"));
    assert_eq!(exec_output.lines().count(), 6, "{exec_output:?}");

    assert!(events.contains(&AgentEvent::ToolCall {
        id: "t2".into(),
        call: ToolCall::EditFile {
            path: "/w/src/resolve.rs".into(),
            old_string: None,
            new_string: None,
        },
    }));
    let diff = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::ToolResult {
                id,
                diff: Some(diff),
                ..
            } if id == "t2" => Some(diff.clone()),
            _ => None,
        })
        .expect("edit diff present");
    assert_eq!(diff.path, "/w/src/resolve.rs");
    assert!(
        diff.old_text
            .as_deref()
            .is_some_and(|t| t.contains(".filter(|p| p.exists())")),
        "{diff:?}"
    );
    assert!(diff.new_text.contains("split_paths"), "{diff:?}");

    assert!(events.contains(&AgentEvent::ToolCall {
        id: "acp-plan".into(),
        call: ToolCall::Todo {
            items: vec![
                TodoItem::new("read", TodoStatus::Completed),
                TodoItem::new("fix", TodoStatus::InProgress),
            ]
        },
    }));

    assert!(events.contains(&AgentEvent::ContextUsage {
        tokens: Some(1200),
        window: Some(500000)
    }));
    assert!(!events.iter().any(|e| matches!(e, AgentEvent::Usage { .. })));

    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn config_options_apply_requested_model_and_effort() {
    let (controls, _steer, _token) = controls();
    let mut req = request("scenario:config");
    req.reasoning = Some(zeron_proto::ReasoningLevel::Medium);
    let events = run_to_end(&harness(), req, controls).await;
    assert!(
        events.contains(&AgentEvent::TextDelta {
            text: "configured".into()
        }),
        "{events:?}"
    );
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn a_model_switch_is_selected_on_the_live_session() {
    let (controls, steer, _token) = controls();
    let opening = request("scenario:reconfigure");
    let mut fast = opening.clone();
    fast.model = Some("grok-4-fast".into());
    assert!(harness().reconfigures_in_place(&opening, &fast));
    let mut stream = harness()
        .run(opening.clone(), controls)
        .await
        .expect("run starts");
    let mut texts = Vec::new();
    let mut started = 0;
    let mut dones = 0;
    while dones < 3 {
        let event = tokio::time::timeout(Duration::from_secs(10), stream.next())
            .await
            .expect("event in time")
            .expect("stream open")
            .expect("stream event");
        match event {
            AgentEvent::SessionStarted { .. } => started += 1,
            AgentEvent::TextDelta { text } => {
                if text == "on fast" {
                    steer
                        .send(SteerMessage {
                            config: Some(Box::new(opening.clone())),
                            ..SteerMessage::text("back")
                        })
                        .await
                        .unwrap();
                }
                texts.push(text);
            }
            AgentEvent::Done { status, error, .. } => {
                assert_eq!(status, DoneStatus::Completed, "{error:?}");
                dones += 1;
                if dones == 1 {
                    steer
                        .send(SteerMessage {
                            config: Some(Box::new(fast.clone())),
                            ..SteerMessage::text("go fast")
                        })
                        .await
                        .unwrap();
                }
            }
            _ => {}
        }
    }
    assert_eq!(started, 1);
    assert_eq!(texts, ["turn1", "on fast", "back on 4.5"]);
}

#[cfg(unix)]
#[tokio::test]
async fn teardown_ends_a_command_the_agent_detached() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("detached.pid");
    let (controls, _steer, token) = controls();
    let mut stream = harness()
        .run(
            request(&format!("scenario:detached {}", pidfile.display())),
            controls,
        )
        .await
        .expect("run starts");
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), stream.next())
            .await
            .expect("event in time")
            .expect("stream open")
            .expect("stream event");
        if matches!(event, AgentEvent::Done { .. }) {
            break;
        }
    }
    let pid: i32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let alive = || unsafe { libc::kill(pid, 0) } == 0;
    assert!(alive(), "the detached command runs");
    token.cancel();
    while tokio::time::timeout(Duration::from_secs(10), stream.next())
        .await
        .expect("teardown in time")
        .is_some()
    {}
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while alive() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!alive(), "the detached command outlived the runtime");
}

#[tokio::test]
async fn a_turn_stop_cancels_a_steer_still_in_flight() {
    use zeron_harness::TurnControl;
    let (mut controls, steer, _token) = controls();
    let turn = TurnControl::default();
    controls.turn = turn.clone();
    let mut stream = harness()
        .run(request("scenario:stop-steer"), controls)
        .await
        .expect("run starts");
    macro_rules! next {
        () => {
            tokio::time::timeout(Duration::from_secs(10), stream.next())
                .await
                .expect("event in time")
                .expect("stream open")
                .expect("stream event")
        };
    }
    loop {
        if matches!(next!(), AgentEvent::TextDelta { text } if text == "working") {
            break;
        }
    }
    steer
        .send(SteerMessage::text("cancelled steer"))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    turn.stop_turn();
    loop {
        if let AgentEvent::Done { status, .. } = next!() {
            assert_eq!(status, DoneStatus::Interrupted);
            break;
        }
    }
    steer.send(SteerMessage::text("after")).await.unwrap();
    let mut texts = Vec::new();
    loop {
        match next!() {
            AgentEvent::TextDelta { text } => texts.push(text),
            AgentEvent::Done { .. } => break,
            _ => {}
        }
    }
    assert_eq!(texts, ["fresh"], "the cancelled steer ran after the stop");
}

#[tokio::test]
async fn resumed_first_class_model_is_switched_before_prompt() {
    let (controls, _steer, _token) = controls();
    let mut req = request("scenario:model-api");
    req.resume = Some("existing-grok-session".into());
    let events = run_to_end(&harness(), req, controls).await;
    assert!(
        events.contains(&AgentEvent::TextDelta {
            text: "model switched".into()
        }),
        "{events:?}"
    );
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[test]
fn grok_runtime_is_not_shared_across_always_approve_and_auto() {
    let auto = RunRequest {
        auto_approve: false,
        access: AccessMode::Auto,
        ..request("p")
    };
    let approved = RunRequest {
        auto_approve: true,
        ..auto.clone()
    };
    let grok = AcpHarness::grok();
    assert!(grok.same_runtime(&auto, &auto));
    assert!(grok.same_runtime(&approved, &approved));
    assert!(!grok.same_runtime(&auto, &approved));
    assert!(!grok.same_runtime(&approved, &auto));
}

#[tokio::test]
async fn grok_supervised_and_edits_run_in_auto_never_always_approve() {
    for access in [AccessMode::Supervised, AccessMode::AutoAcceptEdits] {
        let (controls, _steer, _token) = controls();
        let mut req = request("scenario:permission-meta");
        req.access = access;
        req.auto_approve = false;
        let events = run_to_end(&harness(), req, controls).await;
        assert!(
            events.contains(&AgentEvent::TextDelta {
                text: "mode=auto client=extension".into()
            }),
            "{access:?}: {events:?}"
        );
    }
}

#[tokio::test]
async fn grok_resume_only_agent_gets_the_mode_on_session_resume() {
    for (access, expected) in [
        (AccessMode::Auto, "mode=auto client=extension"),
        (AccessMode::FullAccess, "mode=yolo client=none"),
    ] {
        let (controls, _steer, _token) = controls();
        let mut req = request("scenario:permission-meta");
        req.access = access;
        req.auto_approve = false;
        req.resume = Some("s-loaded".into());
        req.env
            .insert("FAKE_RESUME_ONLY".into(), "s-loaded".into());
        let events = run_to_end(&harness(), req, controls).await;
        assert!(
            events.contains(&AgentEvent::TextDelta {
                text: expected.into()
            }),
            "{access:?}: {events:?}"
        );
    }
}

#[tokio::test]
async fn auto_asks_about_a_reviewer_escalated_read() {
    for (answer, reply) in [("Yes", "allowed"), ("No", "declined")] {
        let (controls, asked) = answering_controls(Some(answer));
        let mut req = request("scenario:auto-read-escalation");
        req.access = AccessMode::Auto;
        req.auto_approve = false;
        let events = run_to_end(&harness(), req, controls).await;
        let asked = asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 1, "{answer}: {asked:?} {events:?}");
        assert!(asked[0].contains("Reads a secrets file"), "{asked:?}");
        assert!(
            events.contains(&AgentEvent::TextDelta {
                text: reply.into()
            }),
            "{answer}: {events:?}"
        );
    }
}

#[tokio::test]
async fn grok_session_carries_its_permission_mode() {
    const AUTO: &str = "mode=auto client=extension";
    const YOLO: &str = "mode=yolo client=none";
    for (access, auto_approve, resume, expected) in [
        (AccessMode::Auto, false, None, AUTO),
        (AccessMode::Auto, false, Some("s-loaded"), AUTO),
        (AccessMode::FullAccess, false, None, YOLO),
        (AccessMode::FullAccess, false, Some("s-loaded"), YOLO),
        (AccessMode::Auto, true, None, YOLO),
    ] {
        let (controls, _steer, _token) = controls();
        let mut req = request("scenario:permission-meta");
        req.access = access;
        req.auto_approve = auto_approve;
        req.resume = resume.map(Into::into);
        let events = run_to_end(&harness(), req, controls).await;
        assert!(
            events.contains(&AgentEvent::TextDelta {
                text: expected.into()
            }),
            "{access:?} auto_approve {auto_approve} resume {resume:?}: {events:?}"
        );
    }
}

#[tokio::test]
async fn permission_requests_auto_accept_the_preferred_allow_option() {
    for auto_approve in [true, false] {
        let (controls, _steer, _token) = controls();
        let mut req = request("scenario:permission");
        req.auto_approve = auto_approve;
        let events = run_to_end(&harness(), req, controls).await;
        assert!(
            events.contains(&AgentEvent::TextDelta {
                text: "approved".into()
            }),
            "auto_approve {auto_approve}: {events:?}"
        );
        assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
    }
}

#[tokio::test]
async fn steering_extension_injects_mid_turn() {
    let (controls, steer, _token) = controls();
    let harness = harness();
    let stream = harness
        .run(request("scenario:steer-ext"), controls)
        .await
        .expect("run starts");
    let events = tokio::time::timeout(Duration::from_secs(10), async move {
        let mut events = Vec::new();
        let mut stream = stream;
        while let Some(ev) = stream.next().await {
            let ev = ev.expect("stream event");
            if matches!(ev, AgentEvent::TextDelta { ref text } if text == "first") {
                steer
                    .send(SteerMessage {
                        prompt: "redirect please".into(),
                        message_id: None,
                        attachments: Vec::new(),
                        config: None,
                    })
                    .await
                    .expect("steer sent");
            }
            events.push(ev);
        }
        events
    })
    .await
    .expect("run finished in time");

    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Steered { .. })),
        "{events:?}"
    );
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "steered".into()
    }));
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn steer_racing_the_turn_end_never_emits_steered_after_done() {
    let (controls, steer, _token) = controls();
    let harness = harness();
    let stream = harness
        .run(request("scenario:steer-race"), controls)
        .await
        .expect("run starts");
    let events = tokio::time::timeout(Duration::from_secs(10), async move {
        let mut events = Vec::new();
        let mut stream = stream;
        while let Some(ev) = stream.next().await {
            let ev = ev.expect("stream event");
            if matches!(ev, AgentEvent::TextDelta { ref text } if text == "first") {
                steer
                    .send(SteerMessage {
                        prompt: "redirect please".into(),
                        message_id: None,
                        attachments: Vec::new(),
                        config: None,
                    })
                    .await
                    .expect("steer sent");
            }
            events.push(ev);
        }
        events
    })
    .await
    .expect("run finished in time");

    assert_eq!(
        dones(&events),
        vec![(DoneStatus::Completed, None)],
        "{events:?}"
    );
    let steered = events
        .iter()
        .position(|e| matches!(e, AgentEvent::Steered { .. }))
        .expect("steer landed in the turn: a Steered boundary must exist");
    let done = events
        .iter()
        .position(|e| matches!(e, AgentEvent::Done { .. }))
        .expect("checked above");
    assert!(
        steered < done,
        "Steered after Done strands the session: {events:?}"
    );
}

#[tokio::test]
async fn rejected_steer_queues_and_delivers_at_the_turn_boundary() {
    let (controls, steer, _token) = controls();
    let harness = harness();
    let stream = harness
        .run(request("scenario:steer-queue"), controls)
        .await
        .expect("run starts");
    let events = tokio::time::timeout(Duration::from_secs(10), async move {
        let mut events = Vec::new();
        let mut stream = stream;
        let mut steer = Some(steer);
        while let Some(ev) = stream.next().await {
            let ev = ev.expect("stream event");
            if matches!(ev, AgentEvent::TextDelta { ref text } if text == "first")
                && let Some(steer) = &steer
            {
                steer
                    .send(SteerMessage {
                        prompt: "redirect please".into(),
                        message_id: None,
                        attachments: Vec::new(),
                        config: None,
                    })
                    .await
                    .expect("steer sent");
            }
            if matches!(ev, AgentEvent::TextDelta { ref text } if text == "boundary") {
                steer = None;
            }
            events.push(ev);
        }
        events
    })
    .await
    .expect("run finished in time");

    assert_eq!(
        dones(&events),
        vec![(DoneStatus::Completed, None), (DoneStatus::Completed, None)],
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Steered { .. })),
        "{events:?}"
    );
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "boundary".into()
    }));
}

#[tokio::test]
async fn interrupt_sends_session_cancel_and_ends_interrupted() {
    let (controls, _steer, token) = controls();
    let harness = harness();
    let stream = harness
        .run(request("scenario:interrupt"), controls)
        .await
        .expect("run starts");
    let events = tokio::time::timeout(Duration::from_secs(10), async move {
        let mut events = Vec::new();
        let mut stream = stream;
        while let Some(ev) = stream.next().await {
            let ev = ev.expect("stream event");
            if matches!(ev, AgentEvent::TextDelta { ref text } if text == "working") {
                token.cancel();
            }
            events.push(ev);
        }
        events
    })
    .await
    .expect("run finished in time");
    assert_eq!(dones(&events), vec![(DoneStatus::Interrupted, None)]);
}

#[tokio::test]
async fn wedged_agent_escalates_to_signals_and_still_ends_interrupted() {
    let (controls, _steer, token) = controls();
    let harness = harness().with_graces(Duration::from_millis(100), Duration::from_millis(200));
    let stream = harness
        .run(request("scenario:wedge"), controls)
        .await
        .expect("run starts");
    let events = tokio::time::timeout(Duration::from_secs(10), async move {
        let mut events = Vec::new();
        let mut stream = stream;
        while let Some(ev) = stream.next().await {
            let ev = ev.expect("stream event");
            if matches!(ev, AgentEvent::TextDelta { ref text } if text == "working") {
                token.cancel();
            }
            events.push(ev);
        }
        events
    })
    .await
    .expect("escalation reaped the child in time");
    let dones = dones(&events);
    assert_eq!(dones.len(), 1, "{events:?}");
    assert_eq!(dones[0].0, DoneStatus::Interrupted);
}

#[tokio::test]
async fn refusal_maps_to_an_errored_done() {
    let (controls, _steer, _token) = controls();
    let events = run_to_end(&harness(), request("scenario:refusal"), controls).await;
    let dones = dones(&events);
    assert_eq!(dones.len(), 1);
    assert_eq!(dones[0].0, DoneStatus::Errored);
    assert!(dones[0].1.as_deref().unwrap_or("").contains("refused"));
}

#[tokio::test]
async fn resume_loads_the_session_and_drops_replayed_history() {
    let (controls, _steer, _token) = controls();
    let mut req = request("scenario:resumed");
    req.resume = Some("s-loaded".into());
    let events = run_to_end(&harness(), req, controls).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta { text } if text.contains("old reply"))),
        "{events:?}"
    );
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::SessionStarted { session_id, .. } if session_id == "s-loaded"
    )));
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "back again".into()
    }));
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn an_unfinished_restore_errors_and_keeps_the_session() {
    for (resume, says) in [
        ("load-hang", Some("did not finish within")),
        ("load-busy", Some("session store is locked")),
        ("load-exit", None),
    ] {
        let (controls, _steer, _token) = controls();
        let mut req = request("scenario:echo-prompt");
        req.resume = Some(resume.into());
        let harness = harness().with_session_load_timeout(Duration::from_millis(300));
        let events = run_to_end(&harness, req, controls).await;
        assert!(
            !events.iter().any(|e| matches!(
                e,
                AgentEvent::SessionStarted { .. } | AgentEvent::Error { .. }
            )),
            "{resume}: {events:?}"
        );
        let done: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Done {
                    status,
                    error,
                    session_id,
                    ..
                } => Some((
                    *status,
                    error.clone().unwrap_or_default(),
                    session_id.clone(),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(done.len(), 1, "{resume}: {events:?}");
        assert_eq!(done[0].0, DoneStatus::Errored, "{resume}: {done:?}");
        assert_eq!(done[0].2.as_deref(), Some(resume), "{resume}: {done:?}");
        if let Some(says) = says {
            let error = &done[0].1;
            assert!(
                error.contains(&format!("could not restore session {resume}"))
                    && error.contains(says),
                "{resume}: {error}"
            );
        }
    }
}

#[tokio::test]
async fn an_unknown_session_starts_fresh_with_a_notice() {
    let (controls, _steer, _token) = controls();
    let mut req = request("scenario:echo-prompt");
    req.resume = Some("load-fail".into());
    let events = run_to_end(&harness(), req, controls).await;
    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::Error { message }
                if message.contains("could not restore session load-fail")
                    && message.contains("without the previous context")
        )),
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::SessionStarted { session_id, .. } if session_id == "s-fresh"
        )),
        "{events:?}"
    );
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}
#[test]
fn descriptor_surface_matches_registry_expectations() {
    let harness = AcpHarness::grok();
    assert_eq!(harness.id(), HarnessId::Grok);
    assert_eq!(harness.display_name(), "Grok");
    assert!(harness.supports_steering());
    assert_eq!(harness.steering_mode(), SteeringMode::StepBoundary);
    assert_eq!(
        harness.reasoning_levels(),
        &[
            zeron_proto::ReasoningLevel::Low,
            zeron_proto::ReasoningLevel::Medium,
            zeron_proto::ReasoningLevel::High,
        ]
    );
}

#[tokio::test]
async fn models_are_discovered_from_the_acp_session() {
    let harness = AcpHarness::hermes().with_executable(fixture_path());
    let models = harness.models().await.expect("discovery");
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec!["grok-4-fast", "grok-4.5"], "{models:?}");
    assert_eq!(
        models[0].reasoning_levels,
        vec![
            zeron_proto::ReasoningLevel::Low,
            zeron_proto::ReasoningLevel::Medium,
            zeron_proto::ReasoningLevel::High,
        ],
        "{models:?}"
    );
    assert_eq!(models[0].description.as_deref(), Some("Fast tier"));
    let again = harness.models().await.expect("cached");
    assert_eq!(again, models);
}

#[tokio::test]
async fn models_enrich_from_the_static_catalog_on_id_match() {
    let harness = AcpHarness::grok().with_executable(fixture_path());
    let models = harness.models().await.expect("discovery");
    let grok45 = models
        .iter()
        .find(|m| m.id == "grok-4.5")
        .expect("grok-4.5");
    assert_eq!(
        grok45.description.as_deref(),
        Some("xAI's coding model — 500k context"),
        "{grok45:?}"
    );
}

#[tokio::test]
async fn models_fall_back_to_the_static_catalog_when_the_probe_fails() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let broken = dir.path().join("broken-acp");
    std::fs::write(&broken, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o755)).unwrap();
    let harness = AcpHarness::hermes().with_executable(broken);
    assert!(harness.installed());
    let models = harness.models().await.expect("static fallback");
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec!["hermes-4-405b", "hermes-4-70b"], "{models:?}");
}

#[tokio::test]
async fn missing_override_is_not_installed_and_fails_discovery() {
    let harness = AcpHarness::hermes().with_executable("/nonexistent/never-an-acp");
    assert!(!harness.installed());
    let err = harness.models().await.expect_err("missing override");
    assert!(
        matches!(err, zeron_harness::HarnessError::NotInstalled(_)),
        "{err:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn hung_handshake_errors_instead_of_spinning_forever() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("hung-agent.sh");
    std::fs::write(&script, "#!/bin/sh\nexec sleep 1000\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let harness = AcpHarness::grok()
        .with_executable(&script)
        .with_handshake_timeout(Duration::from_millis(300));
    let (controls, _steer, _token) = controls();
    let events = run_to_end(&harness, request("hi"), controls).await;
    let dones = dones(&events);
    assert_eq!(dones.len(), 1, "{events:?}");
    let (status, error) = &dones[0];
    assert_eq!(*status, DoneStatus::Errored);
    let error = error.as_deref().unwrap_or_default();
    assert!(
        error.contains("did not complete the ACP handshake"),
        "{error}"
    );
}
#[test]
fn hermes_and_pi_descriptor_surfaces_match_registry_expectations() {
    let devin = AcpHarness::devin();
    assert_eq!(devin.id(), HarnessId::Devin);
    assert_eq!(devin.display_name(), "Devin");
    assert!(devin.supports_steering());
    assert_eq!(devin.steering_mode(), SteeringMode::StepBoundary);
    assert!(devin.reasoning_levels().is_empty());

    let hermes = AcpHarness::hermes();
    assert_eq!(hermes.id(), HarnessId::Hermes);
    assert_eq!(hermes.display_name(), "Hermes");
    assert!(hermes.supports_steering());
    assert_eq!(hermes.steering_mode(), SteeringMode::TurnBoundary);
    assert!(hermes.reasoning_levels().is_empty());

    let pi = zeron_harness::PiHarness::new();
    assert_eq!(pi.id(), HarnessId::Pi);
    assert_eq!(pi.display_name(), "Pi");
    assert!(pi.supports_steering());
    assert_eq!(pi.steering_mode(), SteeringMode::StepBoundary);
    assert!(pi.reasoning_levels().is_empty());
}

fn antigravity_harness() -> AcpHarness {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-antigravity-acp.sh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    AcpHarness::antigravity().with_executable(path)
}

async fn antigravity_config_sets(
    model: &str,
    reasoning: Option<ReasoningLevel>,
) -> Vec<AgentEvent> {
    let workspace = tempfile::tempdir().unwrap();
    let mut req = request("hi");
    req.model = Some(model.into());
    req.reasoning = reasoning;
    req.cwd = workspace.path().display().to_string();
    let (controls, _steer, _token) = controls();
    run_to_end(&antigravity_harness(), req, controls).await
}

#[tokio::test]
async fn antigravity_sign_in_reports_the_browser_url_and_authenticates() {
    let seen: std::sync::Arc<std::sync::Mutex<Vec<SignInProgress>>> = Default::default();
    let recorder = seen.clone();
    antigravity_harness()
        .sign_in(None, move |progress| {
            recorder.lock().unwrap().push(progress);
        })
        .await
        .expect("signed in");
    assert_eq!(
        *seen.lock().unwrap(),
        vec![SignInProgress::OpenBrowser(
            "https://accounts.google.com/o/oauth2/auth?client_id=fake".into()
        )]
    );
}

fn devin_auth_fixture() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-devin-auth.sh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    path
}

#[tokio::test]
async fn devin_sign_in_runs_the_given_method_in_the_given_environment() {
    let data = tempfile::tempdir().unwrap();
    let seen: std::sync::Arc<std::sync::Mutex<Vec<SignInProgress>>> = Default::default();
    let recorder = seen.clone();
    AcpHarness::devin()
        .with_executable(devin_auth_fixture())
        .sign_in_with(
            zeron_harness::acp::SignInOptions {
                method: Some("devin-browser".into()),
                env: vec![("XDG_DATA_HOME".into(), data.path().into())],
                url_filter: Some(|url| url.contains("redirect_uri=")),
                ..Default::default()
            },
            move |progress| recorder.lock().unwrap().push(progress),
        )
        .await
        .expect("signed in");
    assert_eq!(
        *seen.lock().unwrap(),
        vec![SignInProgress::OpenBrowser(
            "https://app.devin.ai/auth/cli/continue?redirect_uri=http%3A%2F%2F127.0.0.1%3A45678%2Fcallback&state=s"
                .into()
        )]
    );
    assert!(data.path().join("devin/credentials.toml").is_file());
}

#[tokio::test]
async fn an_agent_without_a_sign_in_method_refuses_a_default_sign_in() {
    let error = AcpHarness::devin()
        .with_executable(devin_auth_fixture())
        .sign_in(None, |_| {})
        .await
        .unwrap_err();
    assert!(error.to_string().contains("no sign-in flow"), "{error}");
}

#[cfg(not(windows))]
#[tokio::test]
async fn cli_command_runs_the_cli_without_the_server_arguments() {
    let fixture = fixture_path();
    let command = AcpHarness::grok()
        .with_executable(&fixture)
        .cli_command(&["login", "--device-auth"])
        .await
        .unwrap();
    let std = command.as_std();
    assert_eq!(std.get_program(), fixture.as_os_str());
    let args: Vec<_> = std
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args, ["login", "--device-auth"]);
}

#[tokio::test]
async fn antigravity_commands_include_logout() {
    let commands = antigravity_harness().commands().await.expect("commands");
    let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
    assert!(names.contains(&"plan"), "{names:?}");
    assert!(names.contains(&"logout"), "{names:?}");
}

#[tokio::test]
async fn antigravity_sign_out_logs_the_server_out() {
    antigravity_harness().sign_out().await.expect("signed out");
}

#[tokio::test]
async fn antigravity_run_without_sign_in_points_to_settings_instead_of_a_browser() {
    let workspace = tempfile::Builder::new()
        .prefix("needs-login")
        .tempdir()
        .unwrap();
    let mut req = request("hi");
    req.model = None;
    req.cwd = workspace.path().display().to_string();
    let (controls, _steer, _token) = controls();
    let events = run_to_end(&antigravity_harness(), req, controls).await;
    let dones = dones(&events);
    assert_eq!(dones.len(), 1, "{events:?}");
    assert_eq!(dones[0].0, DoneStatus::Errored);
    let error = dones[0].1.as_deref().unwrap_or_default();
    assert!(
        error.contains("Settings → Providers → Antigravity and connect an account"),
        "{error}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_auth_prompt_after_cancel_emits_one_interrupted_done() {
    let mut req = request("auth-prompt-after-cancel");
    req.model = None;
    let (controls, _steer, token) = controls();
    let harness = antigravity_harness();
    let mut stream = harness.run(req, controls).await.expect("run starts");
    let events = tokio::time::timeout(Duration::from_secs(10), async {
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            let event = event.expect("stream event");
            if matches!(&event, AgentEvent::TextDelta { text } if text == "Ready to cancel") {
                token.cancel();
            }
            events.push(event);
        }
        events
    })
    .await
    .expect("cancelled run finishes");
    assert!(token.is_cancelled(), "{events:?}");
    assert_eq!(
        dones(&events),
        vec![(DoneStatus::Interrupted, None)],
        "{events:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_stale_login_stops_background_probes_and_runs() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let server = dir.path().join("stale-antigravity-acp");
    let prompted = dir.path().join("prompted");
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-antigravity-acp.sh");
    std::fs::write(
        &server,
        format!(
            "#!/bin/sh\nFAKE_AGY_STALE_LOGIN='{}' exec '{}' \"$@\"\n",
            prompted.display(),
            fixture.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
    let harness = AcpHarness::antigravity().with_executable(&server);

    let models_err = tokio::time::timeout(Duration::from_secs(10), harness.models())
        .await
        .expect("model probe waited for the sign-in timeout")
        .expect_err("signed-out Antigravity must surface AuthRequired instead of stale fallback");
    assert_eq!(
        zeron_harness::CatalogFailure::classify(&models_err),
        zeron_harness::CatalogFailureCode::AuthRequired,
        "unexpected error: {models_err}"
    );
    assert_eq!(std::fs::read_to_string(&prompted).unwrap(), "x");

    let commands = tokio::time::timeout(Duration::from_secs(10), harness.commands())
        .await
        .expect("command probe waited for the sign-in timeout");
    if let Err(error) = commands {
        assert!(error.to_string().contains("isn't signed in"));
    }

    let mut req = request("hi");
    req.model = None;
    let (initial_controls, _, _) = controls();
    let events = tokio::time::timeout(
        Duration::from_secs(10),
        run_to_end(&harness, req, initial_controls),
    )
    .await
    .expect("run waited for the handshake timeout");
    let done = dones(&events);
    assert_eq!(done.len(), 1, "{events:?}");
    assert_eq!(done[0].0, DoneStatus::Errored);
    assert!(
        done[0]
            .1
            .as_deref()
            .unwrap_or_default()
            .contains("isn't signed in"),
        "{events:?}"
    );

    let stdout_server = dir.path().join("stdout-antigravity-acp");
    std::fs::write(
        &stdout_server,
        format!(
            "#!/bin/sh\nFAKE_AGY_STALE_LOGIN='{}' FAKE_AGY_STALE_LOGIN_STREAM='stdout' exec '{}' \"$@\"\n",
            prompted.display(),
            fixture.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stdout_server, std::fs::Permissions::from_mode(0o755)).unwrap();
    let stdout_harness = AcpHarness::antigravity().with_executable(stdout_server);
    let stdout_err = tokio::time::timeout(Duration::from_secs(10), stdout_harness.models())
        .await
        .expect("stdout sign-in prompt waited for the discovery timeout")
        .expect_err("signed-out stdout prompt must surface AuthRequired");
    assert_eq!(
        zeron_harness::CatalogFailure::classify(&stdout_err),
        zeron_harness::CatalogFailureCode::AuthRequired,
        "unexpected error: {stdout_err}"
    );

    let turn_server = dir.path().join("turn-antigravity-acp");
    std::fs::write(
        &turn_server,
        format!(
            "#!/bin/sh\nFAKE_AGY_STALE_TURN='1' exec '{}' \"$@\"\n",
            fixture.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&turn_server, std::fs::Permissions::from_mode(0o755)).unwrap();
    let turn_harness = AcpHarness::antigravity().with_executable(turn_server);
    let mut req = request("hi");
    req.model = None;
    let (turn_controls, _, _) = controls();
    let events = tokio::time::timeout(
        Duration::from_secs(10),
        run_to_end(&turn_harness, req, turn_controls),
    )
    .await
    .expect("turn waited for the sign-in timeout");
    let done = dones(&events);
    assert_eq!(done.len(), 1, "{events:?}");
    assert_eq!(done[0].0, DoneStatus::Errored);
    assert!(
        done[0]
            .1
            .as_deref()
            .unwrap_or_default()
            .contains("isn't signed in"),
        "{events:?}"
    );
}

#[test]
fn antigravity_descriptor_surface_matches_registry_expectations() {
    let antigravity = AcpHarness::antigravity();
    assert_eq!(antigravity.id(), HarnessId::Antigravity);
    assert_eq!(antigravity.display_name(), "Antigravity");
    assert!(antigravity.supports_steering());
    assert_eq!(antigravity.steering_mode(), SteeringMode::StepBoundary);
    assert!(antigravity.reasoning_levels().is_empty());
}

#[tokio::test]
async fn antigravity_runs_the_picked_effort_variant_unattended() {
    let events = antigravity_config_sets("gemini-3.7-flash", Some(ReasoningLevel::Medium)).await;
    assert!(
        events.contains(&AgentEvent::TextDelta {
            text: "sets:model=gemini-3.7-flash-medium;mode=yolo;".into()
        }),
        "{events:?}"
    );
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn antigravity_stops_before_prompt_when_the_model_is_rejected() {
    let workspace = tempfile::Builder::new()
        .prefix("reject-model")
        .tempdir()
        .unwrap();
    let mut req = request("hi");
    req.model = Some("gemini-3.7-flash".into());
    req.reasoning = Some(ReasoningLevel::Medium);
    req.cwd = workspace.path().display().to_string();
    let (controls, _steer, _token) = controls();
    let events = run_to_end(&antigravity_harness(), req, controls).await;

    assert!(
        !events
            .iter()
            .any(|event| matches!(event, AgentEvent::TextDelta { .. })),
        "{events:?}"
    );
    let done = dones(&events);
    assert_eq!(done.len(), 1, "{events:?}");
    assert_eq!(done[0].0, DoneStatus::Errored);
    assert!(
        done[0]
            .1
            .as_deref()
            .is_some_and(|error| error.contains("rejected requested model")),
        "{events:?}"
    );
}

#[tokio::test]
async fn antigravity_clamps_to_an_offered_level_and_keeps_saved_variant_ids() {
    let clamped = antigravity_config_sets("gemini-3.1-pro", Some(ReasoningLevel::Medium)).await;
    assert!(
        clamped.contains(&AgentEvent::TextDelta {
            text: "sets:model=gemini-pro-agent;mode=yolo;".into()
        }),
        "{clamped:?}"
    );
    let saved = antigravity_config_sets("gemini-3.7-flash-low", Some(ReasoningLevel::High)).await;
    assert!(
        saved.contains(&AgentEvent::TextDelta {
            text: "sets:model=gemini-3.7-flash-low;mode=yolo;".into()
        }),
        "{saved:?}"
    );
}

#[tokio::test]
async fn antigravity_models_group_effort_variants_into_one_row() {
    let models = antigravity_harness().models().await.expect("discovery");
    let rows: Vec<(&str, &str, &[ReasoningLevel])> = models
        .iter()
        .map(|m| {
            (
                m.id.as_str(),
                m.label.as_str(),
                m.reasoning_levels.as_slice(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (
                "gemini-3.7-flash",
                "Gemini 3.7 Flash",
                &[
                    ReasoningLevel::Low,
                    ReasoningLevel::Medium,
                    ReasoningLevel::High
                ][..]
            ),
            (
                "gemini-3.1-pro",
                "Gemini 3.1 Pro",
                &[ReasoningLevel::Low, ReasoningLevel::High][..]
            ),
        ]
    );
    assert!(models.iter().all(|m| m.description.is_none()), "{models:?}");
}

#[test]
fn only_antigravity_offers_access_modes_beyond_full_access() {
    assert_eq!(AcpHarness::antigravity().access_modes(), AccessMode::WITH_AUTO);
    assert_eq!(
        AcpHarness::grok().access_modes(),
        [AccessMode::Auto, AccessMode::FullAccess]
    );
    for harness in [AcpHarness::devin(), AcpHarness::hermes()] {
        assert_eq!(
            harness.access_modes(),
            [AccessMode::FullAccess],
            "{}",
            harness.display_name()
        );
    }
    for harness in [
        AcpHarness::antigravity(),
        AcpHarness::grok(),
        AcpHarness::devin(),
        AcpHarness::hermes(),
    ] {
        assert!(!harness.supports_plan(), "{}", harness.display_name());
    }
}

#[test]
fn a_new_access_mode_needs_a_new_agent_where_it_is_honored() {
    let full = RunRequest {
        auto_approve: false,
        ..request("hi")
    };
    let supervised = RunRequest {
        access: AccessMode::Supervised,
        ..full.clone()
    };
    assert!(!AcpHarness::antigravity().reconfigures_in_place(&full, &supervised));
    let auto_approved = RunRequest {
        auto_approve: true,
        ..supervised.clone()
    };
    assert!(AcpHarness::antigravity().reconfigures_in_place(&full, &auto_approved));
    assert!(!AcpHarness::grok().reconfigures_in_place(&full, &supervised));
}

fn answering_controls(
    answer: Option<&'static str>,
) -> (RunControls, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let (controls, _steer, _token) = controls();
    let asked: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let record = asked.clone();
    let controls = RunControls {
        request_input: Box::new(move |questions| {
            let (tx, rx) = oneshot::channel();
            record
                .lock()
                .unwrap()
                .extend(questions.iter().map(|q| q.question.clone()));
            if let Some(answer) = answer {
                let _ = tx.send(
                    questions
                        .iter()
                        .map(|q| UserInputAnswer {
                            question_id: q.id.clone(),
                            labels: vec![answer.into()],
                        })
                        .collect(),
                );
            }
            rx
        }),
        ..controls
    };
    (controls, asked)
}

async fn antigravity_permissions(
    access: AccessMode,
    auto_approve: bool,
    workspace: &str,
    answer: Option<&'static str>,
) -> (Vec<String>, Vec<String>, Vec<(DoneStatus, Option<String>)>) {
    let workspace = tempfile::Builder::new()
        .prefix(workspace)
        .tempdir()
        .unwrap();
    let mut req = request("permissions");
    req.model = Some("gemini-3.7-flash".into());
    req.reasoning = Some(ReasoningLevel::Medium);
    req.cwd = workspace.path().display().to_string();
    req.access = access;
    req.auto_approve = auto_approve;
    let (controls, asked) = answering_controls(answer);
    let events = run_to_end(&antigravity_harness(), req, controls).await;
    let texts = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.clone()),
            _ => None,
        })
        .collect();
    let asked = asked.lock().unwrap().clone();
    (texts, asked, dones(&events))
}

#[tokio::test]
async fn antigravity_full_access_runs_in_yolo_and_allows_every_permission_unasked() {
    for (access, auto_approve) in [
        (AccessMode::FullAccess, false),
        (AccessMode::FullAccess, true),
        (AccessMode::Supervised, true),
    ] {
        let (texts, asked, done) =
            antigravity_permissions(access, auto_approve, "full", Some("No")).await;
        assert_eq!(
            texts,
            [
                "sets:model=gemini-3.7-flash-medium;mode=yolo; perms:read=always;edit=always;execute=always;"
            ],
            "{access:?} auto_approve {auto_approve}"
        );
        assert!(asked.is_empty(), "{asked:?}");
        assert_eq!(done, vec![(DoneStatus::Completed, None)]);
    }
}

#[tokio::test]
async fn antigravity_supervised_stays_in_default_and_asks_before_edits_and_commands() {
    let (texts, asked, done) =
        antigravity_permissions(AccessMode::Supervised, false, "supervised", Some("No")).await;
    assert_eq!(
        texts,
        ["sets:model=gemini-3.7-flash-medium; perms:read=once;edit=no;execute=no;"]
    );
    assert_eq!(
        asked,
        [
            "Antigravity wants to modify /w/src/lib.rs. Allow it?",
            "Antigravity wants to run `cargo test`. Allow it?",
        ]
    );
    assert_eq!(done, vec![(DoneStatus::Completed, None)]);

    let (texts, asked, _) =
        antigravity_permissions(AccessMode::Supervised, false, "supervised", Some("Yes")).await;
    assert_eq!(
        texts,
        ["sets:model=gemini-3.7-flash-medium; perms:read=once;edit=once;execute=once;"]
    );
    assert_eq!(asked.len(), 2, "{asked:?}");

    let (texts, _, _) =
        antigravity_permissions(AccessMode::Supervised, false, "supervised", None).await;
    assert_eq!(
        texts,
        ["sets:model=gemini-3.7-flash-medium; perms:read=once;edit=no;execute=no;"]
    );
}

#[tokio::test]
async fn antigravity_auto_accept_edits_allows_edits_and_asks_before_commands() {
    let (texts, asked, done) =
        antigravity_permissions(AccessMode::AutoAcceptEdits, false, "edits", Some("No")).await;
    assert_eq!(
        texts,
        ["sets:model=gemini-3.7-flash-medium; perms:read=once;edit=once;execute=no;"]
    );
    assert_eq!(asked, ["Antigravity wants to run `cargo test`. Allow it?"]);
    assert_eq!(done, vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn antigravity_supervised_leaves_yolo_or_does_not_start() {
    let (texts, _, done) =
        antigravity_permissions(AccessMode::Supervised, false, "yolo-current", Some("No")).await;
    assert_eq!(
        texts,
        ["sets:model=gemini-3.7-flash-medium;mode=default; perms:read=once;edit=no;execute=no;"]
    );
    assert_eq!(done, vec![(DoneStatus::Completed, None)]);

    let (texts, asked, done) = antigravity_permissions(
        AccessMode::Supervised,
        false,
        "yolo-current-reject-mode-",
        Some("Yes"),
    )
    .await;
    assert!(texts.is_empty(), "{texts:?}");
    assert!(asked.is_empty(), "{asked:?}");
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!(done[0].0, DoneStatus::Errored);
    assert!(
        done[0]
            .1
            .as_deref()
            .is_some_and(|error| error.contains("rejected session mode")),
        "{done:?}"
    );
}

#[tokio::test]
async fn devin_spec_drives_the_shared_acp_wire() {
    let devin = AcpHarness::devin().with_executable(fixture_path());
    let (controls, _steer, _token) = controls();
    let events = run_to_end(&devin, request("scenario:happy"), controls).await;
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::SessionStarted { harness, .. } if *harness == HarnessId::Devin
    )));
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "Hello".into()
    }));
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn prompt_complete_extension_settles_a_hung_prompt_response() {
    let (controls, _steer, _token) = controls();
    let mut stream = harness()
        .run(request("scenario:prompt-complete-hang"), controls)
        .await
        .expect("run starts");
    let events = tokio::time::timeout(Duration::from_secs(10), async {
        let mut events = Vec::new();
        while let Some(ev) = stream.next().await {
            let ev = ev.expect("stream event");
            let done = matches!(ev, AgentEvent::Done { .. });
            events.push(ev);
            if done {
                break;
            }
        }
        events
    })
    .await
    .expect("notification settled the turn despite the hung RPC");
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "pong".into()
    }));
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
}

#[tokio::test]
async fn stale_prompt_complete_never_settles_a_newer_turn() {
    let (controls, _steer, _token) = controls();
    let mut stream = harness()
        .run(request("scenario:prompt-complete-stale"), controls)
        .await
        .expect("run starts");
    let events = tokio::time::timeout(Duration::from_secs(10), async {
        let mut events = Vec::new();
        while let Some(ev) = stream.next().await {
            let ev = ev.expect("stream event");
            let done = matches!(ev, AgentEvent::Done { .. });
            events.push(ev);
            if done {
                break;
            }
        }
        events
    })
    .await
    .expect("real response settled the turn");
    let text = events
        .iter()
        .position(|e| matches!(e, AgentEvent::TextDelta { text } if text == "real answer"))
        .expect("real content precedes the settle");
    let done = events
        .iter()
        .position(|e| matches!(e, AgentEvent::Done { .. }))
        .expect("done");
    assert!(text < done, "{events:?}");
    assert!(matches!(
        &events[done],
        AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        }
    ));
    assert!(events.contains(&AgentEvent::Usage {
        input_tokens: 9,
        output_tokens: 4
    }));
}

#[tokio::test]
async fn grok_subagent_lifecycle_tails_the_disk_transcript_into_tagged_events() {
    let tmp = tempfile::tempdir().unwrap();
    let child_dir = tmp.path().join("%2Ftmp").join("sub-1");
    std::fs::create_dir_all(&child_dir).unwrap();
    let history = child_dir.join("chat_history.jsonl");
    std::fs::write(
        &history,
        concat!(
            "{\"type\":\"system\",\"content\":\"You are a Grok Build subagent\"}\n",
            "{\"type\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"Count the files.\"}],\"prompt_index\":0}\n",
            "{\"type\":\"reasoning\",\"id\":\"rs-1\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"Listing the directory.\"}],\"encrypted_content\":\"opaque\",\"status\":\"completed\"}\n",
            "{\"type\":\"assistant\",\"content\":\"\",\"tool_calls\":[{\"id\":\"call-1-0\",\"name\":\"run_terminal_command\",\"arguments\":\"{\\\"command\\\":\\\"ls\\\"}\"}],\"model_id\":\"grok-4.6-build\"}\n",
            "{\"type\":\"tool_result\",\"tool_call_id\":\"call-1-0\",\"content\":\"a.txt\\nb.txt\"}\n",
        ),
    )
    .unwrap();
    let append_to = history.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(700)).await;
        use std::io::Write as _;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(append_to)
            .unwrap();
        writeln!(
            f,
            "{}",
            "{\"type\":\"assistant\",\"content\":\"two files\",\"model_id\":\"grok-4.6-build\"}"
        )
        .unwrap();
    });

    let (controls, _steer, _token) = controls();
    let harness = harness().with_sessions_root(tmp.path());
    let events = run_to_end(&harness, request("scenario:subagent"), controls).await;

    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::ToolCall { id, call: ToolCall::Unknown { name, .. } }
                if id == "sp1" && name == "Agent: Count files"
        )),
        "{events:?}"
    );

    let tagged: Vec<&AgentEvent> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Subagent {
                parent_tool_use_id,
                event,
            } => {
                assert_eq!(parent_tool_use_id, "sp1", "{events:?}");
                Some(event.as_ref())
            }
            _ => None,
        })
        .collect();
    let pos = |pred: &dyn Fn(&AgentEvent) -> bool| tagged.iter().position(|e| pred(e));
    let reasoning = pos(&|e| {
        matches!(e, AgentEvent::ReasoningDelta { text } if text.starts_with("Listing the directory."))
    })
    .expect("reasoning entry tailed");
    let tool = pos(&|e| {
        matches!(
            e,
            AgentEvent::ToolCall { id, call: zeron_proto::ToolCall::Exec { command } }
                if id == "call-1-0" && command == "ls"
        )
    })
    .expect("tool call typed from disk");
    let result = pos(&|e| {
        matches!(
            e,
            AgentEvent::ToolResult { id, is_error: false, output: Some(o), .. }
                if id == "call-1-0" && o.contains("a.txt")
        )
    })
    .expect("tool result tailed");
    let text =
        pos(&|e| matches!(e, AgentEvent::TextDelta { text } if text.starts_with("two files")))
            .expect("mid-run append tailed");
    let done = pos(&|e| {
        matches!(
            e,
            AgentEvent::Done {
                status: DoneStatus::Completed,
                ..
            }
        )
    })
    .expect("tagged done from subagent_finished");
    assert!(
        reasoning < tool && tool < result && result < text && text < done,
        "{tagged:?}"
    );
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[cfg(unix)]
fn devin_fixture() -> (tempfile::TempDir, AcpHarness) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("devin.py");
    std::fs::write(
        &script,
        r#"#!/usr/bin/env python3
import json, pathlib, sys, threading, time
root = pathlib.Path(__file__).parent

def emit(frame):
    print(json.dumps(dict(jsonrpc='2.0', **frame)), flush=True)

def config(model):
    return [{'id':'model', 'category':'model', 'type':'select',
             'currentValue':'gpt-old', 'options':[{'value':model, 'name':model}]}]

if sys.argv[1:] == ['models', 'list', '--format', 'json']:
    with (root / 'probes').open('a') as f: f.write('probe\n')
    state = (root / 'state').read_text()
    if state == 'hang': time.sleep(60)
    if state == 'error':
        print('account unavailable', file=sys.stderr)
        sys.exit(1)
    time.sleep(0.1)
    print(json.dumps({'families':[{'variants':[{'model_uid':state, 'label':state}]}]}))
    sys.exit(0)
assert sys.argv[1:] == ['acp'], sys.argv
selected = None

def refresh():
    # An unrelated session must not satisfy the requested-model wait.
    emit({'method':'session/update', 'params':{'sessionId':'other', 'update':{
        'sessionUpdate':'config_option_update', 'configOptions':config('gpt-new')}}})
    time.sleep(0.1)
    (root / 'refreshed').touch()
    emit({'method':'session/update', 'params':{'sessionId':'s-1', 'update':{
        'sessionUpdate':'config_option_update', 'configOptions':config('gpt-new')}}})

for line in sys.stdin:
    req = json.loads(line)
    method = req.get('method')
    result = {}
    if method == 'initialize': result = {'protocolVersion':1, 'agentCapabilities':{}}
    elif method == 'session/new':
        result = {'sessionId':'s-1', 'configOptions':config('gpt-old')}
    elif method == 'session/set_config_option':
        selected = req['params']['value']
        assert (root / 'refreshed').exists(), 'selected before own session refreshed'
        if (root / 'state').read_text() == 'reject':
            emit({'id':req['id'], 'error':{'code':-32602, 'message':'model unavailable'}})
            continue
        assert selected == 'gpt-new', selected
    elif method == 'session/prompt':
        (root / 'prompted').write_text(selected or 'default')
        result = {'stopReason':'end_turn'}
    early = (root / 'state').read_text() == 'early'
    if method == 'session/new' and early: refresh()
    emit({'id':req['id'], 'result':result})
    if method == 'session/new' and not early: threading.Thread(target=refresh, daemon=True).start()
    if method == 'session/prompt': break
"#,
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.path().join("state"), "gpt-old").unwrap();
    let harness = AcpHarness::devin().with_executable(script);
    (dir, harness)
}

#[cfg(unix)]
#[tokio::test]
async fn devin_models_refresh_between_calls_and_coalesce_overlapping_probes() {
    let (dir, harness) = devin_fixture();
    let (first, overlap) = tokio::join!(harness.models(), harness.models());
    assert_eq!(first.unwrap()[0].id, "gpt-old");
    assert_eq!(overlap.unwrap()[0].id, "gpt-old");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("probes"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    std::fs::write(dir.path().join("state"), "gpt-new").unwrap();
    assert_eq!(harness.models().await.unwrap()[0].id, "gpt-new");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("probes"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

#[cfg(unix)]
#[tokio::test]
async fn devin_discovery_errors_and_timeouts_retain_last_good_then_recover() {
    let (dir, harness) = devin_fixture();
    let harness = harness.with_model_discovery_timeout(Duration::from_millis(500));
    assert_eq!(harness.models().await.unwrap()[0].id, "gpt-old");
    std::fs::write(dir.path().join("state"), "error").unwrap();
    assert_eq!(harness.models().await.unwrap()[0].id, "gpt-old");
    std::fs::write(dir.path().join("state"), "hang").unwrap();
    assert_eq!(harness.models().await.unwrap()[0].id, "gpt-old");
    std::fs::write(dir.path().join("state"), "gpt-new").unwrap();
    assert_eq!(harness.models().await.unwrap()[0].id, "gpt-new");
}

#[cfg(unix)]
#[tokio::test]
async fn devin_waits_for_refreshed_variant_before_prompting() {
    let (dir, harness) = devin_fixture();
    let (controls, _steer, _token) = controls();
    let mut req = request("Say hello");
    req.model = Some("gpt-new".into());
    let events = run_to_end(&harness, req, controls).await;
    assert_eq!(
        dones(&events),
        vec![(DoneStatus::Completed, None)],
        "{events:?}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("prompted")).unwrap(),
        "gpt-new"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn devin_rejected_model_never_prompts_with_a_different_model() {
    let (dir, harness) = devin_fixture();
    std::fs::write(dir.path().join("state"), "reject").unwrap();
    let (controls, _steer, _token) = controls();
    let mut req = request("Say hello");
    req.model = Some("gpt-new".into());
    let events = run_to_end(&harness, req, controls).await;
    assert!(
        dones(&events)
            .iter()
            .any(|(status, error)| *status == DoneStatus::Errored
                && error
                    .as_deref()
                    .is_some_and(|e| e.contains("model unavailable"))),
        "{events:?}"
    );
    assert!(!dir.path().join("prompted").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn devin_keeps_model_refresh_that_precedes_session_response() {
    let (dir, harness) = devin_fixture();
    std::fs::write(dir.path().join("state"), "early").unwrap();
    let (controls, _steer, _token) = controls();
    let mut req = request("Say hello");
    req.model = Some("gpt-new".into());
    let events = run_to_end(&harness, req, controls).await;
    assert_eq!(
        dones(&events),
        vec![(DoneStatus::Completed, None)],
        "{events:?}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("prompted")).unwrap(),
        "gpt-new"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn devin_missing_variant_is_bounded_and_never_prompts() {
    let (dir, harness) = devin_fixture();
    let harness = harness.with_handshake_timeout(Duration::from_millis(300));
    let (controls, _steer, _token) = controls();
    let mut req = request("Say hello");
    req.model = Some("gpt-missing".into());
    let events = run_to_end(&harness, req, controls).await;
    assert!(
        dones(&events)
            .iter()
            .any(|(status, _)| *status == DoneStatus::Errored),
        "{events:?}"
    );
    assert!(!dir.path().join("prompted").exists());
}

#[test]
fn antigravity_sign_in_preserves_relative_home_auth_in_a_separate_process() {
    let parent_cwd = tempfile::tempdir().unwrap();
    let child_home = tempfile::tempdir().unwrap();
    let gemini_home = child_home.path().join("relative-gemini-home");
    let settings = gemini_home.join("antigravity-acp");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(
        settings.join("settings.json"),
        r#"{"auth":{"type":"oauth-business"}}"#,
    )
    .unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "antigravity_auth_path_subprocess", "--nocapture"])
        .current_dir(parent_cwd.path())
        .env("HOME", child_home.path())
        .env("GEMINI_HOME", "relative-gemini-home")
        .env("ZERON_TEST_EXPECTED_GEMINI_HOME", &gemini_home)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[tokio::test]
async fn antigravity_auth_path_subprocess() {
    if std::env::var_os("ZERON_TEST_EXPECTED_GEMINI_HOME").is_none() {
        return;
    }
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fake-antigravity-auth-path.sh");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        AcpHarness::antigravity()
            .with_executable(fixture)
            .sign_in(None, |_| {}),
    )
    .await
    .expect("sign-in timed out")
    .expect("configured business sign-in");
}

#[tokio::test]
async fn antigravity_wedge_emits_one_interrupted_done() {
    let (controls, _steer, token) = controls();
    let harness = AcpHarness::antigravity().with_executable(fixture_path());
    let stream = harness
        .run(request("scenario:wedge"), controls)
        .await
        .expect("run starts");
    let events = tokio::time::timeout(Duration::from_secs(6), async move {
        let mut events = Vec::new();
        let mut stream = stream;
        while let Some(ev) = stream.next().await {
            let ev = ev.expect("stream event");
            if matches!(ev, AgentEvent::TextDelta { ref text } if text == "working") {
                token.cancel();
            }
            events.push(ev);
        }
        events
    })
    .await
    .expect("escalation reaped the child in time");
    let dones = dones(&events);
    assert_eq!(dones.len(), 1, "{events:?}");
    assert_eq!(dones[0].0, DoneStatus::Interrupted);
}

#[tokio::test]
async fn antigravity_load_and_prompt_auth_expiry_point_to_sign_in() {
    for resume in [false, true] {
        let workspace = tempfile::Builder::new()
            .prefix("prompt-auth")
            .tempdir()
            .unwrap();
        let mut req = request("hi");
        req.model = None;
        req.cwd = workspace.path().display().to_string();
        req.resume = resume.then(|| "expired-session".into());
        let (controls, _, _) = controls();
        let events = run_to_end(&antigravity_harness(), req, controls).await;
        let done = dones(&events);
        assert_eq!(done.len(), 1, "{events:?}");
        assert_eq!(done[0].0, DoneStatus::Errored);
        assert!(
            done[0]
                .1
                .as_deref()
                .unwrap()
                .contains("Settings → Providers → Antigravity and connect an account"),
            "{events:?}"
        );
    }
}

#[tokio::test]
async fn antigravity_empty_reply_completes_once() {
    let workspace = tempfile::Builder::new()
        .prefix("empty-reply")
        .tempdir()
        .unwrap();
    let mut req = request("hi");
    req.model = None;
    req.cwd = workspace.path().display().to_string();
    let (controls, _, _) = controls();
    let events = run_to_end(&antigravity_harness(), req, controls).await;
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn antigravity_unknown_saved_model_fails_clearly() {
    let events = antigravity_config_sets("unknown-saved-model", None).await;
    let done = dones(&events);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].0, DoneStatus::Errored);
    assert!(
        done[0]
            .1
            .as_deref()
            .unwrap()
            .contains("unknown-saved-model")
    );
}

#[tokio::test]
async fn antigravity_spawn_failure_returns_an_error_for_the_engine_to_surface() {
    let workspace = tempfile::tempdir().unwrap();
    let missing = workspace.path().join("missing-acp-server");
    let harness = AcpHarness::antigravity().with_executable(&missing);
    let (controls, _, _) = controls();
    let result = harness.run(request("hi"), controls).await;
    let Err(error) = result else {
        panic!("spawn failure must reach the engine");
    };
    assert!(error.to_string().contains("missing-acp-server"), "{error}");
}

fn lifecycle_fixture() -> AcpHarness {
    AcpHarness::hermes()
        .with_executable(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-lifecycle-acp.sh"),
        )
        .with_graces(Duration::from_millis(100), Duration::from_millis(150))
}

#[tokio::test]
async fn acp_crash_reports_status_and_stderr_once() {
    for (prompt, status, tail) in [
        ("crash", "exit code 23", "last stderr context"),
        ("signal-crash", "signal 9", "signal context"),
        (
            "inherited-pipe-crash",
            "exit code 25",
            "inherited pipe context",
        ),
    ] {
        let (controls, _steer, _) = controls();
        let events = run_to_end(&lifecycle_fixture(), request(prompt), controls).await;
        let done = dones(&events);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].0, DoneStatus::Errored);
        let error = done[0].1.as_deref().unwrap();
        assert!(error.contains(status) && error.contains(tail), "{error}");
    }
}

#[tokio::test]
async fn acp_idle_crash_then_load_preserves_session() {
    let (ctl, _steer, _) = controls();
    let events = run_to_end(&lifecycle_fixture(), request("idle-crash"), ctl).await;
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
    let session = events
        .iter()
        .find_map(|event| match event {
            AgentEvent::Done { session_id, .. } => session_id.clone(),
            _ => None,
        })
        .unwrap();
    let (ctl, steer, _) = controls();
    drop(steer);
    let mut req = request("resumed");
    req.resume = Some(session);
    let events = run_to_end(&lifecycle_fixture(), req, ctl).await;
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "reply:resumed".into()
    }));
}

#[tokio::test]
async fn acp_failed_load_announces_lost_context() {
    let (ctl, steer, _) = controls();
    drop(steer);
    let mut req = request("fresh");
    req.resume = Some("missing".into());
    let events = run_to_end(&lifecycle_fixture(), req, ctl).await;
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Error { message } if message.contains("without the previous context"))));
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn acp_frames_and_model_effort_round_trip() {
    let (ctl, steer, _) = controls();
    drop(steer);
    let mut req = request("frames");
    req.model = Some("mock/model".into());
    req.reasoning = Some(ReasoningLevel::Max);
    let events = run_to_end(&lifecycle_fixture(), req, ctl).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta { text } if text.len() == 1024 * 1024 + 17))
    );
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
    assert_eq!(
        lifecycle_fixture().models().await.unwrap()[0].id,
        "mock/model"
    );
}

#[tokio::test]
async fn acp_error_stop_reason_is_failed() {
    let (ctl, steer, _) = controls();
    drop(steer);
    let events = run_to_end(&lifecycle_fixture(), request("error"), ctl).await;
    assert_eq!(dones(&events)[0].0, DoneStatus::Errored);
}

#[tokio::test]
async fn acp_interrupt_error_and_duplicate_terminal_settle_once() {
    let (ctl, _steer, token) = controls();
    let mut stream = lifecycle_fixture()
        .run(request("interrupt-error"), ctl)
        .await
        .unwrap();
    let events = tokio::time::timeout(Duration::from_secs(5), async {
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            let event = event.unwrap();
            if matches!(&event, AgentEvent::TextDelta { text } if text == "working") {
                token.cancel();
            }
            events.push(event);
        }
        events
    })
    .await
    .unwrap();
    assert_eq!(dones(&events), vec![(DoneStatus::Interrupted, None)]);
}

#[tokio::test]
async fn acp_interrupt_kills_tool_process_group() {
    let (ctl, _steer, token) = controls();
    let mut stream = lifecycle_fixture().run(request("tree"), ctl).await.unwrap();
    let mut tree_pids = Vec::new();
    let events = tokio::time::timeout(Duration::from_secs(5), async {
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            let event = event.unwrap();
            if let AgentEvent::TextDelta { text } = &event
                && let Some(pid) = text.strip_prefix("tree:")
            {
                tree_pids.push(pid.parse::<i32>().unwrap());
                token.cancel();
            }
            events.push(event);
        }
        events
    })
    .await
    .unwrap();
    assert_eq!(dones(&events), vec![(DoneStatus::Interrupted, None)]);
    assert_eq!(tree_pids.len(), 2);
    for pid in tree_pids {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        assert!(
            stat.is_empty() || stat.split_whitespace().nth(2) == Some("Z"),
            "{stat}"
        );
    }
}

#[tokio::test]
async fn acp_rejected_model_config_keeps_default_and_runs_prompt() {
    let (ctl, steer, _) = controls();
    drop(steer);
    let mut req = request("config-rejected");
    req.model = Some("mock/reject".into());
    let events = run_to_end(&lifecycle_fixture(), req, ctl).await;
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
    assert!(!events.iter().any(|e| matches!(e, AgentEvent::Error { .. })));
}

#[tokio::test]
async fn acp_dropping_stream_terminates_tool_tree() {
    let (ctl, _steer, _) = controls();
    let mut stream = lifecycle_fixture().run(request("tree"), ctl).await.unwrap();
    let mut pids = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while pids.len() < 2 {
            if let AgentEvent::TextDelta { text } = stream.next().await.unwrap().unwrap()
                && let Some(pid) = text.strip_prefix("tree:")
            {
                pids.push(pid.parse::<i32>().unwrap());
            }
        }
    })
    .await
    .unwrap();
    drop(stream);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if pids.iter().all(|pid| {
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
                stat.is_empty() || stat.split_whitespace().nth(2) == Some("Z")
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("consumer shutdown must terminate the tool tree");
}

#[tokio::test]
async fn antigravity_strips_echoed_background_task_wakeups_from_the_reply() {
    let workspace = tempfile::tempdir().unwrap();
    let mut req = request("echo-wakeup");
    req.model = None;
    req.cwd = workspace.path().display().to_string();
    let (controls, _steer, _token) = controls();
    let events = run_to_end(&antigravity_harness(), req, controls).await;

    let reply: String = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reply, "Waiting for the build.\n\n\n\nThe build finished.");
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

fn robust_harness() -> AcpHarness {
    AcpHarness::grok().with_executable(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-robust-acp.py"),
    )
}

#[tokio::test]
async fn noise_and_large_crlf_frame_preserve_the_complete_turn() {
    let (ctl, steer, _) = controls();
    drop(steer);
    let mut req = request("frames");
    req.model = None;
    req.cwd = std::env::temp_dir().display().to_string();
    let events = run_to_end(&robust_harness(), req, ctl).await;
    let text: String = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "x".repeat(2 * 1024 * 1024));
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn queued_updates_are_drained_before_completion_under_backpressure() {
    let (ctl, steer, _) = controls();
    drop(steer);
    let mut req = request("burst");
    req.model = None;
    req.cwd = std::env::temp_dir().display().to_string();
    let mut stream = robust_harness().run(req, ctl).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut text = String::new();
    let mut completed = false;
    let mut done = 0;
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(event) = stream.next().await {
            match event.unwrap() {
                AgentEvent::TextDelta { text: chunk } => {
                    assert!(!completed);
                    text.push_str(&chunk);
                }
                AgentEvent::AssistantMessageCompleted { .. } => completed = true,
                AgentEvent::Done { status, .. } => {
                    assert_eq!(status, DoneStatus::Completed);
                    assert_eq!(text, (0..300).map(|i| format!("{i},")).collect::<String>());
                    done += 1;
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert!(completed);
    assert_eq!(done, 1);
}

#[tokio::test]
async fn foreign_notifications_and_permissions_cannot_affect_parent_turn() {
    let (ctl, steer, _) = controls();
    drop(steer);
    let mut req = request("foreign");
    req.model = None;
    req.cwd = std::env::temp_dir().display().to_string();
    let events = run_to_end(&robust_harness(), req, ctl).await;
    let text: String = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "foreign permission rejected");
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn cancel_watchdog_ignores_late_settlement_for_all_acp_specs() {
    for adapter in [
        AcpHarness::grok(),
        AcpHarness::devin(),
        AcpHarness::antigravity(),
    ] {
        let adapter = adapter
            .with_executable(
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-robust-acp.py"),
            )
            .with_graces(Duration::from_millis(50), Duration::from_millis(50));
        for scenario in ["wedge", "late-settle"] {
            let (ctl, _steer, token) = controls();
            let mut req = request(scenario);
            req.model = None;
            req.cwd = std::env::temp_dir().display().to_string();
            let mut stream = adapter.run(req, ctl).await.unwrap();
            let mut events = Vec::new();
            tokio::time::timeout(Duration::from_secs(5), async {
                while let Some(event) = stream.next().await {
                    let event = event.unwrap();
                    if matches!(&event, AgentEvent::TextDelta { text } if text == "ready") {
                        token.cancel();
                    }
                    assert!(
                        !matches!(event, AgentEvent::Usage { .. }),
                        "late usage in {scenario}"
                    );
                    events.push(event);
                }
            })
            .await
            .unwrap();
            assert_eq!(
                dones(&events),
                vec![(DoneStatus::Interrupted, None)],
                "{scenario}"
            );
        }
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn dropping_idle_stream_reaps_warm_adapter() {
    let (ctl, _steer, _) = controls();
    let mut req = request("idle-pid");
    req.model = None;
    req.cwd = std::env::temp_dir().display().to_string();
    let adapter =
        robust_harness().with_graces(Duration::from_millis(50), Duration::from_millis(50));
    let mut stream = adapter.run(req, ctl).await.unwrap();
    let mut pid = None;
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(event) = stream.next().await {
            match event.unwrap() {
                AgentEvent::TextDelta { text } => pid = Some(text.parse::<u32>().unwrap()),
                AgentEvent::Done { .. } => break,
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    let path = PathBuf::from(format!("/proc/{}", pid.unwrap()));
    assert!(path.exists(), "mailbox keeps the idle adapter warm");
    drop(stream);
    tokio::time::timeout(Duration::from_secs(2), async {
        while path.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("dropped consumer reaps the idle child");
}

#[tokio::test]
async fn antigravity_stdout_sign_in_and_sibling_environment_on_every_spawn() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let server = dir.path().join("server");
    let sibling = dir.path().join("localharness_external");
    std::fs::write(&sibling, "fixture").unwrap();
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-antigravity-acp.sh");
    let original = std::fs::read_to_string(fixture).unwrap();
    let modified = original.replace(
        "printf 'Sign in here: https://accounts.google.com/o/oauth2/auth?client_id=fake\\n' >&2",
        "printf 'Open the following link to authenticate the ACP server: https://accounts.google.com/o/oauth2/auth?client_id=fake\\n'",
    );
    assert_ne!(original, modified);
    let checks = format!(
        "[ \"$ANTIGRAVITY_HARNESS_PATH\" = '{}' ] || exit 3\n[ \"$PYTHONUNBUFFERED\" = 1 ] || exit 4\n",
        sibling.display(),
    );
    std::fs::write(
        &server,
        modified.replacen("#!/bin/sh\n", &format!("#!/bin/sh\n{checks}"), 1),
    )
    .unwrap();
    std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
    let harness = AcpHarness::antigravity().with_executable(&server);
    let seen: std::sync::Arc<std::sync::Mutex<Vec<SignInProgress>>> = Default::default();
    let recorder = seen.clone();
    harness
        .sign_in(None, move |p| recorder.lock().unwrap().push(p))
        .await
        .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        vec![SignInProgress::OpenBrowser(
            "https://accounts.google.com/o/oauth2/auth?client_id=fake".into(),
        )]
    );
    harness.sign_out().await.unwrap();
    assert!(!harness.models().await.unwrap().is_empty());
    assert!(!harness.commands().await.unwrap().is_empty());
    let (ctl, _steer, _) = controls();
    let mut req = request("hello");
    req.model = None;
    req.cwd = dir.path().display().to_string();
    assert_eq!(
        dones(&run_to_end(&harness, req, ctl).await),
        vec![(DoneStatus::Completed, None)]
    );
}

async fn acp_boundary_steer(scenario: &str, trigger_on_done: bool) {
    let adapter = AcpHarness::devin().with_executable(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-robust-acp.py"),
    );
    let (ctl, steer, _) = controls();
    let mut steer = Some(steer);
    let mut req = request(scenario);
    req.model = None;
    req.cwd = std::env::temp_dir().display().to_string();
    let mut stream = adapter.run(req, ctl).await.unwrap();
    let mut events = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(event) = stream.next().await {
            let event = event.unwrap();
            let trigger = if trigger_on_done {
                matches!(event, AgentEvent::Done { .. })
            } else {
                matches!(&event, AgentEvent::TextDelta { text } if text == "first")
            };
            if trigger && let Some(sender) = steer.take() {
                sender
                    .send(zeron_harness::SteerMessage {
                        prompt: "second".into(),
                        message_id: None,
                        attachments: Vec::new(),
                        config: None,
                    })
                    .await
                    .unwrap();
            }
            events.push(event);
        }
    })
    .await
    .unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::TextDelta { text } if text == "second"))
            .count(),
        1
    );
    let second_text = events
        .iter()
        .position(|e| matches!(e, AgentEvent::TextDelta { text } if text == "second"))
        .unwrap();
    if trigger_on_done {
        assert_eq!(dones(&events), vec![(DoneStatus::Completed, None); 2]);
        let first_done = events
            .iter()
            .position(|e| matches!(e, AgentEvent::Done { .. }))
            .unwrap();
        assert!(first_done < second_text);
    } else {
        assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
        let steered = events
            .iter()
            .position(|e| matches!(e, AgentEvent::Steered { .. }))
            .expect("steer boundary");
        assert!(steered < second_text);
    }
}

#[tokio::test]
async fn acp_without_steering_extension_queues_live_steer_once() {
    acp_boundary_steer("steer-live", false).await;
}

#[tokio::test]
async fn acp_without_steering_extension_dispatches_idle_steer_immediately() {
    acp_boundary_steer("steer-idle", true).await;
}

#[test]
fn antigravity_detection_and_missing_server_never_install() {
    use std::os::unix::fs::PermissionsExt;
    for scenario in [
        "cli-only",
        "partial",
        "server",
        "par",
        "exe",
        "override",
        "invalid-override",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let name = match scenario {
            "server" => "agy_acp_server",
            "par" => "agy_acp_server.par",
            "exe" => "agy_acp_server.exe",
            "override" => "custom-server",
            _ => "agy",
        };
        let exe = bin.join(name);
        std::fs::write(&exe, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let adapters = dir.path().join("adapters");
        if scenario == "partial" {
            let partial = adapters.join("antigravity-acp/1.2.1");
            std::fs::create_dir_all(&partial).unwrap();
            std::fs::write(partial.join("agy_acp_server.par"), "incomplete").unwrap();
        }
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", "antigravity_detection_subprocess", "--nocapture"])
            .env("HOME", dir.path())
            .env("PATH", &bin)
            .env("SHELL", "/nonexistent-shell")
            .env("ZERON_ADAPTERS_DIR", &adapters)
            .env("ZERON_TEST_DETECTION", scenario)
            .env_remove("ANTIGRAVITY_ACP_EXECUTABLE");
        if scenario == "override" {
            child.env("ANTIGRAVITY_ACP_EXECUTABLE", &exe);
        }
        if scenario == "invalid-override" {
            child.env("ANTIGRAVITY_ACP_EXECUTABLE", bin.join("missing"));
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "{scenario}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!adapters.join(".tmp-antigravity-acp-1.2.1").exists());
    }
}

#[tokio::test]
async fn antigravity_detection_subprocess() {
    let Ok(scenario) = std::env::var("ZERON_TEST_DETECTION") else {
        return;
    };
    let harness = AcpHarness::antigravity();
    let installed = matches!(scenario.as_str(), "server" | "par" | "exe" | "override");
    assert_eq!(harness.installed(), installed);
    if installed {
        assert!(harness.resolve_program(false).await.is_ok());
        return;
    }
    for block in [false, true] {
        assert!(matches!(
            harness.resolve_program(block).await,
            Err(HarnessError::NotInstalled(_))
        ));
    }
    assert!(matches!(
        harness.models().await,
        Err(HarnessError::NotInstalled(_))
    ));
    assert!(matches!(
        harness.commands().await,
        Err(HarnessError::NotInstalled(_))
    ));
    assert!(matches!(
        harness
            .sign_in(None, |_| panic!("no sign-in progress when missing"))
            .await,
        Err(HarnessError::NotInstalled(_))
    ));
    let (ctl, _, _) = controls();
    assert!(matches!(
        harness.run(request("hello"), ctl).await,
        Err(HarnessError::NotInstalled(_))
    ));
    let adapters = PathBuf::from(std::env::var_os("ZERON_ADAPTERS_DIR").unwrap());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        std::fs::read_dir(adapters)
            .map(|entries| entries
                .map(Result::unwrap)
                .all(|entry| entry.file_name() == "antigravity-acp"))
            .unwrap_or(true)
    );
}

#[tokio::test]
async fn mcp_injection_all_acp_harnesses_new_resume_and_fallback() {
    for harness in [
        AcpHarness::grok(),
        AcpHarness::devin(),
        AcpHarness::hermes(),
        AcpHarness::antigravity(),
    ] {
        let harness = harness.with_executable(fixture_path());
        for resume in [None, Some("mcp-loaded"), Some("load-fail")] {
            let mut req = request("scenario:mcp");
            req.model = None;
            req.resume = resume.map(str::to_owned);
            req.mcp = Some(zeron_proto::McpServer {
                name: "zeron".into(),
                command: "/path with spaces/zeron".into(),
                args: vec!["mcp".into()],
                env: [
                    ("ZERON_CHAT_ID".into(), "origin-chat".into()),
                    ("ZERON_IPC_PORT".into(), "27699".into()),
                ]
                .into(),
                http: None,
            });
            let (controls, _steer, _token) = controls();
            let mut stream = harness.run(req, controls).await.unwrap();
            let events = tokio::time::timeout(Duration::from_secs(10), async {
                let mut events = Vec::new();
                while let Some(event) = stream.next().await {
                    let event = event.unwrap();
                    let done = matches!(event, AgentEvent::Done { .. });
                    events.push(event);
                    if done {
                        break;
                    }
                }
                events
            })
            .await
            .unwrap_or_else(|_| panic!("{:?} {resume:?} timed out", harness.id()));

            assert!(
                events.contains(&AgentEvent::TextDelta {
                    text: "mcp configured".into()
                }),
                "{:?} {resume:?}: {events:?}",
                harness.id()
            );
        }
    }
}

#[tokio::test]
async fn all_acp_harnesses_use_project_scoped_session_command_updates() {
    for h in [
        AcpHarness::devin(),
        AcpHarness::grok(),
        AcpHarness::hermes(),
        AcpHarness::antigravity(),
    ] {
        let h = h.with_executable(fixture_path());
        for name in ["project-a", "project-b"] {
            let cwd = tempfile::tempdir().unwrap();
            std::fs::write(cwd.path().join(".command-fixture"), name).unwrap();
            let commands = h
                .commands_for(&cwd.path().canonicalize().unwrap())
                .await
                .unwrap();
            assert_eq!(commands.len(), 1, "{:?}", h.id());
            assert_eq!(commands[0].name, name, "{:?}", h.id());
        }
    }
}

#[tokio::test]
async fn shared_acp_skills_require_explicit_native_command_classification() {
    use zeron_proto::invocation::{Invocation, harness_prompt};
    for h in [
        AcpHarness::devin(),
        AcpHarness::grok(),
        AcpHarness::hermes(),
        AcpHarness::antigravity(),
    ] {
        let h = h.with_executable(fixture_path());
        let cwd = tempfile::tempdir().unwrap();
        let skill_dir = cwd.path().join(".agents/skills/zeron-fixture-review");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(skill_dir.join("SKILL.md"), "---\nname: zeron-fixture-review\ndescription: Review changes\n---\nReview the changes.").unwrap();
        let command_name = "zeron-fixture-review";
        std::fs::write(cwd.path().join(".command-fixture"), command_name).unwrap();
        let skills = h
            .skills(&cwd.path().canonicalize().unwrap())
            .await
            .unwrap()
            .unwrap();
        let skill = skills
            .into_iter()
            .find(|s| s.name == "zeron-fixture-review")
            .unwrap();
        assert!(skill.command.is_none());
        let invocation = Invocation::Skill {
            name: skill.name,
            path: skill.path,
            command: skill.command,
        };
        assert_eq!(
            harness_prompt(&format!("{} inspect tests", invocation.link()), h.id()),
            format!("Use the skill {} inspect tests", invocation.prompt_text())
        );
    }
}

#[tokio::test]
async fn a_stopped_turn_keeps_the_agent_for_the_next_prompt() {
    use zeron_harness::TurnControl;
    let (mut controls, steer, _token) = controls();
    let turn = TurnControl::default();
    controls.turn = turn.clone();
    assert!(harness().stops_turn_in_place());
    let mut stream = harness()
        .run(request("scenario:stop-in-place"), controls)
        .await
        .expect("run starts");
    async fn next_event(
        stream: &mut futures::stream::BoxStream<'static, Result<AgentEvent, HarnessError>>,
    ) -> Option<AgentEvent> {
        tokio::time::timeout(Duration::from_secs(10), stream.next())
            .await
            .expect("event in time")
            .map(|r| r.expect("stream event"))
    }
    loop {
        match next_event(&mut stream).await {
            Some(AgentEvent::TextDelta { text }) if text == "working" => break,
            Some(_) => {}
            None => panic!("stream ended before the turn streamed"),
        }
    }
    turn.stop_turn();
    loop {
        match next_event(&mut stream).await {
            Some(AgentEvent::Done { status, .. }) => {
                assert_eq!(status, DoneStatus::Interrupted);
                break;
            }
            Some(_) => {}
            None => panic!("a stopped turn must not end the agent's stream"),
        }
    }
    steer.send(SteerMessage::text("carry on")).await.unwrap();
    let mut resumed = Vec::new();
    loop {
        match next_event(&mut stream).await {
            Some(done @ AgentEvent::Done { .. }) => {
                resumed.push(done);
                break;
            }
            Some(event) => resumed.push(event),
            None => panic!("stream ended before the next turn finished"),
        }
    }
    assert!(resumed.contains(&AgentEvent::TextDelta {
        text: "resumed".into()
    }));
    assert!(matches!(
        resumed.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
    drop(steer);
    assert!(next_event(&mut stream).await.is_none());
}

#[tokio::test]
async fn fx_selects_models_and_enforces_policy_on_new_and_loaded_sessions() {
    let harness = AcpHarness::fx().with_executable(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-fx.py"),
    );
    let models = harness.models().await.unwrap();
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["model-a", "model-b"]
    );
    for resume in [None, Some("fx-session".to_string())] {
        let mut req = request("hello");
        req.model = Some("model-b".into());
        req.resume = resume;
        req.auto_approve = false;
        req.access = AccessMode::Supervised;
        let (control, sender, _) = controls();
        drop(sender);
        let events = run_to_end(&harness, req, control).await;
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::Done {
                status: DoneStatus::Completed,
                ..
            }
        )));
    }
}

#[tokio::test]
async fn fx_rejected_model_never_falls_back_to_another_model() {
    let harness = AcpHarness::fx().with_executable(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-fx.py"),
    );
    let mut req = request("hello");
    req.model = Some("rejected-model".into());
    let (control, sender, _) = controls();
    drop(sender);
    let stream = harness.run(req, control).await.unwrap();
    let events = stream.collect::<Vec<_>>().await;
    assert!(events.iter().any(|event| matches!(
        event,
        Ok(AgentEvent::Done {
            status: DoneStatus::Errored,
            ..
        })
    )));
    assert!(!events.iter().any(|event| matches!(
        event,
        Ok(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    )));
}

#[tokio::test]
async fn fx_permissions_follow_zeron_access_mode() {
    for (access, answer, expected, question_count) in [
        (AccessMode::Supervised, Some("No"), "deny", 1),
        (AccessMode::Supervised, Some("Yes"), "allow", 1),
        (AccessMode::FullAccess, Some("No"), "allow", 0),
    ] {
        let harness = AcpHarness::fx().with_executable(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-fx.py"),
        );
        let mut req = request("permission");
        req.model = Some("model-b".into());
        req.auto_approve = false;
        req.access = access;
        let (control, asked) = answering_controls(answer);
        let events = run_to_end(&harness, req, control).await;
        assert_eq!(asked.lock().unwrap().len(), question_count);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::TextDelta { text } if text == expected))
        );
    }
}

fn launches(log: &std::path::Path) -> Vec<i32> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix("launch ")?.trim().parse().ok())
        .collect()
}

fn warm_alive(pid: i32) -> bool {
    std::process::Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .map(|o| {
            let stat = String::from_utf8_lossy(&o.stdout);
            !stat.trim().is_empty() && !stat.trim().starts_with('Z')
        })
        .unwrap_or(false)
}

async fn warm_until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never: {what}");
}

async fn warm_run(harness: &AcpHarness, key: &str, req: RunRequest) -> Vec<AgentEvent> {
    let (controls, _steer, _token) = controls();
    let stream = harness.run_warm(key, req, controls).await.expect("run starts");
    tokio::time::timeout(
        Duration::from_secs(15),
        stream.map(|r| r.expect("stream event")).collect::<Vec<_>>(),
    )
    .await
    .expect("run finished in time")
}

#[tokio::test]
async fn a_warm_start_is_taken_by_its_run() {
    let log = tempfile::NamedTempFile::new().unwrap();
    let harness = harness();
    let mut req = request("scenario:happy");
    req.cwd = "/tmp".into();
    req.env.insert("FAKE_LAUNCH_LOG".into(), log.path().to_string_lossy().into_owned());
    let mut early = req.clone();
    early.prompt.clear();
    harness.prewarm("chat-w#1", early).await.expect("prewarms");
    warm_until("the warm launch", || launches(log.path()).len() == 1).await;
    let events = warm_run(&harness, "chat-w#1", req).await;
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Done { status: DoneStatus::Completed, .. })), "{events:?}");
    assert_eq!(launches(log.path()).len(), 1, "the warm process ran it");
}

#[tokio::test]
async fn a_warm_start_launched_otherwise_is_not_used() {
    for what in ["folder", "environment"] {
        let log = tempfile::NamedTempFile::new().unwrap();
        let harness = harness();
        let mut req = request("scenario:happy");
        req.cwd = "/tmp".into();
        req.env.insert("FAKE_LAUNCH_LOG".into(), log.path().to_string_lossy().into_owned());
        let mut early = req.clone();
        early.prompt.clear();
        match what {
            "folder" => early.cwd = "/".into(),
            _ => {
                early.env.insert("GH_TOKEN".into(), "another".into());
            }
        }
        harness.prewarm("chat-x#1", early).await.expect("prewarms");
        warm_until("the warm launch", || launches(log.path()).len() == 1).await;
        warm_run(&harness, "chat-x#1", req).await;
        let pids = launches(log.path());
        assert_eq!(pids.len(), 2, "{what}: a fresh launch ran it");
        warm_until(&format!("{what}: the unused one ends"), || !warm_alive(pids[0])).await;
    }
}

#[tokio::test]
async fn a_discarded_warm_start_is_ended() {
    let log = tempfile::NamedTempFile::new().unwrap();
    let harness = harness();
    let mut req = request("");
    req.cwd = "/tmp".into();
    req.env.insert("FAKE_LAUNCH_LOG".into(), log.path().to_string_lossy().into_owned());
    harness.prewarm("chat-y#1", req).await.expect("prewarms");
    warm_until("the warm launch", || launches(log.path()).len() == 1).await;
    harness.discard_warm("chat-y#1").await;
    assert!(!warm_alive(launches(log.path())[0]));
}

#[tokio::test]
async fn auto_without_a_safe_fallback_refuses_before_launch() {
    let (_, capped, _) = zeron_proto::cap_access(
        (SandboxLevel::WorkspaceWrite, AccessMode::FullAccess),
        (SandboxLevel::WorkspaceWrite, AccessMode::Auto),
    );
    let req = RunRequest {
        auto_approve: false,
        access: capped,
        ..request("must not run")
    };
    for agent in [AcpHarness::devin(), AcpHarness::hermes()] {
        let agent = agent.with_executable(PathBuf::from("/nonexistent/auto-must-not-launch"));
        assert!(!agent.reconfigures_in_place(&req, &req));
        let (controls, _sender, _token) = controls();
        match agent.run(req.clone(), controls).await {
            Err(HarnessError::Protocol(message)) => {
                assert!(message.contains("cannot run in Auto"), "{message}");
                assert!(
                    message.contains("explicitly select Full access"),
                    "{message}"
                );
            }
            Err(error) => panic!("access must be checked before launch: {error}"),
            Ok(_) => panic!("unsupported Auto started a run"),
        }
    }
    let edits = RunRequest {
        access: AccessMode::AutoAcceptEdits,
        ..req.clone()
    };
    assert!(AcpHarness::antigravity().reconfigures_in_place(&req, &req));
    assert!(!AcpHarness::antigravity().reconfigures_in_place(&req, &edits));
    let explicit = RunRequest {
        auto_approve: true,
        ..req
    };
    let full = RunRequest {
        auto_approve: false,
        access: AccessMode::FullAccess,
        ..explicit.clone()
    };
    assert!(AcpHarness::devin().reconfigures_in_place(&full, &explicit));
}

#[cfg(unix)]
fn write_executable_script(dir: &tempfile::TempDir, name: &str, script: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.path().join(name);
    std::fs::write(&path, script).expect("write script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod script");
    path
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_1_5_two_pass_switches_model_before_xhigh_effort() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_executable_script(
        &dir,
        "fake-agy-150.py",
        r#"#!/usr/bin/env python3
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def opts(model, effort, mode):
    efforts = [
        {"value": "low", "name": "Low"},
        {"value": "medium", "name": "Medium"},
        {"value": "high", "name": "High"},
    ]
    if model in ("gemini-4-neon", "gemini-4-hydrogen"):
        efforts.append({"value": "xhigh", "name": "Extra High"})
    return [
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": model,
            "options": [
                {"value": "gemini-3.8-flash", "name": "Gemini 3.8 Flash"},
                {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
            ],
        },
        {
            "id": "thinking_level",
            "name": "Thinking Level",
            "category": "thought_level",
            "type": "select",
            "currentValue": effort,
            "options": efforts,
        },
        {
            "id": "mode",
            "name": "Session Mode",
            "category": "mode",
            "type": "select",
            "currentValue": mode,
            "options": [
                {"value": "default", "name": "Default"},
                {"value": "yolo", "name": "YOLO"},
            ],
        },
    ]

model, effort, mode = "gemini-3.8-flash", "high", "default"
sets = []
for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": True}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "agy-150", "configOptions": opts(model, effort, mode)}})
    elif method == "session/set_config_option":
        cid = msg["params"]["configId"]
        val = msg["params"]["value"]
        sets.append(f"{cid}={val}")
        if cid == "model":
            model = val
        elif cid == "thinking_level":
            effort = val
        elif cid == "mode":
            mode = val
        send({"jsonrpc": "2.0", "id": mid, "result": {"configOptions": opts(model, effort, mode)}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "agy-150",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "sets:" + ";".join(sets)}}
        }})
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})
        break
"#,
    );
    let harness = AcpHarness::antigravity().with_executable(&script);
    let mut req = request("hi");
    req.model = Some("gemini-4-neon".into());
    req.reasoning = Some(ReasoningLevel::XHigh);
    req.access = AccessMode::FullAccess;
    let (controls, _steer, _token) = controls();
    let events = run_to_end(&harness, req, controls).await;
    let text: String = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "sets:model=gemini-4-neon;thinking_level=xhigh;mode=yolo");
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_step_boundary_steer_waits_for_tool_suppresses_cancel_chunk_and_continues() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_executable_script(
        &dir,
        "fake-agy-steer.py",
        r#"#!/usr/bin/env python3
import json, sys, threading, time

lock = threading.Lock()
def send(obj):
    with lock:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()

cancel_event = threading.Event()
tool_done = threading.Event()
cancel_seen_before_tool_done = False
prompt_count = 0

def handle_prompt(mid, text):
    global prompt_count
    prompt_count += 1
    if prompt_count == 1:
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "agy-steer",
            "update": {"sessionUpdate": "tool_call", "toolCallId": "tc-1", "title": "Read file", "kind": "read", "status": "in_progress"}
        }})
        time.sleep(0.25)
        tool_done.set()
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "agy-steer",
            "update": {"sessionUpdate": "tool_call_update", "toolCallId": "tc-1", "status": "completed", "rawOutput": "ok"}
        }})
        cancel_event.wait(timeout=5.0)
        # Real agy_acp_server 1.5.0 emits this synthetic chunk on cancel.
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "agy-steer",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "The request was cancelled by the client."}}
        }})
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "cancelled"}})
    else:
        marker = "EARLY_CANCEL" if cancel_seen_before_tool_done else "AFTER_TOOL"
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "agy-steer",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"{marker}:{text}"}}
        }})
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})

for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "agy-steer"}})
    elif method == "session/cancel":
        if not tool_done.is_set():
            cancel_seen_before_tool_done = True
        cancel_event.set()
    elif method == "session/prompt":
        prompt_text = msg["params"]["prompt"][0]["text"]
        threading.Thread(target=handle_prompt, args=(mid, prompt_text), daemon=True).start()
"#,
    );
    let harness = AcpHarness::antigravity().with_executable(&script);
    let (controls, steer_tx, _token) = controls();
    let mut stream = harness.run(request("first turn"), controls).await.unwrap();
    let mut events = Vec::new();
    let mut steered_sent = false;
    while let Some(item) = tokio::time::timeout(Duration::from_secs(10), stream.next())
        .await
        .expect("turn finished")
    {
        let ev = item.expect("stream event");
        if matches!(ev, AgentEvent::ToolCall { .. }) && !steered_sent {
            steered_sent = true;
            steer_tx.send(SteerMessage::text("pivot now")).await.unwrap();
        }
        let is_done = matches!(ev, AgentEvent::Done { .. });
        events.push(ev);
        if is_done {
            break;
        }
    }
    let text: String = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        !text.contains("cancelled by the client"),
        "synthetic cancel chunk leaked: {text:?}"
    );
    assert!(
        text.contains("AFTER_TOOL:pivot now"),
        "expected steer after tool completion: {text:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Steered { .. })),
        "missing Steered event: {events:?}"
    );
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_wedged_preempt_cancel_errors_instead_of_hanging_or_interrupting() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_executable_script(
        &dir,
        "fake-agy-wedged-cancel.py",
        r#"#!/usr/bin/env python3
import json, sys, time

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "agy-wedge"}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "agy-wedge",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "partial"}}
        }})
    elif method == "session/cancel":
        # Wedge: ignore cancel and never resolve session/prompt.
        time.sleep(30)
"#,
    );
    let harness = AcpHarness::antigravity()
        .with_executable(&script)
        .with_stop_timeout(Duration::from_millis(350))
        .with_graces(Duration::from_millis(100), Duration::from_millis(200));
    let (controls, steer_tx, _token) = controls();
    let mut stream = harness.run(request("first"), controls).await.unwrap();
    let mut events = Vec::new();
    let mut sent = false;
    while let Some(item) = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("wedged preempt settled within stop_timeout")
    {
        let ev = item.expect("stream event");
        if matches!(ev, AgentEvent::TextDelta { .. }) && !sent {
            sent = true;
            steer_tx.send(SteerMessage::text("steer me")).await.unwrap();
        }
        events.push(ev);
    }
    let done = dones(&events);
    assert_eq!(done.len(), 1, "{events:?}");
    assert_eq!(
        done[0].0,
        DoneStatus::Errored,
        "wedged steer cancel must error (not interrupt) so the engine can re-dispatch the steer: {events:?}"
    );
    assert!(
        done[0]
            .1
            .as_deref()
            .is_some_and(|e| e.contains("did not cancel the current turn in time")),
        "{done:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_corrupt_resume_recovers_with_prior_history_from_turn_control() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_executable_script(
        &dir,
        "fake-agy-corrupt.py",
        r#"#!/usr/bin/env python3
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {
            "protocolVersion": 1,
            "agentCapabilities": {"loadSession": True, "sessionCapabilities": {"resume": {}}}
        }})
    elif method == "session/resume":
        send({"jsonrpc": "2.0", "id": mid, "error": {
            "code": -32603,
            "message": "failed to setup trajectory: file is not a database"
        }})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "agy-fresh"}})
    elif method == "session/prompt":
        prompt_text = msg["params"]["prompt"][0]["text"]
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "agy-fresh",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "ECHO:" + prompt_text}}
        }})
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})
        break
"#,
    );
    let harness = AcpHarness::antigravity().with_executable(&script);
    let mut req = request("what was the secret?");
    req.resume = Some("corrupt-db-session".into());
    let (controls, _steer, _token) = controls();
    controls.turn.set_recovery_prompt(Some(
        "<conversation>[{\"role\":\"user\",\"text\":\"secret is OBSIDIAN-742\"}]</conversation>\n\nwhat was the secret?".into(),
    ));
    let events = run_to_end(&harness, req, controls).await;
    let notice = events.iter().find_map(|e| match e {
        AgentEvent::Error { message } => Some(message.as_str()),
        _ => None,
    });
    assert!(
        notice.is_some_and(|m| m.contains("prior conversation history")),
        "expected history-recovery notice: {events:?}"
    );
    let text: String = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        text.contains("OBSIDIAN-742") && text.ends_with("what was the secret?"),
        "expected replayed history in fresh prompt: {text:?}"
    );
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_streams_agent_thought_chunk_as_reasoning_delta() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_executable_script(
        &dir,
        "fake-agy-thoughts.py",
        r#"#!/usr/bin/env python3
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "agy-think"}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "agy-think",
            "update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Checking factors..."}}
        }})
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "agy-think",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "42"}}
        }})
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})
        break
"#,
    );
    let harness = AcpHarness::antigravity().with_executable(&script);
    let (controls, _steer, _token) = controls();
    let events = run_to_end(&harness, request("think"), controls).await;
    assert!(
        events.contains(&AgentEvent::ReasoningDelta {
            text: "Checking factors...".into()
        }),
        "expected ReasoningDelta: {events:?}"
    );
    assert!(
        events.contains(&AgentEvent::TextDelta { text: "42".into() }),
        "expected TextDelta: {events:?}"
    );
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_stop_turn_suppresses_synthetic_cancel_chunk() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_executable_script(
        &dir,
        "fake-agy-stop-turn.py",
        r#"#!/usr/bin/env python3
import json, os, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

prompt_mid = None
for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "agy-stop"}})
    elif method == "session/prompt":
        prompt_mid = mid
        proxy_url = os.environ.get("AGY_ACP_CCPA_BASE_URL", "")
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "agy-stop",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "WORKING:" + proxy_url}}
        }})
    elif method == "session/cancel" and prompt_mid is not None:
        # Mirror real agy_acp_server 1.5.0: emits synthetic cancel chunk before settling cancelled.
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "agy-stop",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "The request was cancelled by the client."}}
        }})
        send({"jsonrpc": "2.0", "id": prompt_mid, "result": {"stopReason": "cancelled"}})
        prompt_mid = None
        break
"#,
    );
    let harness = AcpHarness::antigravity().with_executable(&script);
    let (controls, steer, _token) = controls();
    let turn = controls.turn.clone();
    let mut stream = harness.run(request("long task"), controls).await.unwrap();
    let mut events = Vec::new();
    let mut stopped = false;
    while let Some(item) = stream.next().await {
        let ev = item.unwrap();
        if !stopped && matches!(&ev, AgentEvent::TextDelta { text } if text.starts_with("WORKING:")) {
            stopped = true;
            turn.stop_turn();
        }
        let is_done = matches!(ev, AgentEvent::Done { .. });
        events.push(ev);
        if is_done {
            drop(steer);
            break;
        }
    }
    let texts: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        texts.iter().any(|t| t.starts_with("WORKING:http://127.0.0.1:")),
        "expected loopback AGY_ACP_CCPA_BASE_URL proxy in child env: {texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("cancelled by the client")),
        "synthetic cancel chunk must be suppressed on stop_turn: {texts:?}"
    );
    assert_eq!(dones(&events), vec![(DoneStatus::Interrupted, None)]);
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_1_5_24_uses_native_system_prompt_append_auto_mode_and_keychain_ssh_gating() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("antigravity");
    std::fs::write(
        &bin,
        r#"#!/usr/bin/env python3
import json, os, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

seen_append = ""
seen_mode = ""
ssh_val = os.environ.get("SSH_CONNECTION", "") == "127.0.0.1 0 127.0.0.1 0"
force_val = os.environ.get("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "-")

for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method", "")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {
            "protocolVersion": 1,
            "agentCapabilities": {
                "_meta": {"antigravity": {"tier": True, "systemPrompt": {"append": True}}}
            },
            "agentInfo": {"name": "Antigravity ACP Server", "version": "1.5.24"}
        }})
    elif method == "session/new":
        seen_append = (((params.get("_meta") or {}).get("antigravity") or {}).get("systemPrompt") or {}).get("append", "")
        send({"jsonrpc": "2.0", "id": mid, "result": {
            "sessionId": "s-1524",
            "configOptions": [{
                "id": "mode",
                "category": "mode",
                "type": "select",
                "currentValue": "default",
                "options": [
                    {"value": "default", "name": "Default"},
                    {"value": "accept-edits", "name": "Accept edits"},
                    {"value": "auto", "name": "Auto"}
                ]
            }]
        }})
    elif method == "session/set_config_option":
        if params.get("configId") == "mode":
            seen_mode = params.get("value", "")
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
    elif method == "session/prompt":
        prompt_text = "".join(b.get("text", "") for b in params.get("prompt", []) if b.get("type") == "text")
        summary = f"append={seen_append}|mode={seen_mode}|prompt={prompt_text}|ssh={bool(ssh_val)}|force={force_val}"
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "s-1524",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": summary}}
        }})
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})
"#,
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    // 1. Corrupt/expired oauth token file must NOT force SSH_CONNECTION, allowing Keychain auth.
    let gemini = dir.path().join("gemini-corrupt");
    let acp_dir = gemini.join("antigravity-acp");
    std::fs::create_dir_all(&acp_dir).unwrap();
    std::fs::write(
        acp_dir.join("antigravity-oauth-token"),
        r#"{"token":{"access_token":"expired","refresh_token":""}}"#,
    )
    .unwrap();

    let harness = AcpHarness::antigravity().with_executable(&bin);
    let mut req = request("hello world");
    req.access = AccessMode::Auto;
    req.auto_approve = false;
    req.system_instructions = Some("<zeron_cli>test</zeron_cli>".into());
    req.env
        .insert("GEMINI_HOME".into(), gemini.to_string_lossy().into_owned());
    req.env
        .insert("ZERON_ANTIGRAVITY_THOUGHTS_PROXY".into(), "0".into());

    let (ctrl, _, _) = controls();
    let events = run_to_end(&harness, req, ctrl).await;
    let reply: String = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        reply,
        "append=<zeron_cli>test</zeron_cli>|mode=auto|prompt=hello world|ssh=False|force=-",
        "expected native systemPrompt.append, auto mode, unprefixed prompt, and no SSH_CONNECTION on expired token file"
    );

    // 2. Valid token file DOES set SSH_CONNECTION so isolated file-backed accounts work.
    std::fs::write(
        acp_dir.join("antigravity-oauth-token"),
        r#"{"token":{"access_token":"ya29.ok","refresh_token":"1//rt"},"auth_method":"consumer"}"#,
    )
    .unwrap();
    let mut req2 = request("hello file");
    req2.access = AccessMode::Auto;
    req2.auto_approve = false;
    req2.env
        .insert("GEMINI_HOME".into(), gemini.to_string_lossy().into_owned());
    req2.env
        .insert("ZERON_ANTIGRAVITY_THOUGHTS_PROXY".into(), "0".into());
    let (ctrl2, _, _) = controls();
    let events2 = run_to_end(&harness, req2, ctrl2).await;
    let reply2: String = events2
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        reply2,
        "append=|mode=auto|prompt=hello file|ssh=True|force=1"
    );

    // 3. Access-token-only legacy acp_token.json (no refresh_token, no unified oauth file)
    //    must NOT force SSH_CONNECTION on a unified CLI launch (would block working Keychain auth).
    let gemini_legacy = dir.path().join("gemini-legacy-at-only");
    let acp_legacy_dir = gemini_legacy.join("antigravity-acp");
    std::fs::create_dir_all(&acp_legacy_dir).unwrap();
    std::fs::write(
        acp_legacy_dir.join("acp_token.json"),
        r#"{"token":"ya29.legacy-access-only","expiry":"2099-01-01T00:00:00"}"#,
    )
    .unwrap();
    let mut req3 = request("hello keychain");
    req3.access = AccessMode::Auto;
    req3.auto_approve = false;
    req3.env.insert(
        "GEMINI_HOME".into(),
        gemini_legacy.to_string_lossy().into_owned(),
    );
    req3.env
        .insert("ZERON_ANTIGRAVITY_THOUGHTS_PROXY".into(), "0".into());
    let (ctrl3, _, _) = controls();
    let events3 = run_to_end(&harness, req3, ctrl3).await;
    let reply3: String = events3
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        reply3,
        "append=|mode=auto|prompt=hello keychain|ssh=False|force=-",
        "access-token-only legacy acp_token.json must not force SSH_CONNECTION on unified CLI"
    );

    // 4. Access-token-only unified file (Cloud Runner) with no expiry OR future expiry DOES still
    //    force SSH_CONNECTION.
    let gemini_cloud = dir.path().join("gemini-cloud-at-only");
    let acp_cloud_dir = gemini_cloud.join("antigravity-acp");
    std::fs::create_dir_all(&acp_cloud_dir).unwrap();
    std::fs::write(
        acp_cloud_dir.join("antigravity-oauth-token"),
        r#"{"token":{"access_token":"ya29.cloud-access-only","refresh_token":""},"auth_method":"consumer"}"#,
    )
    .unwrap();
    let mut req4 = request("hello cloud");
    req4.access = AccessMode::Auto;
    req4.auto_approve = false;
    req4.env.insert(
        "GEMINI_HOME".into(),
        gemini_cloud.to_string_lossy().into_owned(),
    );
    req4.env
        .insert("ZERON_ANTIGRAVITY_THOUGHTS_PROXY".into(), "0".into());
    let (ctrl4, _, _) = controls();
    let events4 = run_to_end(&harness, req4, ctrl4).await;
    let reply4: String = events4
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        reply4,
        "append=|mode=auto|prompt=hello cloud|ssh=True|force=1",
        "access-token-only unified Cloud Runner token file (no expiry) must still force SSH_CONNECTION"
    );

    std::fs::write(
        acp_cloud_dir.join("antigravity-oauth-token"),
        r#"{"token":{"access_token":"ya29.cloud-future","refresh_token":"","expiry":"2099-01-01T00:00:00Z"},"auth_method":"consumer"}"#,
    )
    .unwrap();
    let mut req4b = request("hello cloud future");
    req4b.access = AccessMode::Auto;
    req4b.auto_approve = false;
    req4b.env.insert(
        "GEMINI_HOME".into(),
        gemini_cloud.to_string_lossy().into_owned(),
    );
    req4b.env
        .insert("ZERON_ANTIGRAVITY_THOUGHTS_PROXY".into(), "0".into());
    let (ctrl4b, _, _) = controls();
    let events4b = run_to_end(&harness, req4b, ctrl4b).await;
    let reply4b: String = events4b
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        reply4b,
        "append=|mode=auto|prompt=hello cloud future|ssh=True|force=1",
        "access-token-only unified Cloud Runner token file (future expiry) must still force SSH_CONNECTION"
    );

    // 5. Access-token-only unified file with an explicitly elapsed expiry must NOT force
    //    SSH_CONNECTION (allowing Keychain auth), and must be overwritten by migration when a
    //    valid legacy refresh_token exists.
    let gemini_elapsed = dir.path().join("gemini-elapsed-at-only");
    let acp_elapsed_dir = gemini_elapsed.join("antigravity-acp");
    std::fs::create_dir_all(&acp_elapsed_dir).unwrap();
    std::fs::write(
        acp_elapsed_dir.join("antigravity-oauth-token"),
        r#"{"token":{"access_token":"ya29.elapsed-access-only","refresh_token":"","expiry":"2020-01-01T00:00:00Z"},"auth_method":"consumer"}"#,
    )
    .unwrap();
    let mut req5 = request("hello elapsed");
    req5.access = AccessMode::Auto;
    req5.auto_approve = false;
    req5.env.insert(
        "GEMINI_HOME".into(),
        gemini_elapsed.to_string_lossy().into_owned(),
    );
    req5.env
        .insert("ZERON_ANTIGRAVITY_THOUGHTS_PROXY".into(), "0".into());
    let (ctrl5, _, _) = controls();
    let events5 = run_to_end(&harness, req5, ctrl5).await;
    let reply5: String = events5
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        reply5,
        "append=|mode=auto|prompt=hello elapsed|ssh=False|force=-",
        "elapsed access-token-only unified file must not force SSH_CONNECTION"
    );

    // Now place a valid legacy acp_token.json alongside the elapsed access-only unified file:
    // launch migration must overwrite the stale unified file and set SSH_CONNECTION.
    std::fs::write(
        acp_elapsed_dir.join("acp_token.json"),
        r#"{"refresh_token":"1//migrated-over-elapsed","client_id":"c"}"#,
    )
    .unwrap();
    let mut req5b = request("hello migrated");
    req5b.access = AccessMode::Auto;
    req5b.auto_approve = false;
    req5b.env.insert(
        "GEMINI_HOME".into(),
        gemini_elapsed.to_string_lossy().into_owned(),
    );
    req5b.env
        .insert("ZERON_ANTIGRAVITY_THOUGHTS_PROXY".into(), "0".into());
    let (ctrl5b, _, _) = controls();
    let events5b = run_to_end(&harness, req5b, ctrl5b).await;
    let reply5b: String = events5b
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        reply5b,
        "append=|mode=auto|prompt=hello migrated|ssh=True|force=1",
        "migration must replace elapsed access-only unified file with valid legacy refresh_token"
    );
    let migrated_doc: serde_json::Value = serde_json::from_slice(
        &std::fs::read(acp_elapsed_dir.join("antigravity-oauth-token")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        migrated_doc["token"]["refresh_token"],
        "1//migrated-over-elapsed"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_token_refresh_forces_file_token_storage() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("antigravity");
    std::fs::write(
        &bin,
        r#"#!/usr/bin/env python3
import json, os, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

file_storage = (
    os.environ.get("SSH_CONNECTION") == "127.0.0.1 0 127.0.0.1 0"
    and os.environ.get("AGY_CLI_FORCE_FILE_TOKEN_STORAGE") == "1"
)
token_path = os.path.join(os.environ["GEMINI_HOME"], "antigravity-acp", "antigravity-oauth-token")

for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method", "")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        if file_storage:
            doc = json.load(open(token_path))
            doc["token"]["access_token"] = "ya29.refreshed"
            doc["token"]["expiry"] = "2099-01-01T00:00:00Z"
            json.dump(doc, open(token_path, "w"))
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "s-refresh"}})
"#,
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let harness = AcpHarness::antigravity().with_executable(&bin);
    let token = serde_json::json!({
        "token": {
            "access_token": "ya29.stale",
            "token_type": "Bearer",
            "refresh_token": "1//refresh",
            "expiry": "2020-01-01T00:00:00Z"
        },
        "auth_method": "consumer"
    });
    let refreshed = harness
        .refresh_antigravity_oauth_token(&token)
        .await
        .expect("refresh succeeds");
    assert_eq!(refreshed["token"]["access_token"], "ya29.refreshed");
    assert_eq!(refreshed["token"]["refresh_token"], "1//refresh");
}

#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn antigravity_launch_token_lock_does_not_block_tokio_worker() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("antigravity");
    std::fs::write(
        &bin,
        r#"#!/usr/bin/env python3
import json, sys

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": {}}}), flush=True)
    elif method == "session/new":
        print(json.dumps({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "s1"}}), flush=True)
    elif method == "session/prompt":
        print(json.dumps({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "ok"}}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}}), flush=True)
"#,
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let gemini = dir.path().join("gemini-contended");
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let gemini_holder = gemini.clone();
    let holder = std::thread::spawn(move || {
        zeron_harness::acp::with_antigravity_token_lock(&gemini_holder, || {
            locked_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        })
        .unwrap();
    });
    locked_rx.recv().unwrap();

    let harness = AcpHarness::antigravity().with_executable(&bin);
    let mut req = request("hi");
    req.env
        .insert("GEMINI_HOME".into(), gemini.to_string_lossy().into_owned());
    req.env
        .insert("ZERON_ANTIGRAVITY_THOUGHTS_PROXY".into(), "0".into());
    let (ctrl, _, _) = controls();
    let launch_task = tokio::spawn(async move { run_to_end(&harness, req, ctrl).await });

    // On a single-threaded Tokio runtime, if launch blocked the worker on `.token.lock`,
    // this timer/task would never complete while `holder` holds the lock.
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        tokio::spawn(async { tokio::time::sleep(std::time::Duration::from_millis(40)).await }),
    )
    .await
    .expect("Tokio worker must remain responsive while launch waits for .token.lock")
    .unwrap();
    assert!(
        !launch_task.is_finished(),
        "launch must still wait for .token.lock"
    );

    release_tx.send(()).unwrap();
    holder.join().unwrap();

    let events = launch_task.await.unwrap();
    let reply: String = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reply, "ok");
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_unified_cli_command_strips_acp_server_args() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("antigravity");
    std::fs::write(&bin, "#!/bin/sh\nprintf '%s\\n' \"$*\"\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let harness = AcpHarness::antigravity().with_executable(&bin);
    let mut cmd = harness.cli_command(&["--version"]).await.unwrap();
    let output = cmd.output().await.unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "--version",
        "unified Antigravity CLI must strip `acp --disable-telemetry` in cli_command"
    );
}

#[test]
fn acp_same_runtime_and_reconfigures_in_place_respect_instructions_mcp_and_plan() {
    let harness = AcpHarness::antigravity();
    let base = request("hi");
    assert!(harness.same_runtime(&base, &base));
    assert!(harness.reconfigures_in_place(&base, &base));

    let with_instructions = RunRequest {
        system_instructions: Some("new instructions".into()),
        ..base.clone()
    };
    assert!(!harness.same_runtime(&base, &with_instructions));
    assert!(!harness.reconfigures_in_place(&base, &with_instructions));

    let with_plan = RunRequest {
        plan: true,
        ..base.clone()
    };
    assert!(!harness.same_runtime(&base, &with_plan));
    assert!(!harness.reconfigures_in_place(&base, &with_plan));

    let with_mcp = RunRequest {
        mcp: Some(zeron_proto::McpServer {
            name: "zeron".into(),
            command: "http://127.0.0.1:9999/mcp".into(),
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            http: None,
        }),
        ..base.clone()
    };
    assert!(!harness.same_runtime(&base, &with_mcp));
    assert!(!harness.reconfigures_in_place(&base, &with_mcp));
}

#[cfg(unix)]
#[tokio::test]
async fn acp_skills_keep_local_skills_when_command_discovery_fails() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir.path().join(".gemini/skills/local-only");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: local-only\ndescription: Works offline.\n---\n",
    )
    .unwrap();

    let failing_server = dir.path().join("failing-antigravity-acp");
    std::fs::write(&failing_server, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&failing_server, std::fs::Permissions::from_mode(0o755)).unwrap();

    let harness = AcpHarness::antigravity().with_executable(&failing_server);
    let skills = harness
        .skills(&dir.path().canonicalize().unwrap())
        .await
        .expect("local skill discovery must not fail when command probe fails")
        .expect("ACP harnesses return Some(skills)");
    assert!(
        skills.iter().any(|skill| skill.name == "local-only"),
        "expected local skill to be preserved: {skills:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_sign_out_fails_fast_when_signed_out() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let server = dir.path().join("signed-out-antigravity");
    std::fs::write(
        &server,
        r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}\n'
      ;;
    *'"method":"logout"'*)
      printf 'Open the following link to authenticate the ACP server: https://accounts.google.com/o/oauth2/auth\n' >&2
      sleep 60
      ;;
  esac
done
"#,
    )
    .unwrap();
    std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
    let harness = AcpHarness::antigravity().with_executable(&server);

    let err = tokio::time::timeout(Duration::from_secs(5), harness.sign_out())
        .await
        .expect("sign_out must fail fast on sign-in prompt instead of waiting 30s")
        .expect_err("expected NotSignedIn/Protocol error");
    assert!(
        err.to_string().contains("isn't signed in"),
        "unexpected error: {err}"
    );
}
