#![cfg(unix)]
use futures::StreamExt;
use std::{os::unix::fs::PermissionsExt, time::Duration};
use tokio::sync::{mpsc, oneshot};
use zeron_harness::{CancellationToken, Harness, OmpHarness, RunControls, SteerMessage};
use zeron_proto::{AgentEvent, DoneStatus, RunRequest, SandboxLevel, UserInputAnswer};

fn isolated_omp() -> (tempfile::TempDir, OmpHarness) {
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("agent");
    let extensions = agent.join("extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    std::fs::write(
        agent.join("config.yml"),
        "retry:\n  enabled: false\ncompaction:\n  enabled: false\n",
    )
    .unwrap();
    std::fs::write(
        extensions.join("probe.ts"),
        include_str!("fixtures/omp-rpc-probe.ts"),
    )
    .unwrap();
    let exe = OmpHarness::new()
        .resolve_executable()
        .expect("Oh My Pi CLI installed");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let quote =
        |p: &std::path::Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
    let wrapper = dir.path().join("omp-probe");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nexport HOME={}\nexec {} \"$@\"\n",
            quote(&home),
            quote(&exe)
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let harness = OmpHarness::new()
        .with_executable(wrapper)
        .with_agent_dir(&agent)
        .with_session_store(dir.path().join("index"));
    (dir, harness)
}

fn controls(answer: &'static str) -> (RunControls, mpsc::Sender<SteerMessage>, CancellationToken) {
    let (steer, steering) = mpsc::channel(8);
    let interrupt = CancellationToken::new();
    (
        RunControls {
            realtime: None,
            execution_lease: None,
            steering,
            interrupt: interrupt.clone(),
            request_input: Box::new(move |questions| {
                let (tx, rx) = oneshot::channel();
                tx.send(vec![UserInputAnswer {
                    question_id: questions[0].id.clone(),
                    labels: vec![answer.into()],
                }])
                .unwrap();
                rx
            }),
            turn: Default::default(),
        },
        steer,
        interrupt,
    )
}

