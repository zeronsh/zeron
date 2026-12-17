//! Limited chats moving to another account, against a whole (local,
//! edge-less) engine whose accounts live under the test's own root.

use chrono::{Duration, Utc};
use futures::StreamExt;
use serde_json::{Value, json};
use zeron_doc::SessionCommandPayload;
use zeron_proto::usage_limit::{LimitPolicy, SessionLimit, switched_message};
use zeron_proto::{HarnessId, SessionStatus};
use zeron_rpc::{Caller, RpcReply, RpcService, methods, with_caller};

use crate::agent_accounts::AgentAccounts;
use crate::agent_accounts::limit_fixtures::*;
use crate::registry::{HarnessRegistry, RunEnvironment};
use crate::rpc::EngineRpc;

/// Where orchestrators the tests don't run live: nothing here runs them.
const REMOTE: &str = "dev-remote";

struct Engine {
    _temp: tempfile::TempDir,
    core: crate::EngineCore,
    rpc: std::sync::Arc<EngineRpc>,
    accounts: AgentAccounts,
    /// Slot ids: A is the machine's login and limited, B has the most
    /// quota, C is full, D has some.
    a: String,
    b: String,
    c: String,
}

async fn engine() -> Engine {
    let temp = tempfile::tempdir().unwrap();
    let mut core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(&temp.path().join("engine")).unwrap(),
        std::sync::Arc::new(HarnessRegistry::new()),
        HarnessId::Codex,
        None,
    )
    .unwrap();
    // Orchestrators on: the switch is its orchestrator's policy.
    core.set_orchestrators(true).await;
    let root = temp.path().join("accounts");
    let accounts = accounts(&root);
    live_claude(&root, "acct-a", "a@example.com");
    let a = claude_slot(&accounts, "acct-a", "a@example.com", "live-token");
    let b = claude_slot(&accounts, "acct-b", "b@example.com", "at-b");
    let c = claude_slot(&accounts, "acct-c", "c@example.com", "at-c");
    claude_slot(&accounts, "acct-d", "d@example.com", "at-d");
    let hour = 3_600_000;
    usage(&accounts, HarnessId::ClaudeCode, "acct-a", vec![window(1.0, hour)], 0);
    usage(&accounts, HarnessId::ClaudeCode, "acct-b", vec![window(0.2, hour)], 0);
    usage(&accounts, HarnessId::ClaudeCode, "acct-c", vec![window(1.0, hour)], 0);
    usage(&accounts, HarnessId::ClaudeCode, "acct-d", vec![window(0.6, hour)], 0);
    core.agent_accounts = accounts.clone();
    let rpc = core.rpc_service();
    Engine { _temp: temp, core, rpc, accounts, a, b, c }
}

async fn call(core: &crate::EngineCore, method: &str, params: Value) -> Result<Value, String> {
    let rpc = core.rpc_service();
    match with_caller(Caller::Local, rpc.handle(method, params)).await {
        Ok(RpcReply::Value(value)) => Ok(value),
        Ok(RpcReply::Stream(mut stream)) => Ok(stream.next().await.unwrap_or(Value::Null)),
        Err(error) => Err(error.to_string()),
    }
}

async fn op(core: &crate::EngineCore, params: Value) -> String {
    call(core, methods::ORCHESTRATE, params).await.unwrap()["id"].as_str().unwrap_or_default().to_owned()
}

/// A Claude Code chat on `device`.
async fn chat(core: &crate::EngineCore, id: &str, device: &str) {
    call(
        core,
        methods::MUTATE,
        json!({"op":"createChat","chatId":id,"deviceId":device,"config":{"harness":"claude-code","sandbox":"workspace-write"}}),
    )
    .await
    .unwrap();
}

async fn set_policy(core: &crate::EngineCore, orchestrator: &str, policy: LimitPolicy) {
    op(core, json!({"op":"updateOrchestrator","id":orchestrator,"crew":{"onLimit":policy}})).await;
}

/// An orchestrator hosted elsewhere, and a crew thread of it hosted here.
async fn crew(e: &Engine, policy: LimitPolicy) -> (String, &'static str) {
    let orchestrator = op(&e.core, json!({"op":"createOrchestrator","name":"Auth","goal":"g","deviceId":REMOTE})).await;
    chat(&e.core, "worker", &e.core.device_id).await;
    op(&e.core, json!({"op":"addToCrew","orchestratorId":orchestrator,"chatId":"worker"})).await;
    set_policy(&e.core, &orchestrator, policy).await;
    (orchestrator, "worker")
}

