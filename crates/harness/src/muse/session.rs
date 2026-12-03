//! One Muse session over one host: open (or resume) it, run its turns, and
//! carry Zeron's steering, stops and answers in.
//!
//! - TURNS. A fresh turn's id is its `turn/start` command id, so the run
//!   knows it before the ack and owns every frame naming it. Its end is the
//!   host's `turn/completed` — authoritative, also for the wake turns Muse
//!   starts on its own when background work finishes (`turn/started` for a
//!   turn nobody submitted).
//! - STEERING. Every later prompt is `turn/start` with `ifBusy: "steer"`:
//!   one atomic command that steers the running turn or starts one when
//!   idle, so a prompt can never fall between the two. Each is confirmed
//!   (`Steered`) when its user-message item enters the conversation.
//! - STOP. `turn/interrupt` ends the turn in place (`cancelled`), leaving
//!   the host and its background subagents running.
//! - APPROVALS are answered from the choices the host offers, one stage at
//!   a time: a staged approval (`cd app && make` is two) moves to its next
//!   requirement with `approval/updated`, and each waits for its own
//!   decision. Full access allows each once, supervised asks the person
//!   (yes allows once, no rejects), a read-only title run denies.
//!   QUESTIONS go to the user through [`RunControls::request_input`].
use super::{
    catalog,
    host::{Host, failed},
    normalize::{Normalizer, string, terminal},
    rpc::{Client, Inbound, command_id},
};
use crate::{HarnessError, SteerMessage, TurnControl};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    task::{AbortHandle, JoinSet},
};
use zeron_proto::{
    AgentEvent, DoneStatus, HarnessId, RunRequest, UserInputAnswer, UserInputQuestion,
};

pub(super) type Input =
    dyn Fn(Vec<UserInputQuestion>) -> oneshot::Receiver<Vec<UserInputAnswer>> + Send + Sync;

/// Anthropic-style caps on inline images apply to Muse too.
const MAX_INLINE_IMAGE_BYTES: u64 = 5 * 1024 * 1024;
const OPEN_TIMEOUT: Duration = Duration::from_secs(60);

/// What a request in flight was for.
enum Pending {
    /// A prompt's `turn/start`; `turn` is the id it would start.
    Prompt {
        turn: String,
        instructions_attached: bool,
    },
    /// Anything else: only a refusal matters.
    Other(&'static str),
}

pub(super) struct Runner {
    pub host: Host,
    client: Client,
    pub tx: mpsc::Sender<Result<AgentEvent, HarnessError>>,
    request: RunRequest,
    read_only: bool,
    session: String,
    root: String,
    assistant: String,
    norm: Normalizer,
    /// The turn this run is in, and turns joined into it.
    active: Option<String>,
    joined: HashSet<String>,
    /// The first prompt was sent and its turn has not ended.
    first: bool,
    interrupting: bool,
    pub error: Option<String>,
    pending: HashMap<u64, Pending>,
    /// Prompts accepted but not yet seen entering the conversation.
    deliveries: VecDeque<()>,
    /// The first user message of the opening prompt is not a delivery.
    initial_message: bool,
    seen_messages: HashSet<String>,
    pub input: Option<Arc<Input>>,
    dialogs: JoinSet<()>,
    questions: HashMap<String, AbortHandle>,
    /// Per open approval, the requirement last decided (or being asked),
    /// so a repeated `approval/updated` for it is not decided twice.
    approvals: HashMap<String, Value>,
    /// Supervised approvals waiting on the person, by approval id.
    asking: HashMap<String, AbortHandle>,
    pub turn: TurnControl,
    /// The Muse it runs, asked who's signed in when a turn ends saying it
    /// isn't (`account::explain_no_models`).
    pub exe: Option<std::path::PathBuf>,
    lost_context: Option<String>,
    prompt_instructions: crate::PromptInstructions,
}

impl Runner {
    pub fn new(
        host: Host,
        tx: mpsc::Sender<Result<AgentEvent, HarnessError>>,
        request: RunRequest,
        read_only: bool,
    ) -> Self {
        let client = host.client();
        let root = workspace_root(Path::new(&request.cwd));
        let prompt_instructions = crate::PromptInstructions::new(
            HarnessId::Muse,
            request.system_instructions.as_deref(),
            request.resume.as_deref(),
            false,
        );
        Self {
            host,
            client,
            tx,
            request,
            read_only,
            session: String::new(),
            root,
            assistant: uuid::Uuid::new_v4().to_string(),
            norm: Normalizer::default(),
            active: None,
            joined: HashSet::new(),
            first: false,
            interrupting: false,
            error: None,
            pending: HashMap::new(),
            deliveries: VecDeque::new(),
            initial_message: true,
            seen_messages: HashSet::new(),
            input: None,
            dialogs: JoinSet::new(),
            questions: HashMap::new(),
            approvals: HashMap::new(),
            asking: HashMap::new(),
            turn: TurnControl::default(),
            exe: None,
            lost_context: None,
            prompt_instructions,
        }
    }

