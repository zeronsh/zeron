use std::sync::Arc;

use serde::Serialize;
use zeron_doc::{MessageRole, SessionCommandEntry, SessionCommandPayload, SessionCommandStatus};

use super::{ChatDocHandle, DocHost, EngineError, now_ms};

/// Where a sent message stands, as this device sees the chat's doc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandPickup {
    pub status: PickupStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_device_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PickupStatus {
    Pending,
    Applied,
    Rejected,
    Expired,
    Superseded,
    Cancelled,
    Held,
    Unknown,
}

impl From<SessionCommandStatus> for PickupStatus {
    fn from(status: SessionCommandStatus) -> Self {
        match status {
            SessionCommandStatus::Pending => Self::Pending,
            SessionCommandStatus::Applied => Self::Applied,
            SessionCommandStatus::Rejected => Self::Rejected,
            SessionCommandStatus::Expired => Self::Expired,
            SessionCommandStatus::Superseded => Self::Superseded,
            SessionCommandStatus::Cancelled => Self::Cancelled,
        }
    }
}

pub(super) fn sent_message_id(payload: &SessionCommandPayload) -> Option<&str> {
    match payload {
        SessionCommandPayload::Run { message_id, .. } => Some(message_id),
        SessionCommandPayload::Steer {
            message_id: Some(message_id),
            ..
        } => Some(message_id),
        _ => None,
    }
}

fn sent_prompt(payload: &SessionCommandPayload) -> Option<&str> {
    match payload {
        SessionCommandPayload::Run { request, .. } => Some(&request.prompt),
        SessionCommandPayload::Steer { prompt, .. } => Some(prompt),
        _ => None,
    }
}

/// The notice an agent gets back when a message it sent never ran.
pub(super) fn undelivered_notice(
    target_chat: &str,
    target_title: Option<&str>,
    status: SessionCommandStatus,
    resolution: Option<&str>,
    body: &str,
) -> String {
    let short: String = target_chat.chars().take(8).collect();
    let chat = match target_title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(title) => format!("{title} ({short})"),
        None => short,
    };
    let what = match status {
        SessionCommandStatus::Expired => {
            "expired before that chat's computer picked it up".to_owned()
        }
        _ => match resolution.map(str::trim).filter(|r| !r.is_empty()) {
            Some(why) => format!("was refused there: {why}"),
            None => "was refused there".to_owned(),
        },
    };
    let quoted: String = body.chars().take(400).collect();
    let more = if body.chars().count() > 400 {
        "…"
    } else {
        ""
    };
    format!(
        "Zeron couldn't deliver your message to chat {chat}: it {what}. It did not run. Resend it with send_message if it still matters.\n\n> {}{more}",
        quoted.replace('\n', "\n> ")
    )
}

impl DocHost {
    /// Where command `command_id` (or held send of that id) stands in `chat_id`.
    pub fn command_pickup(
        &self,
        chat_id: &str,
        command_id: &str,
    ) -> Result<CommandPickup, EngineError> {
        let host_device_id = self.remote_host_for(chat_id);
        let handle = self.open(chat_id)?;
        if let Some(entry) = handle
            .doc
            .read_commands()?
            .into_iter()
            .find(|c| c.id == command_id)
        {
            let mut status = PickupStatus::from(entry.status);
            let expires_at = entry.effective_expiry();
            let reason = if entry.status == SessionCommandStatus::Pending {
                if now_ms() >= expires_at {
                    status = PickupStatus::Expired;
                    Some("expired before the host picked it up".to_owned())
                } else {
                    Some(match &host_device_id {
                        Some(host) => self.waiting_on_host_reason(host),
                        None => "this computer hasn't run it yet".to_owned(),
                    })
                }
            } else {
                None
            };
            return Ok(CommandPickup {
                status,
                resolution: entry.resolution,
                reason,
                expires_at: Some(expires_at),
                host_device_id,
            });
        }
        if let Some(send) = self
            .inner
            .store
            .held_sends_for(chat_id)?
            .into_iter()
            .find(|s| s.id == command_id)
        {
            let reason = match send.failure {
                Some(failure) => format!("held on this computer: {failure}"),
                None => "held on this computer until its upload reaches Zeron Cloud".to_owned(),
            };
            return Ok(CommandPickup {
                status: PickupStatus::Held,
                resolution: None,
                reason: Some(reason),
                expires_at: None,
                host_device_id,
            });
        }
        Ok(CommandPickup {
            status: PickupStatus::Unknown,
            resolution: None,
            reason: Some("no such send in this chat on this computer".to_owned()),
            expires_at: None,
            host_device_id,
        })
    }

