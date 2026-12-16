//! Goal verification in a separate, short-lived chat. All harnesses report
//! assistant text through the session journal, so a verdict needs no tool
//! call, IPC listener or provider-specific structured-output support.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use zeron_proto::{
    AccessMode, AgentEvent, ChatConfig, DoneStatus, RunRequest, SandboxLevel, SessionStatus,
};

use crate::doc_host::WeakDocHost;
use crate::goal::{VerifierVerdict, verdict_schema};
use crate::{DocHost, JournaledEvent, SessionsEngine, WorkspaceHost, new_id};

pub const DEFAULT_MAX_REPAIRS: u32 = 3;
pub const DEFAULT_MAX_NUDGES: u32 = 1;

/// The only supported result schema is [`verdict_schema`]. Verification is
/// read-only and defaults to the requesting chat's harness and model.
#[derive(Debug, Clone)]
pub struct AskSpec {
    pub label: String,
    pub verifier: Option<zeron_proto::GoalVerifier>,
    pub title: Option<String>,
    pub prompt: String,
    pub result_schema: Value,
    pub result_description: String,
    pub read_only: bool,
    pub timeout: Duration,
    pub max_repairs: u32,
    /// Missing replies share the overall repair budget.
    pub max_nudges: u32,
}

impl AskSpec {
    pub fn new(label: impl Into<String>, prompt: impl Into<String>, result_schema: Value) -> Self {
        Self {
            label: label.into(),
            verifier: None,
            title: None,
            prompt: prompt.into(),
            result_schema,
            result_description: String::new(),
            read_only: true,
            timeout: crate::goal::VERIFIER_TIMEOUT,
            max_repairs: DEFAULT_MAX_REPAIRS,
            max_nudges: DEFAULT_MAX_NUDGES,
        }
    }

    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn prompt(&self, repair: Option<&AskError>) -> String {
        // Some harnesses have no resumable session. The repair must carry
        // enough context for a fresh invocation to answer independently.
        let correction = repair
            .map(|error| format!("\n\nCorrect your previous verdict. {error}."))
            .unwrap_or_default();
        format!(
            "{}{correction}\n\nYou are a read-only verifier in plan mode. Do not modify anything, \
             delegate, ask questions, request approval or escalate access. If you cannot verify \
             the objective, report that it did not pass.\n{}\nReturn exactly one JSON object as \
             your entire final reply, without commentary or Markdown. Follow this JSON schema.\n{}",
            self.prompt, self.result_description, self.result_schema
        )
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AskUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub elapsed_ms: u64,
    pub turns: u32,
}

impl AskUsage {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }
}

#[derive(Debug, Clone)]
pub struct AskOutcome {
    pub result: Value,
    pub child_chat_id: String,
    pub usage: AskUsage,
    pub repairs: u32,
    pub nudged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AskError {
    #[error("verifier setup failed: {0}")]
    Setup(String),
    #[error("verification cancelled")]
    Cancelled,
    #[error("the verifier did not answer within {0:?}")]
    Timeout(Duration),
    #[error("the verifier requested input: {0}")]
    NeedsInput(String),
    #[error("the verifier's turn failed: {0}")]
    TurnFailed(String),
    #[error("the verifier returned no verdict")]
    NoResult,
    #[error("invalid verifier verdict: {0}")]
    InvalidResult(String),
}

/// Include the child and its spend on failure as well as success.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{error}")]
pub struct AskFailure {
    pub error: AskError,
    pub child_chat_id: Option<String>,
    pub usage: AskUsage,
}

impl AskFailure {
    pub fn new(error: AskError) -> Self {
        Self {
            error,
            child_chat_id: None,
            usage: AskUsage::default(),
        }
    }
}

/// The controller can substitute [`FakeAsk`] without running a harness.
#[async_trait]
pub trait AskBackend: Send + Sync {
    async fn ask(
        &self,
        parent_chat_id: &str,
        spec: AskSpec,
        cancel: CancellationToken,
    ) -> Result<AskOutcome, AskFailure>;
}

// Deliberately support just the host's fixed verdict contract. An unknown
// schema must fail closed instead of silently ignoring some of its clauses.
fn check_schema(schema: &Value) -> Result<(), AskError> {
    if *schema != verdict_schema() {
        return Err(AskError::Setup("unsupported verifier schema".into()));
    }
    Ok(())
}

/// Validate the host's goal verdict contract for real and scripted replies.
pub fn validate_result(schema: &Value, value: &Value) -> Result<(), AskError> {
    check_schema(schema)?;
    if value.as_object().is_none_or(|obj| {
        obj.keys()
            .any(|key| schema["properties"].get(key).is_none())
    }) {
        return Err(AskError::InvalidResult(
            "expected an object with only passed, reason and optional nextAction".into(),
        ));
    }
    if !value["passed"].is_boolean() {
        return Err(AskError::InvalidResult("passed must be a boolean".into()));
    }
    if value["reason"].as_str().is_none_or(|s| s.trim().is_empty()) {
        return Err(AskError::InvalidResult(
            "reason must be a non-empty string".into(),
        ));
    }
    if value.get("nextAction").is_some_and(|v| !v.is_string()) {
        return Err(AskError::InvalidResult(
            "nextAction must be a string".into(),
        ));
    }
    Ok(())
}

fn parse_verdict(schema: &Value, text: &str) -> Result<Value, AskError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(AskError::NoResult);
    }
    let value = serde_json::from_str(text)
        .map_err(|_| AskError::InvalidResult("expected a single JSON object".into()))?;
    validate_result(schema, &value)?;
    // Deserialize from the original bytes too. Decoding directly into a
    // Value alone would silently accept a second, conflicting "passed".
    serde_json::from_str::<VerifierVerdict>(text)
        .map_err(|_| AskError::InvalidResult("expected each field exactly once".into()))?;
    Ok(value)
}

