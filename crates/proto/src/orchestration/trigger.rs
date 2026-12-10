//! What starts a bot by itself: its triggers. Each is a row the person
//! writes (registry kind `triggers`): a source (a schedule, a mention, a
//! message from another bot, a GitHub event…), an optional gate the event
//! must pass, and what it does (wake the bot with a prompt, or start one of
//! its flows). The bot's host evaluates them and publishes how each stands
//! ([`TriggerState`], read-only for everyone else, as `progress` is).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A standing rule that starts a bot. Synced (registry kind `triggers`),
/// written by the person only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trigger {
    pub id: String,
    /// The bot's id (its `Orchestrator` row's).
    pub bot_id: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub source: TriggerSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<Rule>,
    pub then: TriggerThen,
    /// Deleted by the person: kept (rows are never deleted), out of the
    /// state everyone reads.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn yes() -> bool {
    true
}

/// Where a trigger's events come from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TriggerSource {
    /// Every N minutes (≥ 5) and/or at these times ("HH:MM") in `tz`.
    #[serde(rename_all = "camelCase")]
    Schedule {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        every_minutes: Option<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        at: Vec<String>,
        #[serde(default)]
        weekdays_only: bool,
        /// An IANA time zone ("Europe/Paris"); "" = the host's own.
        #[serde(default)]
        tz: String,
    },
    /// The bot is mentioned in another chat.
    Mention,
    /// Another bot sends it a message (`from`: that bot only).
    #[serde(rename_all = "camelCase")]
    Message {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    /// A GitHub event on `repo` ("owner/name"), polled by the host through
    /// `gh`: "pull_request.opened", "issue.opened", "check.failed"…
    #[serde(rename_all = "camelCase")]
    Github { repo: String, event: String },
    /// (Second wave.) An event a plugin raises.
    #[serde(rename_all = "camelCase")]
    Plugin { plugin: String, event: String },
    /// (Second wave.) A signed call to the bot's hook on the edge.
    #[serde(rename_all = "camelCase")]
    Webhook { hook_id: String },
    #[serde(other)]
    Other,
}

/// What an event must pass to start the bot: not a repeat of one already
/// seen (by `dedupe_key`, a field of the event), and every match.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matches: Vec<FieldMatch>,
}

/// One field of the event (a dotted path: "pull_request.user.login") and
/// what it must be: equal, ignoring case, with `*` matching any run of
/// characters. A list field matches when one of its items does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldMatch {
    pub field: String,
    pub value: String,
}

impl Rule {
    /// Whether `event` passes every match.
    pub fn passes(&self, event: &serde_json::Value) -> bool {
        self.matches.iter().all(|m| field(event, &m.field).is_some_and(|v| value_matches(v, &m.value)))
    }

    /// The event's dedupe key, when the rule has one and the event that field.
    pub fn key(&self, event: &serde_json::Value) -> Option<String> {
        let v = field(event, self.dedupe_key.as_deref()?)?;
        Some(match v {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        })
    }
}

/// `event`'s field at a dotted path.
fn field<'a>(event: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    path.split('.').filter(|p| !p.is_empty()).try_fold(event, |v, key| match v {
        serde_json::Value::Array(items) => key.parse::<usize>().ok().and_then(|i| items.get(i)),
        _ => v.get(key),
    })
}

fn value_matches(v: &serde_json::Value, want: &str) -> bool {
    match v {
        serde_json::Value::Array(items) => items.iter().any(|i| value_matches(i, want)),
        serde_json::Value::Object(o) => o.get("name").or_else(|| o.get("login")).is_some_and(|n| value_matches(n, want)),
        serde_json::Value::String(s) => glob(&s.to_lowercase(), &want.to_lowercase()),
        serde_json::Value::Null => want.is_empty(),
        other => glob(&other.to_string(), &want.to_lowercase()),
    }
}

/// `text` against `pattern`, `*` matching any run of characters.
fn glob(text: &str, pattern: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else { return false };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else { return rest.is_empty() };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// What a trigger does when it fires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TriggerThen {
    /// A turn in the bot's chat, told `prompt` (and what the event was).
    Wake {
        #[serde(default)]
        prompt: String,
    },
    /// A run of one of the bot's flows.
    #[serde(rename_all = "camelCase")]
    StartFlow { flow_id: String },
    #[serde(other)]
    Other,
}

/// How a trigger stands, published by its bot's host (registry kind
/// `triggerStates`, keyed by trigger id), read-only for everyone else.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerState {
    pub trigger_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fired_at: Option<DateTime<Utc>>,
    /// A schedule's next time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_due_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_result: Option<TriggerResult>,
    /// Times it fired today (the host's day, in the schedule's zone).
    #[serde(default)]
    pub fired_today: u32,
    pub updated_at: DateTime<Utc>,
}

/// Whether a bot's "Asks you" is enforced on its machine, published by its
/// host (registry kind `botStates`, keyed by bot id), read-only for
/// everyone else. A bot with no row: its machine hasn't said (it may run a
/// Zeron from before bots, which enforces nothing).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotState {
    pub bot_id: String,
    /// Every call its runs make to a connector passes the gate, and nothing
    /// else lets them reach one.
    pub enforced: bool,
    /// Why not, in plain words, when it isn't.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// The host that says so.
    pub device_id: String,
    pub updated_at: DateTime<Utc>,
}

