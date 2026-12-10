//! A crew thread's message to its own orchestrator is a report, never a user
//! turn: whatever path sends it (Zeron's `send_message`, a queued row, a raw
//! `QueueCommand`), it's filed as a `message` report (the first line its
//! summary, the whole text its detail). This keeps older prompts and agents
//! that `send_message` their orchestrator working without the spam.

use serde_json::{Value, json};
use zeron_rpc::{Caller, RpcError, RpcReply, methods};

use super::EngineRpc;
use crate::orchestration::report::{file_report_for, message_report};

/// The text an agent's send carries to `chatId`, when `method` sends one.
fn sent_text(method: &str, params: &Value) -> Option<String> {
    let text = match method {
        methods::QUEUE_MESSAGE => params["text"].as_str(),
        methods::QUEUE_COMMAND => match params["command"]["kind"].as_str() {
            Some("run") => params["command"]["request"]["prompt"].as_str(),
            Some("steer") => params["command"]["prompt"].as_str(),
            _ => None,
        },
        _ => None,
    }?;
    // The sender's own routing header (the MCP writes one) isn't the message.
    let body = match zeron_proto::agent_messages::agent_message_sender(text) {
        Some((_, body)) => body,
        None => text,
    };
    Some(body.to_owned())
}

/// The crew rules each thread was last sent, by thread: a thread is sent
/// its rules again only when they changed.
fn rules_sent() -> &'static std::sync::Mutex<std::collections::HashMap<String, u64>> {
    static SENT: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, u64>>> =
        std::sync::OnceLock::new();
    SENT.get_or_init(Default::default)
}

fn rules_hash(rules: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    rules.trim().hash(&mut h);
    h.finish()
}

/// Where a send's text sits in its params.
fn text_slot<'a>(method: &str, params: &'a mut Value) -> Option<&'a mut Value> {
    match method {
        methods::QUEUE_MESSAGE => Some(&mut params["text"]),
        methods::QUEUE_COMMAND => match params["command"]["kind"].as_str() {
            Some("run") => Some(&mut params["command"]["request"]["prompt"]),
            Some("steer") => Some(&mut params["command"]["prompt"]),
            _ => None,
        },
        _ => None,
    }
}

/// A mention a send raises, sent once the send is made.
pub(super) struct Mention {
    trigger: zeron_proto::orchestration::Trigger,
    bot: zeron_proto::orchestration::Orchestrator,
    by: String,
    event: String,
    taint: crate::orchestration::actions::Taint,
    hops: u8,
}

/// What an agent's send becomes ([`EngineRpc::bot_send`]).
pub(super) enum BotSend {
    /// Sent, with the engine's mark, its text as it now reads when changed.
    Send { mark: Option<zeron_doc::Injected>, text: Option<String> },
    /// Kept in the paused receiver's queue, with its mark.
    Held { mark: Option<zeron_doc::Injected> },
    /// The receiver's flow started instead (`{ run }`).
    Flow(Box<Value>),
}

/// The most messages one bot sends another in an hour.
pub(super) const PAIR_PER_HOUR: usize = 20;

/// Count a message from bot `from` to bot `to` at `now`: false when the
/// last hour's are at [`PAIR_PER_HOUR`] already (this one isn't counted).
/// Kept in the sender bot's chat doc, so a restart doesn't reset it.
fn pair_sent(rpc: &EngineRpc, from: &str, to: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(handle) = rpc.doc_host_ref().open(from) else { return false };
    let hour_ago = (now - chrono::Duration::hours(1)).timestamp_millis();
    let mut times = handle.doc().pair_sends(to);
    times.retain(|t| *t > hour_ago);
    if times.len() >= PAIR_PER_HOUR {
        return false;
    }
    times.push(now.timestamp_millis());
    handle.doc().set_pair_sends(to, &times).is_ok()
}

