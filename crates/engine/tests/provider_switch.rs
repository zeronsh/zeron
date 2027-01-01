use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use zeron_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use zeron_engine::{EngineCore, HarnessRegistry};
use zeron_harness::{Harness, HarnessError, RunControls};
use zeron_proto::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode,
};
use zeron_rpc::methods;

type Seen = Arc<Mutex<Vec<(HarnessId, RunRequest)>>>;

struct Fake {
    id: HarnessId,
    name: &'static str,
    seen: Seen,
    gate: Option<Arc<Notify>>,
    failures: Arc<std::sync::atomic::AtomicUsize>,
    steerable: bool,
    takes_context: Option<Keeps>,
}

/// How an agent holds context added to its session without a turn.
#[derive(Clone, Copy, PartialEq)]
enum Keeps {
    OnDisk,
    InMemory,
}

const LIVE: &str = "live";

#[async_trait]
impl Harness for Fake {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn display_name(&self) -> &str {
        self.name
    }
    fn supports_steering(&self) -> bool {
        self.steerable
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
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
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let mut request = request;
        if let Some(keeps) = self.takes_context
            && let Some(context) = controls.turn.take_prior_context()
        {
            request.env.insert("CONTEXT".into(), context);
            match keeps {
                Keeps::OnDisk => controls.turn.note_context_saved(),
                Keeps::InMemory => controls.turn.note_context_added(),
            }
        }
        self.seen.lock().unwrap().push((self.id, request.clone()));
        let fail = self
            .failures
            .fetch_update(
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
                |n| n.checked_sub(1),
            )
            .is_ok();
        if fail {
            return Ok(futures::stream::iter(vec![Ok(AgentEvent::Done {
                status: DoneStatus::Errored,
                result: None,
                error: Some("not signed in".into()),
                session_id: None,
            })])
            .boxed());
        }
        let session = format!("{}-session", self.name.to_lowercase());
        let gate = self.gate.clone();
        let name = self.name;
        let id = self.id;
        let steers = self.steerable.then(|| {
            let seen = self.seen.clone();
            let session = session.clone();
            futures::stream::unfold(controls.steering, move |mut steering| {
                let (seen, session, mut request) = (seen.clone(), session.clone(), request.clone());
                async move {
                    let steer = steering.recv().await?;
                    request.env.clear();
                    request.prompt = steer.prompt;
                    request.resume = Some(LIVE.into());
                    seen.lock().unwrap().push((id, request));
                    let events = vec![
                        Ok(AgentEvent::Steered {
                            assistant_message_id: None,
                            next_assistant_message_id: Some(uuid::Uuid::new_v4().to_string()),
                        }),
                        Ok(AgentEvent::TextDelta {
                            text: format!("{name} live answer"),
                        }),
                        Ok(AgentEvent::Done {
                            status: DoneStatus::Completed,
                            result: None,
                            error: None,
                            session_id: Some(session),
                        }),
                    ];
                    Some((futures::stream::iter(events), steering))
                }
            })
            .flatten()
        });
        let first = futures::stream::once(async move {
            if let Some(gate) = gate {
                gate.notified().await;
            }
            vec![
                Ok(AgentEvent::SessionStarted {
                    harness: id,
                    model: "m".into(),
                    tools: vec![],
                    cwd: "/tmp".into(),
                    session_id: session.clone(),
                    assistant_message_id: format!("{name}-a"),
                }),
                Ok(AgentEvent::TextDelta {
                    text: format!("{name} answer"),
                }),
                Ok(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: Some(session),
                }),
            ]
        })
        .flat_map(futures::stream::iter);
        Ok(match steers {
            Some(steers) => first.chain(steers).boxed(),
            None => first.boxed(),
        })
    }
}

const CLAUDE: HarnessId = HarnessId::ClaudeCode;
const CODEX: HarnessId = HarnessId::Codex;

struct Rig {
    core: EngineCore,
    seen: Seen,
    gate: Arc<Notify>,
    _dir: tempfile::TempDir,
}

fn rig(gated: Option<HarnessId>) -> Rig {
    rig_with(gated, 0)
}

