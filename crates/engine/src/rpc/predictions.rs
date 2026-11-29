use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::StreamExt;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::time::Instant;
use zeron_harness::{CancellationToken, Harness, RunControls};
use zeron_proto::{
    AccessMode, AgentEvent, AgentUsageWindow, Chat, DoneStatus, HarnessId, NativeTurnOutcome,
    ReasoningLevel, RunRequest, SandboxLevel, SessionStatus,
};
use zeron_rpc::{RpcError, RpcReply, methods, parse_params};

use super::{EngineRpc, prediction_context};
use crate::doc_host::ChatDocHandle;

const DEADLINE: Duration = Duration::from_secs(10);
const DEBOUNCE: Duration = Duration::from_millis(150);
const RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_REQUESTS: usize = 6;
const MAX_CANCELLED: usize = 32;
const PLUGIN: &str = "composer-predictions";

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Invocation {
    plugin_id: String,
    plugin_hash: String,
    request_id: String,
}

impl Invocation {
    fn valid(&self) -> bool {
        self.plugin_id == PLUGIN
            && self.plugin_hash.len() <= 128
            && !self.plugin_hash.is_empty()
            && self.request_id.len() <= 128
            && !self.request_id.is_empty()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    plugin_id: String,
    plugin_hash: String,
    request_id: String,
    chat_id: String,
    completed_turn: String,
    harness: HarnessId,
    model: String,
    reasoning: Option<ReasoningLevel>,
    #[serde(default)]
    model_options: Map<String, Value>,
    #[serde(default)]
    pending_selection: bool,
    #[serde(default)]
    manual_selection: bool,
    #[serde(default)]
    max_chars: Option<usize>,
}

impl Request {
    fn invocation(&self) -> Invocation {
        Invocation {
            plugin_id: self.plugin_id.clone(),
            plugin_hash: self.plugin_hash.clone(),
            request_id: self.request_id.clone(),
        }
    }

    fn valid(&self) -> bool {
        !self.chat_id.is_empty()
            && self.chat_id.len() <= 128
            && self
                .chat_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            && !self.completed_turn.is_empty()
            && self.completed_turn.len() <= 128
            && !self.model.trim().is_empty()
            && self.model.len() <= 256
            && !self.model.chars().any(char::is_control)
            && self.model_options.len() <= 16
            && self.model_options.iter().all(|(name, value)| {
                !name.is_empty()
                    && name.len() <= 64
                    && value
                        .as_str()
                        .is_some_and(|s| !s.is_empty() && s.len() <= 128)
            })
    }
}

#[derive(Default)]
pub(super) struct Predictions {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    active: Option<(Invocation, CancellationToken)>,
    attempts: VecDeque<(Instant, String, String)>,
    cancelled: VecDeque<(Instant, Invocation)>,
    account_changes: usize,
}

impl Predictions {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn admit(&self, invocation: Invocation, request: &Request) -> Option<Job<'_>> {
        let mut state = self.state();
        state
            .attempts
            .retain(|(at, _, _)| at.elapsed() < RATE_WINDOW);
        state.cancelled.retain(|(at, _)| at.elapsed() < RATE_WINDOW);
        if state.active.is_some()
            || state.account_changes != 0
            || state.attempts.len() >= MAX_REQUESTS
            || state.cancelled.iter().any(|(_, id)| *id == invocation)
            || state
                .attempts
                .iter()
                .any(|(_, chat, turn)| *chat == request.chat_id && *turn == request.completed_turn)
        {
            return None;
        }
        let token = CancellationToken::new();
        state.attempts.push_back((
            Instant::now(),
            request.chat_id.clone(),
            request.completed_turn.clone(),
        ));
        state.active = Some((invocation, token.clone()));
        Some(Job {
            broker: self,
            token,
        })
    }

    fn cancel(&self, invocation: Invocation) {
        let mut state = self.state();
        if let Some((active, token)) = &state.active
            && *active == invocation
        {
            token.cancel();
            return;
        }
        if state.cancelled.len() >= MAX_CANCELLED {
            state.cancelled.pop_front();
        }
        state.cancelled.push_back((Instant::now(), invocation));
    }

    pub(super) fn account_change(&self) -> AccountChange<'_> {
        let mut state = self.state();
        state.account_changes += 1;
        if let Some((_, token)) = &state.active {
            token.cancel();
        }
        AccountChange(self)
    }
}

pub(super) struct AccountChange<'a>(&'a Predictions);

impl Drop for AccountChange<'_> {
    fn drop(&mut self) {
        self.0.state().account_changes -= 1;
    }
}

struct Job<'a> {
    broker: &'a Predictions,
    token: CancellationToken,
}