#[derive(Clone)]
pub struct AskService {
    sessions: SessionsEngine,
    workspace: WorkspaceHost,
    // The doc host owns this service.
    host: WeakDocHost,
}

fn setup(error: impl std::fmt::Display) -> AskError {
    AskError::Setup(error.to_string())
}

impl AskService {
    pub fn new(sessions: SessionsEngine, workspace: WorkspaceHost, doc_host: DocHost) -> Self {
        Self {
            sessions,
            workspace,
            host: doc_host.downgrade(),
        }
    }

    fn create_child(&self, parent_id: &str, spec: &AskSpec) -> Result<Child<'_>, AskError> {
        let host = self.host.upgrade().ok_or(AskError::Cancelled)?;
        let parent = self
            .workspace
            .chat(parent_id)
            .map_err(setup)?
            .ok_or_else(|| setup(format!("no such chat: {parent_id}")))?;
        if parent.device_id != self.workspace.device_id() {
            return Err(setup("only the parent chat's host can verify its goal"));
        }
        // The lowest permissions in both orders also cover parents that
        // auto-approve. Never copy a parent's resume id, credentials or tools.
        let mut cwd = parent.cwd;
        let mut config = match parent.config {
            Some(config) => ChatConfig {
                sandbox: SandboxLevel::ReadOnly,
                unrecognized_sandbox: None,
                access: AccessMode::Supervised,
                plan: true,
                ..config
            },
            None => {
                let previous = self.sessions.last_request(parent_id);
                if cwd.is_none() {
                    cwd = previous.as_ref().map(|r| r.cwd.clone());
                }
                ChatConfig {
                    harness: previous
                        .as_ref()
                        .and_then(|r| r.harness)
                        .unwrap_or_else(|| host.harness_for(parent_id)),
                    model: previous.as_ref().and_then(|r| r.model.clone()),
                    reasoning: previous.as_ref().and_then(|r| r.reasoning),
                    unrecognized_reasoning: None,
                    model_options: previous.map(|r| r.model_options).unwrap_or_default(),
                    sandbox: SandboxLevel::ReadOnly,
                    unrecognized_sandbox: None,
                    access: AccessMode::Supervised,
                    plan: true,
                }
            }
        };
        // A provider switch is an explicit choice by the person who set
        // the goal. Model identifiers and options are provider-specific.
        if let Some(verifier) = spec.verifier
            && config.harness != verifier.into()
        {
            config.harness = verifier.into();
            config.model = None;
            config.reasoning = None;
            config.unrecognized_reasoning = None;
            config.model_options.clear();
        }
        let id = new_id();
        self.workspace
            .create_chat_hosted(
                &id,
                parent.space_id.as_deref(),
                Some(&parent.device_id),
                Some(&parent.device_id),
                Some(config),
                cwd,
                Some(parent.parent_chat_id.unwrap_or(parent.id)),
                None,
            )
            .map_err(setup)?;
        // Direct session dispatch leaves the archive bit intact. Set it
        // before any cancellation point so even a crash leaves a hidden row.
        self.workspace.set_chat_archived(&id, true).map_err(setup)?;
        Ok(Child {
            service: self,
            id,
            journal: JournalCursor::default(),
        })
    }
}

