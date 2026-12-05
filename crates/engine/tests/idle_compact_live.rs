use std::{sync::Arc, time::Duration};
use zeron_doc::{MessagePart, MessageRole, SessionCommandPayload, SessionMessageEntry};
use zeron_engine::{EngineCore, HarnessRegistry};
use zeron_harness::{ClaudeHarness, Harness};
use zeron_proto::{ChatConfig, RunRequest, SandboxLevel, SessionStatus};

const CHAT: &str = "idle";

fn entries(core: &EngineCore) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap()
}

fn compactions(entries: &[SessionMessageEntry]) -> Vec<MessagePart> {
    entries
        .iter()
        .flat_map(|e| e.parts.iter())
        .filter(|p| matches!(p, MessagePart::Compaction { .. }))
        .cloned()
        .collect()
}

async fn wait(core: &EngineCore, secs: u64, what: &str, mut done: impl FnMut() -> bool) {
    let ok = tokio::time::timeout(Duration::from_secs(secs), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .is_ok();
    if !ok {
        let all = entries(core);
        core.shutdown().await;
        panic!("timeout waiting for {what}: {all:#?}");
    }
}

#[tokio::test]
#[ignore = "uses real model quota; runs Claude Code"]
async fn an_idle_claude_chat_compacts_before_its_cache_expires() {
    unsafe {
        let after = std::env::var("ZERON_TEST_IDLE_AFTER_MS").unwrap_or_else(|_| "15000".into());
        std::env::set_var("ZERON_IDLE_COMPACT_AFTER_MS", after);
        std::env::set_var("ZERON_IDLE_COMPACT_MIN_TOKENS", "1000");
    }
    let model = std::env::var("ZERON_TEST_MODEL").ok();
    let harness: Arc<dyn Harness> = Arc::new(ClaudeHarness::new());
    let id = harness.id();
    let dir = tempfile::tempdir().unwrap();
    let registry = HarnessRegistry::new();
    registry.register(harness);
    let core =
        EngineCore::assemble(&dir.path().join("engine"), Arc::new(registry), id, None).unwrap();
    let cwd = dir.path().to_str().unwrap().to_owned();
    core.workspace
        .create_space(CHAT, &core.device_id, &cwd, None, false)
        .unwrap();
    core.workspace
        .create_chat(CHAT, Some(CHAT), None, None, None)
        .unwrap();
    core.workspace
        .set_chat_config(
            CHAT,
            &ChatConfig {
                harness: id,
                model: model.clone(),
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::DangerFullAccess,
                access: Default::default(),
                plan: false,
            },
        )
        .unwrap();
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                message_id: "u0".into(),
                request: RunRequest {
                    mcp: None,
                    prompt: "This is an automated test. Remember the code word HERON. Reply with one short sentence.".into(),
                    harness: Some(id),
                    model,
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
    let status = |core: &EngineCore| core.sessions.session_status(CHAT).map(|s| s.status);
    wait(&core, 180, "the first turn's end", || {
        status(&core) == Some(SessionStatus::Idle)
            && entries(&core)
                .iter()
                .any(|e| e.role == MessageRole::Assistant)
    })
    .await;
    let usage = core.doc_host.open(CHAT).unwrap().doc().context_usage();
    println!("after the turn: {usage:?}");
    let armed = core.sessions.idle_compaction_armed_at(CHAT);
    println!("armed at: {armed:?}");
    assert!(armed.is_some(), "nothing armed after the turn");
    assert!(
        usage.and_then(|u| u.cache_expires_at).is_some(),
        "no cache expiry written"
    );

    wait(&core, 300, "the idle compaction to finish", || {
        let all = entries(&core);
        let done = compactions(&all).iter().any(|p| {
            matches!(
                p,
                MessagePart::Compaction {
                    post_tokens: Some(_),
                    summary: Some(_),
                    ..
                }
            )
        });
        done && status(&core) == Some(SessionStatus::Idle)
    })
    .await;
    let all = entries(&core);
    let parts = compactions(&all);
    println!("compaction: {parts:#?}");
    println!(
        "after the compaction: {:?}",
        core.doc_host.open(CHAT).unwrap().doc().context_usage()
    );
    assert_eq!(parts.len(), 1, "one divider");
    let users = all.iter().filter(|e| e.role == MessageRole::User).count();
    assert_eq!(users, 1, "the engine's /compact writes no user message");
    assert_eq!(
        core.sessions.idle_compaction_armed_at(CHAT),
        None,
        "a compaction arms nothing: once an idle spell"
    );
    let session = core.sessions.session_status(CHAT).unwrap();
    println!("last completed turn: {:?}", session.last_completed_turn);
    core.shutdown().await;
}