impl Drop for Job<'_> {
    fn drop(&mut self) {
        self.token.cancel();
        self.broker.state().active = None;
    }
}

enum Outcome {
    Suggestion(String),
    Unsupported,
}

impl EngineRpc {
    pub(super) async fn prediction_rpc(
        &self,
        method: &str,
        params: Value,
    ) -> Result<RpcReply, RpcError> {
        if !zeron_rpc::caller().is_local() {
            return Err(RpcError::Failed(
                "Composer predictions require local IPC".into(),
            ));
        }
        match method {
            methods::COMPOSER_PREDICTION => {
                let request = parse_params(params)?;
                let outcome = tokio::time::timeout(DEADLINE, self.predict(request))
                    .await
                    .ok()
                    .flatten();
                RpcReply::value(&match outcome {
                    Some(Outcome::Suggestion(text)) => json!({ "text": text }),
                    Some(Outcome::Unsupported) => json!({ "text": null, "unsupported": true }),
                    None => json!({ "text": null }),
                })
            }
            methods::CANCEL_COMPOSER_PREDICTION => {
                let invocation: Invocation = parse_params(params)?;
                if invocation.valid() {
                    self.predictions.cancel(invocation);
                }
                RpcReply::value(&json!({}))
            }
            _ => Err(RpcError::UnknownMethod(method.to_owned())),
        }
    }

    fn completion(&self, request: &Request) -> Option<NativeTurnOutcome> {
        let status = self.sessions.session_status(&request.chat_id)?;
        let outcome = status.last_turn_outcome?;
        let age_ms = (chrono::Utc::now() - outcome.finished_at).num_milliseconds();
        (status.device_id == self.doc_host.device_id()
            && status.status == SessionStatus::Idle
            && status.last_completed_turn.as_deref() == Some(&request.completed_turn)
            && outcome.status == DoneStatus::Completed
            && (0..=20_000).contains(&age_ms)
            && status.running_subagents == 0
            && !self.sessions.holds_background_work(&request.chat_id)
            && !self.sessions.any_active())
        .then_some(outcome)
    }

    fn prediction_chat(&self, request: &Request) -> Option<Chat> {
        let chat = self.workspace.chat(&request.chat_id).ok()??;
        if chat.archived || chat.device_id != self.doc_host.device_id() {
            return None;
        }
        let config = chat.config.as_ref()?;
        if request.harness == HarnessId::Mock
            && config.harness != HarnessId::Mock
            && !request.manual_selection
        {
            return None;
        }
        if !request.pending_selection
            && !request.manual_selection
            && (config.harness != request.harness
                || config.model.as_deref() != Some(&request.model)
                || config.reasoning != request.reasoning
                || config.model_options != request.model_options)
        {
            return None;
        }
        Some(chat)
    }

    fn prediction_ready(
        &self,
        request: &Request,
        outcome: NativeTurnOutcome,
        chat: &Chat,
        doc: &ChatDocHandle,
    ) -> bool {
        self.completion(request) == Some(outcome)
            && self
                .prediction_chat(request)
                .is_some_and(|now| now.config == chat.config)
            && self.plugins.as_ref().is_some_and(|plugins| {
                plugins.prediction_allowed(&request.plugin_id, &request.plugin_hash)
            })
            && !self.registry.update_pending(request.harness)
            && self.registry.prediction_enabled(request.harness)
            && doc
                .doc()
                .read_queue()
                .is_ok_and(|entries| entries.is_empty())
    }