fn request(cwd: &std::path::Path, prompt: &str, resume: Option<String>) -> RunRequest {
    RunRequest {
        prompt: prompt.into(),
        harness: None,
        model: Some("zeron-probe/mock".into()),
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd.display().to_string(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        access: Default::default(),
        plan: false,
        code_mode: false,
        zeron_mcp_only: false,
        resume,
        attachments: vec![],
        worktree: None,
        mcp: None,
        env: Default::default(),
        extra_mcp: Vec::new(),
        system_instructions: None,
        disable_native_subagents: false,
    }
}

#[tokio::test]
#[ignore = "requires Oh My Pi >= 18.11.0 installed; uses only a local mock provider"]
async fn real_omp_mock_lifecycle() {
    let (dir, harness) = isolated_omp();
    let cwd = dir.path();
    let mut session: Option<String> = None;
    for (prompt, expected) in [
        ("/probe-noop", DoneStatus::Completed),
        ("hello", DoneStatus::Completed),
        ("resume", DoneStatus::Completed),
        ("/probe-input", DoneStatus::Completed),
        ("error", DoneStatus::Errored),
        ("slow", DoneStatus::Interrupted),
        ("steering slow", DoneStatus::Completed),
        ("/probe-new", DoneStatus::Completed),
        ("after new", DoneStatus::Completed),
    ] {
        let (c, steer, interrupt) = controls("local answer");
        let previous = session.clone();
        let mut stream = harness
            .run(request(cwd, prompt, session.clone()), c)
            .await
            .unwrap();
        let mut sender = Some(steer);
        let mut done = 0;
        let mut confirmed = 0;
        let mut errors = vec![];
        let mut text = String::new();
        tokio::time::timeout(Duration::from_secs(30), async {
            while let Some(event) = stream.next().await {
                match event.unwrap() {
                    AgentEvent::SessionStarted { session_id, .. } => {
                        session = Some(session_id);
                        if prompt == "steering slow" {
                            if let Some(tx) = sender.take() {
                                tx.send(SteerMessage::text("redirect")).await.unwrap();
                            }
                        } else {
                            sender.take();
                        }
                        if prompt == "slow" {
                            let token = interrupt.clone();
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(150)).await;
                                token.cancel();
                            });
                        }
                    }
                    AgentEvent::TextDelta { text: delta } => text.push_str(&delta),
                    AgentEvent::Steered { .. } => confirmed += 1,
                    AgentEvent::Error { message } => errors.push(message),
                    AgentEvent::Done {
                        status,
                        error,
                        session_id,
                        ..
                    } => {
                        assert_eq!(
                            session_id, session,
                            "Done must publish the current native session identity"
                        );
                        assert_eq!(status, expected, "{prompt}: {error:?} {text}");
                        done += 1;
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("native OMP run must settle");
        assert_eq!(done, 1, "{prompt}: {text}");
        match prompt {
            "hello" | "resume" => assert_eq!(text, format!("MOCK:{prompt}")),
            "/probe-input" => assert!(text.contains("answer:local answer"), "{text}"),
            "steering slow" => {
                assert_eq!(confirmed, 1);
                assert!(text.contains("MOCK:redirect"), "{text}");
            }
            "/probe-new" => assert_ne!(session, previous),
            _ => {}
        }
        if matches!(
            prompt,
            "resume" | "/probe-input" | "error" | "slow" | "steering slow"
        ) {
            assert_eq!(session, previous, "{prompt} resumes the same session");
        }
        assert!(errors.is_empty(), "{prompt}: {errors:?}");
    }
    let file = std::fs::read_dir(cwd.join("agent/sessions"))
        .unwrap()
        .flat_map(|project| {
            let path = project.unwrap().path();
            path.is_dir()
                .then(|| std::fs::read_dir(path).unwrap())
                .into_iter()
                .flatten()
        })
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            std::fs::read_to_string(path)
                .is_ok_and(|text| text.contains(session.as_deref().unwrap()))
        })
        .expect("the last session was persisted");
    std::fs::remove_file(file).unwrap();
    let (c, tx, _) = controls("unused");
    drop(tx);
    let events: Vec<_> = tokio::time::timeout(
        Duration::from_secs(30),
        harness
            .run(request(cwd, "after loss", session.clone()), c)
            .await
            .unwrap()
            .map(Result::unwrap)
            .collect(),
    )
    .await
    .expect("native OMP run must settle");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Error { message }
            if message.contains("without the previous context"))),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Done { status, session_id, .. }
            if *status == DoneStatus::Completed && session_id.is_some() && *session_id != session)),
        "{events:?}"
    );
}

#[tokio::test]
#[ignore = "requires Oh My Pi >= 18.11.0 installed; uses only a local mock provider"]
async fn real_omp_catalog_lists_extension_models_and_commands() {
    let (dir, harness) = isolated_omp();
    let models = harness.models().await.unwrap();
    assert!(
        models.iter().any(|m| m.id == "zeron-probe/mock"),
        "{models:?}"
    );
    let commands = harness.commands_for(dir.path()).await.unwrap();
    for expected in ["probe-noop", "probe-new", "compact"] {
        assert!(
            commands.iter().any(|c| c.name == expected),
            "{expected}: {commands:?}"
        );
    }
}

#[tokio::test]
#[ignore = "requires Oh My Pi >= 18.11.0 and node installed; uses only a local mock provider"]
async fn real_omp_offers_zeron_mcp_tools_to_the_model() {
    let (dir, harness) = isolated_omp();
    let cwd = dir.path();
    let mut req = request(cwd, "tools", None);
    req.mcp = Some(zeron_proto::McpServer {
        name: "zeron".into(),
        command: "node".into(),
        args: vec![
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/pi-mcp-test.mjs")
                .display()
                .to_string(),
            "server".into(),
        ],
        env: [("ZERON_CHAT_ID".to_string(), "live".to_string())].into(),
        http: None,
    });
    let (c, tx, _) = controls("unused");
    drop(tx);
    let events: Vec<_> = tokio::time::timeout(
        Duration::from_secs(30),
        harness
            .run(req, c)
            .await
            .unwrap()
            .map(Result::unwrap)
            .collect(),
    )
    .await
    .expect("native OMP run must settle");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Done { status, .. }
            if *status == DoneStatus::Completed)),
        "{events:?}"
    );
    let tools = wait_probe_lines(&cwd.join("probe-tools.jsonl"), 1).await;
    let offered: Vec<_> = tools[0]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t.as_str())
        .collect();
    for expected in ["zeron_whoami", "zeron_send_message", "zeron_wait_for_turn"] {
        assert!(offered.contains(&expected), "{expected}: {offered:?}");
    }
}

