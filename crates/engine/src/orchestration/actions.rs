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
}

/// The bot whose grants `chat`'s runs work under: its own row, or its
/// crew's orchestrator.
fn bot_of(orchestration: &Orchestration, chat: &str) -> Option<Orchestrator> {
    let id = match orchestration.role_of(chat) {
        super::ChatRole::Orchestrator { id } | super::ChatRole::Crew { orchestrator_id: id, .. } => id,
        _ => return None,
    };
    orchestration.orchestrator(&id).filter(|o| o.kind == OrchestratorKind::Standard)
}

/// A connector, by the id or the name a run gave it: its id, and its
/// tool's read-only hint.
async fn connector(rpc: &EngineRpc, chat: &str, server: &str, tool: &str) -> (String, Option<bool>) {
    let Some(servers) = rpc.mcp_servers() else { return (server.to_owned(), None) };
    let pool = servers.pool();
    let id = zeron_mcp::ExternalMcpPool::list_servers(&*pool)
        .await
        .into_iter()
        .find(|s| s.id == server || s.name == server)
        .map_or_else(|| server.to_owned(), |s| s.id);
    let scope = zeron_mcp::pool::SessionScope { chat_id: Some(chat.to_owned()), cwd: None, revocation: None };
    let read_only = zeron_mcp::ExternalMcpPool::list_tools(&*pool, &scope, Some(server.to_owned()), None, false)
        .await
        .ok()
        .and_then(|tools| tools.into_iter().find(|t| t.name == tool))
        .and_then(|t| t.read_only);
    (id, read_only)
}

/// Whether `chat`'s current turn carries an outside event.
fn tainted(rpc: &EngineRpc, chat: &str) -> bool {
    let Ok(handle) = rpc.doc_host_ref().open(chat) else { return false };
    let Ok(entries) = handle.doc().read_entries_shared() else { return false };
    entries
        .iter()
        .rev()
        .find(|e| e.role == zeron_doc::MessageRole::User)
        .is_some_and(|e| {
            e.parts.iter().any(|p| {
                matches!(p, zeron_doc::MessagePart::Injected { injected, .. } if injected.taint.as_deref() == Some(zeron_doc::injected::EXTERNAL))
            })
        })
}

/// The level of `tool` on `server` for `bot`, as its run in `chat` meets it.
async fn level_for(rpc: &EngineRpc, chat: &str, bot: &Orchestrator, server: &str, tool: &str) -> (String, Level) {
    let (id, read_only) = connector(rpc, chat, server, tool).await;
    let defaults = rpc.orchestration().workspace().read_orchestration_with(|doc| doc.default_grants());
    let level = Grants::effective(&defaults, &bot.grants).level(&id, tool, read_only, tainted(rpc, chat));
    (id, level)
}

/// The gate's say on `chat`'s call of `tool` on `server` (`card`: a flow's
/// action step's card, whose result the call ends).
pub(crate) async fn decide(
    orchestration: &Orchestration,
    chat: &str,
    server: &str,
    tool: &str,
    args: &Value,
    card: Option<&str>,
) -> zeron_mcp::Gate {
    if !orchestration.is_on() || bot_of(orchestration, chat).is_none() {
        return zeron_mcp::Gate::Go;
    }
    match orchestration.rpc() {
        Some(rpc) => decide_on(&rpc, chat, server, tool, args, card).await,
        None => zeron_mcp::Gate::Refuse("Zeron is stopping: a bot's calls wait for it".into()),
    }
}

/// [`decide`], on `rpc`.
pub(crate) async fn decide_on(
    rpc: &EngineRpc,
    chat: &str,
    server: &str,
    tool: &str,
    args: &Value,
    card: Option<&str>,
) -> zeron_mcp::Gate {
    let orchestration = rpc.orchestration();
    if !orchestration.is_on() {
        return zeron_mcp::Gate::Go;
    }
    let Some(bot) = bot_of(orchestration, chat) else {
        return zeron_mcp::Gate::Go;
    };
    let (id, level) = level_for(rpc, chat, &bot, server, tool).await;
    match level {
        Level::Allowed => zeron_mcp::Gate::Go,
        Level::Ask => match hold(rpc, chat, &bot, &id, tool, args, card, Utc::now()) {
            Ok(said) => zeron_mcp::Gate::Held(said),
            Err(error) => zeron_mcp::Gate::Refuse(format!("{tool} asks the person first, and couldn't be held: {error}")),
        },
        Level::Off | Level::Other => zeron_mcp::Gate::Refuse(format!("{tool} on {server} is off for {}", bot.name)),
    }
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
            Caller::Peer { device: Some(device) } if !zeron_proto::is_cloud_device(&device, "") => device,
            _ => return Err(failed("Only the person approves a held action, and never from a Cloud session")),
        };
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
        held.resolution = Some(Resolution { verdict, args, by_device: device, at: now });
        handle.doc().put_held_action(&held).map_err(|e| failed(e.to_string()))?;
        if self.doc_host_ref().is_host(&ask.from_chat)
            && let Some(rpc) = orchestration.rpc()
        {
            let chat = ask.from_chat.clone();
            orchestration.spawn(async move { apply(&rpc, &chat, held).await });
        }
        Ok(json!({ "id": action_id }))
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

