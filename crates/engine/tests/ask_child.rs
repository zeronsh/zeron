//! Exercise the goal verifier through sessions, without an IPC server or a
//! live model. The scripted harness sees the actual dispatched request.

mod support;

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use support::*;
use tokio_util::sync::CancellationToken;
use zeron_engine::ask::{AskBackend, AskError, AskSpec};
use zeron_engine::goal::verdict_schema;
use zeron_harness::{Harness, HarnessError, RunControls};
use zeron_proto::{
    AccessMode, AgentEvent, DoneStatus, GoalStatus, HarnessId, Model, ReasoningLevel, RunRequest,
    SandboxLevel, SteeringMode, UserInputQuestion,
};

const PASS: &str = r#"{"passed":true,"reason":"checked the file"}"#;
const FAIL: &str = r#"{"passed":false,"reason":"missing test","nextAction":"Add a test"}"#;

struct Rig {
    env: Env,
    ask: Arc<dyn AskBackend>,
    _dir: tempfile::TempDir,
}

fn rig(handler: Handler) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let env = assemble(&dir.path().join("data"), Default::default(), handler);
    env.chat("parent", SandboxLevel::WorkspaceWrite);
    let ask = env.core.doc_host.ask_backend().unwrap();
    Rig {
        env,
        ask,
        _dir: dir,
    }
}

fn spec() -> AskSpec {
    AskSpec::new("Verifier", "Check the reported changes.", verdict_schema())
        .read_only()
        .with_timeout(Duration::from_secs(10))
}

fn archived(rig: &Rig, id: &str) -> zeron_proto::Chat {
    let core = &rig.env.core;
    let row = core.workspace.chat(id).unwrap().unwrap();
    assert_eq!(row.parent_chat_id.as_deref(), Some("parent"));
    assert!(!row.is_top_level());
    assert!(row.archived);
    assert!(core.doc_host.open(id).unwrap().doc().ask_child().is_some());
    assert!(!core.sessions.has_run(id));
    assert!(!core.sessions.turn_in_flight(id));
    row
}

