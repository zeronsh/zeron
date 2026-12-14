#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use zeron_doc::{
    MessagePart, MessageRole, MessageStatus, SessionCommandPayload, SessionMessageEntry,
};
use zeron_engine::{EngineCore, HarnessRegistry};
use zeron_harness::{AcpHarness, Harness};
use zeron_proto::{
    AccessMode, HarnessId, ReasoningLevel, RunRequest, SandboxLevel, SessionStatus,
};

const CHAT: &str = "chat-agy-live";
const DEVICE: &str = "dev-agy-live";

struct EnvGuard {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let previous = std::env::var_os(key);
        unsafe {
            std::env::set_var(key, value);
        }
        Self { key, previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.previous {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

fn antigravity_binary() -> PathBuf {
    if let Ok(path) = std::env::var("AGY_ACP_BIN") {
        return PathBuf::from(path);
    }
    let home = std::env::var("HOME").expect("HOME set");
    for version in ["1.5.24", "1.5.15"] {
        let unified = PathBuf::from(&home)
            .join(".zeron/adapters/antigravity-acp")
            .join(version)
            .join("antigravity");
        if unified.exists() {
            return unified;
        }
    }
    PathBuf::from(home).join(".zeron/adapters/antigravity-acp/1.5.0/agy_acp_server.par")
}

async fn prepare_isolated_gemini_home(tmp: &tempfile::TempDir, bin: &Path) -> PathBuf {
    let home = tmp.path().join("gemini-home");
    std::fs::create_dir_all(&home).unwrap();
    let harness = AcpHarness::antigravity().with_executable(bin);
    harness
        .sign_in_with(
            zeron_harness::acp::SignInOptions {
                env: vec![("GEMINI_HOME".into(), home.as_os_str().to_owned())],
                ..Default::default()
            },
            |_| {},
        )
        .await
        .expect("interactive ACP sign-in");
    assert!(harness.antigravity_signed_in(Some(&home)).await.unwrap());
    home
}

fn assemble(data_dir: &Path, bin: &Path) -> EngineCore {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(AcpHarness::antigravity().with_executable(bin)));
    EngineCore::assemble(data_dir, Arc::new(registry), HarnessId::Antigravity, None)
        .expect("engine core assembles")
}

fn pre_title(core: &EngineCore, cwd: &Path) {
    core.workspace
        .create_space(
            "space-agy-live",
            &core.device_id,
            &cwd.display().to_string(),
            None,
            false,
        )
        .expect("create space");
    core.workspace
        .create_chat(CHAT, Some("space-agy-live"), None, None, None)
        .expect("create chat");
    core.workspace
        .rename_chat(CHAT, "Antigravity Live E2E")
        .expect("rename chat");
}

fn make_request(
    cwd: &Path,
    gemini_home: &Path,
    model: &str,
    reasoning: ReasoningLevel,
    prompt: &str,
) -> RunRequest {
    let mut env = std::collections::BTreeMap::new();
    env.insert("GEMINI_HOME".into(), gemini_home.display().to_string());
    RunRequest {
        mcp: None,
        prompt: prompt.into(),
        harness: Some(HarnessId::Antigravity),
        model: Some(model.into()),
        reasoning: Some(reasoning),
        model_options: Default::default(),
        cwd: cwd.display().to_string(),
        sandbox: SandboxLevel::DangerFullAccess,
        auto_approve: true,
        access: AccessMode::FullAccess,
        plan: false,
        code_mode: false,
        zeron_mcp_only: false,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
        env,
        extra_mcp: Vec::new(),
        system_instructions: None,
        disable_native_subagents: false,
    }
}

fn entries_now(core: &EngineCore) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(CHAT)
        .ok()
        .and_then(|h| h.doc().read_entries().ok())
        .unwrap_or_default()
}

fn entry_text(entry: &SessionMessageEntry) -> String {
    entry
        .parts
        .iter()
        .filter_map(|p| match p {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn entry_errors(entry: &SessionMessageEntry) -> Vec<String> {
    entry
        .parts
        .iter()
        .filter_map(|p| match p {
            MessagePart::Error { message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

fn complete_assistant_count(core: &EngineCore) -> usize {
    entries_now(core)
        .iter()
        .filter(|e| e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete))
        .count()
}

async fn wait_for<F: FnMut() -> bool>(mut predicate: F, timeout_secs: u64, what: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
    while !predicate() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out after {timeout_secs}s waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
#[ignore = "live end-to-end test with interactive ACP sign-in"]
async fn antigravity_1_5_live_e2e_discovery_steer_stop_and_corrupt_recovery() {
    let bin = antigravity_binary();
    assert!(
        bin.exists(),
        "real agy_acp_server 1.5.0 not found at {}",
        bin.display()
    );

    let tmp = tempfile::tempdir().unwrap();
    let gemini_home = prepare_isolated_gemini_home(&tmp, &bin).await;
    let cwd = tmp.path().join("workspace");
    std::fs::create_dir_all(&cwd).unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::write(data_dir.join("device-id"), DEVICE).unwrap();

    let _gemini_guard = EnvGuard::set("GEMINI_HOME", &gemini_home);

    eprintln!("[1/6] Testing live model discovery...");
    let harness = AcpHarness::antigravity().with_executable(&bin);
    let models = harness
        .model_catalog(true)
        .await
        .expect("live model discovery")
        .models;
    eprintln!(
        "Discovered {} models: {:?}",
        models.len(),
        models
            .iter()
            .map(|m| (&m.id, &m.reasoning_levels))
            .collect::<Vec<_>>()
    );
    let neon = models
        .iter()
        .find(|m| m.id == "gemini-4-neon")
        .expect("gemini-4-neon discovered");
    assert_eq!(
        neon.reasoning_levels,
        vec![
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
            ReasoningLevel::XHigh,
        ]
    );
    let flash = models
        .iter()
        .find(|m| m.id == "gemini-3.8-flash")
        .expect("gemini-3.8-flash discovered");
    assert_eq!(
        flash.reasoning_levels,
        vec![
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
        ]
    );

    eprintln!("[2/6] Testing Turn 1 on gemini-4-neon + XHigh...");
    let core = assemble(&data_dir, &bin);
    pre_title(&core, &cwd);
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                request: make_request(
                    &cwd,
                    &gemini_home,
                    "gemini-4-neon",
                    ReasoningLevel::XHigh,
                    "Remember the exact secret code word OBSIDIAN-742. Do not call any tools. Reply with only the single word STORED.",
                ),
                message_id: "msg-1".into(),
            },
        )
        .unwrap();
    wait_for(|| complete_assistant_count(&core) >= 1, 90, "turn 1 completion").await;
    let t1_entries = entries_now(&core);
    let t1_reply = t1_entries
        .iter()
        .rev()
        .find(|e| e.role == MessageRole::Assistant)
        .map(entry_text)
        .unwrap_or_default();
    eprintln!("Turn 1 reply: {t1_reply:?}");
    assert!(
        t1_reply.to_ascii_uppercase().contains("STORED"),
        "unexpected Turn 1 reply: {t1_reply:?}"
    );
    wait_for(
        || {
            core.workspace
                .chat(CHAT)
                .ok()
                .flatten()
                .and_then(|c| c.harness_session_id)
                .is_some()
        },
        15,
        "harness_session_id saved after turn 1",
    )
    .await;
    let session_id = core
        .workspace
        .chat(CHAT)
        .unwrap()
        .unwrap()
        .harness_session_id
        .expect("harness session id saved after turn 1");
    eprintln!("Saved Antigravity session id: {session_id}");

    eprintln!("[3/6] Testing mid-turn Steer...");
    let before_steer = complete_assistant_count(&core);
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                request: make_request(
                    &cwd,
                    &gemini_home,
                    "gemini-3.8-flash",
                    ReasoningLevel::Low,
                    "Write a detailed 500-word essay about the history of the printing press. Do not use any tools.",
                ),
                message_id: "msg-2".into(),
            },
        )
        .unwrap();
    wait_for(
        || {
            entries_now(&core)
                .iter()
                .rev()
                .find(|e| e.role == MessageRole::Assistant)
                .is_some_and(|e| e.status != Some(MessageStatus::Complete) && !entry_text(e).is_empty())
        },
        60,
        "turn 2 streaming text before steer",
    )
    .await;
    core.sessions
        .steer(
            CHAT,
            "Stop writing the essay immediately. Do not call tools. Reply with only the exact token STEER-OK.".into(),
            Some("msg-2-steer".into()),
        )
        .await
        .expect("mid-turn steer accepted");
    wait_for(
        || {
            core.sessions
                .session_status(CHAT)
                .is_some_and(|s| s.status == SessionStatus::Idle)
                && complete_assistant_count(&core) > before_steer
        },
        90,
        "steered turn completion",
    )
    .await;
    let after_steer_entries = entries_now(&core);
    let all_text_so_far: String = after_steer_entries.iter().map(entry_text).collect();
    assert!(
        !all_text_so_far.contains("The request was cancelled by the client."),
        "synthetic cancel chunk leaked into transcript: {all_text_so_far:?}"
    );
    let last_reply = after_steer_entries
        .iter()
        .rev()
        .find(|e| e.role == MessageRole::Assistant)
        .map(entry_text)
        .unwrap_or_default();
    eprintln!("Steered reply: {last_reply:?}");
    assert!(
        last_reply.contains("STEER-OK"),
        "steer reply did not contain STEER-OK: {last_reply:?}"
    );

    eprintln!("[4/6] Testing mid-turn Stop + follow-up...");
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                request: make_request(
                    &cwd,
                    &gemini_home,
                    "gemini-3.8-flash",
                    ReasoningLevel::Low,
                    "Write a 500-word essay about ocean currents. Do not use any tools.",
                ),
                message_id: "msg-3".into(),
            },
        )
        .unwrap();
    wait_for(
        || {
            entries_now(&core)
                .iter()
                .rev()
                .find(|e| e.role == MessageRole::Assistant)
                .is_some_and(|e| e.status != Some(MessageStatus::Complete) && !entry_text(e).is_empty())
        },
        60,
        "turn 3 streaming text before Stop",
    )
    .await;
    core.sessions.interrupt(CHAT).await.expect("interrupt succeeds");
    wait_for(
        || {
            core.sessions
                .session_status(CHAT)
                .is_some_and(|s| s.status == SessionStatus::Idle)
        },
        30,
        "session idle after Stop",
    )
    .await;
    let after_stop_text: String = entries_now(&core).iter().map(entry_text).collect();
    assert!(
        !after_stop_text.contains("The request was cancelled by the client."),
        "synthetic cancel chunk leaked on Stop: {after_stop_text:?}"
    );
    eprintln!("Stop settled cleanly without synthetic cancel noise.");

    core.shutdown().await;
    drop(core);

    eprintln!("[5/6] Corrupting isolated trajectory DB and testing automatic recovery...");
    let conv_dir = gemini_home.join(if harness.uses_unified_antigravity_cli() {
        "antigravity-cli/conversations"
    } else {
        "antigravity-acp/conversations"
    });
    let db_path = conv_dir.join(format!("{session_id}.db"));
    assert!(
        db_path.exists(),
        "expected isolated trajectory DB at {}",
        db_path.display()
    );
    for suffix in ["", "-wal", "-shm"] {
        let p = conv_dir.join(format!("{session_id}.db{suffix}"));
        if suffix.is_empty() {
            std::fs::write(&p, b"NOT A SQLITE DATABASE - CORRUPTED BY LIVE TEST").unwrap();
        } else if p.exists() {
            let _ = std::fs::remove_file(&p);
        }
    }

    let core = assemble(&data_dir, &bin);
    let before_recovery = complete_assistant_count(&core);
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                request: make_request(
                    &cwd,
                    &gemini_home,
                    "gemini-3.8-flash",
                    ReasoningLevel::Low,
                    "What was the exact secret code word I asked you to remember in our very first message? Do not call tools. Reply with only that code word.",
                ),
                message_id: "msg-4".into(),
            },
        )
        .unwrap();
    wait_for(
        || complete_assistant_count(&core) > before_recovery,
        90,
        "recovered turn completion",
    )
    .await;
    let recovered_entries = entries_now(&core);
    let recovered_assistant = recovered_entries
        .iter()
        .rev()
        .find(|e| e.role == MessageRole::Assistant)
        .expect("recovered assistant entry");
    let recovered_text = entry_text(recovered_assistant);
    let recovered_notes = entry_errors(recovered_assistant);
    eprintln!("Recovered notices: {recovered_notes:?}");
    eprintln!("Recovered reply: {recovered_text:?}");
    assert!(
        recovered_notes
            .iter()
            .any(|n| n.contains("prior conversation history")),
        "expected visible history-recovery notice: {recovered_notes:?}"
    );
    assert!(
        recovered_text.contains("OBSIDIAN-742"),
        "Antigravity failed to recall OBSIDIAN-742 after corrupt DB recovery: {recovered_text:?}"
    );
    wait_for(
        || {
            core.workspace
                .chat(CHAT)
                .ok()
                .flatten()
                .and_then(|c| c.harness_session_id)
                .is_some_and(|id| id != session_id)
        },
        15,
        "recovered harness_session_id saved",
    )
    .await;
    let new_session_id = core
        .workspace
        .chat(CHAT)
        .unwrap()
        .unwrap()
        .harness_session_id
        .expect("new session id saved");
    assert_ne!(
        new_session_id, session_id,
        "recovered turn must replace the corrupted session id"
    );

