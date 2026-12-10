//! What a bot may use (its grants), the fuses on how often it runs, and the
//! held actions it raises: a connector call that waits for the person's
//! Approve before it is made.
//!
//! Grants are kept twice: the account's defaults (`OrchestrationState::
//! defaults`) and each bot's own (`Orchestrator::grants`). The two are
//! combined level by level, the stricter winning, so a bot's own grants only
//! ever narrow what the account allows.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How far a bot may use a capability. In the app: Off, Asks you, Allowed
/// ("Reads" is reads Allowed, writes Off).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    Off,
    /// Asks you: the call is held for the person's Approve.
    Ask,
    Allowed,
    /// A newer peer's level: read as [`Level::Off`].
    #[serde(other)]
    Other,
}

impl Level {
    /// Strictest first: Off, then Ask, then Allowed.
    fn rank(self) -> u8 {
        match self {
            Level::Off | Level::Other => 0,
            Level::Ask => 1,
            Level::Allowed => 2,
        }
    }

    /// The stricter of the two.
    pub fn min(self, other: Level) -> Level {
        if other.rank() < self.rank() { other } else { self }
    }

    /// As read: an unknown level is Off.
    pub fn known(self) -> Level {
        if self == Level::Other { Level::Off } else { self }
    }
}

/// A connector's levels: for its read-only tools, for the rest, and per
/// tool by name (which wins over both).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorGrant {
    #[serde(default = "allowed")]
    pub reads: Level,
    #[serde(default = "allowed")]
    pub writes: Level,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tools: BTreeMap<String, Level>,
}

fn allowed() -> Level {
    Level::Allowed
}

/// Which bots a bot may send a message to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MessageGrant {
    #[default]
    All,
    /// These bots only (by id).
    Bots(Vec<String>),
    None,
}

impl MessageGrant {
    pub fn allows(&self, bot: &str) -> bool {
        match self {
            MessageGrant::All => true,
            MessageGrant::Bots(ids) => ids.iter().any(|id| id == bot),
            MessageGrant::None => false,
        }
    }

    /// The stricter of the two: the bots both allow.
    pub fn min(&self, other: &MessageGrant) -> MessageGrant {
        match (self, other) {
            (MessageGrant::None, _) | (_, MessageGrant::None) => MessageGrant::None,
            (MessageGrant::All, b) | (b, MessageGrant::All) => b.clone(),
            (MessageGrant::Bots(a), MessageGrant::Bots(b)) => {
                MessageGrant::Bots(a.iter().filter(|id| b.contains(id)).cloned().collect())
            }
        }
    }
}

/// What a bot may reach. Every part absent or empty: the account's
/// defaults, untouched.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grants {
    /// By the connector's server id; absent = the account's default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub connectors: BTreeMap<String, ConnectorGrant>,
    /// The skills it may load, by name; `None` = every skill on its machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    /// By plugin id; absent = the account's default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugins: BTreeMap<String, Level>,
    #[serde(default, skip_serializing_if = "MessageGrant::is_all")]
    pub message: MessageGrant,
}

impl MessageGrant {
    fn is_all(&self) -> bool {
        *self == MessageGrant::All
    }
}

impl Grants {
    pub fn is_default(&self) -> bool {
        *self == Grants::default()
    }
}

/// Fuses: the most a bot starts (by a trigger) and runs turns in a day.
/// `None` = the engine's default, set high; a fuse that trips shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_per_day: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turns_per_day: Option<u32>,
}

impl Limits {
    pub fn is_default(&self) -> bool {
        *self == Limits::default()
    }
}

/// A held action, as its Approval ask shows it: what will be sent, where,
/// and where it stands. The payload itself stays in the doc of the chat
/// whose run made the call; `exec_on` (that chat's device) runs it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionHead {
    pub id: String,
    /// What it does, in a few words ("Send an email to Ana").
    pub label: String,
    /// The connector's server id and the tool.
    pub server: String,
    pub tool: String,
    /// The arguments as the person is shown them (long values cut).
    #[serde(default)]
    pub args_preview: Value,
    /// The device that runs it once approved.
    pub exec_on: String,
    pub expires_at: DateTime<Utc>,
    /// The digest of the call as held: an Approve carries the one the
    /// person saw, and runs only while it still matches.
    pub digest: String,
    pub state: ActionState,
    /// Its result or why it failed or was refused, in a line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionState {
    Held,
    Running,
    Done,
    Failed,
    Expired,
    /// The run-time checks refused it (changed, paused, no longer granted…).
    Refused,
    #[serde(other)]
    Other,
}

/// The person's answer to a held action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ActionVerdict {
    /// Run it (with the person's edited arguments, when they edited).
    Approve,
    /// Don't run it; these words go back to the bot.
    SendBack { words: String },
    Dismiss,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stricter_wins() {
        assert_eq!(Level::Allowed.min(Level::Ask), Level::Ask);
        assert_eq!(Level::Ask.min(Level::Off), Level::Off);
        assert_eq!(Level::Other.min(Level::Allowed).known(), Level::Off);
        let some = MessageGrant::Bots(vec!["a".into(), "b".into()]);
        assert_eq!(MessageGrant::All.min(&some), some);
        assert_eq!(some.min(&MessageGrant::Bots(vec!["b".into()])), MessageGrant::Bots(vec!["b".into()]));
        assert_eq!(some.min(&MessageGrant::None), MessageGrant::None);
    }

    #[test]
    fn grants_read_and_write_back() {
        assert_eq!(serde_json::to_value(Grants::default()).unwrap(), serde_json::json!({}));
        let json = serde_json::json!({
            "connectors": { "gmail": { "reads": "allowed", "writes": "ask", "tools": { "send": "off" } } },
            "skills": ["triage"],
            "plugins": { "linear": "allowed" },
            "message": { "bots": ["bot-2"] },
        });
        let grants: Grants = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(grants.connectors["gmail"].tools["send"], Level::Off);
        assert!(grants.message.allows("bot-2") && !grants.message.allows("bot-3"));
        assert_eq!(serde_json::to_value(&grants).unwrap(), json);
        // A connector grant that names only writes leaves reads alone.
        let one: ConnectorGrant = serde_json::from_str(r#"{"writes":"off"}"#).unwrap();
        assert_eq!((one.reads, one.writes), (Level::Allowed, Level::Off));
        // A newer peer's level reads, as Off.
        let newer: Level = serde_json::from_str(r#""always""#).unwrap();
        assert_eq!(newer.known(), Level::Off);
        assert_eq!(serde_json::to_value(MessageGrant::None).unwrap(), "none");
    }

    #[test]
    fn an_action_head_reads_and_writes_back() {
        let json = serde_json::json!({
            "id": "act-1", "label": "Send an email to Ana", "server": "gmail", "tool": "send_email",
            "argsPreview": { "to": "ana@example.com" }, "execOn": "dev-mac",
            "expiresAt": "2026-12-11T10:00:00Z", "digest": "abc", "state": "held",
        });
        let head: ActionHead = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(head.state, ActionState::Held);
        assert_eq!(serde_json::to_value(&head).unwrap(), json);
        let verdict: ActionVerdict = serde_json::from_str(r#"{"kind":"sendBack","words":"shorter"}"#).unwrap();
        assert_eq!(verdict, ActionVerdict::SendBack { words: "shorter".into() });
    }
}
