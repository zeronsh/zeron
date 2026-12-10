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

    /// What a bot may use: the account's defaults (`account`) and its own
    /// (`bot`) level by level, the stricter winning. A connector neither
    /// names reads as the account's default: reads Allowed, writes Asks you.
    /// The one function behind what a bot is offered, what is held for the
    /// person, and what is refused.
    pub fn effective(account: &Grants, bot: &Grants) -> Grants {
        let mut connectors = BTreeMap::new();
        for server in account.connectors.keys().chain(bot.connectors.keys()) {
            let a = account.connectors.get(server).cloned().unwrap_or_else(ConnectorGrant::account_default);
            let b = bot.connectors.get(server).cloned().unwrap_or_else(ConnectorGrant::open);
            let mut tools = BTreeMap::new();
            for tool in a.tools.keys().chain(b.tools.keys()) {
                let level = a.tools.get(tool).copied().unwrap_or(Level::Allowed).min(b.tools.get(tool).copied().unwrap_or(Level::Allowed));
                tools.insert(tool.clone(), level);
            }
            connectors.insert(server.clone(), ConnectorGrant { reads: a.reads.min(b.reads), writes: a.writes.min(b.writes), tools });
        }
        let skills = match (&account.skills, &bot.skills) {
            (Some(a), Some(b)) => Some(a.iter().filter(|s| b.contains(s)).cloned().collect()),
            (a, b) => a.clone().or_else(|| b.clone()),
        };
        let mut plugins = account.plugins.clone();
        for (id, level) in &bot.plugins {
            let was = plugins.get(id).copied().unwrap_or(Level::Allowed);
            plugins.insert(id.clone(), was.min(*level));
        }
        Grants { connectors, skills, plugins, message: account.message.min(&bot.message) }
    }

    /// The level of `tool` on connector `server` under these (effective)
    /// grants: its own, else its connector's for reads (`read_only`, from
    /// the tool's read-only hint; unknown counts as a write) or writes. In a
    /// tainted turn (one that carries an outside event) an Allowed write
    /// asks you.
    pub fn level(&self, server: &str, tool: &str, read_only: Option<bool>, tainted: bool) -> Level {
        let grant = self.connectors.get(server).cloned().unwrap_or_else(ConnectorGrant::account_default);
        let read = read_only == Some(true);
        let level = grant.tools.get(tool).copied().unwrap_or(if read { grant.reads } else { grant.writes }).known();
        if tainted && !read && level == Level::Allowed { Level::Ask } else { level }
    }
}

impl ConnectorGrant {
    /// The account's default for a connector: reads Allowed, writes Asks you.
    pub fn account_default() -> Self {
        ConnectorGrant { reads: Level::Allowed, writes: Level::Ask, tools: BTreeMap::new() }
    }

    /// A bot's own when it says nothing: no narrower than the account's.
    fn open() -> Self {
        ConnectorGrant { reads: Level::Allowed, writes: Level::Allowed, tools: BTreeMap::new() }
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

/// A held action as the doc of the chat whose run made the call keeps it
/// (its `held` map, by id): the call itself, and what came of it. Written
/// by that chat's host; the person's resolution is written by any device
/// and applied by the host, once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldAction {
    pub id: String,
    pub ask_id: String,
    /// The bot it is held for.
    pub bot_id: String,
    /// A flow's action step it is: the step's card, which its result ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
    pub server: String,
    pub tool: String,
    pub args: Value,
    pub digest: String,
    /// The connector as it was when held (a changed one isn't run).
    #[serde(default)]
    pub connector: String,
    pub state: ActionState,
    pub held_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    /// The person's answer, until the host applies it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
    /// What came of it, in a line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

/// The person's answer to a held action: the audit line kept with it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolution {
    pub verdict: ActionVerdict,
    /// Their edited arguments, when they edited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    /// The device they answered from.
    pub by_device: String,
    pub at: DateTime<Utc>,
}

/// The digest of a call as the person is shown it: what Approve checks.
pub fn digest(server: &str, tool: &str, args: &Value) -> String {
    // (FNV-1a over the call's canonical JSON: a check that it is the same
    // call, not a secret.)
    let text = serde_json::json!({ "server": server, "tool": tool, "args": args }).to_string();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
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
    fn effective_grants_take_the_stricter_and_default_writes_to_asking() {
        let none = Grants::default();
        let e = Grants::effective(&none, &none);
        assert_eq!(e.level("gmail", "search", Some(true), false), Level::Allowed);
        assert_eq!(e.level("gmail", "send", Some(false), false), Level::Ask);
        assert_eq!(e.level("gmail", "send", None, false), Level::Ask, "no hint: a write");
        let mut account = Grants::default();
        account.connectors.insert("gmail".into(), ConnectorGrant { reads: Level::Allowed, writes: Level::Allowed, tools: BTreeMap::new() });
        let mut bot = Grants::default();
        bot.connectors.insert(
            "gmail".into(),
            ConnectorGrant { reads: Level::Allowed, writes: Level::Ask, tools: BTreeMap::from([("delete".into(), Level::Off)]) },
        );
        let e = Grants::effective(&account, &bot);
        assert_eq!(e.level("gmail", "send", Some(false), false), Level::Ask, "the bot's stricter");
        assert_eq!(e.level("gmail", "delete", Some(false), false), Level::Off);
        assert_eq!(Grants::effective(&account, &none).level("gmail", "send", None, false), Level::Allowed);
        // A tainted turn asks before an Allowed write, never a read.
        assert_eq!(Grants::effective(&account, &none).level("gmail", "send", None, true), Level::Ask);
        assert_eq!(e.level("gmail", "search", Some(true), true), Level::Allowed);
        // Skills: both lists; plugins and messages: the stricter.
        account.skills = Some(vec!["a".into(), "b".into()]);
        bot.skills = Some(vec!["b".into(), "c".into()]);
        bot.message = MessageGrant::None;
        let e = Grants::effective(&account, &bot);
        assert_eq!(e.skills, Some(vec!["b".to_owned()]));
        assert_eq!(e.message, MessageGrant::None);
        let d = digest("gmail", "send", &serde_json::json!({ "to": "a" }));
        assert_eq!(d, digest("gmail", "send", &serde_json::json!({ "to": "a" })));
        assert_ne!(d, digest("gmail", "send", &serde_json::json!({ "to": "b" })));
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