/// State kept outside the cancellable future so cleanup and accounting also
/// cover timeouts during dispatch, repeated malformed answers and input waits.
struct Child<'a> {
    service: &'a AskService,
    id: String,
    journal: JournalCursor,
}

impl Child<'_> {
    fn prepare(&self, spec: &AskSpec) -> Result<RunRequest, AskError> {
        let workspace = &self.service.workspace;
        workspace
            .rename_chat(&self.id, spec.title.as_deref().unwrap_or(&spec.label))
            .map_err(setup)?;
        let host = self.service.host.upgrade().ok_or(AskError::Cancelled)?;
        host.open(&self.id)
            .map_err(setup)?
            .doc()
            .set_ask_child("ask")
            .map_err(setup)?;
        host.request_from_chat_row(&self.id, "")
            .ok_or_else(|| setup("missing verifier chat"))
    }

    async fn run(&mut self, spec: &AskSpec) -> Result<(Value, bool), AskError> {
        let request = self.prepare(spec)?;
        let harness = request
            .harness
            .ok_or_else(|| setup("missing verifier harness"))?;
        let sessions = &self.service.sessions;
        let mut changes = sessions.watch_sessions();
        let mut repair = None;
        let mut nudges = 0;
        loop {
            let before = sessions
                .session_status(&self.id)
                .and_then(|s| s.last_completed_turn);
            let mut turn = request.clone();
            turn.prompt = spec.prompt(repair.as_ref());
            sessions
                .dispatch(&self.id, harness, turn, Some(new_id()))
                .await
                .map_err(setup)?;
            self.journal.usage.turns += 1;
            // Done is published before the session has finished committing
            // its segment. Wait for that transition before sending a repair.
            let session = loop {
                let session = sessions
                    .session_status(&self.id)
                    .ok_or_else(|| AskError::TurnFailed("missing verifier session".into()))?;
                if session.status != SessionStatus::Working && session.waiting.is_none() {
                    break session;
                }
                changes.changed().await.map_err(|_| AskError::Cancelled)?;
            };
            if session.status == SessionStatus::AwaitingInput {
                // The status can precede the corresponding journal entry.
                // Stop the child first, then recover the question in cleanup.
                return Err(AskError::NeedsInput("a question or approval".into()));
            }
            let output = self.read_turn().await?;
            if session.status != SessionStatus::Idle
                || session.last_completed_turn == before
                || !session
                    .last_turn_outcome
                    .is_some_and(|o| o.status == DoneStatus::Completed)
            {
                return Err(AskError::TurnFailed(
                    "turn interrupted or incomplete".into(),
                ));
            }
            let error = match parse_verdict(&spec.result_schema, &output) {
                Ok(value) => return Ok((value, nudges > 0)),
                Err(error) => error,
            };
            if self.journal.usage.turns > spec.max_repairs.min(DEFAULT_MAX_REPAIRS) {
                return Err(error);
            }
            if error == AskError::NoResult {
                if nudges >= spec.max_nudges {
                    return Err(error);
                }
                nudges += 1;
            }
            repair = Some(error);
        }
    }

    async fn read_turn(&mut self) -> Result<String, AskError> {
        let sessions = self.service.sessions.clone();
        let id = self.id.clone();
        // Replay once when a turn settles. Keep disk I/O, folding and the
        // destruction of potentially large tool payloads off the async worker.
        let mut journal = self.journal;
        let (journal, result) = tokio::task::spawn_blocking(move || {
            let result = sessions
                .replay_events(&id, journal.last_seq)
                .map_err(setup)
                .and_then(|events| journal.consume(events));
            (journal, result)
        })
        .await
        .map_err(setup)?;
        self.journal = journal;
        result
    }
}

#[derive(Clone, Copy, Default)]
struct JournalCursor {
    last_seq: u64,
    usage: AskUsage,
}