#[tokio::test]
#[ignore = "requires Oh My Pi >= 19.1.0 installed; uses only a local mock provider"]
async fn real_omp_ask_form_and_system_instructions() {
    let (dir, harness) = isolated_omp();
    let cwd = dir.path();
    for (prompt, expected) in [("ask", "MOCK:ask-result:"), ("system", "MOCK:system:true")] {
        let mut req = request(cwd, prompt, None);
        req.system_instructions = Some("ZERON-PROBE-INSTRUCTIONS".into());
        let (c, tx, _) = controls("unused");
        drop(tx);
        let events: Vec<_> = tokio::time::timeout(
            Duration::from_secs(30),
            harness
                .run(req, c)
                .await
                .unwrap()
                .map(Result::unwrap)
                .collect(),
        )
        .await
        .expect("native OMP run must settle");
        let text: String = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::TextDelta { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::Done { status, .. }
                if *status == DoneStatus::Completed)),
            "{prompt}: {events:?}"
        );
        if prompt == "ask" {
            assert!(
                text.contains("Oh My Pi asked a question that Zeron cannot show yet."),
                "{text}"
            );
            assert!(text.contains(expected), "{prompt}: {text}");
            assert!(text.contains(r#""pick": "first""#), "{text}");
        } else {
            assert!(text.starts_with(expected), "{prompt}: {text}");
        }
    }
}

async fn settle(harness: &OmpHarness, req: RunRequest) -> (Vec<AgentEvent>, String) {
    let (c, tx, _) = controls("unused");
    drop(tx);
    let events: Vec<_> = tokio::time::timeout(
        Duration::from_secs(90),
        harness
            .run(req, c)
            .await
            .unwrap()
            .map(Result::unwrap)
            .collect(),
    )
    .await
    .expect("native OMP run must settle");
    let text = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    (events, text)
}

fn statuses(events: &[AgentEvent]) -> Vec<DoneStatus> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Done { status, .. } => Some(*status),
            _ => None,
        })
        .collect()
}

#[tokio::test]
#[ignore = "requires Oh My Pi >= 19.1.0 installed; uses only a local mock provider"]
async fn real_omp_resumes_with_the_picked_model_when_the_saved_one_is_gone() {
    let (dir, harness) = isolated_omp();
    let cwd = dir.path();
    let mut first = request(cwd, "which-model", None);
    first.model = Some("zeron-probe/old".into());
    let (events, text) = settle(&harness, first).await;
    assert_eq!(text, "MOCK:model:old", "{events:?}");
    let session = events.iter().find_map(|e| match e {
        AgentEvent::Done { session_id, .. } => session_id.clone(),
        _ => None,
    });
    std::fs::write(cwd.join("probe-model-gone"), "").unwrap();
    let (events, text) = settle(&harness, request(cwd, "which-model", session.clone())).await;
    assert_eq!(statuses(&events), vec![DoneStatus::Completed], "{events:?}");
    assert_eq!(text, "MOCK:model:mock", "{events:?}");
    let (events, _) = settle(&harness, request(cwd, "after", session)).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::Error { message }
            if message.contains("without the previous context"))),
        "the resumed session keeps its history: {events:?}"
    );
}

fn write_png(path: &std::path::Path, side: u32) {
    use std::io::Write;
    let chunk = |out: &mut Vec<u8>, kind: &[u8], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        out.extend(kind);
        out.extend(data);
        out.extend(crc.sum().to_be_bytes());
    };
    let mut header = side.to_be_bytes().to_vec();
    header.extend(side.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    let row = 1 + 3 * side as usize;
    let mut raw = vec![0u8; row * side as usize];
    let mut seed = 0x9e37_79b9u32;
    for (i, byte) in raw.iter_mut().enumerate() {
        if i % row != 0 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            *byte = seed as u8;
        }
    }
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
    zlib.write_all(&raw).unwrap();
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut png, b"IHDR", &header);
    chunk(&mut png, b"IDAT", &zlib.finish().unwrap());
    chunk(&mut png, b"IEND", &[]);
    std::fs::write(path, png).unwrap();
}