/// Apply the person's answers to the held actions of chats hosted here, and
/// expire those left too long. Run by the host's timer.
pub(crate) async fn apply_resolutions(orchestration: &Orchestration, rpc: &EngineRpc, now: DateTime<Utc>) {
    let held: Vec<(String, String, bool)> = orchestration.scan(|s| {
        s.asks
            .iter()
            .filter(|a| a.state == AskState::Open)
            .filter_map(|a| a.action.as_ref().filter(|h| h.state == ActionState::Held).map(|h| (a.from_chat.clone(), h.id.clone(), h.expires_at <= now)))
            .collect()
    });
    for (chat, id, expired) in held {
        if !rpc.doc_host_ref().is_host(&chat) {
            continue;
        }
        let Some(action) = rpc.doc_host_ref().open(&chat).ok().and_then(|h| h.doc().held_action(&id)) else { continue };
        if action.state != ActionState::Held {
            continue;
        }
        if action.resolution.is_some() || expired {
            apply(rpc, &chat, action).await;
        }
    }
}

/// Apply `action`'s resolution on its chat's host: checked again, then run,
/// sent back or dismissed (or expired); the ask closed, the run's chat told.
async fn apply(rpc: &EngineRpc, chat: &str, mut action: HeldAction) {
    let orchestration = rpc.orchestration();
    let Ok(handle) = rpc.doc_host_ref().open(chat) else { return };
    // (Read again: applied once, whoever got here first.)
    match handle.doc().held_action(&action.id) {
        Some(now_held) if now_held.state == ActionState::Held => action = now_held,
        _ => return,
    }
    let now = Utc::now();
    let bot = orchestration.orchestrator(&action.bot_id);
    let refused = if action.expires_at <= now {
        Some((ActionState::Expired, "It expired before it was approved".to_owned()))
    } else if action.digest != digest(&action.server, &action.tool, &action.args) {
        Some((ActionState::Refused, "The call changed after it was held".to_owned()))
    } else if !bot.as_ref().is_some_and(|b| !b.paused && !b.archived) {
        Some((ActionState::Refused, "Its bot is paused".to_owned()))
    } else if connector_mark(rpc, &action.server) != action.connector {
        Some((ActionState::Refused, "Its connector changed since it was held".to_owned()))
    } else {
        None
    };
    let Some(resolution) = action.resolution.clone() else {
        if let Some((state, why)) = refused.filter(|(s, _)| *s == ActionState::Expired) {
            finish(rpc, chat, &mut action, state, &why, None).await;
        }
        return;
    };
    if let Some((state, why)) = refused {
        finish(rpc, chat, &mut action, state, &why, Some(&resolution)).await;
        return;
    }
    match &resolution.verdict {
        ActionVerdict::Approve => {
            let level = match &bot {
                Some(bot) => level_for(rpc, chat, bot, &action.server, &action.tool).await.1,
                None => Level::Off,
            };
            if !matches!(level, Level::Ask | Level::Allowed) {
                finish(rpc, chat, &mut action, ActionState::Refused, "It isn't allowed any more", Some(&resolution)).await;
                return;
            }
            let args = resolution.args.clone().unwrap_or_else(|| action.args.clone());
            action.state = ActionState::Running;
            let _ = handle.doc().put_held_action(&action);
            set_head(orchestration, &action, None, now);
            let Some(servers) = rpc.mcp_servers() else {
                finish(rpc, chat, &mut action, ActionState::Failed, "This machine has no connectors", Some(&resolution)).await;
                return;
            };
            let scope = zeron_mcp::pool::SessionScope { chat_id: Some(chat.to_owned()), cwd: None, revocation: None };
            let called = zeron_mcp::ExternalMcpPool::call_tool(&*servers.pool(), &scope, action.server.clone(), action.tool.clone(), args).await;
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
        ActionVerdict::SendBack { words } => {
            let said = format!("Sent back: {}", words.trim());
            finish(rpc, chat, &mut action, ActionState::Refused, &said, Some(&resolution)).await;
        }
        ActionVerdict::Dismiss => {
            finish(rpc, chat, &mut action, ActionState::Refused, "Dismissed: don't send it", Some(&resolution)).await;
        }
    }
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