/// What came of an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TriggerResult {
    Fired,
    /// It didn't start the bot, and why ("paused", "a repeat", "the day's
    /// starts are used up"…).
    Skipped { reason: String },
    #[serde(other)]
    Other,
}

/// A line of a trigger's log (the `triggerLog` op's reply): what came of an
/// event. The same result again right after is folded into the line before
/// (`count`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerLogEntry {
    pub trigger_id: String,
    pub at: DateTime<Utc>,
    pub result: TriggerResult,
    /// What the event was, in a line.
    #[serde(default)]
    pub summary: String,
    /// Results folded into this line (1: it alone); `at` is the latest's.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub count: u32,
}

fn one() -> u32 {
    1
}

fn is_one(n: &u32) -> bool {
    *n == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_trigger_reads_and_writes_back() {
        let json = json!({
            "id": "tr-1", "botId": "bot-1", "enabled": true,
            "source": { "kind": "schedule", "at": ["09:00"], "weekdaysOnly": true, "tz": "Europe/Paris" },
            "gate": { "dedupeKey": "pull_request.number", "matches": [{ "field": "action", "value": "opened" }] },
            "then": { "kind": "wake", "prompt": "Morning round" },
            "createdAt": "2026-12-10T08:00:00Z", "updatedAt": "2026-12-10T08:00:00Z",
        });
        let t: Trigger = serde_json::from_value(json.clone()).unwrap();
        assert!(matches!(&t.source, TriggerSource::Schedule { tz, .. } if tz == "Europe/Paris"));
        assert_eq!(serde_json::to_value(&t).unwrap(), json);
        // `enabled` absent: on.
        let mut bare = json;
        bare.as_object_mut().unwrap().remove("enabled");
        assert!(serde_json::from_value::<Trigger>(bare).unwrap().enabled);
    }

    #[test]
    fn every_source_and_a_newer_one_read() {
        for (json, want) in [
            (json!({ "kind": "mention" }), TriggerSource::Mention),
            (json!({ "kind": "message", "from": "bot-2" }), TriggerSource::Message { from: Some("bot-2".into()) }),
            (
                json!({ "kind": "github", "repo": "zeronsh/zeron", "event": "pull_request.opened" }),
                TriggerSource::Github { repo: "zeronsh/zeron".into(), event: "pull_request.opened".into() },
            ),
            (json!({ "kind": "webhook", "hookId": "h1" }), TriggerSource::Webhook { hook_id: "h1".into() }),
            (json!({ "kind": "email" }), TriggerSource::Other),
        ] {
            assert_eq!(serde_json::from_value::<TriggerSource>(json).unwrap(), want);
        }
        let then: TriggerThen = serde_json::from_value(json!({ "kind": "startFlow", "flowId": "fl-1" })).unwrap();
        assert_eq!(then, TriggerThen::StartFlow { flow_id: "fl-1".into() });
    }

    #[test]
    fn a_rule_gates_on_fields_and_names_the_repeat() {
        let pr = json!({ "number": 42, "title": "Fix login", "draft": false,
            "user": { "login": "Ana" }, "labels": [{ "name": "bug" }, { "name": "ui" }], "base": { "ref": "main" } });
        let rule = |matches: &[(&str, &str)]| Rule {
            dedupe_key: Some("number".into()),
            matches: matches.iter().map(|(f, v)| FieldMatch { field: (*f).into(), value: (*v).into() }).collect(),
        };
        assert!(rule(&[]).passes(&pr));
        assert!(rule(&[("user.login", "ana"), ("labels", "BUG"), ("base.ref", "ma*")]).passes(&pr));
        assert!(rule(&[("title", "*login")]).passes(&pr) && rule(&[("draft", "false")]).passes(&pr));
        assert!(!rule(&[("labels", "docs")]).passes(&pr));
        assert!(!rule(&[("user.login", "bob")]).passes(&pr) && !rule(&[("missing", "x")]).passes(&pr));
        assert_eq!(rule(&[]).key(&pr).as_deref(), Some("42"));
        assert_eq!(Rule::default().key(&pr), None);
    }

    #[test]
    fn state_and_log_read_and_write_back() {
        let state = json!({
            "triggerId": "tr-1", "lastFiredAt": "2026-12-10T09:00:00Z", "nextDueAt": "2026-12-11T08:00:00Z",
            "lastResult": { "kind": "skipped", "reason": "paused" }, "firedToday": 1,
            "updatedAt": "2026-12-10T09:00:00Z",
        });
        let s: TriggerState = serde_json::from_value(state.clone()).unwrap();
        assert_eq!(s.last_result, Some(TriggerResult::Skipped { reason: "paused".into() }));
        assert_eq!(serde_json::to_value(&s).unwrap(), state);
        let line = json!({ "triggerId": "tr-1", "at": "2026-12-10T09:00:00Z", "result": { "kind": "fired" }, "summary": "09:00" });
        let l: TriggerLogEntry = serde_json::from_value(line.clone()).unwrap();
        assert_eq!(l.count, 1);
        assert_eq!(serde_json::to_value(&l).unwrap(), line);
    }
}