fn rig_with(gated: Option<HarnessId>, codex_failures: usize) -> Rig {
    rig_in(tempfile::tempdir().unwrap(), gated, codex_failures, false, None)
}

fn steerable_rig() -> Rig {
    rig_in(tempfile::tempdir().unwrap(), None, 0, true, None)
}

fn context_rig(keeps: Keeps) -> Rig {
    rig_in(tempfile::tempdir().unwrap(), None, 0, true, Some(keeps))
}

fn rig_in(
    dir: tempfile::TempDir,
    gated: Option<HarnessId>,
    codex_failures: usize,
    steerable: bool,
    takes_context: Option<Keeps>,
) -> Rig {
    let seen: Seen = Arc::default();
    let gate = Arc::new(Notify::new());
    let registry = HarnessRegistry::new();
    for (id, name) in [(CLAUDE, "Claude"), (CODEX, "Codex")] {
        registry.register(Arc::new(Fake {
            id,
            name,
            seen: seen.clone(),
            gate: (gated == Some(id)).then(|| gate.clone()),
            failures: Arc::new(std::sync::atomic::AtomicUsize::new(
                if id == CODEX { codex_failures } else { 0 },
            )),
            steerable,
            takes_context,
        }));
    }
    let core = EngineCore::assemble(dir.path(), Arc::new(registry), CLAUDE, None).unwrap();
    if core.workspace.chat("main").unwrap().is_none() {
        core.workspace
            .create_chat(
                "main",
                None,
                Some(&core.device_id),
                None,
                Some("/tmp".into()),
            )
            .unwrap();
    }
    Rig {
        core,
        seen,
        gate,
        _dir: dir,
    }
}