fn limit(e: &Engine, until_in: Duration) -> SessionLimit {
    SessionLimit {
        provider: "claude".into(),
        account_slot: Some(e.a.clone()),
        account_label: Some("a@example.com".into()),
        window: Some("5-hour".into()),
        until: Some(Utc::now() + until_in),
        since: Utc::now(),
        attempt: 0,
        switched_to: None,
    }
}

fn arm_limit(e: &Engine, chat: &str, l: &SessionLimit) {
    let mark = crate::run_journal::LimitMark { chat_id: chat.into(), limit: l.clone(), resumed_at: None };
    assert!(e.core.sessions.restore_limited(&mark));
    e.core.sessions.note_limit_mark_for_test(&mark);
}

const ON: LimitPolicy = LimitPolicy { switch_account: true, switch_harness: false };

/// What the engine sent `chat` (runs, steers and queued rows), with what it
/// said each one is.
fn sent(core: &crate::EngineCore, chat: &str) -> Vec<(String, Option<zeron_doc::Injected>)> {
    let handle = core.doc_host.open(chat).unwrap();
    let commands = handle.doc().read_commands().unwrap().into_iter().filter_map(|c| match c.payload {
        SessionCommandPayload::Run { request, injected, .. } => Some((request.prompt, injected)),
        SessionCommandPayload::Steer { prompt, injected, .. } => Some((prompt, injected)),
        _ => None,
    });
    let rows = handle.doc().read_queue().unwrap().into_iter().map(|r| (r.text, r.injected));
    commands.chain(rows).collect()
}

async fn token(accounts: &AgentAccounts, chat: &str) -> Option<String> {
    let mut request: zeron_proto::RunRequest =
        serde_json::from_str(r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"workspace-write","resume":null}"#)
            .unwrap();
    run_environment(accounts).prepare(HarnessId::ClaudeCode, Some(chat), &mut request).await.unwrap();
    request.env.get("CLAUDE_CODE_OAUTH_TOKEN").cloned()
}

#[tokio::test]
async fn off_by_default_and_never_for_a_standalone_chat() {
    let e = engine().await;
    let (orchestrator, worker) = crew(&e, LimitPolicy::default()).await;
    assert_eq!(e.rpc.switch_account_for_limit(worker, &limit(&e, Duration::hours(1))).await, None, "off");
    chat(&e.core, "solo", &e.core.device_id).await;
    set_policy(&e.core, &orchestrator, ON).await;
    assert_eq!(e.rpc.switch_account_for_limit("solo", &limit(&e, Duration::hours(1))).await, None, "standalone");
    assert!(e.accounts.limit_switch("solo").is_none());
    assert_eq!(token(&e.accounts, "solo").await, None);
    assert!(sent(&e.core, "solo").is_empty());
}

#[tokio::test]
async fn a_crew_thread_follows_its_orchestrator_onto_the_account_with_the_most_quota() {
    let e = engine().await;
    let (_, worker) = crew(&e, ON).await;
    let lim = limit(&e, Duration::hours(1));
    arm_limit(&e, worker, &lim);
    let switched = e.rpc.switch_account_for_limit(worker, &lim).await.expect("switched");
    // Never A (limited), never C (full); B over D (more headroom).
    assert_eq!((switched.account_slot.as_str(), switched.account_label.as_str()), (e.b.as_str(), "b@example.com"));
    assert_eq!((switched.harness, switched.model), (None, None));
    // Its next run is on B; the machine's login stays A.
    assert_eq!(token(&e.accounts, worker).await.as_deref(), Some("at-b"));
    assert_eq!(e.rpc.limit_switch_of(worker).map(|s| s.label).as_deref(), Some("b@example.com"));
    let told = sent(&e.core, worker);
    let (text, injected) = told.last().expect("told to continue");
    assert_eq!(text, &switched_message("b@example.com", "a@example.com"));
    let injected = injected.as_ref().unwrap();
    assert_eq!((injected.kind.as_str(), injected.chat_id.as_deref()), (zeron_doc::injected::LIMIT_RESET, Some(worker)));
    let _ = &e.c;
}