impl EngineRpc {
    /// The mention events a send will raise (`[title](zeron-chat:id)` of a
    /// bot with a mention trigger), sent with [`Self::send_mentions`] once
    /// the send is made. A sender a bot governs mentions only the bots its
    /// grants let it message, within the hop cap; a bot past its fuses, or
    /// whose trigger's rule doesn't let the mention through, isn't sent it.
    pub(super) fn mentions_in(&self, method: &str, params: &Value) -> Vec<Mention> {
        use crate::orchestration::{actions, wake};
        use zeron_proto::orchestration::{OrchestratorKind, TriggerSource};
        let (Some(target), Some(text)) = (params["chatId"].as_str(), sent_text(method, params)) else {
            return Vec::new();
        };
        let links = zeron_proto::chat_mentions::chat_mention_links(&text);
        if links.is_empty() {
            return Vec::new();
        }
        let caller = match zeron_rpc::caller() {
            Caller::Agent { chat: Some(chat) } => Some(chat),
            _ => None,
        };
        let sender = match caller.as_deref().map(|c| actions::governor(self, c)) {
            Some(Err(_)) => return Vec::new(),
            Some(Ok(sender)) => sender,
            None => None,
        };
        let mine = match caller.as_deref().map(|c| actions::owner(self, c)) {
            Some(Err(_)) => return Vec::new(),
            Some(Ok(mine)) => mine.map(|m| m.id),
            None => None,
        };
        let (taint, hops) = match (&caller, &sender) {
            (Some(chat), Some(s)) => (s.taint.max(actions::Taint::Agent), wake::hops_of(self, chat).saturating_add(1)),
            (Some(chat), None) => (actions::Taint::Agent, wake::hops_of(self, chat).saturating_add(1)),
            (None, _) => (actions::Taint::Person, 0),
        };
        let place = self.workspace_host().chat(target).ok().flatten().and_then(|c| c.title).unwrap_or_else(|| target.to_owned());
        let event = format!("[Mentioned in {place}] {}", zeron_proto::orchestration::prompt_text::one_line(&text, 400));
        let payload = serde_json::json!({ "by": caller, "chat": target, "text": text });
        let orchestration = self.orchestration();
        let defaults = orchestration.workspace().read_orchestration_with(|doc| doc.default_grants());
        let triggers = orchestration.scan(|s| s.triggers.clone());
        let now = chrono::Utc::now();
        let mut out = Vec::new();
        for link in links {
            if link.chat_id == target || caller.as_deref() == Some(link.chat_id.as_str()) {
                continue;
            }
            let Some(bot) = orchestration.orchestrator(&link.chat_id).filter(|o| o.kind == OrchestratorKind::Standard) else {
                continue;
            };
            if let Some(s) = sender.as_ref().filter(|_| mine.as_deref() != Some(bot.id.as_str()))
                && (!s.grants(&defaults).message.allows(&bot.id) || hops > wake::MAX_HOPS)
            {
                continue;
            }
            if wake::refusal(orchestration, self, &bot, &TriggerSource::Mention, now).is_some() {
                continue;
            }
            for trigger in triggers.iter().filter(|t| t.bot_id == bot.id && t.enabled && matches!(t.source, TriggerSource::Mention)) {
                if trigger.gate.as_ref().is_none_or(|g| g.passes(&payload)) {
                    out.push(Mention { trigger: trigger.clone(), bot: bot.clone(), by: target.to_owned(), event: event.clone(), taint, hops });
                }
            }
        }
        out
    }

    /// The mention events of a send that was made.
    pub(super) fn send_mentions(&self, mentions: Vec<Mention>) {
        for m in mentions {
            if let Err(error) = crate::orchestration::wake::send_event(self, &m.trigger, &m.bot, &m.by, &m.event, m.taint.word(), m.hops) {
                tracing::warn!(trigger = %m.trigger.id, %error, "mention not sent to its bot");
            }
        }
    }