impl JournalCursor {
    fn consume(&mut self, events: Vec<JournaledEvent>) -> Result<String, AskError> {
        let mut text = String::new();
        let mut boundary = false;
        let mut completed = false;
        let mut failure = None;
        for entry in events {
            if entry.seq <= self.last_seq {
                continue;
            }
            // Journal replay skips malformed records. A missing delta or
            // error makes the verdict ambiguous, but usage still counts.
            if entry.seq != self.last_seq + 1 {
                failure.get_or_insert_with(|| {
                    AskError::TurnFailed("incomplete verifier journal".into())
                });
            }
            self.last_seq = entry.seq;
            match entry.event {
                AgentEvent::Usage {
                    input_tokens,
                    output_tokens,
                } => {
                    self.usage.input_tokens = self.usage.input_tokens.saturating_add(input_tokens);
                    self.usage.output_tokens =
                        self.usage.output_tokens.saturating_add(output_tokens);
                }
                AgentEvent::InputRequested { questions, .. } => {
                    failure = Some(AskError::NeedsInput(
                        questions
                            .first()
                            .map(|q| q.question.clone())
                            .unwrap_or_else(|| "a question or approval".into()),
                    ));
                }
                AgentEvent::Error { message } => {
                    failure.get_or_insert(AskError::TurnFailed(message));
                }
                AgentEvent::TextDelta { text: delta } => {
                    if boundary {
                        text.clear();
                        boundary = false;
                    }
                    text.push_str(&delta);
                }
                AgentEvent::AssistantMessageCompleted { .. } => boundary = true,
                AgentEvent::ToolCall { .. } | AgentEvent::Steered { .. } => text.clear(),
                AgentEvent::Done {
                    status,
                    result,
                    error,
                    ..
                } => {
                    if status != DoneStatus::Completed || error.is_some() {
                        failure.get_or_insert_with(|| {
                            AskError::TurnFailed(error.unwrap_or_else(|| format!("{status:?}")))
                        });
                    }
                    if let Some(result) = result.filter(|s| !s.trim().is_empty()) {
                        text = result;
                    }
                    completed = status == DoneStatus::Completed;
                }
                _ => {}
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        if !completed {
            return Err(AskError::TurnFailed(
                "no completed turn in the verifier journal".into(),
            ));
        }
        Ok(text)
    }
}

impl Drop for Child<'_> {
    fn drop(&mut self) {
        // A doc host worker can be dropped outright during shutdown.
        if (self.service.sessions.has_run(&self.id)
            || self.service.sessions.turn_in_flight(&self.id))
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            let id = self.id.clone();
            let sessions = self.service.sessions.clone();
            handle.spawn(async move {
                let _ = sessions.interrupt(&id).await;
            });
        }
    }
}

#[async_trait]
impl AskBackend for AskService {
    async fn ask(
        &self,
        parent_chat_id: &str,
        spec: AskSpec,
        cancel: CancellationToken,
    ) -> Result<AskOutcome, AskFailure> {
        let started = Instant::now();
        if cancel.is_cancelled() {
            return Err(AskFailure::new(AskError::Cancelled));
        }
        if spec.timeout.is_zero() {
            return Err(AskFailure::new(AskError::Timeout(spec.timeout)));
        }
        check_schema(&spec.result_schema).map_err(AskFailure::new)?;
        let mut child = self
            .create_child(parent_chat_id, &spec)
            .map_err(AskFailure::new)?;
        let mut result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(AskError::Cancelled),
            _ = tokio::time::sleep(spec.timeout.saturating_sub(started.elapsed())) => Err(AskError::Timeout(spec.timeout)),
            result = child.run(&spec) => result,
        };
        let child_chat_id = child.id.clone();
        // Steerable harnesses can still have a live runtime after Done.
        if self.sessions.has_run(&child_chat_id) || self.sessions.turn_in_flight(&child_chat_id) {
            let _ = self.sessions.interrupt(&child_chat_id).await;
        }
        if matches!(
            result,
            Err(AskError::Cancelled | AskError::Timeout(_) | AskError::NeedsInput(_))
        ) {
            // Account for a turn interrupted before its final event.
            let tail = child.read_turn().await;
            if matches!(result, Err(AskError::NeedsInput(_)))
                && let Err(error @ AskError::NeedsInput(_)) = tail
            {
                result = Err(error);
            }
        }
        let mut usage = child.journal.usage;
        drop(child);
        usage.elapsed_ms = started.elapsed().as_millis() as u64;
        match result {
            Ok((result, nudged)) => Ok(AskOutcome {
                result,
                child_chat_id,
                usage,
                repairs: usage.turns - 1,
                nudged,
            }),
            Err(error) => Err(AskFailure {
                error,
                child_chat_id: Some(child_chat_id),
                usage,
            }),
        }
    }
}

/// Scripted verifier for exercising the controller without launching a model.
#[derive(Debug, Clone)]
pub enum FakeReply {
    Result(Value),
    ResultWithUsage(Value, AskUsage),
    Fail(AskError),
    After(Duration, Box<FakeReply>),
    Hang,
}

#[derive(Debug, Clone)]
pub struct FakeCall {
    pub parent_chat_id: String,
    pub spec: AskSpec,
}

