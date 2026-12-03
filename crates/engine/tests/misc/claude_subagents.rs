use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use zeron_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry, SubagentStatus};
use zeron_engine::{EngineCore, EngineProfile, HarnessRegistry, SteerOutcome};
use zeron_harness::ClaudeHarness;
use zeron_proto::{HarnessId, RunRequest, SandboxLevel, SessionStatus};

const CHAT: &str = "claude-subagents";
const CHIP: &str = "forked-command-fanout-a4d8fe55a62c09757";

fn request(dir: &Path, scenario: &str) -> RunRequest {
    RunRequest {
        mcp: None,
        prompt: scenario.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: dir.display().to_string(),
        sandbox: SandboxLevel::ReadOnly,
        auto_approve: false,
        access: Default::default(),
        plan: false,
        code_mode: false,
        zeron_mcp_only: false,
        attachments: vec![],
        worktree: None,
        resume: None,
        env: [(
            "CLAUDE_CONFIG_DIR".to_owned(),
            dir.join("claude").display().to_string(),
        )]
        .into(),
        extra_mcp: Vec::new(),
        system_instructions: None,
        disable_native_subagents: false,
    }
}

fn assemble(dir: &Path) -> (EngineCore, EngineProfile) {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../harness/tests/fixtures/fake-claude.sh");
    let registry = Arc::new(HarnessRegistry::new());
    registry.register(Arc::new(ClaudeHarness::new().with_executable(fixture)));
    let profile = EngineProfile::development(dir, "test-org", "test-user");
    let core =
        EngineCore::assemble_with_profile(profile.clone(), registry, HarnessId::ClaudeCode, None)
            .unwrap();
    (core, profile)
}

fn entries(core: &EngineCore, doc: &str) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(doc)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap_or_default()
}

fn rows(core: &EngineCore) -> Vec<(String, Option<String>, Option<SubagentStatus>)> {
    entries(core, CHAT)
        .iter()
        .flat_map(|e| &e.parts)
        .filter_map(|p| match p {
            MessagePart::Tool {
                id,
                call,
                subagent_ref,
                subagent_status,
                ..
            } if call.is_subagent_spawn() => {
                Some((id.clone(), subagent_ref.clone(), *subagent_status))
            }
            _ => None,
        })
        .collect()
}

fn badge(core: &EngineCore) -> Option<u32> {
    core.sessions
        .session_status(CHAT)
        .map(|s| s.running_subagents)
}

