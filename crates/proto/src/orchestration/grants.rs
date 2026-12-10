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
/// tool by name, which only ever narrows its class's. A class left out is
/// the default: reads Allowed, writes Asks you.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorGrant {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<Level>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writes: Option<Level>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tools: BTreeMap<String, Level>,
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
    /// (`bot`) level by level, the stricter winning at every level. A
    /// connector the account doesn't name has the default (reads Allowed,
    /// writes Asks you); one the bot doesn't name is left as the account
    /// has it. The one function behind what a bot is offered, what is held
    /// for the person, and what is refused.
    pub fn effective(account: &Grants, bot: &Grants) -> Grants {
        let mut connectors = BTreeMap::new();
        for server in account.connectors.keys().chain(bot.connectors.keys()) {
            let a = account.connectors.get(server).map_or_else(ConnectorGrant::default_classes, ConnectorGrant::classes);
            let b = bot.connectors.get(server).map_or((Level::Allowed, Level::Allowed), ConnectorGrant::classes);
            let mut tools = BTreeMap::new();
            for grant in [account.connectors.get(server), bot.connectors.get(server)].into_iter().flatten() {
                for (tool, level) in &grant.tools {
                    let was = tools.get(tool).copied().unwrap_or(Level::Allowed);
                    tools.insert(tool.clone(), was.min(level.known()));
                }
            }
            connectors.insert(
                server.clone(),
                ConnectorGrant { reads: Some(a.0.min(b.0)), writes: Some(a.1.min(b.1)), tools },
            );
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
    /// grants: its connector's for reads (`read_only`, the tool's own hint;
    /// unknown counts as a write) or writes, narrowed by its own. In a
    /// tainted turn (one that carries an outside event) an Allowed write
    /// asks you.
    pub fn level(&self, server: &str, tool: &str, read_only: Option<bool>, tainted: bool) -> Level {
        let read = read_only == Some(true);
        let (reads, writes) = self.connectors.get(server).map_or_else(ConnectorGrant::default_classes, ConnectorGrant::classes);
        let own = self.connectors.get(server).and_then(|g| g.tools.get(tool)).copied().unwrap_or(Level::Allowed);
        let level = own.known().min(if read { reads } else { writes });
        if tainted && !read && level == Level::Allowed { Level::Ask } else { level }
    }

    /// Whether any level of connector `server` is Asks you or Off: the call
    /// must be judged before it is made.
    pub fn restricts(&self, server: &str) -> bool {
        let (reads, writes) = self.connectors.get(server).map_or_else(ConnectorGrant::default_classes, ConnectorGrant::classes);
        let tools = self.connectors.get(server).into_iter().flat_map(|g| g.tools.values().copied());
        std::iter::once(reads).chain(std::iter::once(writes)).chain(tools).any(|l| l.known() != Level::Allowed)
    }
}

impl ConnectorGrant {
    /// The default classes: reads Allowed, writes Asks you.
    fn default_classes() -> (Level, Level) {
        (Level::Allowed, Level::Ask)
    }

    /// Its reads' and writes' levels, the default for one left out.
    fn classes(&self) -> (Level, Level) {
        let (reads, writes) = Self::default_classes();
        (self.reads.map_or(reads, Level::known), self.writes.map_or(writes, Level::known))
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
    /// Something in the preview was cut: the whole arguments are read with
    /// the `heldArgs` op before approving.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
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
    /// The other bots whose grants judged the turn that made it: the
    /// strictest of all of them is what it is judged by again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bots: Vec<String>,
    /// That turn's taint (`"external"`: an outside event started it) and
    /// hops: what the turn its answer starts carries on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hops: Option<u8>,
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
    /// The ask the person answered, and the digest of the call they were
    /// shown: its host runs it only if both are still this call's.
    pub ask_id: String,
    pub seen: String,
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
    // (SHA-256 over the call's JSON, in hex: two calls that differ don't
    // share one, however they were made to.)
    use sha2::Digest as _;
    let text = serde_json::json!({ "server": server, "tool": tool, "args": args }).to_string();
    format!("{:x}", sha2::Sha256::digest(text.as_bytes()))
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

    fn grant(reads: Option<Level>, writes: Option<Level>, tools: &[(&str, Level)]) -> ConnectorGrant {
        ConnectorGrant { reads, writes, tools: tools.iter().map(|(t, l)| ((*t).to_owned(), *l)).collect() }
    }

    fn with(server: &str, g: ConnectorGrant) -> Grants {
        Grants { connectors: BTreeMap::from([(server.to_owned(), g)]), ..Default::default() }
    }

    #[test]
    fn effective_grants_take_the_stricter_at_every_level() {
        let none = Grants::default();
        let e = Grants::effective(&none, &none);
        assert_eq!(e.level("gmail", "search", Some(true), false), Level::Allowed);
        assert_eq!(e.level("gmail", "send", Some(false), false), Level::Ask);
        assert_eq!(e.level("gmail", "send", None, false), Level::Ask, "no hint: a write");
        // A tool's own level never loosens its class, on either side.
        let account_off = with("gmail", grant(None, Some(Level::Off), &[]));
        let bot_allows_send = with("gmail", grant(None, None, &[("send", Level::Allowed)]));
        assert_eq!(Grants::effective(&account_off, &bot_allows_send).level("gmail", "send", None, false), Level::Off);
        let account_allows_send = with("gmail", grant(None, Some(Level::Allowed), &[("send", Level::Allowed)]));
        let bot_off = with("gmail", grant(None, Some(Level::Off), &[]));
        assert_eq!(Grants::effective(&account_allows_send, &bot_off).level("gmail", "send", None, false), Level::Off);
        // A grant that leaves writes out has the default writes: Asks you.
        for partial in [grant(None, None, &[("x", Level::Off)]), grant(Some(Level::Off), None, &[])] {
            assert_eq!(Grants::effective(&with("gmail", partial), &none).level("gmail", "send", None, false), Level::Ask);
        }
        // Allowed only when said; the bot narrows, per tool too.
        let account = with("gmail", grant(None, Some(Level::Allowed), &[]));
        assert_eq!(Grants::effective(&account, &none).level("gmail", "send", None, false), Level::Allowed);
        let bot = with("gmail", grant(None, Some(Level::Allowed), &[("delete", Level::Off)]));
        let e = Grants::effective(&account, &bot);
        assert_eq!(e.level("gmail", "send", None, false), Level::Allowed);
        assert_eq!(e.level("gmail", "delete", None, false), Level::Off);
        assert!(e.restricts("gmail") && !Grants::effective(&account, &none).restricts("gmail"));
        assert!(Grants::effective(&none, &none).restricts("other"), "writes ask by default");
        // A tainted turn asks before an Allowed write, never a read.
        assert_eq!(Grants::effective(&account, &none).level("gmail", "send", None, true), Level::Ask);
        assert_eq!(e.level("gmail", "search", Some(true), true), Level::Allowed);
        // Skills: both lists; messages: the stricter.
        let mut a = Grants { skills: Some(vec!["a".into(), "b".into()]), ..Default::default() };
        let b = Grants { skills: Some(vec!["b".into(), "c".into()]), message: MessageGrant::None, ..Default::default() };
        a.message = MessageGrant::All;
        let e = Grants::effective(&a, &b);
        assert_eq!(e.skills, Some(vec!["b".to_owned()]));
        assert_eq!(e.message, MessageGrant::None);
        let d = digest("gmail", "send", &serde_json::json!({ "to": "a" }));
        assert_eq!(d, digest("gmail", "send", &serde_json::json!({ "to": "a" })));
        assert_ne!(d, digest("gmail", "send", &serde_json::json!({ "to": "b" })));
        assert_eq!(d.len(), 64);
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
        // A connector grant that names only writes leaves reads out.
        let one: ConnectorGrant = serde_json::from_str(r#"{"writes":"off"}"#).unwrap();
        assert_eq!((one.reads, one.writes), (None, Some(Level::Off)));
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