type FakeHandler = dyn Fn(&FakeCall) -> Option<FakeReply> + Send + Sync;

#[derive(Default)]
pub struct FakeAsk {
    script: Mutex<VecDeque<FakeReply>>,
    handler: Mutex<Option<Arc<FakeHandler>>>,
    calls: Mutex<Vec<FakeCall>>,
    cancelled: AtomicUsize,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FakeAsk {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn push(&self, reply: FakeReply) -> &Self {
        lock(&self.script).push_back(reply);
        self
    }

    pub fn push_result(&self, result: Value) -> &Self {
        self.push(FakeReply::Result(result))
    }

    pub fn on_call(
        &self,
        handler: impl Fn(&FakeCall) -> Option<FakeReply> + Send + Sync + 'static,
    ) {
        *lock(&self.handler) = Some(Arc::new(handler));
    }

    pub fn calls(&self) -> Vec<FakeCall> {
        lock(&self.calls).clone()
    }

    pub fn cancelled(&self) -> usize {
        self.cancelled.load(Ordering::SeqCst)
    }

    async fn play(&self, call: &FakeCall, usage: &mut AskUsage) -> Result<Value, AskError> {
        let handler = lock(&self.handler).clone();
        let mut reply = handler
            .and_then(|f| f(call))
            .or_else(|| lock(&self.script).pop_front())
            .ok_or_else(|| setup("FakeAsk has no scripted reply"))?;
        let value = loop {
            match reply {
                FakeReply::After(delay, next) => {
                    tokio::time::sleep(delay).await;
                    reply = *next;
                }
                FakeReply::Hang => return std::future::pending().await,
                FakeReply::Fail(error) => return Err(error),
                FakeReply::Result(value) => {
                    usage.turns = 1;
                    break value;
                }
                FakeReply::ResultWithUsage(value, cost) => {
                    *usage = cost;
                    break value;
                }
            }
        };
        validate_result(&call.spec.result_schema, &value)?;
        Ok(value)
    }
}

#[async_trait]
impl AskBackend for FakeAsk {
    async fn ask(
        &self,
        parent_chat_id: &str,
        spec: AskSpec,
        cancel: CancellationToken,
    ) -> Result<AskOutcome, AskFailure> {
        let call = FakeCall {
            parent_chat_id: parent_chat_id.into(),
            spec,
        };
        let child_chat_id = {
            let mut calls = lock(&self.calls);
            calls.push(call.clone());
            format!("fake-child-{}", calls.len())
        };
        let mut usage = AskUsage::default();
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                self.cancelled.fetch_add(1, Ordering::SeqCst);
                Err(AskError::Cancelled)
            }
            _ = tokio::time::sleep(call.spec.timeout) => Err(AskError::Timeout(call.spec.timeout)),
            result = self.play(&call, &mut usage) => result,
        };
        match result {
            Ok(result) => Ok(AskOutcome {
                result,
                child_chat_id,
                usage,
                repairs: 0,
                nudged: false,
            }),
            Err(error) => Err(AskFailure {
                error,
                child_chat_id: Some(child_chat_id),
                usage,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gap_in_the_journal_fails_closed_and_preserves_usage() {
        let mut cursor = JournalCursor::default();
        let result = cursor.consume(vec![
            JournaledEvent {
                seq: 1,
                event: AgentEvent::TextDelta {
                    text: r#"{"passed":true,"reason":"verified"}"#.into(),
                },
            },
            JournaledEvent {
                seq: 3,
                event: AgentEvent::Usage {
                    input_tokens: 8,
                    output_tokens: 3,
                },
            },
            JournaledEvent {
                seq: 4,
                event: AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: None,
                },
            },
        ]);
        assert!(matches!(result, Err(AskError::TurnFailed(_))));
        assert_eq!(cursor.usage.total_tokens(), 11);
    }

    #[test]
    fn ambiguous_or_malformed_verdicts_are_repairable_errors() {
        let schema = verdict_schema();
        for text in [
            r#"{"passed":true,"reason":"  "}"#,
            r#"{"passed":"false","reason":"no"}"#,
            r#"{"passed":false,"passed":true,"reason":"no"}"#,
            r#"{"passed":true,"reason":"yes","nextAction":null}"#,
            r#"{"passed":true,"reason":"yes","extra":42}"#,
            r#"{"passed":true,"reason":"yes"} {}"#,
        ] {
            assert!(
                matches!(
                    parse_verdict(&schema, text),
                    Err(AskError::InvalidResult(_))
                ),
                "{text}"
            );
        }
    }
}
