#![cfg(unix)]
use std::{sync::Arc, time::Duration};
use zeron_engine::{EngineCore, HarnessRegistry};
use zeron_harness::OmpHarness;
use zeron_proto::{HarnessId, RunRequest, SandboxLevel};

fn core(dir: &std::path::Path) -> EngineCore {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../harness/tests/fixtures/fake-omp-rpc.py");
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(
        OmpHarness::new()
            .with_executable(fixture)
            .with_agent_dir(dir.join("agent"))
            .with_session_store(dir.join("index"))
            .with_graces(Duration::from_millis(50), Duration::from_millis(100)),
    ));
    EngineCore::assemble(dir, Arc::new(registry), HarnessId::Omp, None).unwrap()
}

fn request(prompt: &str, cwd: &std::path::Path) -> RunRequest {
    RunRequest {
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd.display().to_string(),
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

#[tokio::test]
async fn omp_idle_crash_next_dispatch_resumes_stored_session() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path());
    let chat = "omp-idle-crash";
    let handle = core.doc_host.open(chat).unwrap();
    for prompt in ["idle-crash", "require-resume"] {
        core.sessions
            .dispatch(chat, HarnessId::Omp, request(prompt, dir.path()), None)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let entries = handle.doc().read_entries().unwrap();
                if entries.iter().any(|entry| entry.parts.iter().any(|part|
                    matches!(part, zeron_doc::MessagePart::Text { text, .. } if text == &format!("reply:{prompt}"))
                )) { break; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("fixture requires --resume on the next dispatch");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    core.shutdown().await;
}

#[tokio::test]
async fn omp_timed_out_question_resolves_and_finishes_without_user_input() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path());
    let chat = "omp-question-timeout";
    let handle = core.doc_host.open(chat).unwrap();
    core.sessions
        .dispatch(chat, HarnessId::Omp, request("/question", dir.path()), None)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !core
            .sessions
            .session_status(chat)
            .is_some_and(|s| s.status == zeron_proto::SessionStatus::AwaitingInput)
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        loop {
            let entries = handle.doc().read_entries().unwrap();
            if entries.iter().any(|entry| {
                entry.parts.iter().any(|part| {
                    matches!(part, zeron_doc::MessagePart::Input { resolved: true, .. })
                })
            }) && core
                .sessions
                .session_status(chat)
                .is_some_and(|s| s.status == zeron_proto::SessionStatus::Idle)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the expired question must not strand the session");
    core.shutdown().await;
}

#[tokio::test]
#[ignore = "requires Oh My Pi >= 18.11.0 installed; uses only a local mock provider"]
async fn real_omp_command_after_a_turn_asks_and_takes_the_answer() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("agent");
    std::fs::create_dir_all(agent.join("extensions")).unwrap();
    std::fs::write(
        agent.join("config.yml"),
        "retry:\n  enabled: false\ncompaction:\n  enabled: false\n",
    )
    .unwrap();
    std::fs::write(
        agent.join("extensions/probe.ts"),
        include_str!("../../../harness/tests/fixtures/omp-rpc-probe.ts"),
    )
    .unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let exe = OmpHarness::new()
        .resolve_executable()
        .expect("Oh My Pi CLI installed");
    let wrapper = dir.path().join("omp-probe");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nexport HOME='{}'\nexec '{}' \"$@\"\n",
            home.display(),
            exe.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(
        OmpHarness::new()
            .with_executable(wrapper)
            .with_agent_dir(&agent)
            .with_session_store(dir.path().join("index")),
    ));
    let core = EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Omp, None).unwrap();
    let chat = "omp-parked-command";
    let handle = core.doc_host.open(chat).unwrap();
    let status = |core: &EngineCore| core.sessions.session_status(chat).map(|s| s.status);
    let shown = || format!("{:?}", handle.doc().read_entries().unwrap());
    let mut first = request("hello", dir.path());
    first.model = Some("zeron-probe/mock".into());
    core.sessions
        .dispatch(chat, HarnessId::Omp, first, None)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), async {
        while !(shown().contains("MOCK:hello")
            && status(&core) == Some(zeron_proto::SessionStatus::Idle))
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the first turn must finish");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let mut command = request("/probe-input", dir.path());
    command.model = Some("zeron-probe/mock".into());
    core.sessions
        .dispatch(chat, HarnessId::Omp, command, None)
        .await
        .unwrap();
    let (request_id, question_id) = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let open = handle
                .doc()
                .read_entries()
                .unwrap()
                .iter()
                .find_map(|entry| {
                    entry.parts.iter().find_map(|part| match part {
                        zeron_doc::MessagePart::Input {
                            request_id,
                            questions,
                            resolved: false,
                            ..
                        } => Some((request_id.clone(), questions[0].id.clone())),
                        _ => None,
                    })
                });
            if let Some(open) = open
                && status(&core) == Some(zeron_proto::SessionStatus::AwaitingInput)
            {
                return open;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the command's question must wait for the person: {}",
            shown()
        )
    });
    assert!(
        core.sessions
            .respond_input(
                chat,
                &request_id,
                vec![zeron_proto::UserInputAnswer {
                    question_id,
                    labels: vec!["live-answer".into()],
                }],
            )
            .unwrap()
    );
    tokio::time::timeout(Duration::from_secs(30), async {
        while !shown().contains("answer:live-answer") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("OMP must receive the answer: {}", shown()));
    core.shutdown().await;
}
