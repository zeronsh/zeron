//! What a bot may use, enforced where its runs call connectors, and the
//! held actions: a call whose level is Asks you isn't made, it is kept for
//! the person.
//!
//! - **The gate** ([`Gate`], the engine's `ActionGate`): every connector
//!   call of a run whose chat is a bot's (the bot's own, or its crew's) is
//!   looked at with the bot's effective grants (`Grants::effective`: the
//!   account's defaults and its own, the stricter winning; a tool's
//!   read-only hint makes it a read; a turn carrying an outside event asks
//!   before any Allowed write). Off: refused. Allowed: made. Asks you: held.
//! - **Held**: the call is kept in the doc of the chat whose run made it
//!   (`held`, written by its host), an Approval ask shows what will be sent
//!   (its action head), and the run is told it waits, so the turn goes on.
//! - **Resolved** (`resolveAction`, the person's only, never from a Cloud
//!   session): their answer is written beside the call, from any device;
//!   the chat's host applies it once ([`apply_resolutions`]), checking again
//!   that it is still held and unexpired, the call unchanged, the grant
//!   still Asks you or Allowed, the connector unchanged and the bot not
//!   paused. Approve runs it with the host's own connectors; the result (or
//!   what the person said) goes back to the run's chat; the audit line (who,
//!   from which device, edited or not, what came of it) stays with the call.

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use zeron_proto::orchestration::{
    ActionHead, ActionState, ActionVerdict, Ask, AskKind, AskOrigin, AskState, CommKind, Grants, HeldAction, Level,
    Orchestrator, OrchestratorKind, Report, ReportState, Resolution, flow::FlowResult, grants::digest,
    prompt_text::one_line,
};
use zeron_rpc::{Caller, RpcError};

use super::Orchestration;
use super::comms::YOU;
use super::ops::{When, deliver};
use crate::rpc::EngineRpc;

/// How long a held action waits for the person.
const HELD_FOR: Duration = Duration::days(7);
/// The longest an argument's text is shown before it is cut.
const PREVIEW_MAX: usize = 400;

fn failed(message: impl Into<String>) -> RpcError {
    RpcError::Failed(message.into())
}

/// The engine's say on a run's connector calls.
pub(crate) struct Gate {
    orchestration: Orchestration,
}

impl Gate {
    pub(crate) fn new(orchestration: Orchestration) -> Self {
        Self { orchestration }
    }
}

impl zeron_mcp::ActionGate for Gate {
    fn gate(
        &self,
        chat_id: &str,
        server: &str,
        tool: &str,
        arguments: &Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = zeron_mcp::Gate> + Send>> {
        let (orchestration, chat, server, tool, args) =
            (self.orchestration.clone(), chat_id.to_owned(), server.to_owned(), tool.to_owned(), arguments.clone());
        Box::pin(async move { decide(&orchestration, &chat, &server, &tool, &args, None).await })
    }

    fn governs(&self, chat_id: &str) -> bool {
        governed(&self.orchestration, chat_id)
    }

    fn withholds(&self, chat_id: &str, server_id: &str) -> bool {
        match self.orchestration.rpc() {
            Some(rpc) => withholds(&rpc, chat_id, server_id),
            None => governed(&self.orchestration, chat_id),
        }
    }

    fn off(&self, chat_id: &str, server_id: &str, tool: &str, read_only: Option<bool>) -> bool {
        self.orchestration.rpc().is_some_and(|rpc| off(&rpc, chat_id, server_id, tool, read_only))
    }
}

/// How far a turn is trusted, the weakest first: the strongest one met on
/// the way to a call is the call's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Taint {
    Person,
    Agent,
    External,
}

impl Taint {
    pub(crate) fn of(word: Option<&str>) -> Taint {
        match word {
            Some(zeron_doc::injected::EXTERNAL) => Taint::External,
            Some(zeron_doc::injected::AGENT) => Taint::Agent,
            _ => Taint::Person,
        }
    }

    pub(crate) fn word(self) -> &'static str {
        match self {
            Taint::Person => zeron_doc::injected::PERSON,
            Taint::Agent => zeron_doc::injected::AGENT,
            Taint::External => zeron_doc::injected::EXTERNAL,
        }
    }
}

/// What a chat's calls answer to: the bot whose grants judge them, and the
/// strongest taint met on the way.
pub(crate) struct Governor {
    pub bot: Orchestrator,
    pub taint: Taint,
}