#[tokio::test]
async fn an_orchestrator_follows_its_own_setting_and_waits_with_nothing_left() {
    let e = engine().await;
    chat(&e.core, "boss", &e.core.device_id).await;
    let orchestrator = op(&e.core, json!({"op":"promoteChat","chatId":"boss","name":"Boss"})).await;
    assert_eq!(orchestrator, "boss");
    assert_eq!(e.rpc.switch_account_for_limit("boss", &limit(&e, Duration::hours(1))).await, None, "off");
    set_policy(&e.core, "boss", ON).await;
    // B and D full too: nothing with quota, it waits.
    usage(&e.accounts, HarnessId::ClaudeCode, "acct-b", vec![window(1.0, 3_600_000)], 0);
    usage(&e.accounts, HarnessId::ClaudeCode, "acct-d", vec![window(0.99, 3_600_000), window(1.0, 600_000)], 0);
    assert_eq!(e.rpc.switch_account_for_limit("boss", &limit(&e, Duration::hours(1))).await, None);
    // Another harness is allowed but none is enabled here: still waits.
    set_policy(&e.core, "boss", LimitPolicy { switch_account: true, switch_harness: true }).await;
    assert_eq!(e.rpc.switch_account_for_limit("boss", &limit(&e, Duration::hours(1))).await, None);
    // D's window reset meanwhile: it goes there.
    usage(&e.accounts, HarnessId::ClaudeCode, "acct-d", vec![window(1.0, -1_000)], 0);
    let lim = limit(&e, Duration::hours(1));
    arm_limit(&e, "boss", &lim);
    let switched = e.rpc.switch_account_for_limit("boss", &lim).await.unwrap();
    assert_eq!(switched.account_label, "d@example.com");
}

#[tokio::test]
async fn the_switch_back_waits_for_the_reset_and_a_turn_boundary() {
    let e = engine().await;
    let (_, worker) = crew(&e, ON).await;
    let limit = limit(&e, Duration::hours(1));
    arm_limit(&e, worker, &limit);
    e.rpc.switch_account_for_limit(worker, &limit).await.unwrap();
    // Before the reset: stays on B.
    assert!(!e.rpc.switch_back_after_reset(worker, &limit).await);
    assert_eq!(token(&e.accounts, worker).await.as_deref(), Some("at-b"));
    // Reset, mid-turn: stays.
    let reset = SessionLimit { until: Some(Utc::now() - Duration::minutes(1)), ..limit.clone() };
    e.core.sessions.set_status_for_test(worker, SessionStatus::Working);
    assert!(!e.rpc.switch_back_after_reset(worker, &reset).await);
    assert_eq!(token(&e.accounts, worker).await.as_deref(), Some("at-b"));
    // Unknown reset: stays.
    e.core.sessions.set_status_for_test(worker, SessionStatus::Idle);
    assert!(!e.rpc.switch_back_after_reset(worker, &SessionLimit { until: None, ..limit.clone() }).await);
    // Reset, between turns: back on the machine's login.
    assert!(e.rpc.switch_back_after_reset(worker, &reset).await);
    assert_eq!(token(&e.accounts, worker).await, None);
    assert!(e.accounts.limit_switch(worker).is_none());
    assert!(!e.rpc.switch_back_after_reset(worker, &reset).await, "once");
}

#[tokio::test]
async fn on_limit_rides_update_orchestrator_and_is_kept() {
    let e = engine().await;
    let orchestrator = op(&e.core, json!({"op":"createOrchestrator","name":"Auth","goal":"g","deviceId":REMOTE})).await;
    assert_eq!(e.core.orchestration.orchestrator(&orchestrator).unwrap().crew.on_limit, LimitPolicy::default());
    let both = LimitPolicy { switch_account: true, switch_harness: true };
    op(&e.core, json!({"op":"updateOrchestrator","id":orchestrator,"crew":{"maxRunning":2,"onLimit":{"switchAccount":true,"switchHarness":true}}})).await;
    let row = e.core.orchestration.orchestrator(&orchestrator).unwrap();
    assert_eq!((row.crew.on_limit, row.crew.max_running), (both, Some(2)));
    // As every client reads it.
    let state = call(&e.core, methods::WATCH_ORCHESTRATION, json!({})).await.unwrap();
    let listed = state["orchestrators"].as_array().unwrap().iter().find(|o| o["id"] == json!(orchestrator)).unwrap().clone();
    assert_eq!(listed["crew"]["onLimit"], json!({"switchAccount": true, "switchHarness": true}));
    let parsed: zeron_proto::orchestration::Orchestrator = serde_json::from_value(listed).unwrap();
    assert_eq!(parsed.crew.on_limit, both);
    // Other settings changed later keep it when they send it back.
    let mut crew = parsed.crew.clone();
    crew.max_running = Some(3);
    op(&e.core, json!({"op":"updateOrchestrator","id":orchestrator,"crew":crew})).await;
    assert_eq!(e.core.orchestration.orchestrator(&orchestrator).unwrap().crew.on_limit, both);
    // Off again.
    set_policy(&e.core, &orchestrator, LimitPolicy::default()).await;
    assert_eq!(e.core.orchestration.orchestrator(&orchestrator).unwrap().crew.on_limit, LimitPolicy::default());
}