#[tokio::test]
#[ignore = "requires Oh My Pi >= 18.11.0 installed; uses only a local mock provider"]
async fn real_omp_takes_only_the_images_that_fit_its_input_limit() {
    let (dir, harness) = isolated_omp();
    let cwd = dir.path();
    let mut req = request(cwd, "images", None);
    for i in 0..4 {
        let path = cwd.join(format!("big-{i}.png"));
        write_png(&path, 2400);
        assert!(std::fs::metadata(&path).unwrap().len() > 16 * 1024 * 1024);
        req.attachments.push(path.display().to_string());
    }
    let (events, text) = settle(&harness, req).await;
    assert_eq!(statuses(&events), vec![DoneStatus::Completed], "{events:?}");
    assert_eq!(text, "MOCK:images:2");
}

#[tokio::test]
#[ignore = "requires Oh My Pi >= 18.11.0 installed; uses only a local mock provider"]
async fn real_omp_rejects_an_oversized_message_and_the_turn_ends() {
    let (dir, harness) = isolated_omp();
    let (events, text) = settle(&harness, request(dir.path(), &"x".repeat(65 << 20), None)).await;
    assert_eq!(
        statuses(&events),
        vec![DoneStatus::Errored],
        "text: {} bytes",
        text.len()
    );
    let shown = format!("{events:?}");
    assert!(
        shown.contains("could not read a message from Zeron"),
        "{}",
        &shown[shown.len().saturating_sub(2000)..]
    );
}

#[tokio::test]
#[ignore = "requires Oh My Pi >= 18.11.0 installed; uses only a local mock provider"]
async fn real_omp_rewriting_its_database_keeps_the_catalog_key() {
    let (dir, harness) = isolated_omp();
    let agent = dir.path().join("agent");
    let snapshot = || ["agent.db", "agent.db-wal"].map(|name| std::fs::read(agent.join(name)).ok());
    harness.models().await.unwrap();
    let key = harness.model_context().unwrap().unwrap().hash;
    let before = snapshot();
    assert!(before[0].is_some(), "OMP creates agent.db");
    harness.models().await.unwrap();
    settle(&harness, request(dir.path(), "hello", None)).await;
    assert_ne!(snapshot(), before, "OMP rewrote agent.db while it ran");
    assert_eq!(harness.model_context().unwrap().unwrap().hash, key);
}