/// The most chats walked to find a chat's bot.
const CHAIN_MAX: usize = 16;

/// The stamps on `chat`'s current turn: the strongest taint, and the chat
/// that sent it, when another chat did.
fn turn_of(rpc: &EngineRpc, chat: &str) -> (Taint, Option<String>) {
    let started = rpc
        .sessions_ref()
        .watch_sessions()
        .borrow()
        .iter()
        .find(|s| s.chat_id == chat && matches!(s.status, zeron_proto::SessionStatus::Working | zeron_proto::SessionStatus::AwaitingInput))
        .and_then(|s| s.started_at);
    let Ok(handle) = rpc.doc_host_ref().open(chat) else { return (Taint::Person, None) };
    let Ok(entries) = handle.doc().read_entries_shared() else { return (Taint::Person, None) };
    // Its turn: the messages since its run began; not running, those after
    // its last answer (what its next turn starts with).
    let turn: Vec<_> = match started {
        Some(at) => entries
            .iter()
            .rev()
            .take_while(|e| e.created_at >= at.timestamp_millis())
            .filter(|e| e.role == zeron_doc::MessageRole::User)
            .collect(),
        None => entries.iter().rev().take_while(|e| e.role == zeron_doc::MessageRole::User).collect(),
    };
    let mut taint = Taint::Person;
    let mut sender = None;
    for e in turn {
        for p in &e.parts {
            if let zeron_doc::MessagePart::Injected { injected, .. } = p {
                taint = taint.max(Taint::of(injected.taint.as_deref()));
                if sender.is_none() && matches!(injected.kind.as_str(), zeron_doc::injected::BOT_MESSAGE | zeron_doc::injected::TRIGGER) {
                    sender = injected.by.clone().filter(|by| by != YOU && by != chat);
                }
            }
        }
    }
    (taint, sender)
}

/// The taint of the flow run whose step `chat` works (a crew thread's card).
fn run_taint(orchestration: &Orchestration, chat: &str) -> Taint {
    let Some(card) = orchestration.crew_of(chat).and_then(|m| m.item_id).and_then(|i| orchestration.item(&i)) else {
        return Taint::Person;
    };
    let Some(step) = card.flow else { return Taint::Person };
    let run = orchestration.workspace().read_orchestration_with(|doc| doc.flow_run(&step.run));
    Taint::of(run.and_then(|r| r.taint).as_deref())
}

/// The bot `chat`'s calls answer to: its own, its crew's orchestrator, or
/// (walking up) that of the chat whose message its turn carries, else its
/// parent's. With the strongest taint met on the way. `None`: no bot's.
pub(crate) fn governor(rpc: &EngineRpc, chat: &str) -> Option<Governor> {
    walk(rpc, chat, Taint::Person, &mut std::collections::HashSet::new())
}

/// [`governor`] from `at`, `taint` met so far, `seen` the chats walked.
fn walk(rpc: &EngineRpc, at: &str, taint: Taint, seen: &mut std::collections::HashSet<String>) -> Option<Governor> {
    if seen.len() >= CHAIN_MAX || !seen.insert(at.to_owned()) {
        return None;
    }
    let orchestration = rpc.orchestration();
    let (here, sender) = turn_of(rpc, at);
    let mut taint = taint.max(here).max(run_taint(orchestration, at));
    let bot = match orchestration.role_of(at) {
        super::ChatRole::Orchestrator { id } => Some(id),
        // (A crew thread works for its bot's turn: that turn's taint too.)
        super::ChatRole::Crew { orchestrator_id: id, .. } => {
            taint = taint.max(turn_of(rpc, &id).0);
            Some(id)
        }
        _ => None,
    };
    if let Some(bot) = bot.and_then(|id| orchestration.orchestrator(&id)).filter(|o| o.kind == OrchestratorKind::Standard) {
        return Some(Governor { bot, taint });
    }
    // The chat whose message its turn carries, else its parent.
    if let Some(found) = sender.and_then(|s| walk(rpc, &s, taint, seen)) {
        return Some(found);
    }
    let parent = rpc.workspace_host().chat(at).ok().flatten()?.parent_chat_id?;
    walk(rpc, &parent, taint, seen)
}