    fn waiting_on_host_reason(&self, host: &str) -> String {
        let device = self
            .workspace()
            .and_then(|ws| ws.read_devices().ok())
            .and_then(|devices| devices.into_iter().find(|d| d.id == host));
        let name = device
            .as_ref()
            .map(|d| d.name.clone())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| host.to_owned());
        let seen = device.and_then(|d| d.last_seen_at);
        let stale = seen.is_none_or(|at| (chrono::Utc::now() - at).num_seconds() > 90);
        if stale {
            match seen {
                Some(at) => format!(
                    "waiting for {name}, which looks offline (last seen {})",
                    at.to_rfc3339()
                ),
                None => format!("waiting for {name}, which looks offline"),
            }
        } else {
            format!("waiting for {name} to pick it up")
        }
    }

    /// A Run/Steer whose message id is already in this chat (an earlier send of
    /// the same message): the id of that earlier send, so a resend is a no-op.
    pub(super) fn earlier_send_of(
        &self,
        handle: &ChatDocHandle,
        payload: &SessionCommandPayload,
    ) -> Result<Option<String>, EngineError> {
        let Some(message_id) = sent_message_id(payload) else {
            return Ok(None);
        };
        let commands = handle.doc.read_commands()?;
        let earlier = commands.iter().find(|c| {
            sent_message_id(&c.payload) == Some(message_id)
                && matches!(
                    c.status,
                    SessionCommandStatus::Pending | SessionCommandStatus::Applied
                )
        });
        if let Some(earlier) = earlier {
            return Ok(Some(earlier.id.clone()));
        }
        if let Some(send) = self
            .inner
            .store
            .held_sends_for(&handle.chat_id)?
            .into_iter()
            .find(|s| s.payload.message_id() == Some(message_id))
        {
            return Ok(Some(send.id));
        }
        let landed = handle
            .doc
            .read_entries_shared()?
            .iter()
            .any(|m| m.id == message_id && m.role == MessageRole::User)
            || handle.doc.read_queue()?.iter().any(|r| r.id == message_id);
        Ok(landed.then(|| message_id.to_owned()))
    }

    /// On the host: `entry` repeats a message an earlier command already
    /// delivered (it landed in the transcript or waits in the queue).
    pub(super) fn repeats_delivered_send(
        &self,
        handle: &Arc<ChatDocHandle>,
        entry: &SessionCommandEntry,
    ) -> bool {
        let Some(message_id) = sent_message_id(&entry.payload) else {
            return false;
        };
        let applied_before = handle.doc.read_commands().is_ok_and(|commands| {
            commands.iter().any(|c| {
                c.id != entry.id
                    && c.status == SessionCommandStatus::Applied
                    && sent_message_id(&c.payload) == Some(message_id)
            })
        });
        if !applied_before {
            return false;
        }
        handle.doc.read_entries_shared().is_ok_and(|entries| {
            entries
                .iter()
                .any(|m| m.id == message_id && m.role == MessageRole::User)
        }) || handle
            .doc
            .read_queue()
            .is_ok_and(|q| q.iter().any(|r| r.id == message_id))
    }

    /// Queue a text row under the sender's own id, once: a resend of an id this
    /// chat already holds (queued, delivered, or sent as a command) is a no-op.
    pub fn queue_message_once(
        &self,
        chat_id: &str,
        id: &str,
        text: &str,
        hold_for_turn_end: bool,
    ) -> Result<(String, bool), EngineError> {
        let handle = self.open(chat_id)?;
        let probe = SessionCommandPayload::Steer {
            prompt: String::new(),
            message_id: Some(id.to_owned()),
        };
        if let Some(earlier) = self.earlier_send_of(&handle, &probe)? {
            return Ok((earlier, true));
        }
        let item = zeron_doc::QueuedMessage {
            id: id.to_owned(),
            text: super::queued_row_text(text, false).to_string(),
            attachments: Vec::new(),
            hold_for_turn_end,
            issued_by: self.inner.config.device_id.clone(),
            issued_at: now_ms(),
            edited_at: None,
            delivery_gate: None,
            config: None,
        };
        if self.hold_row_if_needed(chat_id, &item, &[])? {
            self.unarchive_on_send(chat_id);
            return Ok((item.id, false));
        }
        handle.doc.push_queued(&item)?;
        handle.publish_queue();
        self.unarchive_on_send(chat_id);
        self.nudge_remote_host(chat_id);
        Ok((item.id, false))
    }

    /// Tell the agent chat that sent `entry` that it never ran.
    pub(super) fn report_undelivered(
        &self,
        handle: &ChatDocHandle,
        entry: &SessionCommandEntry,
        status: SessionCommandStatus,
        resolution: Option<&str>,
    ) {
        if !matches!(
            status,
            SessionCommandStatus::Expired | SessionCommandStatus::Rejected
        ) {
            return;
        }
        let Some(prompt) = sent_prompt(&entry.payload) else {
            return;
        };
        let Some((sender, body)) = zeron_proto::agent_messages::agent_message_sender(prompt) else {
            return;
        };
        if sender.chat_id == handle.chat_id {
            return;
        }
        let known = self
            .workspace()
            .and_then(|ws| ws.chat(&sender.chat_id).ok().flatten());
        if known.is_none() {
            return;
        }
        let title = self
            .workspace()
            .and_then(|ws| ws.chat(&handle.chat_id).ok().flatten())
            .and_then(|chat| chat.title);
        let notice =
            undelivered_notice(&handle.chat_id, title.as_deref(), status, resolution, body);
        if let Err(err) =
            self.queue_message_with_behavior(&sender.chat_id, &notice, Vec::new(), true)
        {
            tracing::warn!(chat = %handle.chat_id, sender = %sender.chat_id, error = %err,
                "undelivered-message notice failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_names_the_chat_and_quotes_the_message() {
        let text = undelivered_notice(
            "1345188f-7d8c",
            Some("Zeron fixes"),
            SessionCommandStatus::Expired,
            None,
            "line one\nline two",
        );
        assert!(text.contains("chat Zeron fixes (1345188f)"), "{text}");
        assert!(text.contains("expired before"), "{text}");
        assert!(text.contains("> line one\n> line two"), "{text}");
        let refused = undelivered_notice(
            "abcdef123",
            None,
            SessionCommandStatus::Rejected,
            Some("no live run and no prior run config"),
            "x",
        );
        assert!(refused.contains("chat abcdef12"), "{refused}");
        assert!(refused.contains("refused there: no live run"), "{refused}");
        assert!(
            !refused.starts_with("[Message from Zeron chat"),
            "never reads as an agent message"
        );
    }
}