#[tokio::test]
async fn switch_aborts_if_orchestrators_off_or_limit_superseded_or_turn_active() {
    let e = engine().await;
    let (_, worker) = crew(&e, ON).await;
    let lim = limit(&e, Duration::hours(1));

    // Stale generation (no live waiting limit): refuses without writing pin or sending continuation.
    assert_eq!(e.rpc.switch_account_for_limit(worker, &lim).await, None);
    assert!(e.accounts.limit_switch(worker).is_none());
    assert!(sent(&e.core, worker).is_empty());

    // Arm the live limit, then mark a turn active: refuses without side effects.
    arm_limit(&e, worker, &lim);
    e.core.sessions.set_status_for_test(worker, SessionStatus::Working);
    assert_eq!(e.rpc.switch_account_for_limit(worker, &lim).await, None);
    assert!(e.accounts.limit_switch(worker).is_none());
    assert!(sent(&e.core, worker).is_empty());

    // Idle again, but Orchestrators turned off: refuses without side effects.
    e.core.sessions.set_status_for_test(worker, SessionStatus::Idle);
    e.core.set_orchestrators(false).await;
    assert_eq!(e.rpc.switch_account_for_limit(worker, &lim).await, None);
    assert!(e.accounts.limit_switch(worker).is_none());
    assert!(sent(&e.core, worker).is_empty());
}