/// The connectors the flow step a call is made for may use (`None`: all its
/// bot may): an action step's (`card`), a crew thread's card's, or the card
/// a bot's current turn was given (a bot step).
fn step_connectors(rpc: &EngineRpc, chat: &str, card: Option<&str>) -> Option<Vec<String>> {
    let orchestration = rpc.orchestration();
    let card = card
        .map(str::to_owned)
        .or_else(|| orchestration.crew_of(chat).and_then(|m| m.item_id))
        .or_else(|| turn_card(rpc, chat))?;
    let step = orchestration.item(&card)?.flow?;
    let run = orchestration.workspace().read_orchestration_with(|doc| doc.flow_run(&step.run))?;
    let node = run.flow.nodes.into_iter().find(|n| n.id == step.node)?;
    node.uses.map(|u| u.connectors)
}

/// The card `chat`'s current turn was given to work on (its engine stamp).
fn turn_card(rpc: &EngineRpc, chat: &str) -> Option<String> {
    let handle = rpc.doc_host_ref().open(chat).ok()?;
    let entries = handle.doc().read_entries_shared().ok()?;
    let last = entries.iter().rev().find(|e| e.role == zeron_doc::MessageRole::User)?;
    last.parts.iter().find_map(|p| match p {
        zeron_doc::MessagePart::Injected { injected, .. } if injected.kind == zeron_doc::injected::ON_CARD => injected.item_id.clone(),
        _ => None,
    })
}

/// The bot `chat` belongs to by what it is: its own row, its crew's
/// orchestrator, else its parent's (whatever its turn carries).
pub(crate) fn owner(rpc: &EngineRpc, chat: &str) -> Option<Orchestrator> {
    let orchestration = rpc.orchestration();
    let mut at = chat.to_owned();
    for _ in 0..CHAIN_MAX {
        if let Some(id) = orchestration.role_of(&at).orchestrator_id() {
            return orchestration.orchestrator(id).filter(|o| o.kind == OrchestratorKind::Standard);
        }
        at = rpc.workspace_host().chat(&at).ok().flatten()?.parent_chat_id?;
    }
    None
}

/// Whether `chat` is a bot's (its calls are judged): without the engine's
/// services, by its own row only.
pub(crate) fn governed(orchestration: &Orchestration, chat: &str) -> bool {
    match orchestration.rpc() {
        Some(rpc) => governor(&rpc, chat).is_some(),
        None => orchestration.role_of(chat).orchestrator_id().is_some(),
    }
}

/// A connector, by the id or name a run gave it, resolved as the pool
/// resolves it: its id, and its tool's read-only hint. `Err`: no such
/// connector here.
async fn connector(rpc: &EngineRpc, chat: &str, server: &str, tool: &str) -> Result<(String, Option<bool>), String> {
    let servers = rpc.mcp_servers().ok_or("this machine has no connectors")?;
    let pool = servers.pool();
    let id = pool.resolve_id(server)?;
    let scope = zeron_mcp::pool::SessionScope { chat_id: Some(chat.to_owned()), cwd: None, revocation: None };
    let read_only = zeron_mcp::ExternalMcpPool::list_tools(&*pool, &scope, Some(format!("id:{id}")), None, false)
        .await
        .ok()
        .and_then(|tools| tools.into_iter().find(|t| t.name == tool))
        .and_then(|t| t.read_only);
    Ok((id, read_only))
}

/// The level `governor`'s bot has for `tool` on connector `id`.
fn level_of(rpc: &EngineRpc, governor: &Governor, id: &str, tool: &str, read_only: Option<bool>, taint: Taint) -> Level {
    let defaults = rpc.orchestration().workspace().read_orchestration_with(|doc| doc.default_grants());
    Grants::effective(&defaults, &governor.bot.grants).level(id, tool, read_only, taint == Taint::External)
}

/// The gate's say on `chat`'s call of `tool` on `server` (`card`: a flow's
/// action step's card, whose result the call ends). Grants apply whether
/// Orchestrators is on or off; whatever can't be judged is refused.
pub(crate) async fn decide(
    orchestration: &Orchestration,
    chat: &str,
    server: &str,
    tool: &str,
    args: &Value,
    card: Option<&str>,
) -> zeron_mcp::Gate {
    match orchestration.rpc() {
        Some(rpc) => decide_on(&rpc, chat, server, tool, args, card, Taint::Person).await,
        None if governed(orchestration, chat) => zeron_mcp::Gate::Refuse("Zeron is stopping: a bot's calls wait for it".into()),
        None => zeron_mcp::Gate::Go,
    }
}