    eprintln!("[6/6] Shutting down and checking for orphan processes...");
    core.shutdown().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let marker = gemini_home.display().to_string();
    let ps_out = std::process::Command::new("ps")
        .args(["eww", "-o", "pid=,comm=,args="])
        .output()
        .expect("ps runs");
    let ps_str = String::from_utf8_lossy(&ps_out.stdout);
    let my_pid = std::process::id().to_string();
    let orphans: Vec<&str> = ps_str
        .lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            let mut parts = trimmed.split_whitespace();
            let Some(pid) = parts.next() else {
                return false;
            };
            let Some(comm) = parts.next() else {
                return false;
            };
            pid != my_pid
                && comm != "ps"
                && line.contains(&marker)
                && (comm.contains("agy_acp")
                    || comm.contains("antigravity")
                    || comm.contains("localharness")
                    || comm.starts_with("python"))
        })
        .collect();
    assert!(
        orphans.is_empty(),
        "orphan Antigravity processes survived shutdown: {orphans:#?}"
    );
    eprintln!("ALL 6 LIVE CHECKS PASSED!");
}

#[tokio::test]
#[ignore = "live Antigravity ACP turn with interactive sign-in"]
async fn antigravity_live_neon_answers_via_acp() {
    let bin = antigravity_binary();
    assert!(bin.is_file(), "missing Antigravity binary at {}", bin.display());

    let tmp = tempfile::tempdir().expect("tempdir");
    let data_dir = tmp.path().join("zeron-data");
    let work_dir = tmp.path().join("work");
    std::fs::create_dir_all(&work_dir).expect("mkdir work");
    let gemini_home = prepare_isolated_gemini_home(&tmp, &bin).await;
    let _gemini_guard = EnvGuard::set("GEMINI_HOME", &gemini_home);

    let core = assemble(&data_dir, &bin);
    pre_title(&core, &work_dir);

    let req = make_request(
        &work_dir,
        &gemini_home,
        "gemini-4-neon",
        ReasoningLevel::High,
        "Compute 17 * 23 step by step, then answer with just the number.",
    );
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                request: req,
                message_id: "neon-think-1".into(),
            },
        )
        .expect("queue_command succeeds");
    wait_for(
        || complete_assistant_count(&core) >= 1,
        120,
        "Neon reasoning turn completes",
    )
    .await;

    let entries = entries_now(&core);
    let assistant = entries
        .iter()
        .rev()
        .find(|e| e.role == MessageRole::Assistant)
        .expect("assistant entry present");
    let text = entry_text(assistant);
    core.shutdown().await;
    assert!(
        text.contains("391"),
        "expected answer containing 391, got: {text:?}"
    );
}