    /// What an agent's send of `text` to `target` becomes when bots govern
    /// the sender's turn (its own chat, its crew, a chat below it, or a turn
    /// a bot's message started): marked with who sent it, the bots that
    /// govern it and how far it is trusted, whatever chat it goes to, the
    /// sender's own included, so the turn it starts answers to them too; and
    /// how many messages between bots led to it. To another bot it must be
    /// allowed by the senders' message grant, within
    /// [`MAX_HOPS`](crate::orchestration::wake::MAX_HOPS) in a row and
    /// [`PAIR_PER_HOUR`] an hour between the two, and within the receiver's
    /// fuses; a receiver that is paused keeps it, marked, until it is
    /// resumed; its message trigger (past its rule) starts its flow, or puts
    /// its prompt first. Every other send goes as it is.
    pub(super) fn bot_send(&self, target: &str, text: &str) -> Result<BotSend, RpcError> {
        use crate::orchestration::{actions, wake};
        use zeron_proto::orchestration::{TriggerSource, TriggerThen};
        let Caller::Agent { chat: Some(caller) } = zeron_rpc::caller() else {
            return Ok(BotSend::Send { mark: None, text: None });
        };
        let refuse = |why: String| Err(RpcError::Failed(why));
        let sender = match actions::governor(self, &caller) {
            Ok(Some(sender)) => sender,
            Ok(None) => return Ok(BotSend::Send { mark: None, text: None }),
            Err(why) => return refuse(format!("Refused: {why}")),
        };
        let taint = sender.taint.max(actions::Taint::Agent);
        let mark = |hops: u8| {
            let mut mark = zeron_doc::Injected::bot_message(&caller, hops);
            mark.taint = Some(taint.word().to_owned());
            mark.bots = sender.ids();
            mark
        };
        // (Its own chat: the next turn answers to the same bots; no hop.)
        if caller == target {
            return Ok(BotSend::Send { mark: Some(mark(wake::hops_of(self, &caller))), text: None });
        }
        let hops = wake::hops_of(self, &caller).saturating_add(1);
        // (Another bot is any but the sender's own: one whose message
        // started this turn too is still another, its cap and fuses hold.)
        let (mine, to) = match (actions::owner(self, &caller), actions::owner(self, target)) {
            (Ok(mine), Ok(to)) => (mine, to),
            (Err(why), _) | (_, Err(why)) => return refuse(format!("Refused: {why}")),
        };
        let to = to.filter(|b| mine.as_ref().is_none_or(|m| m.id != b.id));
        let Some(to) = to else {
            return Ok(BotSend::Send { mark: Some(mark(hops)), text: None });
        };
        let orchestration = self.orchestration();
        let defaults = orchestration.workspace().read_orchestration_with(|doc| doc.default_grants());
        if !sender.grants(&defaults).message.allows(&to.id) {
            return refuse(format!("{} may not message {}: what it may use says so", sender.bot().name, to.name));
        }
        if hops > wake::MAX_HOPS {
            return refuse(format!(
                "Refused: {} messages between bots in a row already. Finish your turn, or ask the person.",
                wake::MAX_HOPS
            ));
        }
        let now = chrono::Utc::now();
        let source = TriggerSource::Message { from: Some(sender.bot().id.clone()) };
        if let Some(why) = wake::refusal(orchestration, self, &to, &source, now).filter(|why| why != "paused") {
            return refuse(format!("{} isn't taking messages now: {why}", to.name));
        }
        if !pair_sent(self, &sender.bot().id, &to.id, now) {
            return refuse(format!("Refused: {} has sent {} {PAIR_PER_HOUR} messages this hour.", sender.bot().name, to.name));
        }
        if to.paused && target == to.id {
            return Ok(BotSend::Held { mark: Some(mark(hops)) });
        }
        // (The sender's own words, not the header the MCP writes on them.)
        let body = zeron_proto::agent_messages::agent_message_sender(text).map_or(text, |(_, body)| body);
        let from = sender.bot().id.clone();
        let payload = serde_json::json!({ "from": from, "chat": caller, "text": body });
        let trigger = orchestration.scan(|s| {
            s.triggers
                .iter()
                .find(|t| {
                    t.bot_id == to.id
                        && t.enabled
                        && matches!(&t.source, TriggerSource::Message { from: f } if f.as_deref().is_none_or(|f| sender.has(f)))
                        && t.gate.as_ref().is_none_or(|g| g.passes(&payload))
                })
                .cloned()
        });
        let Some(trigger) = trigger else { return Ok(BotSend::Send { mark: Some(mark(hops)), text: None }) };
        Ok(match &trigger.then {
            TriggerThen::StartFlow { flow_id } => {
                let by = zeron_proto::orchestration::flow::StartedBy::Trigger { id: trigger.id.clone() };
                let result = self.start_flow(&to.id, Some(flow_id), body, by, taint);
                let recorded = match &result {
                    Ok(_) => zeron_proto::orchestration::TriggerResult::Fired,
                    Err(e) => zeron_proto::orchestration::TriggerResult::Skipped { reason: e.to_string() },
                };
                wake::record(orchestration, &trigger, &recorded, body, now);
                BotSend::Flow(Box::new(result?))
            }
            then => {
                let prompt = match then {
                    TriggerThen::Wake { prompt } if !prompt.trim().is_empty() => Some(format!("{}\n\n{text}", prompt.trim())),
                    _ => None,
                };
                let mut stamp = zeron_doc::Injected::trigger(&trigger.id, Some(&caller), taint.word(), hops);
                stamp.bots = sender.ids();
                BotSend::Send { mark: Some(stamp), text: prompt }
            }
        })
    }