#[tokio::test]
async fn verifies_in_a_hidden_plan_chat_using_the_parents_model_and_workspace() {
    let rig = rig(Arc::new(|_, _, out, _| {
        out.send(AgentEvent::TextDelta {
            text: "Inspecting files".into(),
        })
        .unwrap();
        out.send(AgentEvent::AssistantMessageCompleted {
            assistant_message_id: "progress".into(),
        })
        .unwrap();
        out.send(AgentEvent::ReasoningDelta { text: PASS.into() })
            .unwrap();
        out.send(AgentEvent::TextDelta {
            text: FAIL[..15].into(),
        })
        .unwrap();
        text_turn(&out, &FAIL[15..], Some((30, 7)));
    }));
    // Normal chats would get a Zeron server on an engine with an IPC port.
    rig.env.core.sessions.set_ipc_port(1);
    let workspace = &rig.env.core.workspace;
    let mut config = workspace.chat_config("parent").unwrap();
    config.model = Some("parent-model".into());
    config.reasoning = Some(ReasoningLevel::Medium);
    config.model_options.insert("tier".into(), json!("fast"));
    workspace.set_chat_config("parent", &config).unwrap();

    let done = rig
        .ask
        .ask("parent", spec(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(done.result["passed"], false);
    assert_eq!(done.result["nextAction"], "Add a test");
    assert_eq!(done.usage.total_tokens(), 37);
    assert_eq!(done.usage.turns, 1);
    assert_eq!(done.repairs, 0);
    let row = archived(&rig, &done.child_chat_id);
    assert_eq!(row.title.as_deref(), Some("Verifier"));
    assert_eq!(row.space_id.as_deref(), Some("space-main"));
    assert_eq!(row.config.as_ref().unwrap().access, AccessMode::Supervised);
    assert!(row.config.as_ref().unwrap().plan);
    let runs = rig.env.runs.lock().unwrap();
    let req = &runs[0];
    assert_eq!(req.harness, Some(HarnessId::Mock));
    assert_eq!(req.model, config.model);
    assert_eq!(req.reasoning, config.reasoning);
    assert_eq!(req.model_options, config.model_options);
    assert_eq!(req.cwd, "/tmp");
    assert!(req.plan);
    assert_eq!(req.access, AccessMode::Supervised);
    assert_eq!(req.sandbox, SandboxLevel::ReadOnly);
    assert!(!req.auto_approve);
    assert!(req.resume.is_none());
    assert!(req.mcp.is_none() && req.extra_mcp.is_empty());
    assert!(req.zeron_mcp_only && req.disable_native_subagents && !req.code_mode);
    assert!(req.prompt.contains("Check the reported changes."));
    assert!(req.prompt.contains("JSON"));
    assert!(!req.prompt.contains("submit_result"));
    assert_eq!(workspace.chat_config("parent"), Some(config));
}

#[tokio::test]
async fn repairs_in_the_same_child_and_counts_all_attempts_including_done_only_results() {
    let rig = rig(Arc::new(|index, _, out, _| match index {
        0 => text_turn(&out, "not JSON", Some((1, 2))),
        1 => text_turn(&out, r#"{"passed":"yes","reason":"x"}"#, Some((2, 3))),
        2 => text_turn(
            &out,
            r#"{"passed":false,"passed":true,"reason":"x"}"#,
            Some((3, 4)),
        ),
        _ => {
            out.send(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: Some(PASS.into()),
                error: None,
                session_id: None,
            })
            .unwrap();
        }
    }));
    let done = rig
        .ask
        .ask("parent", spec(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(done.repairs, 3);
    assert_eq!(done.usage.turns, 4);
    assert_eq!(done.usage.input_tokens, 6);
    assert_eq!(done.usage.output_tokens, 9);
    assert_eq!(done.result["passed"], true);
    assert!(rig.env.prompts()[1].contains("Check the reported changes."));
    assert!(rig.env.prompts()[2].contains("passed must be a boolean"));
    archived(&rig, &done.child_chat_id);
    assert_eq!(rig.env.user_text(&done.child_chat_id).len(), 4);
    assert_eq!(rig.env.core.workspace.read_chats().unwrap().len(), 2);
}

// Exercise the other session lifecycle too. A steerable adapter receives
// another prompt on the same stream and normally parks after a completed turn.
struct Persistent(Arc<dyn Harness>, &'static [AccessMode], HarnessId);

#[async_trait::async_trait]
impl Harness for Persistent {
    fn id(&self) -> HarnessId {
        self.2
    }
    fn display_name(&self) -> &str {
        self.0.display_name()
    }
    fn access_modes(&self) -> &[AccessMode] {
        self.1
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        self.0.reasoning_levels()
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        self.0.models().await
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<futures::stream::BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError>
    {
        self.0.run(request, controls).await
    }
}

#[tokio::test]
async fn an_explicit_verifier_uses_its_own_defaults_and_keeps_the_worker() {
    let rig = rig(Arc::new(|_, request, out, _| {
        let reply = if request.plan {
            PASS
        } else {
            "Ran the checks."
        };
        text_turn(&out, reply, Some((10, 1)));
    }));
    let registry = &rig.env.core.registry;
    let harness = registry.resolve(HarnessId::Mock).unwrap();
    registry.register(Arc::new(Persistent(
        harness,
        &AccessMode::ALL,
        HarnessId::Codex,
    )));
    let workspace = &rig.env.core.workspace;
    let mut config = workspace.chat_config("parent").unwrap();
    config.model = Some("worker-model".into());
    config.reasoning = Some(ReasoningLevel::Medium);
    config.model_options.insert("tier".into(), json!("fast"));
    workspace.set_chat_config("parent", &config).unwrap();
    rig.env.goal_command(
        "parent",
        zeron_proto::GoalCommand::Set {
            objective: "Check the build".into(),
            limits: Default::default(),
            replace: false,
            verifier: Some(zeron_proto::GoalVerifier::Codex),
        },
    );
    wait_for(
        || {
            rig.env
                .goal("parent")
                .is_some_and(|g| g.status == GoalStatus::Complete)
        },
        "goal with separate verifier",
    )
    .await;
    let runs = rig.env.runs.lock().unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].harness, Some(HarnessId::Mock));
    assert_eq!(runs[1].harness, Some(HarnessId::Codex));
    assert!(runs[1].plan && runs[1].model.is_none() && runs[1].reasoning.is_none());
    assert!(runs[1].model_options.is_empty());
    assert_eq!(runs[1].access, AccessMode::Supervised);
    assert_eq!(workspace.chat_config("parent"), Some(config));
}

#[tokio::test]
async fn verifier_never_falls_back_to_auto_or_full_access() {
    for modes in [
        &[AccessMode::FullAccess][..],
        &[AccessMode::Auto, AccessMode::FullAccess][..],
    ] {
        let rig = rig(Arc::new(|_, _, out, _| text_turn(&out, PASS, None)));
        let registry = &rig.env.core.registry;
        let harness = registry.resolve(HarnessId::Mock).unwrap();
        registry.register(Arc::new(Persistent(harness, modes, HarnessId::Mock)));
        let failure = rig
            .ask
            .ask("parent", spec(), CancellationToken::new())
            .await
            .unwrap_err();
        assert!(failure.error.to_string().contains("Supervised access"));
        assert!(rig.env.prompts().is_empty());
        assert_eq!(failure.usage.turns, 0);
    }
}

#[tokio::test]
async fn a_persistent_harness_repairs_in_place_and_is_released_after_success() {
    let rig = rig(Arc::new(|_, _, out, mut controls| {
        tokio::spawn(async move {
            text_turn(&out, "incomplete", Some((10, 1)));
            let Some(repair) = controls.steering.recv().await else {
                return;
            };
            assert!(repair.prompt.contains("Correct your previous verdict"));
            out.send(AgentEvent::Steered {
                assistant_message_id: None,
                next_assistant_message_id: None,
            })
            .unwrap();
            text_turn(&out, PASS, Some((20, 2)));
            controls.interrupt.cancelled().await;
            interrupted(&out);
        });
    }));
    let registry = &rig.env.core.registry;
    let harness = registry.resolve(HarnessId::Mock).unwrap();
    registry.register(Arc::new(Persistent(
        harness,
        &AccessMode::ALL,
        HarnessId::Mock,
    )));
    let done = rig
        .ask
        .ask("parent", spec(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(done.result["passed"], true);
    assert_eq!(done.repairs, 1);
    assert_eq!(done.usage.total_tokens(), 33);
    assert_eq!(rig.env.prompts().len(), 1, "single runtime");
    assert_eq!(rig.env.user_text(&done.child_chat_id).len(), 2);
    archived(&rig, &done.child_chat_id);
}

#[tokio::test]
async fn no_result_does_not_reuse_a_prior_message_or_a_reasoning_block() {
    let rig = rig(Arc::new(|_, _, out, _| {
        out.send(AgentEvent::ReasoningDelta { text: PASS.into() })
            .unwrap();
        text_turn(&out, "", Some((1, 0)));
    }));
    let failure = rig
        .ask
        .ask("parent", spec(), CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(failure.error, AskError::NoResult);
    assert_eq!(failure.usage.turns, 2);
    assert_eq!(failure.usage.total_tokens(), 2);
    archived(&rig, failure.child_chat_id.as_ref().unwrap());
}

#[tokio::test]
async fn asking_from_a_side_chat_stays_one_level_deep_and_read_only() {
    let rig = rig(Arc::new(|_, _, out, _| text_turn(&out, PASS, None)));
    let ws = &rig.env.core.workspace;
    let mut config = ws.chat_config("parent").unwrap();
    config.sandbox = SandboxLevel::ReadOnly;
    config.access = AccessMode::Supervised;
    ws.create_chat_with_parent(
        "side",
        Some("space-main"),
        None,
        Some(config),
        None,
        Some("parent".into()),
    )
    .unwrap();
    let done = rig
        .ask
        .ask("side", spec(), CancellationToken::new())
        .await
        .unwrap();
    let config = archived(&rig, &done.child_chat_id).config.unwrap();
    assert_eq!(config.sandbox, SandboxLevel::ReadOnly);
    assert_eq!(config.access, AccessMode::Supervised);
}

#[tokio::test]
async fn the_controller_can_verify_a_round_without_any_mcp_server() {
    let rig = rig(Arc::new(|_, request, out, _| {
        if request.plan {
            text_turn(&out, PASS, Some((40, 6)));
        } else {
            text_turn(&out, "Checked <worker> report", Some((8, 9)));
        }
    }));
    rig.env.set_goal("parent", "Check the file");
    wait_for(
        || {
            rig.env
                .goal("parent")
                .is_some_and(|goal| goal.status == GoalStatus::Complete)
        },
        "the real child verifier to complete the goal",
    )
    .await;
    let goal = rig.env.goal("parent").unwrap();
    assert_eq!(goal.iteration, 1);
    assert_eq!(goal.verifier_tokens_used, 46);
    assert_eq!(goal.tokens_used, 17);
    let verdict = goal.last_verdict().unwrap();
    assert_eq!(verdict.reason, "checked the file");
    archived(&rig, verdict.verifier_chat_id.as_ref().unwrap());
    let prompts = rig.env.prompts();
    assert_eq!(prompts.len(), 2);
    assert!(prompts[1].contains("Checked &lt;worker&gt; report"));
}

#[tokio::test]
async fn never_searches_prose_for_a_pass_and_hard_caps_repairs_at_three() {
    let rig = rig(Arc::new(|_, _, out, _| {
        text_turn(&out, &format!("Example: {PASS}"), Some((11, 5)));
    }));
    let mut spec = spec();
    spec.max_repairs = u32::MAX;
    let failure = rig
        .ask
        .ask("parent", spec, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(
        matches!(failure.error, AskError::InvalidResult(_)),
        "{failure:?}"
    );
    assert_eq!(failure.usage.turns, 4);
    assert_eq!(failure.usage.total_tokens(), 64);
    assert_eq!(rig.env.prompts().len(), 4);
    archived(&rig, failure.child_chat_id.as_ref().unwrap());
}

#[tokio::test]
async fn an_interrupted_turn_cannot_pass_even_if_it_printed_a_verdict() {
    let rig = rig(Arc::new(|_, _, out, _| {
        out.send(AgentEvent::TextDelta { text: PASS.into() })
            .unwrap();
        out.send(AgentEvent::Usage {
            input_tokens: 11,
            output_tokens: 2,
        })
        .unwrap();
        interrupted(&out);
    }));
    let failure = rig
        .ask
        .ask("parent", spec(), CancellationToken::new())
        .await
        .unwrap_err();
    assert!(
        matches!(failure.error, AskError::TurnFailed(_)),
        "{failure:?}"
    );
    assert_eq!(failure.usage.total_tokens(), 13);
    assert_eq!(failure.usage.turns, 1);
    archived(&rig, failure.child_chat_id.as_ref().unwrap());
}

#[tokio::test]
async fn a_harness_error_wins_over_a_valid_looking_result() {
    let rig = rig(Arc::new(|_, _, out, _| {
        out.send(AgentEvent::Done {
            status: DoneStatus::Errored,
            result: Some(PASS.into()),
            error: Some("provider unavailable".into()),
            session_id: None,
        })
        .unwrap();
    }));
    let failure = rig
        .ask
        .ask("parent", spec(), CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(
        failure.error,
        AskError::TurnFailed("provider unavailable".into())
    );
    assert_eq!(failure.usage.turns, 1);
    archived(&rig, failure.child_chat_id.as_ref().unwrap());
}

#[tokio::test]
async fn unsupported_schema_never_launches_a_child() {
    let rig = hanging();
    let mut spec = spec();
    spec.result_schema = json!({"type":"object"});
    let failure = rig
        .ask
        .ask("parent", spec, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(failure.error, AskError::Setup(_)));
    assert!(failure.child_chat_id.is_none());
    assert!(rig.env.prompts().is_empty());
    assert_eq!(rig.env.core.workspace.read_chats().unwrap().len(), 1);
}

#[tokio::test]
async fn a_question_fails_immediately_without_answering_or_retrying() {
    let rig = rig(Arc::new(|_, _, out, controls| {
        tokio::spawn(async move {
            let answers = (controls.request_input)(vec![UserInputQuestion {
                id: "approval".into(),
                header: "Approve operation".into(),
                question: "Run a command?".into(),
                options: vec!["Yes".into(), "No".into()],
                multi_select: false,
                prefill: None,
                multiline: false,
                note: None,
            }])
            .await
            .unwrap_or_default();
            assert!(answers.is_empty());
            interrupted(&out);
        });
    }));
    let failure = rig
        .ask
        .ask("parent", spec(), CancellationToken::new())
        .await
        .unwrap_err();
    assert!(
        matches!(failure.error, AskError::NeedsInput(_)),
        "{failure:?}"
    );
    assert_eq!(failure.usage.turns, 1);
    archived(&rig, failure.child_chat_id.as_ref().unwrap());
}

fn hanging() -> Rig {
    rig(Arc::new(|_, _, out, controls| {
        tokio::spawn(async move {
            out.send(AgentEvent::Usage {
                input_tokens: 21,
                output_tokens: 1,
            })
            .unwrap();
            controls.interrupt.cancelled().await;
            interrupted(&out);
        });
    }))
}

#[tokio::test]
async fn timeout_interrupts_the_child_and_preserves_its_cost() {
    let rig = hanging();
    let timeout = Duration::from_secs(1);
    let failure = rig
        .ask
        .ask(
            "parent",
            spec().with_timeout(timeout),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(failure.error, AskError::Timeout(timeout));
    assert_eq!(failure.usage.total_tokens(), 22);
    archived(&rig, failure.child_chat_id.as_ref().unwrap());
}

#[tokio::test]
async fn cancellation_before_and_during_dispatch_leaves_no_running_child() {
    let rig = hanging();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let before = rig.ask.ask("parent", spec(), cancel).await.unwrap_err();
    assert_eq!(before.error, AskError::Cancelled);
    assert!(before.child_chat_id.is_none());
    assert_eq!(rig.env.core.workspace.read_chats().unwrap().len(), 1);

    let cancel = CancellationToken::new();
    let (result, ()) = tokio::join!(rig.ask.ask("parent", spec(), cancel.clone()), async {
        wait_for(|| !rig.env.prompts().is_empty(), "verifier to start").await;
        cancel.cancel();
    });
    let failure = result.unwrap_err();
    assert_eq!(failure.error, AskError::Cancelled);
    archived(&rig, failure.child_chat_id.as_ref().unwrap());
}

#[tokio::test]
async fn dropping_the_controller_worker_also_releases_the_child() {
    let rig = hanging();
    let backend = rig.ask.clone();
    let worker = tokio::spawn(async move {
        backend
            .ask("parent", spec(), CancellationToken::new())
            .await
    });
    wait_for(|| !rig.env.prompts().is_empty(), "verifier to start").await;
    let child = rig
        .env
        .core
        .workspace
        .read_chats()
        .unwrap()
        .into_iter()
        .find(|row| row.parent_chat_id.is_some())
        .unwrap();
    assert!(child.archived);
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    wait_for(
        || {
            !rig.env.core.sessions.has_run(&child.id)
                && !rig.env.core.sessions.turn_in_flight(&child.id)
        },
        "dropped verifier to stop",
    )
    .await;
    archived(&rig, &child.id);
}