#[tokio::test]
#[ignore = "live verification of unified Antigravity CLI manifest install"]
async fn antigravity_live_unified_cli_install() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let adapters_dir = tmp.path().join("adapters");
    std::fs::create_dir_all(&adapters_dir).expect("mkdir adapters");
    let _adapters_guard = EnvGuard::set("ZERON_ADAPTERS_DIR", &adapters_dir);

    eprintln!("Fetching live Antigravity manifest & installing verified release...");
    let client = reqwest::Client::new();
    let release = zeron_harness::acp::fetch_antigravity_release(&client)
        .await
        .expect("live Antigravity release manifest fetch");
    eprintln!("Fetched release {}", release.version);
    assert!(
        release.installable(),
        "expected release {} to be installable on this platform",
        release.version
    );
    let installed_bin = zeron_harness::acp::install_antigravity_release(&release)
        .await
        .expect("live Antigravity release install");
    assert!(
        installed_bin.is_file(),
        "installed binary missing at {}",
        installed_bin.display()
    );
    assert!(
        zeron_harness::acp::is_unified_antigravity_cli(&installed_bin),
        "installed binary {} should be recognized as unified CLI",
        installed_bin.display()
    );
}

#[tokio::test]
#[ignore = "queries the signed-in default profile through agy usage"]
async fn antigravity_live_native_usage() {
    let harness = AcpHarness::antigravity().with_executable(antigravity_binary());
    let body = harness.antigravity_usage_json(None).await.expect("agy usage");
    let (windows, _) = zeron_proto::plan_usage::antigravity(&body).expect("usage format");
    assert!(!windows.is_empty());
}