    /// An agent's message to another chat, for the comms feed.
    pub(super) fn note_agent_message(&self, method: &str, params: &Value) {
        let Caller::Agent { chat: Some(caller) } = zeron_rpc::caller() else {
            return;
        };
        let (Some(target), Some(text)) = (params["chatId"].as_str(), sent_text(method, params)) else {
            return;
        };
        if target == caller {
            return;
        }
        let summary = zeron_proto::orchestration::prompt_text::one_line(&text, 140);
        self.orchestration()
            .comms()
            .say(zeron_proto::orchestration::CommKind::Message, &caller, target, &summary);
    }

    /// An orchestrator's send to a thread in its own crew starts with its
    /// crew rules (`[Crew rules from <name>]`) the first time, and again
    /// whenever they change.
    pub(super) fn with_crew_rules(&self, method: &str, params: &mut Value) {
        let Caller::Agent { chat: Some(caller) } = zeron_rpc::caller() else {
            return;
        };
        let Some(target) = params["chatId"].as_str().map(str::to_owned) else {
            return;
        };
        let orchestration = self.orchestration();
        let Some(orchestrator) = orchestration.orchestrator(&caller) else {
            return;
        };
        if orchestrator.crew_rules.trim().is_empty()
            || orchestration.crew_of(&target).is_none_or(|m| m.orchestrator_id != caller)
        {
            return;
        }
        let Some(slot) = text_slot(method, params) else { return };
        let Some(text) = slot.as_str() else { return };
        let hash = rules_hash(&orchestrator.crew_rules);
        {
            let mut sent = rules_sent().lock().unwrap_or_else(|e| e.into_inner());
            if sent.get(&target) == Some(&hash) {
                return;
            }
            sent.insert(target.clone(), hash);
        }
        // Under the sender's own header (the gate writes it afresh).
        let body = match zeron_proto::agent_messages::agent_message_sender(text) {
            Some((sender, body)) if sender.chat_id == caller => body,
            _ => text,
        };
        let rules = zeron_proto::orchestration::role_prompts::crew_rules_block(&orchestrator.name, &orchestrator.crew_rules);
        *slot = json!(format!("{rules}{body}"));
    }