/// [`decide`], on `rpc`; `taint`: the run's, when the call is a flow's.
pub(crate) async fn decide_on(
    rpc: &EngineRpc,
    chat: &str,
    server: &str,
    tool: &str,
    args: &Value,
    card: Option<&str>,
    taint: Taint,
) -> zeron_mcp::Gate {
    let Some(governor) = governor(rpc, chat) else {
        return zeron_mcp::Gate::Go;
    };
    let (id, read_only) = match connector(rpc, chat, server, tool).await {
        Ok(found) => found,
        Err(why) => return zeron_mcp::Gate::Refuse(format!("{tool}: {why}")),
    };
    // A flow step that lists the connectors it may use uses only those.
    if let Some(uses) = step_connectors(rpc, chat, card)
        && !uses.iter().any(|c| *c == id)
    {
        return zeron_mcp::Gate::Refuse(format!("{tool}: this step may use only {}", uses.join(", ")));
    }
    match level_of(rpc, &governor, &id, tool, read_only, governor.taint.max(taint)) {
        Level::Allowed => zeron_mcp::Gate::Go,
        Level::Ask => match hold(rpc, chat, &governor.bot, &id, tool, args, card, Utc::now()) {
            Ok(said) => zeron_mcp::Gate::Held(said),
            Err(error) => zeron_mcp::Gate::Refuse(format!("{tool} asks the person first, and couldn't be held: {error}")),
        },
        Level::Off | Level::Other => zeron_mcp::Gate::Refuse(format!("{tool} on {server} is off for {}", governor.bot.name)),
    }
}

/// Whether `chat` (a bot's) mustn't be handed connector `server_id` to call
/// directly: some level of it asks or is off, which only a gated route
/// keeps.
pub(crate) fn withholds(rpc: &EngineRpc, chat: &str, server_id: &str) -> bool {
    let Some(governor) = governor(rpc, chat) else { return false };
    let defaults = rpc.orchestration().workspace().read_orchestration_with(|doc| doc.default_grants());
    Grants::effective(&defaults, &governor.bot.grants).restricts(server_id) || governor.taint == Taint::External
}

/// Whether `tool` of connector `server_id` is off for `chat` (a bot's): it
/// isn't offered.
pub(crate) fn off(rpc: &EngineRpc, chat: &str, server_id: &str, tool: &str, read_only: Option<bool>) -> bool {
    governor(rpc, chat).is_some_and(|g| matches!(level_of(rpc, &g, server_id, tool, read_only, g.taint), Level::Off | Level::Other))
}

/// `args` as the person is shown them: long texts cut.
fn preview(args: &Value) -> Value {
    match args {
        Value::String(s) if s.chars().count() > PREVIEW_MAX => Value::String(format!("{}…", s.chars().take(PREVIEW_MAX).collect::<String>())),
        Value::Array(items) => Value::Array(items.iter().map(preview).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), preview(v))).collect()),
        other => other.clone(),
    }
}

/// Keep `chat`'s call for the person: in its doc, and an Approval ask that
/// shows it. What the run is told.
#[allow(clippy::too_many_arguments)]
fn hold(
    rpc: &EngineRpc,
    chat: &str,
    bot: &Orchestrator,
    server: &str,
    tool: &str,
    args: &Value,
    card: Option<&str>,
    now: DateTime<Utc>,
) -> Result<String, String> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let label = format!("{tool} on {server}");
    let held = HeldAction {
        id: id.clone(),
        ask_id: format!("held-{id}"),
        bot_id: bot.id.clone(),
        card_id: card.map(str::to_owned),
        server: server.to_owned(),
        tool: tool.to_owned(),
        args: args.clone(),
        digest: digest(server, tool, args),
        connector: connector_mark(rpc, server),
        state: ActionState::Held,
        held_at: now,
        expires_at: now + HELD_FOR,
        resolution: None,
        outcome: None,
    };
    let handle = rpc.doc_host_ref().open(chat).map_err(|e| e.to_string())?;
    handle.doc().put_held_action(&held).map_err(|e| e.to_string())?;
    let ask = Ask {
        id: held.ask_id.clone(),
        from_chat: chat.to_owned(),
        orchestrator_id: Some(bot.id.clone()),
        item_id: card.map(str::to_owned),
        kind: AskKind::Approval,
        question: format!("Approve {label}?"),
        options: Vec::new(),
        urgent: false,
        state: AskState::Open,
        answer: None,
        created_at: now,
        answered_at: None,
        dump_id: None,
        route_id: None,
        quiet: false,
        origin: AskOrigin::Tool,
        turn_id: None,
        updated_at: None,
        escalated_at: None,
        answered_via: None,
        images: Vec::new(),
        recommendation: None,
        links: Vec::new(),
        context: None,
        deferred_until: None,
        action: Some(ActionHead {
            id: id.clone(),
            label: label.clone(),
            server: server.to_owned(),
            tool: tool.to_owned(),
            args_preview: preview(args),
            truncated: preview(args) != *args,
            exec_on: rpc.orchestration().device_id().to_owned(),
            expires_at: held.expires_at,
            digest: held.digest.clone(),
            state: ActionState::Held,
            outcome: None,
        }),
    };
    let orchestration = rpc.orchestration();
    orchestration.workspace().write_orchestration(|doc| doc.upsert_ask(&ask));
    orchestration.comms().say(CommKind::Ask, chat, YOU, &ask.question);
    Ok(format!(
        "Held for the person's approval: {label} (action {id}). It isn't sent until they approve it, and its result comes back to you then. Carry on with what doesn't depend on it, or end your turn."
    ))
}