fn texts(entries: &[SessionMessageEntry], role: MessageRole) -> Vec<&str> {
    entries
        .iter()
        .filter(|e| e.role == role)
        .flat_map(|e| &e.parts)
        .filter_map(|p| match p {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

async fn until(what: &str, done: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_typed_fork_is_a_running_row_until_its_replayed_transcript_lands() {
    let dir = tempfile::tempdir().unwrap();
    let (core, profile) = assemble(dir.path());
    core.sessions
        .dispatch(
            CHAT,
            HarnessId::ClaudeCode,
            request(dir.path(), "scenario:typed-fork-replay"),
            Some("user-prompt".into()),
        )
        .await
        .unwrap();
    let sub = format!("{CHAT}--sub--{CHIP}");
    let running = (
        CHIP.to_owned(),
        Some(sub.clone()),
        Some(SubagentStatus::Running),
    );

    until("the fork's running row", || {
        rows(&core) == [running.clone()] && badge(&core) == Some(1)
    })
    .await;
    let opened = entries(&core, &sub);
    assert_eq!(opened.len(), 1, "{opened:?}");
    assert_eq!(opened[0].role, MessageRole::User);
    let prompt = texts(&opened, MessageRole::User).concat();
    assert!(
        prompt.starts_with("Base directory for this skill:"),
        "{prompt}"
    );
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Working)
    );

    std::fs::write(dir.path().join("release"), "").unwrap();
    until("the turn's end", || {
        core.sessions
            .session_status(CHAT)
            .is_some_and(|s| s.status == SessionStatus::Idle)
            && entries(&core, CHAT).iter().any(|e| {
                e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete)
            })
    })
    .await;
    assert_eq!(badge(&core), Some(0));
    assert_eq!(
        rows(&core),
        [(
            CHIP.to_owned(),
            Some(sub.clone()),
            Some(SubagentStatus::Done)
        )]
    );
    let tab = entries(&core, &sub);
    assert_eq!(
        tab.iter().map(|e| e.role).collect::<Vec<_>>(),
        [MessageRole::User, MessageRole::Assistant],
        "{tab:?}"
    );
    assert_eq!(texts(&tab, MessageRole::User).concat(), prompt);
    assert!(
        tab.iter()
            .all(|e| e.status == Some(MessageStatus::Complete)),
        "{tab:?}"
    );
    let shape: Vec<&str> = tab[1]
        .parts
        .iter()
        .map(|p| match p {
            MessagePart::Reasoning { .. } => "thinking",
            MessagePart::Tool {
                call,
                resolved: true,
                ..
            } if call.is_subagent_spawn() => "agent",
            MessagePart::Text { text, .. } if text.trim() == "alpha bravo" => "reply",
            _ => "other",
        })
        .collect();
    assert_eq!(
        shape,
        ["thinking", "agent", "agent", "thinking", "reply"],
        "{tab:?}"
    );
    core.shutdown().await;
    drop(core);

    let db = rusqlite::Connection::open(profile.store_root().join("docs.sqlite3")).unwrap();
    let ids: Vec<String> = db
        .prepare("SELECT doc_id FROM snapshots WHERE doc_id LIKE 'claude-subagents--sub--%'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(ids, [sub]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_typed_fork_sent_to_a_parked_session_keeps_its_chip() {
    const PROBE: &str = "forked-command-probe-t2";
    let dir = tempfile::tempdir().unwrap();
    let (core, _profile) = assemble(dir.path());
    core.sessions
        .dispatch(
            CHAT,
            HarnessId::ClaudeCode,
            request(dir.path(), "scenario:typed-fork-parked-steer"),
            Some("user-prompt".into()),
        )
        .await
        .unwrap();
    let idle = || {
        core.sessions
            .session_status(CHAT)
            .is_some_and(|s| s.status == SessionStatus::Idle)
    };
    until("the first turn's end", || {
        idle()
            && entries(&core, CHAT).iter().any(|e| {
                e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete)
            })
    })
    .await;

    assert_eq!(
        core.sessions.steer(CHAT, "/probe", None).await.unwrap(),
        SteerOutcome::Accepted
    );
    let sub = format!("{CHAT}--sub--{PROBE}");
    let row = |status| (PROBE.to_owned(), Some(sub.clone()), Some(status));
    until("the fork's running row", || {
        rows(&core) == [row(SubagentStatus::Running)] && badge(&core) == Some(1)
    })
    .await;
    std::fs::write(dir.path().join("release"), "").unwrap();
    until("the fork's end", || {
        idle() && rows(&core) == [row(SubagentStatus::Done)]
    })
    .await;
    assert_eq!(badge(&core), Some(0));
    let tab = entries(&core, &sub);
    assert_eq!(
        tab.iter().map(|e| e.role).collect::<Vec<_>>(),
        [MessageRole::User, MessageRole::Assistant],
        "{tab:?}"
    );
    assert_eq!(texts(&tab, MessageRole::User).concat(), "Probe.");
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_typed_forks_tab_fills_from_its_transcript_on_disk_while_the_cli_holds_it() {
    const SLOW_CHIP: &str = "forked-command-f-slow-steps-ae74593bb0c051579";
    let dir = tempfile::tempdir().unwrap();
    let (core, _profile) = assemble(dir.path());
    core.sessions
        .dispatch(
            CHAT,
            HarnessId::ClaudeCode,
            request(dir.path(), "scenario:typed-fork-on-disk"),
            Some("user-prompt".into()),
        )
        .await
        .unwrap();
    let sub = format!("{CHAT}--sub--{SLOW_CHIP}");
    let steps = |tab: &[SessionMessageEntry]| -> Vec<&'static str> {
        tab.iter()
            .filter(|e| e.role == MessageRole::Assistant)
            .flat_map(|e| &e.parts)
            .map(|p| match p {
                MessagePart::Reasoning { .. } => "thinking",
                MessagePart::Tool { resolved: true, .. } => "step",
                MessagePart::Text { text, .. } if text.trim() == "steps done" => "reply",
                _ => "other",
            })
            .collect()
    };
    let read = ["thinking", "step", "thinking", "step", "step", "reply"];
    let running = (
        SLOW_CHIP.to_owned(),
        Some(sub.clone()),
        Some(SubagentStatus::Running),
    );

    until("the fork's running row", || {
        rows(&core) == [running.clone()]
    })
    .await;
    until("the fork's steps in its tab", || {
        steps(&entries(&core, &sub)) == read
    })
    .await;
    assert_eq!(rows(&core), [running]);
    assert_eq!(badge(&core), Some(1));

    std::fs::write(dir.path().join("release"), "").unwrap();
    until("the turn's end", || {
        core.sessions
            .session_status(CHAT)
            .is_some_and(|s| s.status == SessionStatus::Idle)
            && badge(&core) == Some(0)
    })
    .await;
    assert_eq!(
        rows(&core),
        [(
            SLOW_CHIP.to_owned(),
            Some(sub.clone()),
            Some(SubagentStatus::Done)
        )]
    );
    let tab = entries(&core, &sub);
    assert_eq!(
        tab.iter().map(|e| e.role).collect::<Vec<_>>(),
        [MessageRole::User, MessageRole::Assistant],
        "{tab:?}"
    );
    assert_eq!(steps(&tab), read, "{tab:?}");
    assert!(
        tab.iter()
            .all(|e| e.status == Some(MessageStatus::Complete)),
        "{tab:?}"
    );
    core.shutdown().await;
}