    /// `Some(reply)` when this call is an agent's run or steer of a thread
    /// whose card the person paused: queued instead, its queue held until
    /// they resume the card. A queued message only has its queue held.
    pub(super) fn held_for_paused_card(&self, method: &str, params: &Value) -> Result<Option<RpcReply>, RpcError> {
        if !matches!(method, methods::QUEUE_MESSAGE | methods::QUEUE_COMMAND) {
            return Ok(None);
        }
        let Caller::Agent { chat: Some(_) } = zeron_rpc::caller() else {
            return Ok(None);
        };
        let Some(target) = params["chatId"].as_str() else {
            return Ok(None);
        };
        let Some(card) = crate::orchestration::board_checks::paused_card_of(self.orchestration(), target) else {
            return Ok(None);
        };
        let Some(text) = text_slot(method, &mut params.clone()).and_then(|v| v.as_str().map(str::to_owned)) else {
            return Ok(None);
        };
        self.doc_host_ref().hold_queue(target);
        let attachments: Vec<String> = params["attachments"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        let id = self
            .doc_host_ref()
            .queue_message(target, &text, attachments)
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        // Said as held, never as a run: it waits in the thread's queue until
        // the person resumes its card.
        let held = json!({ "cardId": card, "reason": crate::orchestration::board_checks::held_reason(&card) });
        let reply = match method {
            methods::QUEUE_MESSAGE => json!({ "id": id, "delivery": "held", "held": held }),
            _ => json!({ "commandId": id, "delivery": "held", "held": held }),
        };
        Ok(Some(RpcReply::value(&reply)?))
    }

    /// `Some(reply)` when this call is a crew thread messaging its own
    /// orchestrator: filed as a report instead, replying as the send would.
    pub(super) async fn crew_message_as_report(
        &self,
        method: &str,
        params: &Value,
    ) -> Result<Option<RpcReply>, RpcError> {
        if !matches!(method, methods::QUEUE_MESSAGE | methods::QUEUE_COMMAND) {
            return Ok(None);
        }
        let Caller::Agent { chat: Some(caller) } = zeron_rpc::caller() else {
            return Ok(None);
        };
        let Some(target) = params["chatId"].as_str() else {
            return Ok(None);
        };
        let Some(text) = sent_text(method, params) else {
            return Ok(None);
        };
        // Any agent's message to the Brain dump: the outcome of the route
        // that went to it, else an update for the person; never a turn of
        // the Brain dump's (orchestration/incoming.rs, which also catches it
        // on the Brain dump's host when an older engine sent it).
        if matches!(self.orchestration().role_of(target), crate::orchestration::ChatRole::BrainDump { .. })
            && target != caller
            && !text.trim().is_empty()
        {
            let filed = self.file_with_brain(&caller, &text);
            let reply = match method {
                methods::QUEUE_MESSAGE => json!({ "id": filed, "outcome": filed }),
                _ => json!({ "commandId": filed, "outcome": filed }),
            };
            return Ok(Some(RpcReply::value(&reply)?));
        }
        // The orchestrator is the crew row's: a send anywhere else is a send.
        let Some(member) = self.orchestration().crew_of(&caller) else {
            return Ok(None);
        };
        if member.orchestrator_id != target || text.trim().is_empty() {
            return Ok(None);
        }
        let filed = file_report_for(self, &caller, &member, message_report(&text)).await?;
        let id = filed["id"].as_str().unwrap_or_default().to_owned();
        let reply = match method {
            methods::QUEUE_MESSAGE => json!({ "id": id, "report": id }),
            _ => json!({ "commandId": id, "report": id }),
        };
        Ok(Some(RpcReply::value(&reply)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_reads_as_a_report() {
        use zeron_proto::orchestration::ReportState;
        let r = message_report("\n  Tests pass on main\nDetails: 412 passed\n");
        assert_eq!(r.state, ReportState::Message);
        assert_eq!(r.summary, "Tests pass on main");
        assert_eq!(r.detail, "Tests pass on main\nDetails: 412 passed");
    }

    #[test]
    fn the_sent_text_is_the_body_under_the_header() {
        let text = zeron_proto::agent_messages::agent_message("Crew (abcd1234)", "abcd1234-full", "done: merged");
        assert_eq!(
            sent_text(methods::QUEUE_MESSAGE, &json!({ "chatId": "o", "text": text })).as_deref(),
            Some("done: merged")
        );
        let run = json!({ "chatId": "o", "command": { "kind": "run", "request": { "prompt": "hi" } } });
        assert_eq!(sent_text(methods::QUEUE_COMMAND, &run).as_deref(), Some("hi"));
        let steer = json!({ "chatId": "o", "command": { "kind": "steer", "prompt": "yo" } });
        assert_eq!(sent_text(methods::QUEUE_COMMAND, &steer).as_deref(), Some("yo"));
        let stop = json!({ "chatId": "o", "command": { "kind": "interrupt" } });
        assert_eq!(sent_text(methods::QUEUE_COMMAND, &stop), None);
    }
}