/// What a connector is now (its configuration's revision): a call held
/// under another isn't run.
fn connector_mark(rpc: &EngineRpc, server: &str) -> String {
    rpc.mcp_servers().and_then(|m| m.config_revision(server)).map(|r| r.to_string()).unwrap_or_default()
}

impl EngineRpc {
    /// `resolveAction`: the person's answer to a held action, written beside
    /// it for its chat's host to apply (here, at once). Never an agent's,
    /// never from a Cloud session.
    pub(crate) fn resolve_action(
        &self,
        ask_id: &str,
        action_id: &str,
        seen: &str,
        verdict: ActionVerdict,
        args: Option<Value>,
        now: DateTime<Utc>,
    ) -> Result<Value, RpcError> {
        let device = match zeron_rpc::caller() {
            Caller::Local => self.orchestration().device_id().to_owned(),
            Caller::Peer { device: Some(device) } => device,
            _ => return Err(failed("Only the person approves a held action")),
        };
        if !person_device(self, &device) {
            return Err(failed("Only the person approves a held action, and never from a Cloud machine"));
        }
        let orchestration = self.orchestration();
        let ask = orchestration
            .workspace()
            .read_orchestration_with(|doc| doc.ask(ask_id))
            .ok_or_else(|| failed(format!("No ask {ask_id}")))?;
        let head = ask.action.as_ref().filter(|a| a.id == action_id).ok_or_else(|| failed("No such held action"))?;
        if head.state != ActionState::Held || ask.state != AskState::Open {
            return Err(failed("It isn't held any more"));
        }
        if head.digest != seen {
            return Err(failed("It changed since you saw it: look again"));
        }
        if head.expires_at <= now {
            return Err(failed("It expired"));
        }
        if let (ActionVerdict::Approve, Some(edited)) = (&verdict, &args)
            && !edited.is_object()
        {
            return Err(RpcError::BadParams("Edited arguments are an object".into()));
        }
        let handle = self.doc_host_ref().open(&ask.from_chat).map_err(|e| failed(e.to_string()))?;
        let mut held = handle.doc().held_action(action_id).ok_or_else(|| failed("Its call hasn't reached this device yet: try again in a moment"))?;
        if held.state != ActionState::Held || held.resolution.is_some() {
            return Err(failed("It was answered already"));
        }
        if held.ask_id != ask_id || digest(&held.server, &held.tool, &held.args) != seen {
            return Err(failed("It changed since you saw it: look again"));
        }
        held.resolution = Some(Resolution { ask_id: ask_id.to_owned(), seen: seen.to_owned(), verdict, args, by_device: device, at: now });
        handle.doc().put_held_action(&held).map_err(|e| failed(e.to_string()))?;
        if self.doc_host_ref().is_host(&ask.from_chat)
            && let Some(rpc) = orchestration.rpc()
        {
            let (chat, id) = (ask.from_chat.clone(), held.id.clone());
            orchestration.spawn(async move { apply(&rpc, &chat, &id, Utc::now()).await });
        }
        Ok(json!({ "id": action_id }))
    }

