//! `proposeBot`: from one sentence, a bot proposed (its name, what it's for,
//! when it runs, the connectors it may use), by the cheap one-shot model the
//! engine already uses, with a plain proposal when no model answers. Nothing
//! is made: the person reads it, changes it and creates the bot themselves.

use serde::Deserialize;
use serde_json::{Value, json};
use zeron_proto::orchestration::TriggerSource;
use zeron_proto::orchestration::prompt_text::one_line;

use crate::rpc::EngineRpc;

/// The sentence read at most.
const TEXT_MAX: usize = 600;
/// A proposed name, at most.
const NAME_MAX: usize = 40;
/// What it's for, and when it runs, at most.
const LINE_MAX: usize = 200;

/// The model's reply, as asked.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Reply {
    name: String,
    purpose: String,
    when: String,
    trigger: Option<Value>,
    connectors: Vec<String>,
}

/// The connectors this machine has: `(id, name)`.
fn connectors(rpc: &EngineRpc) -> Vec<(String, String)> {
    rpc.mcp_servers().map(|s| s.snapshot().servers.into_iter().map(|v| (v.id, v.name)).collect()).unwrap_or_default()
}

fn prompt(text: &str, connectors: &[(String, String)]) -> String {
    let list = if connectors.is_empty() {
        "(none)".to_owned()
    } else {
        connectors.iter().map(|(id, name)| format!("- {id}: {name}")).collect::<Vec<_>>().join("\n")
    };
    format!(
        "A person describes, in one sentence, an assistant (a \"bot\") they want. Propose it.\n\
         Reply with one JSON object and nothing else:\n\
         {{\"name\": short name (1 to 3 words), \"purpose\": what it's for (one sentence), \
         \"when\": when it runs (one short sentence), \"trigger\": null or one of \
         {{\"kind\":\"schedule\",\"everyMinutes\":N}} (N >= 5), \
         {{\"kind\":\"schedule\",\"at\":[\"HH:MM\"],\"weekdaysOnly\":bool}}, \
         {{\"kind\":\"github\",\"repo\":\"owner/name\",\"event\":\"pull_request.opened\"|\"issue.opened\"|\"check.failed\"}}, \
         {{\"kind\":\"mention\"}}, \
         \"connectors\": the ids it needs, only from this list:\n{list}}}\n\n\
         Sentence: {}",
        one_line(text, TEXT_MAX)
    )
}

/// The JSON object in a reply (bare, or fenced, or after a line of words).
fn object_in(raw: &str) -> Option<Reply> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    serde_json::from_str(raw.get(start..=end)?).ok()
}

/// A trigger the model proposed, kept only when it is one of the kinds
/// asked for and reads as one.
fn trigger_of(value: Option<Value>) -> Option<TriggerSource> {
    match serde_json::from_value::<TriggerSource>(value?).ok()? {
        t @ (TriggerSource::Schedule { .. } | TriggerSource::Github { .. } | TriggerSource::Mention) => Some(t),
        _ => None,
    }
}

/// The plain proposal: its first words for a name, the sentence for what
/// it's for, run by hand, nothing to use.
fn plain(text: &str) -> Value {
    let name: String = text.split_whitespace().take(3).collect::<Vec<_>>().join(" ");
    json!({
        "name": one_line(if name.is_empty() { "New bot" } else { &name }, NAME_MAX),
        "purpose": one_line(text, LINE_MAX),
        "when": "When you start it",
        "connectors": [],
        "proposedBy": "plain",
    })
}

/// What the model proposed, checked: the name and lines cut, the trigger
/// one that reads, the connectors only ones this machine has. `None` when
/// it said nothing usable.
fn checked(reply: Reply, known: &[(String, String)]) -> Option<Value> {
    let name = one_line(&reply.name, NAME_MAX);
    let purpose = one_line(&reply.purpose, LINE_MAX);
    if name.is_empty() || purpose.is_empty() {
        return None;
    }
    let mut connectors: Vec<String> =
        reply.connectors.into_iter().filter(|id| known.iter().any(|(k, _)| k == id)).collect();
    connectors.dedup();
    let mut out = json!({
        "name": name,
        "purpose": purpose,
        "when": one_line(&reply.when, LINE_MAX),
        "connectors": connectors,
        "proposedBy": "model",
    });
    if let Some(trigger) = trigger_of(reply.trigger) {
        out["trigger"] = serde_json::to_value(trigger).unwrap_or(Value::Null);
    }
    Some(out)
}

/// Replies `{ name, purpose, when, trigger?, connectors, proposedBy }`.
pub(crate) async fn propose_bot(rpc: &EngineRpc, text: &str) -> Value {
    let text = text.trim();
    if text.is_empty() {
        return plain("");
    }
    let known = connectors(rpc);
    let harness = rpc.doc_host_ref().default_harness();
    let raw = rpc.orchestration().progress().one_shot(rpc)(harness, prompt(text, &known)).await;
    raw.as_deref().and_then(object_in).and_then(|r| checked(r, &known)).unwrap_or_else(|| plain(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fenced_reply_is_read_and_checked() {
        let known = vec![("gh".to_owned(), "GitHub".to_owned())];
        let raw = "Here:\n```json\n{\"name\":\"PR watcher\",\"purpose\":\"Reviews new pull requests\",\"when\":\"When a PR opens\",\
                   \"trigger\":{\"kind\":\"github\",\"repo\":\"a/b\",\"event\":\"pull_request.opened\"},\
                   \"connectors\":[\"gh\",\"made-up\",\"gh\"]}\n```";
        let out = checked(object_in(raw).expect("object"), &known).expect("usable");
        assert_eq!(out["name"], "PR watcher");
        assert_eq!(out["connectors"], json!(["gh"]));
        assert_eq!(out["trigger"]["kind"], "github");
        assert_eq!(out["proposedBy"], "model");
    }

    #[test]
    fn a_webhook_or_nonsense_trigger_is_dropped() {
        let reply = Reply {
            name: "X".into(),
            purpose: "Y".into(),
            trigger: Some(json!({ "kind": "webhook", "hookId": "h" })),
            ..Reply::default()
        };
        assert!(checked(reply, &[]).expect("usable").get("trigger").is_none());
        let reply = Reply { name: "X".into(), purpose: "Y".into(), trigger: Some(json!("daily")), ..Reply::default() };
        assert!(checked(reply, &[]).expect("usable").get("trigger").is_none());
    }

    #[test]
    fn no_answer_gives_the_plain_proposal() {
        assert!(object_in("I can't help with that").is_none());
        assert!(checked(Reply::default(), &[]).is_none());
        let out = plain("Watch my repo and tell me when CI breaks");
        assert_eq!(out["name"], "Watch my repo");
        assert_eq!(out["proposedBy"], "plain");
        assert_eq!(out["connectors"], json!([]));
    }
}