    async fn predict(&self, request: Request) -> Option<Outcome> {
        let invocation = request.invocation();
        let plugins = self.plugins.as_ref()?;
        if !request.valid()
            || !invocation.valid()
            || !plugins.prediction_allowed(&request.plugin_id, &request.plugin_hash)
        {
            return None;
        }
        let outcome = self.completion(&request)?;
        let chat = self.prediction_chat(&request)?;
        if self.registry.update_pending(request.harness) {
            return None;
        }
        if !self.registry.prediction_enabled(request.harness) {
            return Some(Outcome::Unsupported);
        }
        let harness = match self.registry.resolve(request.harness) {
            Ok(harness) if harness.supports_prediction(&request.model) => harness,
            _ => return Some(Outcome::Unsupported),
        };
        let doc = self.doc_host.open_local(&request.chat_id).ok()?;
        let mut sessions = self.sessions.watch_sessions();
        let mut chats = self.workspace.watch_chats();
        let mut grants = plugins.watch_prediction_grants();
        let mut queue = doc.watch_queue();
        let job = self.predictions.admit(invocation, &request)?;
        let profile = self.auth.as_ref().map(|auth| auth.state());
        let max_chars = request.max_chars.unwrap_or(240).clamp(40, 240);

        let inference = async {
            tokio::time::sleep(DEBOUNCE).await;
            if !self.prediction_ready(&request, outcome, &chat, &doc) {
                return None;
            }
            let revision = doc.doc().doc().state_frontiers();
            let context = prediction_context::prompt(
                doc.doc(),
                &chat,
                &request.completed_turn,
                max_chars,
                self.doc_host.device_id(),
            )?;
            let lease = Arc::new(self.registry.try_prediction_lease(request.harness)?);
            let scratch = tempfile::tempdir().ok()?;
            let credential = self.registry.run_credential(request.harness).await;
            let mut input = RunRequest {
                prompt: context.prompt,
                harness: Some(request.harness),
                model: Some(request.model.clone()),
                reasoning: request.reasoning,
                model_options: request.model_options.clone(),
                cwd: scratch.path().to_str()?.to_owned(),
                sandbox: SandboxLevel::ReadOnly,
                auto_approve: false,
                access: AccessMode::Supervised,
                plan: false,
                resume: None,
                attachments: Vec::new(),
                worktree: None,
                mcp: None,
                extra_mcp: Vec::new(),
                env: Default::default(),
            };
            self.registry
                .prepare_run(request.harness, &mut input)
                .await
                .ok()?;
            if self.registry.run_credential(request.harness).await != credential
                || self.auth.as_ref().map(|auth| auth.state()) != profile
                || doc.doc().doc().state_frontiers() != revision
                || !self.prediction_ready(&request, outcome, &chat, &doc)
            {
                return None;
            }
            let (text, usage) =
                collect(harness.as_ref(), input, &request, job.token.clone(), lease).await?;
            if let Some(((windows, plan_label), credential)) = usage.zip(credential.as_ref()) {
                self.registry
                    .record_plan_usage(request.harness, credential, windows, plan_label)
                    .await;
            }
            if self.registry.run_credential(request.harness).await != credential
                || self.auth.as_ref().map(|auth| auth.state()) != profile
                || doc.doc().doc().state_frontiers() != revision
                || !self.prediction_ready(&request, outcome, &chat, &doc)
            {
                return None;
            }
            prediction_context::validate(&text, max_chars, &context.latest_user)
        };
        tokio::pin!(inference);
        loop {
            tokio::select! {
                biased;
                _ = job.token.cancelled() => return None,
                result = sessions.changed() => result.ok()?,
                result = chats.changed() => result.ok()?,
                result = grants.changed() => result.ok()?,
                result = queue.changed() => result.ok()?,
                text = &mut inference => return text.filter(|_| !job.token.is_cancelled()).map(Outcome::Suggestion),
            }
            if !self.prediction_ready(&request, outcome, &chat, &doc) {
                return None;
            }
        }
    }
}

type Usage = (Vec<AgentUsageWindow>, Option<String>);

async fn collect(
    harness: &dyn Harness,
    input: RunRequest,
    request: &Request,
    interrupt: CancellationToken,
    lease: Arc<tokio::sync::OwnedRwLockReadGuard<()>>,
) -> Option<(String, Option<Usage>)> {
    let (_steering_tx, steering) = tokio::sync::mpsc::channel(1);
    let controls = RunControls {
        realtime: None,
        execution_lease: Some(lease),
        request_input: Box::new({
            let interrupt = interrupt.clone();
            move |_| {
                interrupt.cancel();
                tokio::sync::oneshot::channel().1
            }
        }),
        steering,
        interrupt,
        turn: Default::default(),
    };
    let mut stream = harness.run_prediction(input, controls).await.ok()?;
    let mut started = false;
    let mut text = String::new();
    let mut usage = None;
    while let Some(event) = stream.next().await {
        match event.ok()? {
            AgentEvent::SessionStarted {
                harness,
                model,
                tools,
                ..
            } if !started
                && harness == request.harness
                && model == request.model
                && tools.is_empty() =>
            {
                started = true;
            }
            AgentEvent::TextDelta { text: delta }
                if started && text.len() + delta.len() <= prediction_context::RAW_OUTPUT_BYTES =>
            {
                text.push_str(&delta);
            }
            AgentEvent::Done {
                status: DoneStatus::Completed,
                error: None,
                ..
            } if started => {
                return Some((text, usage));
            }
            AgentEvent::PlanUsage {
                windows,
                plan_label,
            } => usage = Some((windows, plan_label)),
            AgentEvent::ReasoningDelta { .. }
            | AgentEvent::Usage { .. }
            | AgentEvent::ContextUsage { .. }
            | AgentEvent::AssistantMessageCompleted { .. } => {}
            _ => return None,
        }
    }
    None
}