    /// `heldArgs`: a held action's whole arguments, for the person to read
    /// before approving what its preview cut.
    pub(crate) fn held_args(&self, ask_id: &str, action_id: &str) -> Result<Value, RpcError> {
        let ask = self
            .orchestration()
            .workspace()
            .read_orchestration_with(|doc| doc.ask(ask_id))
            .filter(|a| a.action.as_ref().is_some_and(|h| h.id == action_id))
            .ok_or_else(|| failed("No such held action"))?;
        let handle = self.doc_host_ref().open(&ask.from_chat).map_err(|e| failed(e.to_string()))?;
        let held = handle
            .doc()
            .held_action(action_id)
            .filter(|h| h.ask_id == ask_id)
            .ok_or_else(|| failed("Its call hasn't reached this device yet: try again in a moment"))?;
        Ok(json!({ "args": held.args, "digest": held.digest }))
    }

    /// `setGrants`: a bot's grants, or the account's defaults.
    pub(crate) fn set_grants(&self, bot: Option<&str>, grants: Grants, now: DateTime<Utc>) -> Result<Value, RpcError> {
        self.orchestration().workspace().write_orchestration(|doc| -> Result<(), RpcError> {
            match bot {
                None => doc.set_default_grants(&grants),
                Some(id) => {
                    let mut row = doc
                        .orchestrator(id)
                        .filter(|o| o.kind == OrchestratorKind::Standard)
                        .ok_or_else(|| failed(format!("No bot {id}")))?;
                    row.grants = grants;
                    row.updated_at = now;
                    doc.upsert_orchestrator(&row);
                }
            }
            Ok(())
        })?;
        Ok(json!({}))
    }
}

/// Whether `device` is one of the person's own: this one, or a device row
/// that isn't a Cloud machine (by its id, platform or capabilities, as the
/// engine tells Cloud devices everywhere). An unknown device isn't.
pub(crate) fn person_device(rpc: &EngineRpc, device: &str) -> bool {
    let here = rpc.orchestration().device_id();
    let rows = rpc.workspace_host().read_devices().unwrap_or_default();
    let row = rows.iter().find(|d| d.id == device);
    let cloud = |d: &zeron_proto::Device| {
        zeron_proto::is_cloud_device(&d.id, &d.platform)
            || d.capabilities.iter().any(|c| c == zeron_proto::CLOUD_SESSION_CAPABILITY || c == zeron_proto::CLOUD_ACCOUNT_CAPABILITY)
    };
    if zeron_proto::is_cloud_device(device, "") || row.is_some_and(cloud) {
        return false;
    }
    // (This machine: the person's, unless it is a Cloud machine itself.)
    if device == here {
        return !zeron_proto::is_cloud_device(here, "") && !rows.iter().any(|d| d.id == here && cloud(d));
    }
    row.is_some()
}

/// Held actions are claimed one at a time: a claim reads and writes the
/// held call with nothing awaited between.
static CLAIMS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// What a claim found to do.
enum Claimed {
    /// Run it: claimed Running, its resolution with it.
    Run(HeldAction, Resolution),
    /// Close it as it is (expired, refused, sent back, dismissed).
    Close(HeldAction, ActionState, String, Option<Resolution>),
}

/// Claim held action `id` of `chat` (its host's): every check that needs
/// nothing awaited, and Held → Running for an approval, in one step, so it
/// is applied once whoever gets here first. `None`: nothing to do (yet).
fn claim(rpc: &EngineRpc, chat: &str, id: &str, now: DateTime<Utc>) -> Option<Claimed> {
    let _one = CLAIMS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let handle = rpc.doc_host_ref().open(chat).ok()?;
    let mut action = handle.doc().held_action(id).filter(|a| a.state == ActionState::Held)?;
    let close = |action: HeldAction, state, why: &str, r: Option<Resolution>| Some(Claimed::Close(action, state, why.to_owned(), r));
    let Some(resolution) = action.resolution.clone() else {
        return (action.expires_at <= now).then(|| close(action, ActionState::Expired, "It expired before it was approved", None)).flatten();
    };
    let bot = rpc.orchestration().orchestrator(&action.bot_id);
    let why = if action.expires_at <= now {
        Some((ActionState::Expired, "It expired before it was approved"))
    } else if resolution.ask_id != action.ask_id || resolution.seen != digest(&action.server, &action.tool, &action.args) {
        Some((ActionState::Refused, "What was approved isn't this call"))
    } else if !person_device(rpc, &resolution.by_device) {
        Some((ActionState::Refused, "It wasn't approved from one of the person's own devices"))
    } else if !bot.as_ref().is_some_and(|b| !b.paused && !b.archived) {
        Some((ActionState::Refused, "Its bot is paused"))
    } else if connector_mark(rpc, &action.server) != action.connector {
        Some((ActionState::Refused, "Its connector changed since it was held"))
    } else {
        None
    };
    if let Some((state, why)) = why {
        return close(action, state, why, Some(resolution));
    }
    match &resolution.verdict {
        ActionVerdict::Approve => {
            action.state = ActionState::Running;
            handle.doc().put_held_action(&action).ok()?;
            Some(Claimed::Run(action, resolution))
        }
        ActionVerdict::SendBack { words } => close(action, ActionState::Refused, &format!("Sent back: {}", words.trim()), Some(resolution)),
        ActionVerdict::Dismiss => close(action, ActionState::Refused, "Dismissed: don't send it", Some(resolution)),
    }
}