#[tokio::test]
async fn unknown_reset_requires_recovery_signal_and_switches_back_once_fresh_probe_recovers() {
    let e = engine().await;
    let (_, worker) = crew(&e, ON).await;

    // Original account with no usage windows and no reset timestamp: no recovery signal, refuses fallback.
    usage(&e.accounts, HarnessId::ClaudeCode, "acct-a", vec![], 0);
    let unknown = SessionLimit { until: None, ..limit(&e, Duration::hours(1)) };
    arm_limit(&e, worker, &unknown);
    assert_eq!(e.rpc.switch_account_for_limit(worker, &unknown).await, None);
    assert!(e.accounts.limit_switch(worker).is_none());

    // Original account has usage windows (currently exhausted, resets_at unknown): switch succeeds.
    usage(
        &e.accounts,
        HarnessId::ClaudeCode,
        "acct-a",
        vec![zeron_proto::AgentUsageWindow {
            label: "5h".into(),
            used_fraction: 1.0,
            resets_at: None,
        }],
        0,
    );
    let switched = e.rpc.switch_account_for_limit(worker, &unknown).await.expect("switched with probe recovery");
    assert_eq!(switched.account_label, "b@example.com");

    // Still exhausted with unknown reset: stays on B.
    e.core.sessions.set_status_for_test(worker, SessionStatus::Idle);
    assert!(!e.rpc.switch_back_after_reset(worker, &unknown).await);
    assert_eq!(token(&e.accounts, worker).await.as_deref(), Some("at-b"));

    // Fresh probe confirms original account recovered: switches back cleanly even with until == None.
    usage(&e.accounts, HarnessId::ClaudeCode, "acct-a", vec![window(0.1, 3_600_000)], 0);
    assert!(e.rpc.switch_back_after_reset(worker, &unknown).await);
    assert_eq!(token(&e.accounts, worker).await, None);
    assert!(e.accounts.limit_switch(worker).is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn same_harness_then_cross_harness_fallback_restores_original_harness_and_pin() {
    let e = engine().await;
    let codex_descriptor: crate::HarnessDescriptor = serde_json::from_value(json!({
        "id": "codex",
        "name": "Codex",
        "supportsSteering": true,
        "steeringMode": "turn-boundary",
        "reasoningLevels": [],
        "installed": true
    }))
    .unwrap();
    e.core.registry.register_lazy(
        codex_descriptor,
        Box::new(|| true),
        Box::new(|| Ok(std::sync::Arc::new(zeron_harness::CodexHarness::new()))),
    );
    let both = LimitPolicy { switch_account: true, switch_harness: true };
    let (_, worker) = crew(&e, both).await;
    let original_cfg = e.core.workspace.chat_config(worker).expect("initial Claude config");
    assert_eq!(original_cfg.harness, HarnessId::ClaudeCode);

    // Prepare a Codex account with fresh headroom for the second (cross-harness) fallback.
    live_codex(&e._temp.path().join("accounts"), "ws-live", "live@example.com");
    let codex_slot_id = codex_slot(&e.accounts, "ws-x", "codex@example.com", "codex-token");
    usage(&e.accounts, HarnessId::Codex, "ws-x", vec![window(0.1, 3_600_000)], 0);

    // Hop 1: same-harness switch (Claude A -> Claude B). `from_config` starts as None.
    let lim1 = limit(&e, Duration::hours(1));
    arm_limit(&e, worker, &lim1);
    let hop1 = e.rpc.switch_account_for_limit(worker, &lim1).await.expect("same-harness hop 1");
    assert_eq!(hop1.account_slot, e.b);
    assert_eq!(hop1.harness, None);
    assert_eq!(e.accounts.limit_switch(worker).unwrap().from_config, None);

    // Exhaust every remaining Claude account (B and D) so the next fallback must cross harnesses to Codex.
    usage(&e.accounts, HarnessId::ClaudeCode, "acct-b", vec![window(1.0, 3_600_000)], 0);
    usage(&e.accounts, HarnessId::ClaudeCode, "acct-d", vec![window(1.0, 3_600_000)], 0);

    // Hop 2: cross-harness switch (Claude B -> Codex). Must save original Claude config in `from_config`.
    let lim2 = SessionLimit {
        account_slot: Some(e.b.clone()),
        account_label: Some("b@example.com".into()),
        since: Utc::now() + Duration::seconds(1),
        ..lim1.clone()
    };
    e.core.sessions.update_limited(worker, |l| *l = Some(lim2.clone()), None);
    // Clear the queued continuation message from hop 1 so hop 2 passes `has_pending_prompt`.
    let handle = e.core.doc_host.open(worker).unwrap();
    for cmd in handle.doc().read_commands().unwrap() {
        e.core.doc_host.mark_command_processed_for_test(&cmd.id);
    }
    let hop2 = e.rpc.switch_account_for_limit(worker, &lim2).await.expect("cross-harness hop 2");
    assert_eq!(hop2.account_slot, codex_slot_id);
    assert_eq!(hop2.harness.as_deref(), Some("codex"));
    assert_eq!(e.core.workspace.chat_config(worker).unwrap().harness, HarnessId::Codex);
    let saved = e.accounts.limit_switch(worker).unwrap();
    assert_eq!(saved.from_harness, HarnessId::ClaudeCode);
    assert_eq!(saved.from_config.as_ref(), Some(&original_cfg));

    // Reset recovery must restore BOTH the original ClaudeCode config AND original pin.
    let reset = SessionLimit { until: Some(Utc::now() - Duration::minutes(1)), ..lim2 };
    e.core.sessions.set_status_for_test(worker, SessionStatus::Idle);
    assert!(e.rpc.switch_back_after_reset(worker, &reset).await);
    assert_eq!(e.core.workspace.chat_config(worker).as_ref(), Some(&original_cfg));
    assert_eq!(token(&e.accounts, worker).await, None);
    assert_eq!(e.accounts.pinned_account(HarnessId::Codex, worker), None);
    assert!(e.accounts.limit_switch(worker).is_none());
}

#[tokio::test]
async fn set_chat_config_if_preserves_newer_config_edits() {
    let temp = tempfile::tempdir().unwrap();
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(temp.path()).unwrap(),
        std::sync::Arc::new(HarnessRegistry::new()),
        HarnessId::Codex,
        None,
    )
    .unwrap();
    let orig = zeron_proto::ChatConfig {
        harness: HarnessId::ClaudeCode,
        model: Some("claude-sonnet".into()),
        reasoning: None,
        unrecognized_reasoning: None,
        model_options: Default::default(),
        sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
        unrecognized_sandbox: None,
        access: Default::default(),
        plan: false,
    };
    let fallback = zeron_proto::ChatConfig {
        harness: HarnessId::Codex,
        model: Some("gpt-5".into()),
        ..orig.clone()
    };
    let user_edit = zeron_proto::ChatConfig {
        harness: HarnessId::Codex,
        model: Some("gpt-5-pro".into()),
        ..orig.clone()
    };
    core.workspace
        .create_chat("cfg-chat", None, Some(&core.device_id), Some(fallback.clone()), None)
        .unwrap();
    // Simulate a concurrent user edit syncing in before conditional restore runs.
    core.workspace.set_chat_config("cfg-chat", &user_edit).unwrap();
    assert!(
        !core.workspace.set_chat_config_if("cfg-chat", &fallback, &orig).unwrap(),
        "conditional restore must not overwrite a newer user config edit"
    );
    assert_eq!(core.workspace.chat_config("cfg-chat").as_ref(), Some(&user_edit));
    // Matching expected config succeeds atomically.
    assert!(core.workspace.set_chat_config_if("cfg-chat", &user_edit, &orig).unwrap());
    assert_eq!(core.workspace.chat_config("cfg-chat").as_ref(), Some(&orig));
    core.shutdown().await;
}