    async fn emit(&self, event: AgentEvent) -> Result<(), HarnessError> {
        self.tx
            .send(Ok(event))
            .await
            .map_err(|_| HarnessError::Protocol("Muse event consumer closed".into()))
    }

    async fn started(&self, model: String) -> Result<(), HarnessError> {
        self.emit(AgentEvent::SessionStarted {
            harness: HarnessId::Muse,
            model,
            tools: vec![],
            cwd: self.request.cwd.clone(),
            session_id: self.session.clone(),
            assistant_message_id: self.assistant.clone(),
        })
        .await
    }

    /// The run's last word for an unfinished turn (teardown, crash).
    pub async fn finish(&mut self) -> Result<(), HarnessError> {
        if self.active.is_none() && !self.first {
            return Ok(());
        }
        self.active = None;
        self.first = false;
        self.dialogs.abort_all();
        let status = if self.error.is_some() {
            DoneStatus::Errored
        } else {
            DoneStatus::Interrupted
        };
        self.emit(AgentEvent::Done {
            status,
            result: None,
            error: self.error.clone(),
            session_id: (!self.session.is_empty()).then(|| self.session.clone()),
        })
        .await
    }

    fn model(&self) -> Option<&str> {
        self.request
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty() && *m != "default")
    }

    fn approval_mode(&self) -> &'static str {
        if self.read_only {
            "denyUnmatched"
        } else if super::full_access(&self.request) {
            "allowAll"
        } else {
            "promptUnmatched"
        }
    }

    /// Without an explicit profile Muse applies its configured default, which
    /// can be an AI reviewer deciding approvals instead of the run.
    fn permission_profile(&self) -> &'static str {
        if super::full_access(&self.request) {
            ":unrestricted"
        } else {
            ":ask-me"
        }
    }

    /// Zeron's MCP server, as a session-scoped stdio server. `optional`: a
    /// server that cannot start must not fail the whole turn.
    /// The plugins' native servers ([`RunRequest::extra_mcp`]) ride beside it.
    fn config(&self) -> Option<Value> {
        session_mcp_config(
            self.request.mcp.as_ref(),
            &self.request.extra_mcp,
            self.host.granted.iter().any(|c| c == "sessionMcp"),
        )
    }

    /// Open the session: resume the stored one, or start fresh — also when
    /// the stored one is gone, with a notice (the engine would otherwise try
    /// the same dead id forever).
    async fn open(&mut self, backlog: &mut Vec<Inbound>) -> Result<Value, HarnessError> {
        // Experimental: `usage/changed` (the subscription meters, observed
        // from Meta's model stream) is delivered only on opted-in connections.
        self.host.initialize_with(self.read_only, true).await?;
        if let Some(id) = self.request.resume.clone() {
            let mut params = json!({
                "sessionId": id,
                "excludeItems": true,
                "permissionProfile": self.permission_profile(),
            });
            if let Some(config) = self.config() {
                params["config"] = config;
            }
            match self.host.call("session/resume", params, backlog).await? {
                Ok(result) => {
                    self.session = id;
                    let mode = json!({"sessionId": self.session, "mode": self.approval_mode()});
                    self.host
                        .call("session/setApprovalMode", mode, backlog)
                        .await?
                        .map_err(|f| failed("session/setApprovalMode", &f))?;
                    return Ok(result);
                }
                Err(failure) if matches!(failure.kind.as_str(), "sessionNotFound" | "notFound") => {
                    self.lost_context = Some(format!(
                        "Muse could not restore session {id}; starting a new session without the \
                         previous context: {}",
                        failure.message
                    ));
                    self.request.resume = None;
                }
                Err(failure) => return Err(failed("session/resume", &failure)),
            }
        }
        self.session = command_id();
        let mut params = json!({
            "sessionId": self.session,
            "workspaceRoot": self.root,
            "providerId": "meta",
            "approvalMode": self.approval_mode(),
        });
        if !self.read_only {
            params["permissionProfile"] = json!(self.permission_profile());
            if let Some(config) = self.config() {
                params["config"] = config;
            }
        }
        if let Some(model) = self.model() {
            params["modelId"] = json!(model);
        }
        let result = self
            .host
            .call("session/start", params, backlog)
            .await?
            .map_err(|f| failed("session/start", &f))?;
        if result["session"]["sessionId"] != self.session.as_str() {
            return Err(HarnessError::Protocol(
                "Muse started a different session than it was asked to".into(),
            ));
        }
        Ok(result)
    }

    /// Run the opening prompt, then every steer, until steering closes and
    /// the last turn has ended.
    pub async fn run(
        &mut self,
        steering: &mut mpsc::Receiver<SteerMessage>,
    ) -> Result<(), HarnessError> {
        let mut backlog = Vec::new();
        let opened = tokio::time::timeout(OPEN_TIMEOUT, self.open(&mut backlog))
            .await
            .map_err(|_| HarnessError::Protocol("Muse startup timed out".into()))??;
        let mut model = opened["session"]["modelId"].as_str().map(str::to_owned);
        if let Some(wanted) = self.model().map(str::to_owned)
            && model.as_deref() != Some(&wanted)
            && self.request.resume.is_some()
        {
            self.set_model(&wanted)?;
            model = Some(wanted);
        }
        self.started(model.unwrap_or_else(|| "default".into()))
            .await?;
        let lost_context = self.lost_context.take();
        if let Some(message) = lost_context.as_ref() {
            self.emit(AgentEvent::Error {
                message: message.clone(),
            })
            .await?;
        }
        // Re-initialize instruction tracking now that we know the real session id
        // and whether resume fell back to a fresh session (`lost_context`).
        self.prompt_instructions = crate::PromptInstructions::new(
            HarnessId::Muse,
            self.request.system_instructions.as_deref(),
            self.request.resume.as_deref(),
            lost_context.is_some(),
        );
        self.prompt_instructions.bind_session_id(&self.session);
        let (prompt, instructions_attached) = if self.read_only {
            (
                format!(
                    "{}\n\n<session_request>\n{}\n</session_request>",
                    crate::TITLE_INSTRUCTIONS,
                    self.request.prompt
                ),
                false,
            )
        } else {
            self.prompt_instructions.prepare(
                &self.request.prompt,
                crate::starts_with_slash_command(&self.request.prompt),
            )
        };
        let attachments = self.request.attachments.clone();
        let turn = self
            .submit(&prompt, &attachments, "queue", instructions_attached)
            .await?;
        self.active = Some(turn);
        self.first = true;
        for frame in backlog {
            self.frame(frame).await?;
        }
        let mut open = !self.read_only;
        loop {
            if !open && self.active.is_none() && self.pending.is_empty() {
                return Ok(());
            }
            tokio::select! {
                frame = self.host.next() => self.frame(frame?).await?,
                steer = steering.recv(), if open => match steer {
                    Some(steer) => self.steer(steer).await?,
                    None => open = false,
                },
                _ = self.turn.stop_requested() => self.stop(),
            }
        }
    }

    fn set_model(&mut self, model: &str) -> Result<(), HarnessError> {
        let id = self.client.request(
            "session/setModel",
            json!({"sessionId": self.session, "model": {"modelId": model, "providerId": "meta"}}),
        )?;
        self.pending.insert(id, Pending::Other("session/setModel"));
        Ok(())
    }

    /// `turn/start` for `prompt`; returns the id a fresh turn would get.
    async fn submit(
        &mut self,
        prompt: &str,
        attachments: &[String],
        if_busy: &str,
        instructions_attached: bool,
    ) -> Result<String, HarnessError> {
        let turn = command_id();
        let mut input = Vec::new();
        if !prompt.is_empty() {
            input.push(json!({"type": "text", "text": prompt}));
        }
        input.extend(load_images(attachments).await);
        if input.is_empty() {
            input.push(json!({"type": "text", "text": "(no message)"}));
        }
        let mut params = json!({
            "sessionId": self.session,
            "commandId": turn,
            "input": input,
            "displayText": if prompt.is_empty() { "Image attachment" } else { prompt },
            "ifBusy": if_busy,
        });
        // A resumed session keeps the root it was created with; pin it to
        // this run's checkout so edits land where Zeron tracks them. The root
        // is sticky (it binds at this turn and persists), and Muse refuses it
        // on a steer, which may launch no turn to bind it to: the run's first
        // prompt carries it, later ones inherit it.
        if if_busy != "steer" {
            params["workspaceRoots"] = json!([self.root]);
        }
        if let Some(effort) = catalog::effort(self.request.reasoning) {
            params["reasoningEffort"] = json!(effort);
        }
        let id = self.client.request("turn/start", params)?;
        self.pending.insert(
            id,
            Pending::Prompt {
                turn: turn.clone(),
                instructions_attached,
            },
        );
        Ok(turn)
    }

    async fn steer(&mut self, steer: SteerMessage) -> Result<(), HarnessError> {
        // A changed model applies on the live session before the prompt it
        // came with (commands run in order); the effort rides the turn.
        if let Some(next) = steer.config {
            let model_changed = next.model != self.request.model;
            self.request.model = next.model.clone();
            self.request.reasoning = next.reasoning;
            self.request.model_options = next.model_options.clone();
            if model_changed && let Some(model) = self.model().map(str::to_owned) {
                self.set_model(&model)?;
            }
        }
        let (delivered, instructions_attached) = if self.read_only {
            (steer.prompt.clone(), false)
        } else {
            self.prompt_instructions.prepare(
                &steer.prompt,
                crate::starts_with_slash_command(&steer.prompt),
            )
        };
        let turn = self
            .submit(&delivered, &steer.attachments, "steer", instructions_attached)
            .await?;
        self.deliveries.push_back(());
        if self.active.is_none() {
            // Idle: this prompt starts the next turn, under its own id.
            self.begin(turn);
        }
        Ok(())
    }

    fn begin(&mut self, turn: String) {
        self.active = Some(turn);
        self.joined.clear();
        self.interrupting = false;
        self.error = None;
        self.norm.reset();
    }

    /// End the turn in place; `turn/completed` (cancelled) ends it for real.
    fn stop(&mut self) {
        let Some(turn) = self.active.clone() else {
            return;
        };
        self.interrupting = true;
        // Muse runs a joined turn first, so a stop must end it too.
        for joined in self.joined.iter().cloned().collect::<Vec<_>>() {
            let _ = self.interrupt_turn(&joined);
        }
        let _ = self.interrupt_turn(&turn);
    }

    fn interrupt_turn(&mut self, turn: &str) -> Result<(), HarnessError> {
        let id = self.client.request(
            "turn/interrupt",
            json!({"sessionId": self.session, "turnId": turn}),
        )?;
        self.pending.insert(id, Pending::Other("turn/interrupt"));
        Ok(())
    }

    /// Runtime teardown: stop the turn, give Muse `grace` to confirm.
    pub async fn interrupt(&mut self, grace: Duration) {
        self.dialogs.abort_all();
        if self.active.is_none() || self.session.is_empty() {
            return;
        }
        self.stop();
        let _ = tokio::time::timeout(grace, async {
            while self.active.is_some() {
                let Ok(frame) = self.host.next().await else {
                    break;
                };
                if self.frame(frame).await.is_err() {
                    break;
                }
            }
        })
        .await;
    }

    /// Its background subagents to the host: the count that holds the
    /// runtime, and the agents themselves, waited on (Muse starts a wake
    /// turn of its own when one ends).
    fn publish_background(&self) {
        self.turn.set_background(self.norm.running_subagents.len());
        self.turn.set_wakes_on_background(true);
        let mut ids: Vec<&String> = self.norm.running_subagents.iter().collect();
        ids.sort();
        self.turn.set_background_agents(
            ids.into_iter()
                .map(|id| zeron_proto::WaitingOn::runtime(id.clone(), zeron_proto::WaitingKind::Agent, "Subagent"))
                .collect(),
        );
    }

    fn owns(&self, turn: &str) -> bool {
        self.active.as_deref() == Some(turn) || self.joined.contains(turn)
    }

    async fn confirm_delivery(&mut self) -> Result<(), HarnessError> {
        if self.deliveries.pop_front().is_some() {
            let old = std::mem::replace(&mut self.assistant, uuid::Uuid::new_v4().to_string());
            self.emit(AgentEvent::Steered {
                assistant_message_id: Some(old),
                next_assistant_message_id: Some(self.assistant.clone()),
            })
            .await?;
        }
        Ok(())
    }

    async fn frame(&mut self, frame: Inbound) -> Result<(), HarnessError> {
        match frame {
            Inbound::Response { id, result } => self.response(id, result).await,
            Inbound::Notification { method, params } => self.notification(&method, params).await,
            Inbound::Request { .. } => Ok(()),
        }
    }

    async fn response(
        &mut self,
        id: u64,
        result: Result<Value, super::rpc::Failure>,
    ) -> Result<(), HarnessError> {
        let Some(pending) = self.pending.remove(&id) else {
            return Ok(());
        };
        match (pending, result) {
            (
                Pending::Prompt {
                    turn,
                    instructions_attached,
                },
                Ok(ack),
            ) => {
                self.prompt_instructions
                    .acknowledge_sent(instructions_attached);
                let absorbed = string(&ack, "turnId").to_owned();
                if absorbed.is_empty() || self.owns(&absorbed) {
                    return Ok(());
                }
                if string(&ack, "disposition") != "queued" && self.active.as_deref() == Some(&turn)
                {
                    // An idle prompt went into a turn that was already running
                    // (a wake not yet announced): that turn is the run's now.
                    self.active = Some(absorbed);
                } else {
                    // Queued behind the running turn: Muse runs it next.
                    self.joined.insert(absorbed);
                }
            }
            (Pending::Prompt { turn, .. }, Err(failure)) => {
                let message = format!("Muse could not take the message: {}", failure.message);
                self.deliveries.pop_front();
                if self.active.as_deref() == Some(&turn) {
                    // The turn this prompt would have started never began.
                    self.error = Some(message);
                    return self.end(DoneStatus::Errored).await;
                }
                self.emit(AgentEvent::Error { message }).await?;
            }
            (Pending::Other(method), Err(failure)) => {
                tracing::warn!(target: "zeron_harness::muse", %method, kind = %failure.kind, "{}", failure.message);
                if method == "session/setModel" {
                    self.emit(AgentEvent::Error {
                        message: format!("Muse kept its model: {}", failure.message),
                    })
                    .await?;
                }
            }
            (Pending::Other(_), Ok(_)) => {}
        }
        Ok(())
    }

    async fn notification(&mut self, method: &str, params: Value) -> Result<(), HarnessError> {
        // Account-wide, so it names no session: the engine records it on the
        // account this run uses.
        if method == "usage/changed" {
            if let Some(usage) = super::account::MuseUsage::parse(&params) {
                self.emit(AgentEvent::PlanUsage {
                    windows: usage.windows(),
                    // Muse 1.4 reports the tier as an opaque numeric id:
                    // a label only when it reads as one.
                    plan_label: Some(usage.tier)
                        .filter(|tier| tier.chars().any(|c| c.is_alphabetic())),
                })
                .await?;
            }
            return Ok(());
        }
        if string(&params, "sessionId") != self.session {
            return Ok(());
        }
        let turn = params["turnId"]
            .as_str()
            .or_else(|| params["item"]["turnId"].as_str())
            .map(str::to_owned);
        match method {
            "turn/started" => {
                let Some(turn) = turn else { return Ok(()) };
                if self.owns(&turn) {
                    return Ok(());
                }
                if self.active.is_some() {
                    self.joined.insert(turn);
                } else {
                    // A wake: Muse resumed on its own (background work ended).
                    self.turn.note_wake();
                    self.begin(turn);
                    self.assistant = uuid::Uuid::new_v4().to_string();
                    self.started(
                        self.request
                            .model
                            .clone()
                            .unwrap_or_else(|| "default".into()),
                    )
                    .await?;
                }
            }
            "item/started" | "item/updated" | "item/completed" => {
                let item = &params["item"];
                let kind = string(item, "kind");
                let ours = turn.as_deref().is_none_or(|t| self.owns(t));
                if self.active.is_none() || !ours {
                    // Background work finishing outside a turn still counts down.
                    if matches!(kind, "subagent" | "workflow") {
                        self.norm.item(item);
                        self.publish_background();
                    }
                    return Ok(());
                }
                if kind == "userMessage" {
                    if self.seen_messages.insert(string(item, "itemId").to_owned()) {
                        if self.initial_message {
                            self.initial_message = false;
                        } else {
                            self.confirm_delivery().await?;
                        }
                    }
                    return Ok(());
                }
                for event in self.norm.item(item) {
                    self.emit(event).await?;
                }
                self.publish_background();
            }
            "item/delta" => {
                if self.active.is_some() {
                    for event in self.norm.delta(&params) {
                        self.emit(event).await?;
                    }
                }
            }
            "turn/completed" => {
                let Some(turn) = turn else { return Ok(()) };
                if self.active.as_deref() == Some(&turn) {
                    let (status, error) = terminal(&params, self.interrupting);
                    self.error = error;
                    // Its account's quota stopped the turn: the engine
                    // waits for the reset and resumes it then.
                    if status == DoneStatus::Errored
                        && let Some(stop) = super::normalize::quota_stop(&params)
                    {
                        self.emit(stop).await?;
                    }
                    // Steers accepted into this turn were part of it.
                    while !self.deliveries.is_empty() && status == DoneStatus::Completed {
                        self.confirm_delivery().await?;
                    }
                    self.end(status).await?;
                } else {
                    self.joined.remove(&turn);
                }
            }
            "session/tokenUsage" if self.active.is_some() => {
                let usage = &params["usage"];
                self.emit(AgentEvent::Usage {
                    input_tokens: params["promptTokens"]
                        .as_u64()
                        .or_else(|| usage["inputTokens"].as_u64())
                        .unwrap_or(0),
                    output_tokens: usage["outputTokens"].as_u64().unwrap_or(0),
                })
                .await?;
            }
            "session/contextUsage" => {
                self.emit(AgentEvent::ContextUsage {
                    tokens: params["usedTokens"].as_u64(),
                    window: params["windowTokens"].as_u64(),
                })
                .await?;
            }
            "approval/requested" | "approval/updated" => self.approve(&params)?,
            "approval/resolved" => {
                let id = string(&params, "approvalId");
                self.approvals.remove(id);
                if let Some(task) = self.asking.remove(id) {
                    task.abort();
                }
            }
            "userInput/requested" => self.ask(&params),
            "userInput/settled" => {
                if let Some(task) = self.questions.remove(string(&params, "userInputId")) {
                    task.abort();
                }
            }
            "view/gap" => {
                self.emit(AgentEvent::Error {
                    message: "Muse dropped part of this session's event stream".into(),
                })
                .await?;
            }
            _ => {}
        }
        Ok(())
    }

    async fn end(&mut self, status: DoneStatus) -> Result<(), HarnessError> {
        self.active = None;
        self.first = false;
        self.joined.clear();
        self.interrupting = false;
        self.deliveries.clear();
        let mut error = self.error.take();
        if let (Some(said), Some(exe)) = (error.as_deref(), self.exe.as_deref())
            && super::account::says_signed_out(said)
        {
            error = Some(super::account::explain_no_models(exe, &self.request.env, said).await);
        }
        self.emit(AgentEvent::Done {
            status,
            result: None,
            error,
            session_id: Some(self.session.clone()),
        })
        .await?;
        self.norm.reset();
        Ok(())
    }

    /// Decide the approval's current stage, once; a stage already resolved
    /// (the update that reports a decision) is left alone.
    fn approve(&mut self, params: &Value) -> Result<(), HarnessError> {
        let approval = string(params, "approvalId").to_owned();
        let requirement = params["currentRequirementId"].clone();
        if approval.is_empty() || requirement.is_null() {
            return Ok(());
        }
        let stages = params["subject"]["stages"].as_array();
        let stage = stages
            .into_iter()
            .flatten()
            .find(|stage| stage["requirementId"] == requirement);
        if stage.is_some_and(|stage| string(&stage["resolution"], "kind") != "unresolved")
            || self.approvals.get(&approval) == Some(&requirement)
        {
            return Ok(());
        }
        self.approvals.insert(approval.clone(), requirement.clone());
        let choices = params["availableChoices"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let pick = |decision: &str, scope: Option<&str>| {
            choices
                .iter()
                .find(|choice| {
                    string(choice, "decision") == decision
                        && scope.is_none_or(|scope| string(choice, "scope") == scope)
                })
                .cloned()
        };
        // A person's yes allows this once; only a run that asks nothing
        // may take a broader choice when Muse offers no single one.
        let once = pick("approved", Some("once")).or_else(|| pick("approved", None));
        let deny = pick("denied", None).or_else(|| pick("abort", None));
        let decide = {
            let client = self.client.clone();
            let session = self.session.clone();
            let approval = approval.clone();
            move |choice: Option<Value>| {
                let Some(choice) = choice else {
                    tracing::warn!(target: "zeron_harness::muse", "Muse offered no usable approval choice");
                    return Ok(None);
                };
                client
                    .request(
                        "approval/decide",
                        json!({
                            "sessionId": session,
                            "approvalId": approval,
                            "requirementId": requirement,
                            "choiceId": choice["choiceId"],
                        }),
                    )
                    .map(Some)
            }
        };
        let input = self.input.clone();
        let ask = !self.read_only && !super::full_access(&self.request);
        let Some(input) = input.filter(|_| ask) else {
            let choice = if self.read_only || ask {
                deny
            } else {
                once.or_else(|| pick("approvedForSession", None))
                    .or_else(|| pick("approvedPolicyAmendment", Some("session")))
            };
            if let Some(id) = decide(choice)? {
                self.pending.insert(id, Pending::Other("approval/decide"));
            }
            return Ok(());
        };
        let question = approval_question(params, stage);
        let answers = (input)(vec![question.clone()]);
        let task = self.dialogs.spawn(async move {
            let answers = answers.await.unwrap_or_default();
            let choice = if crate::approval::approved(&question, &answers) {
                once
            } else {
                deny
            };
            let _ = decide(choice);
        });
        if let Some(previous) = self.asking.insert(approval, task) {
            previous.abort();
        }
        Ok(())
    }

    /// A question for the user; answered (or cancelled) off the event loop.
    fn ask(&mut self, params: &Value) {
        let user_input = string(params, "userInputId").to_owned();
        let client = self.client.clone();
        let session = self.session.clone();
        let Some(input) = self.input.clone().filter(|_| !self.read_only) else {
            let _ = client.request(
                "userInput/cancel",
                json!({"sessionId": session, "userInputId": user_input,
                       "reason": "This run cannot ask the user."}),
            );
            return;
        };
        let raw: Vec<Value> = params["questions"].as_array().cloned().unwrap_or_default();
        let questions: Vec<UserInputQuestion> = raw
            .iter()
            .map(|q| UserInputQuestion {
                note: None,
                id: string(q, "id").into(),
                header: string(q, "header").into(),
                question: string(q, "question").into(),
                options: q["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|o| o["label"].as_str().map(str::to_owned))
                    .collect(),
                multi_select: q["selection"]["mode"] == "multiple",
                prefill: None,
                multiline: false,
            })
            .collect();
        let answers = (input)(questions.clone());
        let id = user_input.clone();
        let task = self.dialogs.spawn(async move {
            let answers = answers.await.unwrap_or_default();
            // No answers: the questions were closed unanswered (or the run
            // stopped waiting) — Muse's own decline, not an empty pick.
            if answers.is_empty() {
                let _ = client.request(
                    "userInput/cancel",
                    json!({"sessionId": session, "userInputId": id,
                           "reason": "The user dismissed the questions without answering."}),
                );
                return;
            }
            let answers: Vec<Value> = questions
                .iter()
                .map(|question| {
                    let labels = answers
                        .iter()
                        .find(|a| a.question_id == question.id)
                        .map(|a| a.labels.clone())
                        .unwrap_or_default();
                    answer(question, &labels)
                })
                .collect();
            let _ = client.request(
                "userInput/answer",
                json!({"sessionId": session, "userInputId": id, "answers": answers}),
            );
        });
        self.questions.insert(user_input, task);
    }
}

/// What a supervised approval asks: the stage's own command when the
/// approval has several ("stage 2 of 3"), else the subject's.
fn approval_question(params: &Value, stage: Option<&Value>) -> UserInputQuestion {
    let subject = &params["subject"];
    match string(subject, "kind") {
        "shell" => {
            let command = string(subject, "command");
            let staged = stage.filter(|s| s["totalStages"].as_u64().unwrap_or(1) > 1);
            let Some(stage) = staged else {
                return crate::approval::command("Muse", command);
            };
            let argv: Vec<&str> = stage["argv"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            crate::approval::question(
                "Approve command",
                format!(
                    "Muse wants to run `{}` (step {} of {} in `{command}`). Allow it?",
                    argv.join(" "),
                    stage["position"].as_u64().unwrap_or(1),
                    stage["totalStages"].as_u64().unwrap_or(1),
                ),
            )
        }
        _ => {
            let path = subject["path"]
                .as_str()
                .or_else(|| subject["filePath"].as_str());
            match path {
                Some(path) => crate::approval::edit("Muse", &[path]),
                None => crate::approval::tool("Muse", string(params, "toolName"), None),
            }
        }
    }
}

/// One MSP answer: offered labels select, anything else is free text
/// (≤ 500 characters, the host's limit).
fn answer(question: &UserInputQuestion, labels: &[String]) -> Value {
    let (selected, free): (Vec<&String>, Vec<&String>) = labels
        .iter()
        .partition(|label| question.options.contains(label));
    let free_text: String = free
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .take(500)
        .collect();
    let mut answer = json!({"questionId": question.id});
    match (question.multi_select, selected.as_slice()) {
        (_, []) => {}
        (false, [first, ..]) => answer["selectedLabel"] = json!(first),
        (true, all) => answer["selectedLabels"] = json!(all),
    }
    if !free_text.is_empty() {
        answer[if selected.is_empty() {
            "freeText"
        } else {
            "note"
        }] = json!(free_text);
    } else if selected.is_empty() {
        // Every answer must say something; an unanswered question declines.
        answer["freeText"] = json!("(no answer)");
    }
    answer
}

/// Muse rejects a non-canonical workspace root (macOS `/tmp`), and on
/// Windows only the verbatim (`\\?\`) canonical form — which is what
/// `canonicalize` returns there.
fn workspace_root(cwd: &Path) -> String {
    std::fs::canonicalize(cwd)
        .unwrap_or_else(|_| cwd.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// Inline attachments as image parts, best-effort: the path refs already
/// ride the prompt text, so an unreadable or unsupported file must not fail
/// the turn.
async fn load_images(paths: &[String]) -> Vec<Value> {
    use base64::Engine as _;
    let mut parts = Vec::new();
    for path in paths {
        let Ok(bytes) = tokio::fs::read(path).await else {
            continue;
        };
        if bytes.is_empty() || bytes.len() as u64 > MAX_INLINE_IMAGE_BYTES {
            continue;
        }
        let Some(media) = media_type(Path::new(path), &bytes) else {
            continue;
        };
        parts.push(json!({
            "type": "image",
            "base64Data": base64::engine::general_purpose::STANDARD.encode(&bytes),
            "mediaType": media,
        }));
    }
    parts
}

fn media_type(path: &Path, bytes: &[u8]) -> Option<&'static str> {
    let by_extension = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("gif") => Some("image/gif"),
        Some("webp") => Some("image/webp"),
        _ => None,
    };
    by_extension.or(match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("image/webp"),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(multi: bool) -> UserInputQuestion {
        UserInputQuestion {
            note: None,
            id: "q".into(),
            header: "h".into(),
            question: "?".into(),
            options: vec!["Yes".into(), "No".into()],
            multi_select: multi,
            prefill: None,
            multiline: false,
        }
    }

    #[test]
    fn answers_select_offered_labels_and_carry_the_rest_as_text() {
        assert_eq!(
            answer(&question(false), &["Yes".into()]),
            json!({"questionId":"q","selectedLabel":"Yes"})
        );
        assert_eq!(
            answer(&question(true), &["Yes".into(), "No".into()]),
            json!({"questionId":"q","selectedLabels":["Yes","No"]})
        );
        assert_eq!(
            answer(&question(false), &["Maybe later".into()]),
            json!({"questionId":"q","freeText":"Maybe later"})
        );
        assert_eq!(
            answer(&question(false), &["No".into(), "because".into()]),
            json!({"questionId":"q","selectedLabel":"No","note":"because"})
        );
        assert_eq!(
            answer(&question(false), &[]),
            json!({"questionId":"q","freeText":"(no answer)"})
        );
    }

    #[test]
    fn images_are_typed_by_extension_or_magic() {
        assert_eq!(media_type(Path::new("a.PNG"), b""), Some("image/png"));
        assert_eq!(
            media_type(Path::new("paste"), &[0xFF, 0xD8, 0xFF, 0]),
            Some("image/jpeg")
        );
        assert_eq!(media_type(Path::new("a.svg"), b"<svg"), None);
    }
}

/// `mcpServers` for a session: Zeron's own server and the plugins' native
/// ones, each optional. `None` when there are none, or when the build can't
/// take session servers (`granted` lacks `sessionMcp`).
fn session_mcp_config(
    mcp: Option<&zeron_proto::McpServer>,
    extras: &[zeron_proto::McpServer],
    session_mcp: bool,
) -> Option<Value> {
    if mcp.is_none() && extras.is_empty() {
        return None;
    }
    if !session_mcp {
        tracing::warn!(
            target: "zeron_harness::muse",
            "this Muse Code build cannot take session MCP servers; running without Zeron's"
        );
        return None;
    }
    let mut servers = serde_json::Map::new();
    for server in extras.iter().chain(mcp) {
        servers.insert(
            server.name.clone(),
            json!({
                "transport": "stdio",
                "command": server.command,
                "args": server.args,
                "env": server.env,
                "mode": "optional",
            }),
        );
    }
    Some(json!({ "mcpServers": servers }))
}

#[cfg(test)]
mod session_mcp_tests {
    use super::*;

    #[test]
    fn session_mcp_config_adds_plugin_servers_beside_zeron() {
        let zeron = zeron_proto::McpServer {
            name: "zeron".into(),
            command: "/opt/zeron/zeron".into(),
            args: vec!["mcp".into()],
            env: Default::default(),
            http: None,
        };
        let extra = zeron_proto::McpServer {
            name: "plugin-focus".into(),
            command: "/data/plugins/.loaded/focus/0123/bin/server".into(),
            args: vec![],
            env: [("FOCUS".to_owned(), "1".to_owned())].into_iter().collect(),
            http: None,
        };
        assert_eq!(session_mcp_config(None, &[], true), None);
        assert_eq!(
            session_mcp_config(Some(&zeron), std::slice::from_ref(&extra), false),
            None
        );
        let config = session_mcp_config(Some(&zeron), std::slice::from_ref(&extra), true).unwrap();
        assert_eq!(config["mcpServers"]["zeron"]["command"], "/opt/zeron/zeron");
        assert_eq!(
            config["mcpServers"]["plugin-focus"],
            json!({
                "transport": "stdio",
                "command": "/data/plugins/.loaded/focus/0123/bin/server",
                "args": [],
                "env": { "FOCUS": "1" },
                "mode": "optional",
            })
        );
        let only = session_mcp_config(None, &[extra], true).unwrap();
        assert_eq!(only["mcpServers"].as_object().unwrap().len(), 1);
    }
}