/// Apply the person's answers to the held actions of chats hosted here, and
/// expire those left too long. Run by the host's timer.
pub(crate) async fn apply_resolutions(orchestration: &Orchestration, rpc: &EngineRpc, now: DateTime<Utc>) {
    let held: Vec<(String, String)> = orchestration.scan(|s| {
        s.asks
            .iter()
            .filter(|a| a.state == AskState::Open)
            .filter_map(|a| a.action.as_ref().filter(|h| h.state == ActionState::Held).map(|h| (a.from_chat.clone(), h.id.clone())))
            .collect()
    });
    for (chat, id) in held {
        if rpc.doc_host_ref().is_host(&chat) {
            apply(rpc, &chat, &id, now).await;
        }
    }
}

/// A held action left Running by a restart (its call cut off): failed, its
/// ask closed. Run once as the host starts.
pub(crate) async fn fail_interrupted(orchestration: &Orchestration, rpc: &EngineRpc) {
    let running: Vec<(String, String)> = orchestration.scan(|s| {
        s.asks
            .iter()
            .filter_map(|a| a.action.as_ref().filter(|h| h.state == ActionState::Running).map(|h| (a.from_chat.clone(), h.id.clone())))
            .collect()
    });
    for (chat, id) in running {
        if !rpc.doc_host_ref().is_host(&chat) {
            continue;
        }
        let found = rpc.doc_host_ref().open(&chat).ok().and_then(|h| h.doc().held_action(&id));
        if let Some(mut action) = found.filter(|a| a.state == ActionState::Running) {
            let resolution = action.resolution.clone();
            let why = "Zeron stopped while it ran: it may or may not have gone through";
            finish(rpc, &chat, &mut action, ActionState::Failed, why, resolution.as_ref()).await;
        }
    }
}

/// Apply held action `id` of `chat` on its host: claimed (checked, once),
/// then its grant checked again and run, or closed as the claim found.
async fn apply(rpc: &EngineRpc, chat: &str, id: &str, now: DateTime<Utc>) {
    let (mut action, resolution) = match claim(rpc, chat, id, now) {
        None => return,
        Some(Claimed::Close(mut action, state, why, resolution)) => {
            finish(rpc, chat, &mut action, state, &why, resolution.as_ref()).await;
            return;
        }
        Some(Claimed::Run(action, resolution)) => (action, resolution),
    };
    set_head(rpc.orchestration(), &action, None, now);
    let level = match governor(rpc, chat) {
        Some(g) => match connector(rpc, chat, &format!("id:{}", action.server), &action.tool).await {
            Ok((id, read_only)) => level_of(rpc, &g, &id, &action.tool, read_only, Taint::Person),
            Err(_) => Level::Off,
        },
        None => Level::Off,
    };
    if !matches!(level, Level::Ask | Level::Allowed) {
        finish(rpc, chat, &mut action, ActionState::Refused, "It isn't allowed any more", Some(&resolution)).await;
        return;
    }
    let Some(servers) = rpc.mcp_servers() else {
        finish(rpc, chat, &mut action, ActionState::Failed, "This machine has no connectors", Some(&resolution)).await;
        return;
    };
    let args = resolution.args.clone().unwrap_or_else(|| action.args.clone());
    let scope = zeron_mcp::pool::SessionScope { chat_id: Some(chat.to_owned()), cwd: None, revocation: None };
    let called = zeron_mcp::ExternalMcpPool::call_tool(&*servers.pool(), &scope, format!("id:{}", action.server), action.tool.clone(), args).await;
    let (state, said) = match called {
        Ok(result) => {
            let text: Vec<&str> = result.content.iter().filter_map(|c| c["text"].as_str()).collect();
            let text = if text.is_empty() { "Done".to_owned() } else { text.join("\n") };
            if result.is_error { (ActionState::Failed, text) } else { (ActionState::Done, text) }
        }
        Err(error) => (ActionState::Failed, error),
    };
    finish(rpc, chat, &mut action, state, &said, Some(&resolution)).await;
}