fn run_request(harness: HarnessId, prompt: &str) -> RunRequest {
    RunRequest {
        mcp: None,
        prompt: prompt.into(),
        harness: Some(harness),
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: "/tmp".into(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        access: Default::default(),
        plan: false,
        code_mode: false,
        zeron_mcp_only: false,
        resume: None,
        attachments: vec![],
        worktree: None,
        env: Default::default(),
        extra_mcp: Vec::new(),
        system_instructions: None,
        disable_native_subagents: false,
    }
}

impl Rig {
    async fn restart(self) -> Rig {
        self.core.shutdown().await;
        let Rig { core, _dir, .. } = self;
        drop(core);
        rig_in(_dir, None, 0, false, None)
    }

    async fn wait_idle(&self, count: usize) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while self.seen.lock().unwrap().len() < count
                || self.core.sessions.session_status("main").is_some_and(|s| {
                    matches!(
                        s.status,
                        SessionStatus::Working | SessionStatus::AwaitingInput
                    )
                })
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("turn settles");
    }

    async fn turn(&self, harness: HarnessId, prompt: &str, message_id: &str) -> RunRequest {
        let before = self.seen.lock().unwrap().len();
        self.core
            .sessions
            .dispatch(
                "main",
                harness,
                run_request(harness, prompt),
                Some(message_id.into()),
            )
            .await
            .unwrap();
        self.wait_idle(before + 1).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        self.seen.lock().unwrap()[before].1.clone()
    }

    async fn sent_turn(&self, harness: HarnessId, prompt: &str, message_id: &str) -> RunRequest {
        self.core
            .doc_host
            .open("main")
            .unwrap()
            .doc()
            .push_message(&SessionMessageEntry {
                id: message_id.into(),
                role: MessageRole::User,
                parts: vec![MessagePart::Text {
                    id: format!("{message_id}-t"),
                    text: prompt.into(),
                }],
                created_at: 0,
                device_id: "phone".into(),
                status: Some(MessageStatus::Complete),
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
        self.turn(harness, prompt, message_id).await
    }

    fn row(&self) -> zeron_proto::Chat {
        self.core.workspace.chat("main").unwrap().unwrap()
    }

    fn entries(&self) -> Vec<SessionMessageEntry> {
        self.core
            .doc_host
            .open("main")
            .unwrap()
            .doc()
            .read_entries()
            .unwrap()
    }

    fn seams(&self) -> Vec<(String, String)> {
        self.entries()
            .iter()
            .flat_map(|entry| entry.parts.iter())
            .filter_map(|part| match part {
                MessagePart::Switch { from, to, .. } => Some((from.clone(), to.clone())),
                _ => None,
            })
            .collect()
    }
}

#[tokio::test]
async fn switching_provider_drops_the_foreign_resume_id_and_replays_the_history_once() {
    let rig = rig(None);

    let first = rig.turn(CLAUDE, "Remember PINEAPPLE", "u1").await;
    assert_eq!(first.resume, None);
    assert_eq!(
        first.prompt, "Remember PINEAPPLE",
        "a plain chat is never wrapped"
    );
    assert_eq!(
        rig.row().harness_session_id.as_deref(),
        Some("claude-session")
    );
    assert_eq!(
        rig.row().harness_session_harness.as_deref(),
        Some("claude-code")
    );

    let again = rig.turn(CLAUDE, "and MANGO", "u2").await;
    assert_eq!(again.resume.as_deref(), Some("claude-session"));
    assert_eq!(again.prompt, "and MANGO");
    assert!(rig.seams().is_empty());

    let switched = rig.turn(CODEX, "What fruit did I mention?", "u3").await;
    assert_eq!(
        switched.resume, None,
        "a foreign session id is never resumed"
    );
    for needle in [
        "PINEAPPLE",
        "MANGO",
        "Claude answer",
        "taking over",
        "What fruit did I mention?",
    ] {
        assert!(
            switched.prompt.contains(needle),
            "history prompt is missing {needle:?}: {}",
            switched.prompt
        );
    }
    assert_eq!(
        rig.seams(),
        vec![("Claude".to_string(), "Codex".to_string())]
    );
    let ids: Vec<_> = rig
        .entries()
        .iter()
        .flat_map(|entry| entry.parts.iter())
        .filter_map(|part| match part {
            MessagePart::Switch {
                from_harness,
                to_harness,
                ..
            } => Some((from_harness.clone(), to_harness.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        ids,
        vec![(Some("claude-code".to_string()), Some("codex".to_string()))]
    );
    assert_eq!(
        rig.row().harness_session_id.as_deref(),
        Some("codex-session")
    );
    assert_eq!(rig.row().harness_session_harness.as_deref(), Some("codex"));

    let entries = rig.entries();
    let seam = entries
        .iter()
        .position(|e| {
            e.parts
                .iter()
                .any(|p| matches!(p, MessagePart::Switch { .. }))
        })
        .unwrap();
    assert_eq!(entries[seam].role, MessageRole::System);
    assert_eq!(entries[seam + 1].id, "u3");

    let follow = rig.turn(CODEX, "thanks", "u4").await;
    assert_eq!(follow.resume.as_deref(), Some("codex-session"));
    assert_eq!(
        follow.prompt, "thanks",
        "history is replayed once, not every turn"
    );
    assert_eq!(rig.seams().len(), 1);

    let back = rig.turn(CLAUDE, "one more thing", "u5").await;
    assert_eq!(back.resume.as_deref(), Some("claude-session"));
    for needle in ["What fruit did I mention?", "Codex answer", "thanks"] {
        assert!(back.prompt.contains(needle), "missing {needle:?}: {}", back.prompt);
    }
    for seen in ["PINEAPPLE", "MANGO", "Claude answer"] {
        assert!(!back.prompt.contains(seen), "replayed {seen:?}: {}", back.prompt);
    }
    assert!(back.prompt.ends_with("one more thing"), "{}", back.prompt);
    assert_eq!(rig.seams().len(), 2);
    assert_eq!(rig.seams()[1], ("Codex".to_string(), "Claude".to_string()));

    let settled = rig.turn(CLAUDE, "and done", "u6").await;
    assert_eq!(settled.resume.as_deref(), Some("claude-session"));
    assert_eq!(settled.prompt, "and done");

    let codex = rig.turn(CODEX, "your turn", "u7").await;
    assert_eq!(codex.resume.as_deref(), Some("codex-session"));
    assert!(codex.prompt.contains("one more thing"), "{}", codex.prompt);
    assert!(codex.prompt.contains("and done"), "{}", codex.prompt);
    assert!(!codex.prompt.contains("What fruit did I mention?"), "{}", codex.prompt);
    assert_eq!(rig.seams().len(), 3);
}

#[tokio::test]
async fn a_switch_back_replays_the_message_that_triggered_the_first_switch() {
    let rig = rig(None);
    rig.sent_turn(CLAUDE, "Remember PINEAPPLE", "u1").await;
    let switched = rig.sent_turn(CODEX, "Which fruit was it?", "u2").await;
    assert!(switched.prompt.contains("PINEAPPLE"), "{}", switched.prompt);

    let back = rig.sent_turn(CLAUDE, "and now?", "u3").await;
    assert_eq!(back.resume.as_deref(), Some("claude-session"));
    for needle in ["Which fruit was it?", "Codex answer"] {
        assert!(back.prompt.contains(needle), "missing {needle:?}: {}", back.prompt);
    }
    assert!(!back.prompt.contains("PINEAPPLE"), "Claude already saw it: {}", back.prompt);

    let entries = rig.entries();
    let above = |message: &str| {
        let at = entries.iter().position(|e| e.id == message).unwrap();
        entries[at - 1]
            .parts
            .iter()
            .any(|p| matches!(p, MessagePart::Switch { .. }))
    };
    assert!(above("u2") && above("u3"), "{entries:#?}");
}

#[tokio::test]
async fn switch_seam_stays_below_earlier_unanswered_user_message_from_previous_provider() {
    let rig = rig(None);
    rig.sent_turn(CLAUDE, "first question", "u1").await;

    let doc = rig.core.doc_host.open("main").unwrap();
    doc.write_user_message("u2_claude", "write a 500 word story", 10)
        .unwrap();
    rig.turn(CODEX, "hmm", "u3_codex").await;

    let entries = rig.entries();
    let u2 = entries.iter().position(|e| e.id == "u2_claude").unwrap();
    let u3 = entries.iter().position(|e| e.id == "u3_codex").unwrap();
    let seam = entries
        .iter()
        .position(|e| e.parts.iter().any(|p| matches!(p, MessagePart::Switch { .. })))
        .unwrap();
    assert!(
        u2 < seam && seam + 1 == u3,
        "seam ({seam}) must sit after u2_claude ({u2}) and directly before u3_codex ({u3}): {entries:#?}"
    );

    doc.write_user_message("u4_codex", "another interrupted prompt", 20)
        .unwrap();
    rig.sent_turn(CLAUDE, "back to claude", "u5_claude").await;

    let entries = rig.entries();
    let u4 = entries.iter().position(|e| e.id == "u4_codex").unwrap();
    let u5 = entries.iter().position(|e| e.id == "u5_claude").unwrap();
    let seam2 = entries
        .iter()
        .rposition(|e| e.parts.iter().any(|p| matches!(p, MessagePart::Switch { .. })))
        .unwrap();
    assert!(
        u4 < seam2 && seam2 + 1 == u5,
        "second seam ({seam2}) must sit after u4_codex ({u4}) and directly before u5_claude ({u5}): {entries:#?}"
    );
}

#[tokio::test]
async fn a_switch_survives_an_engine_restart_and_a_retried_dispatch_writes_one_seam() {
    let dir = tempfile::tempdir().unwrap();
    let seen: Seen = Arc::default();
    let make = |dir: &std::path::Path| {
        let registry = HarnessRegistry::new();
        for (id, name) in [(CLAUDE, "Claude"), (CODEX, "Codex")] {
            registry.register(Arc::new(Fake {
                id,
                name,
                seen: seen.clone(),
                gate: None,
                failures: Arc::default(),
                steerable: false,
                takes_context: None,
            }));
        }
        EngineCore::assemble(dir, Arc::new(registry), CLAUDE, None).unwrap()
    };

    {
        let core = make(dir.path());
        core.workspace
            .create_chat(
                "main",
                None,
                Some(&core.device_id),
                None,
                Some("/tmp".into()),
            )
            .unwrap();
        core.sessions
            .dispatch(
                "main",
                CLAUDE,
                run_request(CLAUDE, "hello"),
                Some("u1".into()),
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while core
                .sessions
                .session_status("main")
                .is_none_or(|s| s.status != SessionStatus::Idle)
                || core
                    .workspace
                    .chat("main")
                    .unwrap()
                    .unwrap()
                    .harness_session_harness
                    .is_none()
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        core.shutdown().await;
    }

    let core = make(dir.path());
    let before = seen.lock().unwrap().len();
    for id in ["u2", "u2"] {
        core.sessions
            .dispatch(
                "main",
                CODEX,
                run_request(CODEX, "continue please"),
                Some(id.into()),
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while core
                .sessions
                .session_status("main")
                .is_some_and(|s| s.status != SessionStatus::Idle)
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }
    let received = seen.lock().unwrap()[before].1.clone();
    assert_eq!(received.resume, None);
    assert!(received.prompt.contains("hello"), "{}", received.prompt);
    let seams = core
        .doc_host
        .open("main")
        .unwrap()
        .doc()
        .read_entries()
        .unwrap()
        .iter()
        .flat_map(|e| e.parts.clone())
        .filter(|p| matches!(p, MessagePart::Switch { .. }))
        .count();
    assert_eq!(seams, 1, "a retried dispatch does not stack seams");

    core.shutdown().await;
    drop(core);
    let core = make(dir.path());
    let before = seen.lock().unwrap().len();
    core.sessions
        .dispatch(
            "main",
            CLAUDE,
            run_request(CLAUDE, "back to you"),
            Some("u3".into()),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while seen.lock().unwrap().len() <= before {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let back = seen.lock().unwrap()[before].1.clone();
    assert_eq!(back.resume.as_deref(), Some("claude-session"));
    assert!(back.prompt.contains("continue please"), "{}", back.prompt);
    assert!(!back.prompt.contains("hello"), "{}", back.prompt);
}

#[tokio::test]
async fn rows_from_before_the_owner_tag_resume_and_are_tagged_from_the_journal() {
    let rig = rig(None);
    rig.turn(CLAUDE, "hello", "u1").await;
    rig.core
        .workspace
        .set_chat_harness_session("main", "claude-session", "/tmp", None);
    assert_eq!(rig.row().harness_session_harness, None);

    let same = rig.turn(CLAUDE, "still here", "u2").await;
    assert_eq!(same.resume.as_deref(), Some("claude-session"));
    assert!(rig.seams().is_empty());
}

#[tokio::test]
async fn replayed_history_is_capped_to_the_newest_messages() {
    let rig = rig(None);
    let doc = rig.core.doc_host.open("main").unwrap();
    let big = "x".repeat(7_000);
    for i in 0..40 {
        let (id, role) = if i % 2 == 0 {
            (format!("u{i}"), MessageRole::User)
        } else {
            (format!("a{i}"), MessageRole::Assistant)
        };
        doc.doc()
            .push_message(&SessionMessageEntry {
                duration_ms: None,
                id: id.clone(),
                role,
                parts: vec![MessagePart::Text {
                    id: format!("{id}-t"),
                    text: format!("msg-{i} {big}"),
                }],
                created_at: i as i64 + 1,
                device_id: "device".into(),
                status: Some(MessageStatus::Complete),
                continuation_of: None,
            })
            .unwrap();
    }
    rig.core
        .workspace
        .set_chat_harness_session("main", "claude-session", "/tmp", Some(CLAUDE));

    let received = rig.turn(CODEX, "summarize", "final").await;
    assert!(
        received.prompt.len() < 100_000,
        "prompt is {} bytes",
        received.prompt.len()
    );
    assert!(
        received.prompt.contains("msg-39"),
        "newest message survives"
    );
    assert!(
        !received.prompt.contains("msg-0 "),
        "oldest message is dropped"
    );
    assert!(received.prompt.contains("earlier messages omitted"));
}

#[tokio::test]
async fn provider_cannot_change_while_a_turn_is_running() {
    let rig = rig(Some(CLAUDE));
    rig.core
        .workspace
        .set_chat_config(
            "main",
            &ChatConfig {
                harness: CLAUDE,
                model: None,
                reasoning: None,
                unrecognized_reasoning: None,
                unrecognized_sandbox: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
                access: Default::default(),
                plan: false,
            },
        )
        .unwrap();
    rig.core
        .sessions
        .dispatch(
            "main",
            CLAUDE,
            run_request(CLAUDE, "long task"),
            Some("u1".into()),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !rig.core.sessions.turn_in_flight("main") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();

    let client = zeron_rpc::memory_client(rig.core.rpc_service());
    let to = |harness: HarnessId| {
        serde_json::json!({
            "op": "setChatConfig",
            "chatId": "main",
            "config": ChatConfig {
                harness,
                model: None,
                reasoning: None,
                unrecognized_reasoning: None,
                unrecognized_sandbox: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
                access: Default::default(),
                plan: false,
            },
        })
    };
    let refused = client.call(methods::MUTATE, to(CODEX)).await;
    let error = refused
        .expect_err("switching mid-turn is refused")
        .to_string();
    assert!(error.contains("finish"), "{error}");
    assert_eq!(rig.row().config.unwrap().harness, CLAUDE);

    client.call(methods::MUTATE, to(CLAUDE)).await.unwrap();

    rig.gate.notify_one();
    rig.wait_idle(1).await;
    client.call(methods::MUTATE, to(CODEX)).await.unwrap();
    assert_eq!(rig.row().config.unwrap().harness, CODEX);
}

#[tokio::test]
async fn returning_after_a_failed_switch_resumes_the_owner_without_replaying_its_own_turns() {
    let rig = rig_with(None, 1);
    rig.turn(CLAUDE, "Remember PINEAPPLE", "u1").await;
    rig.turn(CODEX, "What fruit?", "u2").await;
    let back = rig.turn(CLAUDE, "Which fruit was it?", "u3").await;
    assert_eq!(back.resume.as_deref(), Some("claude-session"));
    assert!(
        !back.prompt.contains("PINEAPPLE"),
        "Claude's own session already holds its turn: {}",
        back.prompt
    );
    assert!(back.prompt.contains("What fruit?"), "{}", back.prompt);
    assert!(back.prompt.ends_with("Which fruit was it?"), "{}", back.prompt);
}

#[tokio::test]
async fn every_switch_writes_its_own_seam() {
    let rig = rig_with(None, 1);
    rig.turn(CLAUDE, "Remember PINEAPPLE", "u1").await;
    rig.turn(CODEX, "What fruit?", "u2").await;
    rig.turn(CLAUDE, "Which fruit was it?", "u3").await;
    let again = rig.turn(CODEX, "And now?", "u4").await;
    assert_eq!(again.resume, None, "Codex never started a session");
    assert!(again.prompt.contains("PINEAPPLE"), "{}", again.prompt);
    let (claude, codex) = ("Claude".to_string(), "Codex".to_string());
    assert_eq!(
        rig.seams(),
        vec![
            (claude.clone(), codex.clone()),
            (codex.clone(), claude.clone()),
            (claude, codex),
        ]
    );
}

#[tokio::test]
async fn a_switched_side_chat_counts_only_its_own_seams() {
    let rig = rig(None);
    let doc = rig.core.doc_host.open("main").unwrap();
    for (id, part) in [
        (
            "switch:1",
            MessagePart::Switch {
                id: "switch:1".into(),
                from: "Claude".into(),
                to: "Codex".into(),
                from_harness: Some("claude-code".into()),
                to_harness: Some("codex".into()),
            },
        ),
        (
            "fork:main",
            MessagePart::Fork {
                id: "fork:main".into(),
                source_chat_id: "parent".into(),
                source_title: "Parent".into(),
            },
        ),
    ] {
        doc.doc()
            .push_message(&SessionMessageEntry {
                duration_ms: None,
                id: id.into(),
                role: MessageRole::System,
                parts: vec![part],
                created_at: 1,
                device_id: "device".into(),
                status: Some(MessageStatus::Complete),
                continuation_of: None,
            })
            .unwrap();
    }
    rig.turn(CLAUDE, "hello", "u1").await;
    assert_eq!(rig.seams().len(), 1, "no seam for the side chat's first run");
    rig.turn(CODEX, "over to you", "u2").await;
    assert_eq!(rig.seams().len(), 2, "the side chat's own switch is marked");
}

fn holds_once(prompt: &str, needle: &str) {
    assert_eq!(prompt.matches(needle).count(), 1, "{needle:?} in: {prompt}");
}

fn holds_none(prompt: &str, needles: &[&str]) {
    for needle in needles {
        assert!(!prompt.contains(needle), "unexpected {needle:?}: {prompt}");
    }
}

#[tokio::test]
async fn a_command_right_after_a_switch_leaves_the_history_to_the_next_message() {
    let rig = rig(None);
    rig.turn(CLAUDE, "Remember PINEAPPLE", "u1").await;

    let command = rig.turn(CODEX, "/review the tests", "u2").await;
    assert_eq!(command.prompt, "/review the tests", "a command is never wrapped");
    let second = rig.turn(CODEX, "/compact", "u3").await;
    assert_eq!(second.prompt, "/compact");

    let next = rig.turn(CODEX, "What fruit?", "u4").await;
    assert_eq!(next.resume.as_deref(), Some("codex-session"));
    holds_once(&next.prompt, "PINEAPPLE");
    holds_once(&next.prompt, "Claude answer");
    holds_none(&next.prompt, &["/review", "/compact", "Codex answer"]);
    assert!(next.prompt.ends_with("What fruit?"), "{}", next.prompt);

    let after = rig.turn(CODEX, "thanks", "u5").await;
    assert_eq!(after.prompt, "thanks", "delivered exactly once");
}

#[tokio::test]
async fn a_command_right_after_a_switch_leaves_the_history_to_the_next_live_message() {
    let rig = steerable_rig();
    rig.turn(CLAUDE, "Remember PINEAPPLE", "u1").await;

    assert_eq!(rig.turn(CODEX, "/review", "u2").await.prompt, "/review");
    let second = rig.turn(CODEX, "/compact", "u3").await;
    assert_eq!(second.resume.as_deref(), Some(LIVE));
    assert_eq!(second.prompt, "/compact");

    let before = rig.seen.lock().unwrap().len();
    rig.core
        .sessions
        .steer("main", "What fruit?", Some("u4".into()))
        .await
        .unwrap();
    rig.wait_idle(before + 1).await;
    let next = rig.seen.lock().unwrap()[before].1.clone();
    assert_eq!(next.resume.as_deref(), Some(LIVE));
    holds_once(&next.prompt, "PINEAPPLE");
    holds_none(&next.prompt, &["/review", "/compact", "Codex"]);
    assert!(next.prompt.ends_with("What fruit?"), "{}", next.prompt);

    assert_eq!(rig.turn(CODEX, "thanks", "u5").await.prompt, "thanks");
    rig.core.sessions.interrupt("main").await.unwrap();
    let cold = rig.turn(CODEX, "again", "u6").await;
    assert_eq!(cold.resume.as_deref(), Some("codex-session"));
    assert_eq!(cold.prompt, "again", "delivered exactly once");
}

#[tokio::test]
async fn history_owed_after_a_command_survives_an_engine_restart() {
    let rig = rig(None);
    rig.turn(CLAUDE, "Remember PINEAPPLE", "u1").await;
    rig.turn(CODEX, "/review", "u2").await;

    let rig = rig.restart().await;
    let next = rig.turn(CODEX, "What fruit?", "u3").await;
    assert_eq!(next.resume.as_deref(), Some("codex-session"));
    holds_once(&next.prompt, "PINEAPPLE");
    holds_none(&next.prompt, &["/review"]);

    let rig = rig.restart().await;
    assert_eq!(rig.turn(CODEX, "thanks", "u4").await.prompt, "thanks");
}

#[tokio::test]
async fn a_command_first_on_the_way_back_keeps_the_missed_messages_owed() {
    let rig = rig(None);
    rig.turn(CLAUDE, "Remember PINEAPPLE", "u1").await;
    rig.turn(CODEX, "Remember MANGO", "u2").await;

    let command = rig.turn(CLAUDE, "/review", "u3").await;
    assert_eq!(command.resume.as_deref(), Some("claude-session"));
    assert_eq!(command.prompt, "/review");

    rig.turn(CODEX, "Remember PAPAYA", "u4").await;
    rig.turn(CLAUDE, "/review again", "u5").await;

    let next = rig.turn(CLAUDE, "Which fruits?", "u6").await;
    assert_eq!(next.resume.as_deref(), Some("claude-session"));
    for missed in ["Remember MANGO", "Remember PAPAYA"] {
        holds_once(&next.prompt, missed);
    }
    holds_none(&next.prompt, &["PINEAPPLE", "/review", "Claude answer"]);
    assert_eq!(rig.turn(CLAUDE, "thanks", "u7").await.prompt, "thanks");
}

#[tokio::test]
async fn history_owed_to_one_agent_is_still_owed_after_visiting_another() {
    let rig = rig(None);
    rig.turn(CLAUDE, "Remember PINEAPPLE", "u1").await;
    rig.turn(CODEX, "/review", "u2").await;
    rig.turn(CLAUDE, "Remember MANGO", "u3").await;
    let next = rig.turn(CODEX, "Which fruits?", "u4").await;
    assert_eq!(next.resume.as_deref(), Some("codex-session"));
    holds_once(&next.prompt, "Remember PINEAPPLE");
    holds_once(&next.prompt, "Remember MANGO");
    holds_none(&next.prompt, &["/review"]);
}

#[tokio::test]
async fn a_command_that_clears_the_session_also_clears_the_history_owed_to_it() {
    for clear in ["/clear", "/new"] {
        let rig = rig(None);
        rig.turn(CLAUDE, "Remember PINEAPPLE", "u1").await;
        rig.turn(CODEX, "/review", "u2").await;
        rig.turn(CODEX, clear, "u3").await;
        let next = rig.turn(CODEX, "a fresh topic", "u4").await;
        assert_eq!(next.prompt, "a fresh topic", "after {clear}");
    }
}

fn context(request: &RunRequest) -> &str {
    request.env.get("CONTEXT").map_or("", String::as_str)
}

#[tokio::test]
async fn an_agent_that_can_take_context_runs_the_command_with_the_history() {
    let rig = context_rig(Keeps::OnDisk);
    rig.turn(CLAUDE, "Remember PINEAPPLE", "u1").await;

    let command = rig.turn(CODEX, "/review", "u2").await;
    assert_eq!(command.prompt, "/review", "the command itself is untouched");
    holds_once(context(&command), "Remember PINEAPPLE");
    holds_none(context(&command), &["/review", "final request"]);

    let next = rig.turn(CODEX, "What fruit?", "u3").await;
    assert_eq!(next.resume.as_deref(), Some(LIVE));
    assert_eq!(next.prompt, "What fruit?", "already in the session");

    let back = rig.turn(CLAUDE, "/review", "u4").await;
    assert_eq!(back.resume.as_deref(), Some("claude-session"));
    holds_once(context(&back), "What fruit?");
    holds_none(context(&back), &["PINEAPPLE"]);

    let rig = rig.restart().await;
    assert_eq!(rig.turn(CLAUDE, "thanks", "u5").await.prompt, "thanks");
}

#[tokio::test]
async fn context_an_agent_never_wrote_down_is_sent_again_after_a_restart_only() {
    let rig = context_rig(Keeps::InMemory);
    rig.turn(CLAUDE, "Remember PINEAPPLE", "u1").await;
    let command = rig.turn(CODEX, "/review", "u2").await;
    holds_once(context(&command), "Remember PINEAPPLE");
    let live = rig.turn(CODEX, "What fruit?", "u3").await;
    assert_eq!(live.resume.as_deref(), Some(LIVE));
    assert_eq!(live.prompt, "What fruit?", "the live process has it");

    let rig = rig.restart().await;
    let next = rig.turn(CODEX, "Still there?", "u4").await;
    holds_once(&next.prompt, "Remember PINEAPPLE");
    assert_eq!(rig.turn(CODEX, "thanks", "u5").await.prompt, "thanks");
}

#[tokio::test]
async fn a_command_that_clears_the_session_is_not_given_the_history() {
    let rig = context_rig(Keeps::OnDisk);
    rig.turn(CLAUDE, "Remember PINEAPPLE", "u1").await;
    let clear = rig.turn(CODEX, "/new", "u2").await;
    assert_eq!(context(&clear), "");
    assert_eq!(rig.turn(CODEX, "a fresh topic", "u3").await.prompt, "a fresh topic");
}