async fn wait_probe_lines(path: &std::path::Path, count: usize) -> Vec<serde_json::Value> {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let lines: Vec<_> = std::fs::read_to_string(path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect();
            if lines.len() >= count {
                return lines;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("OMP probe must reach the expected barrier")
}

#[tokio::test]
#[ignore = "requires Oh My Pi >= 18.11.0 installed; uses only a local mock provider"]
async fn real_omp_steering_bursts_share_the_next_model_call() {
    let (dir, harness) = isolated_omp();
    let cwd = dir.path();
    let (c, tx, _) = controls("unused");
    let mut stream = harness
        .run(request(cwd, "burst hold", None), c)
        .await
        .unwrap();
    let calls = cwd.join("probe-model-calls.jsonl");
    let inputs = cwd.join("probe-inputs.jsonl");
    assert_eq!(
        wait_probe_lines(&calls, 1).await[0],
        serde_json::json!(["burst hold"])
    );
    let burst: Vec<_> = (0..40).map(|i| format!("burst-{}", i / 2)).collect();
    for (i, prompt) in burst.iter().enumerate() {
        tx.send(SteerMessage {
            prompt: prompt.clone(),
            message_id: Some(format!("burst-user-{i}")),
            attachments: Vec::new(),
            config: None,
        })
        .await
        .unwrap();
    }
    assert_eq!(
        wait_probe_lines(&inputs, burst.len()).await,
        burst
            .iter()
            .map(|s| serde_json::json!(s))
            .collect::<Vec<_>>()
    );
    assert_eq!(wait_probe_lines(&calls, 1).await.len(), 1);
    std::fs::write(cwd.join("probe-release-initial"), "").unwrap();
    let snapshot = wait_probe_lines(&calls, 2).await;
    assert_eq!(snapshot.len(), 2);
    assert_eq!(snapshot[1], serde_json::json!(burst));
    let late = vec!["late-1", "late-2", "late-3"];
    for prompt in &late {
        tx.send(SteerMessage::text(*prompt)).await.unwrap();
    }
    drop(tx);
    wait_probe_lines(&inputs, burst.len() + late.len()).await;
    assert_eq!(wait_probe_lines(&calls, 2).await.len(), 2);
    std::fs::write(cwd.join("probe-release-burst"), "").unwrap();
    let snapshot = wait_probe_lines(&calls, 3).await;
    assert_eq!(snapshot.len(), 3);
    assert_eq!(snapshot[2], serde_json::json!(late));
    std::fs::write(cwd.join("probe-release-late"), "").unwrap();
    let mut confirmed = 0;
    let mut done = vec![];
    let mut text = String::new();
    tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(event) = stream.next().await {
            match event.unwrap() {
                AgentEvent::Steered { .. } => confirmed += 1,
                AgentEvent::Done { status, .. } => done.push(status),
                AgentEvent::TextDelta { text: delta } => text.push_str(&delta),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(confirmed, burst.len() + late.len());
    assert_eq!(done, vec![DoneStatus::Completed]);
    assert_eq!(
        text,
        format!(
            "MOCK:burst holdMOCK:{}MOCK:{}",
            burst.join("|"),
            late.join("|")
        )
    );
}

#[tokio::test]
#[ignore = "requires the CLI installed; uses only a local mock provider"]
async fn prior_context_reaches_the_command_and_survives_a_resume() {
    let (dir, harness) = isolated_omp();
    let cwd = dir.path();
    std::fs::create_dir_all(cwd.join("agent/prompts")).unwrap();
    std::fs::write(cwd.join("agent/prompts/recall.md"), "recall $ARGUMENTS").unwrap();
    let turn = async |prompt: &str, resume: Option<String>, context: Option<&str>| {
        let (steer, steering) = mpsc::channel(1);
        drop(steer);
        let controls = RunControls {
            realtime: None,
            execution_lease: None,
            steering,
            interrupt: CancellationToken::new(),
            request_input: Box::new(|_| oneshot::channel().1),
            turn: Default::default(),
        };
        let control = controls.turn.clone();
        control.set_prior_context(context.map(str::to_owned));
        let request = RunRequest {
            prompt: prompt.into(),
            harness: None,
            model: Some("zeron-probe/mock".into()),
            reasoning: None,
            model_options: Default::default(),
            cwd: cwd.display().to_string(),
            sandbox: SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            access: Default::default(),
            plan: false,
            code_mode: false,
            zeron_mcp_only: false,
            resume,
            attachments: vec![],
            worktree: None,
            mcp: None,
            env: Default::default(),
            extra_mcp: Vec::new(),
            system_instructions: None,
            disable_native_subagents: false,
        };
        let stream = harness.run(request, controls).await.unwrap();
        let events: Vec<_> =
            tokio::time::timeout(Duration::from_secs(40), stream.map(Result::unwrap).collect())
                .await
                .expect("the run settles");
        let (mut text, mut session) = (String::new(), None);
        for event in events {
            match event {
                AgentEvent::TextDelta { text: delta } => text.push_str(&delta),
                AgentEvent::Done { status, error, session_id, .. } => {
                    assert_eq!(status, DoneStatus::Completed, "{prompt}: {error:?}");
                    session = session_id;
                }
                _ => {}
            }
        }
        (text, session, control)
    };

    let (text, session, control) = turn("/recall first", None, Some("FRUIT:PINEAPPLE")).await;
    assert!(text.contains("recall first") && text.contains("FRUIT:PINEAPPLE"), "{text}");
    assert!(control.context_saved(), "the model turn wrote the session file");

    let (text, session, control) =
        turn("/recall second", session, Some("FRUIT:MANGO")).await;
    assert!(text.contains("FRUIT:PINEAPPLE") && text.contains("FRUIT:MANGO"), "{text}");
    assert!(control.context_saved());

    let (text, _, _) = turn("recall third", session, None).await;
    assert_eq!(text.matches("FRUIT:PINEAPPLE").count(), 1, "{text}");

    let (_, _, control) = turn("/probe-noop", None, Some("FRUIT:KIWI")).await;
    assert!(control.context_added());
    assert!(!control.context_saved(), "no model turn, so no session file yet");

    let (_, session, _) = turn("/probe-new", None, Some("FRUIT:KIWI")).await;
    let (text, _, _) = turn("recall after new", session, None).await;
    assert!(!text.contains("FRUIT:KIWI"), "{text}");
}