/// `action`'s ask head as it now stands.
fn set_head(orchestration: &Orchestration, action: &HeldAction, closed: Option<(&str, bool)>, now: DateTime<Utc>) {
    orchestration.workspace().write_orchestration(|doc| {
        let Some(mut ask) = doc.ask(&action.ask_id) else { return };
        if let Some(head) = ask.action.as_mut() {
            head.state = action.state;
            head.outcome = action.outcome.clone();
        }
        if let Some((answer, by_person)) = closed {
            ask.state = AskState::Answered;
            ask.answer = Some(answer.to_owned());
            ask.answered_at = Some(now);
            ask.answered_via = Some(if by_person {
                zeron_proto::orchestration::AnswerVia::Person
            } else {
                zeron_proto::orchestration::AnswerVia::Resolved
            });
        }
        doc.upsert_ask(&ask);
    });
}

/// `action` ended `state`, with `said`: kept in its doc (the audit line),
/// its ask closed, and the run's chat told (a flow's step ended instead).
async fn finish(rpc: &EngineRpc, chat: &str, action: &mut HeldAction, state: ActionState, said: &str, resolution: Option<&Resolution>) {
    let orchestration = rpc.orchestration();
    let now = Utc::now();
    action.state = state;
    action.outcome = Some(one_line(said, 400));
    if let Ok(handle) = rpc.doc_host_ref().open(chat) {
        let _ = handle.doc().put_held_action(action);
    }
    // (What ended a while ago is let go of: the chat keeps its newest.)
    if let Ok(handle) = rpc.doc_host_ref().open(chat) {
        let _ = handle.doc().prune_held(now, zeron_doc::PRUNE_AFTER_DAYS);
    }
    let edited = resolution.is_some_and(|r| r.args.is_some());
    let answer = match (resolution.map(|r| &r.verdict), state) {
        (Some(ActionVerdict::Approve), ActionState::Done) => if edited { "Approved, edited" } else { "Approved" },
        (Some(ActionVerdict::Approve), _) => "Approved, didn't go through",
        (Some(ActionVerdict::SendBack { .. }), _) => "Sent back",
        (Some(ActionVerdict::Dismiss), _) => "Dismissed",
        (None, _) => "Expired",
    };
    set_head(orchestration, action, Some((answer, resolution.is_some())), now);
    let label = format!("{} on {}", action.tool, action.server);
    orchestration.comms().say(CommKind::Answer, YOU, chat, &format!("{answer}: {label}"));
    // A flow's action step: its result ends the step.
    if let Some(card) = &action.card_id {
        let done = state == ActionState::Done;
        let report = Report {
            id: uuid::Uuid::new_v4().simple().to_string(),
            orchestrator_id: action.bot_id.clone(),
            from_chat: action.bot_id.clone(),
            item_id: Some(card.clone()),
            state: if done { ReportState::Done } else { ReportState::Failed },
            summary: one_line(said, 140),
            detail: said.to_owned(),
            links: Vec::new(),
            progress: None,
            at: now,
            result: done.then_some(FlowResult::Pass),
        };
        rpc.flow_on_report(&report);
        return;
    }
    let told = format!("[{answer}: {label} (action {})] {}", action.id, one_line(said, 2000));
    let said = zeron_doc::Injected::answer(&action.ask_id, chat, None, false);
    if let Err(error) = deliver(rpc, chat, &told, None, When::Next, Some(said)) {
        tracing::warn!(%chat, %error, "held action: its result wasn't sent back");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_will_be_sent_is_shown_cut() {
        let long = "x".repeat(1000);
        let shown = preview(&json!({ "to": "ana@example.com", "body": long, "cc": [long] }));
        assert_eq!(shown["to"], "ana@example.com");
        assert_eq!(shown["body"].as_str().unwrap().chars().count(), PREVIEW_MAX + 1);
        assert!(shown["cc"][0].as_str().unwrap().ends_with('…'));
    }
}