#[tokio::test]
#[ignore = "requires AGY_ACP_BIN and an offline GEMINI_API_KEY fixture"]
async fn antigravity_native_key_profile_is_detected_through_acp() {
    assert_eq!(std::env::var("GEMINI_API_KEY").unwrap(), "zeron-offline-check");
    let tmp = tempfile::tempdir().unwrap();
    let config = zeron_engine::AgentAccountsConfig::isolated(tmp.path());
    let home = config.antigravity_home.as_ref().unwrap();
    let dir = home.join("antigravity-cli");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), r#"{"auth":{"type":"gemini-api-key"}}"#).unwrap();
    let accounts = zeron_engine::AgentAccounts::new(config);
    accounts.override_cli(HarnessId::Antigravity, antigravity_binary());
    let refresh = accounts.list(true);
    tokio::pin!(refresh);
    tokio::select! {
        biased;
        result = &mut refresh => panic!("ACP probe finished synchronously: {result:?}"),
        _ = std::future::ready(()) => {}
    }
    // Suspend the real ACP probe while a second request reads the cached list.
    let cached = tokio::time::timeout(Duration::from_secs(5), accounts.list(false))
        .await
        .expect("account listing waited for the suspended ACP probe")
        .unwrap();
    assert!(!cached.accounts.iter().any(|row| row.harness == HarnessId::Antigravity));
    let snapshot = refresh.await.unwrap();
    let row = snapshot.accounts.iter()
        .find(|row| row.harness == HarnessId::Antigravity)
        .expect("ACP confirmed the key profile");
    assert!(row.active && !row.switchable);
    assert_eq!(row.auth_kind, Some(zeron_proto::AgentAuthKind::ApiKey));
    assert!(row.usage_windows.is_empty() && row.usage_error.is_none());
    assert!(!tmp.path().join("data/agent-accounts/antigravity").exists());
}
