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

impl EngineRpc {
    /// A send that mentions bots (`[title](zeron-chat:id)`): each one's
    /// mention triggers sent the event, stamped with who it came from.
    pub(super) fn notice_mentions(&self, method: &str, params: &Value) {
        let (Some(target), Some(text)) = (params["chatId"].as_str(), sent_text(method, params)) else {
            return;
        };
        let mentions = zeron_proto::chat_mentions::chat_mention_links(&text);
        if mentions.is_empty() {
            return;
        }
        let caller = match zeron_rpc::caller() {
            Caller::Agent { chat: Some(chat) } => Some(chat),
            _ => None,
        };
        let (taint, hops) = match &caller {
            Some(chat) => (zeron_doc::injected::AGENT, crate::orchestration::wake::hops_of(self, chat).saturating_add(1)),
            None => (zeron_doc::injected::PERSON, 0),
        };
        if hops > crate::orchestration::wake::MAX_HOPS {
            return;
        }
        let place = self.workspace_host().chat(target).ok().flatten().and_then(|c| c.title).unwrap_or_else(|| target.to_owned());
        let event = format!("[Mentioned in {place}] {}", zeron_proto::orchestration::prompt_text::one_line(&text, 400));
        let state = self.orchestration().scan(|s| (s.orchestrators.clone(), s.triggers.clone()));
        for link in mentions {
            if link.chat_id == target || caller.as_deref() == Some(link.chat_id.as_str()) {
                continue;
            }
            let Some(bot) = state.0.iter().find(|o| {
                o.id == link.chat_id && o.kind == zeron_proto::orchestration::OrchestratorKind::Standard
            }) else {
                continue;
            };
            let mentioned = state.1.iter().filter(|t| {
                t.bot_id == bot.id && matches!(t.source, zeron_proto::orchestration::TriggerSource::Mention)
            });
            for trigger in mentioned {
                if let Err(error) = crate::orchestration::wake::send_event(self, trigger, bot, target, &event, taint, hops) {
                    tracing::warn!(trigger = %trigger.id, %error, "mention not sent to its bot");
                }
            }
        }
    }

    /// The engine's mark on a bot's message to another bot: how many
    /// messages between bots led to it, and the receiver's message trigger
    /// it fires. Refused past [`MAX_HOPS`](crate::orchestration::wake::MAX_HOPS)
    /// in a row, or when the sender's grants don't let it message that bot.
    /// `None` for every other send.
    pub(super) fn bot_message_mark(&self, target: &str) -> Result<Option<zeron_doc::Injected>, RpcError> {
        use zeron_proto::orchestration::{OrchestratorKind, TriggerSource};
        let Caller::Agent { chat: Some(caller) } = zeron_rpc::caller() else {
            return Ok(None);
        };
        let Some(orchestration) = self.active_orchestration() else {
            return Ok(None);
        };
        if caller == target {
            return Ok(None);
        }
        let bot = |id: &str| orchestration.orchestrator(id).filter(|o| o.kind == OrchestratorKind::Standard);
        let Some(from) = bot(&caller) else { return Ok(None) };
        let Some(to) = bot(target) else { return Ok(None) };
        let defaults = orchestration.workspace().read_orchestration_with(|doc| doc.default_grants());
        if !from.grants.message.min(&defaults.message).allows(&to.id) {
            return Err(RpcError::Failed(format!("{} may not message {}: what it may use says so", from.name, to.name)));
        }
        let hops = crate::orchestration::wake::hops_of(self, &caller).saturating_add(1);
        if hops > crate::orchestration::wake::MAX_HOPS {
            return Err(RpcError::Failed(format!(
                "Refused: {} messages between bots in a row already. Finish your turn, or ask the person.",
                crate::orchestration::wake::MAX_HOPS
            )));
        }
        let trigger = orchestration.scan(|s| {
            s.triggers
                .iter()
                .find(|t| {
                    t.bot_id == to.id
                        && t.enabled
                        && matches!(&t.source, TriggerSource::Message { from } if from.as_deref().is_none_or(|f| f == caller))
                })
                .cloned()
        });
        Ok(Some(match trigger {
            Some(t) => zeron_doc::Injected::trigger(&t.id, Some(&caller), zeron_doc::injected::AGENT, hops),
            None => zeron_doc::Injected::bot_message(&caller, hops),
        }))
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
