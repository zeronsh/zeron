use std::path::Path;
use std::time::Duration;

use futures::StreamExt;
use futures::stream::{self, BoxStream};
use serde_json::Value;
use zeron_proto::AgentEvent;

use crate::HarnessError;

const REFUSAL: &str = "Verify your account to continue";

const LOAD_CODE_ASSIST: &str = "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ineligible {
    pub reason: String,
    pub url: String,
}

pub(crate) fn ineligible(reply: &Value) -> Option<Ineligible> {
    reply.get("ineligibleTiers")?.as_array()?.iter().find_map(|tier| {
        let url = tier.get("validationUrl")?.as_str()?.trim();
        if !url.starts_with("https://") {
            return None;
        }
        let reason = tier
            .get("reasonMessage")
            .or_else(|| tier.get("validationErrorMessage"))
            .and_then(Value::as_str)
            .unwrap_or(REFUSAL)
            .trim()
            .to_owned();
        Some(Ineligible { reason, url: url.to_owned() })
    })
}

pub(crate) fn message(ineligible: &Ineligible) -> String {
    format!(
        "Google hasn't cleared this account for Antigravity yet (Gemini on the web doesn't ask): {} \
         Verify it at {}, then send again.",
        ineligible.reason.replace("\n\n", " "),
        ineligible.url
    )
}

fn token_in(home: &Path) -> Option<String> {
    let dir = home.join("antigravity-acp");
    let valid_token = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty() && *t != "expired")
            .map(str::to_owned)
    };
    if let Ok(bytes) = std::fs::read(dir.join("antigravity-oauth-token"))
        && let Ok(doc) = serde_json::from_slice::<Value>(&bytes)
        && let Some(token) = valid_token(doc.pointer("/token/access_token"))
    {
        return Some(token);
    }
    let bytes = std::fs::read(dir.join("acp_token.json")).ok()?;
    let token = serde_json::from_slice::<Value>(&bytes).ok()?;
    valid_token(token.get("token")).or_else(|| valid_token(token.get("access_token")))
}

async fn ask(token: &str) -> Option<Ineligible> {
    let reply = reqwest::Client::new()
        .post(LOAD_CODE_ASSIST)
        .bearer_auth(token)
        .json(&serde_json::json!({ "metadata": { "ideType": "ANTIGRAVITY", "pluginType": "GEMINI" } }))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?
        .json::<Value>()
        .await
        .ok()?;
    ineligible(&reply)
}

pub(crate) fn explain_refusals(
    events: BoxStream<'static, Result<AgentEvent, HarnessError>>,
    home: Option<std::path::PathBuf>,
) -> BoxStream<'static, Result<AgentEvent, HarnessError>> {
    stream::unfold(
        (events, String::new(), false),
        move |(mut events, mut turn_text, mut said)| {
            let home = home.clone();
            async move {
                let event = events.next().await?;
                let mut out = vec![];
                match &event {
                    Ok(AgentEvent::TextDelta { text }) => {
                        if turn_text.len() < 4096 {
                            turn_text.push_str(text);
                        }
                    }
                    Ok(AgentEvent::Error { message: msg }) => {
                        if msg.contains(REFUSAL) && !said {
                            let token = home.as_deref().and_then(token_in);
                            if let Some(found) = match token {
                                Some(token) => ask(&token).await,
                                None => None,
                            } {
                                said = true;
                                out.push(Ok(AgentEvent::Error { message: message(&found) }));
                            }
                        }
                    }
                    Ok(AgentEvent::Done { error, .. }) => {
                        let refused = turn_text.contains(REFUSAL)
                            || error.as_deref().is_some_and(|e| e.contains(REFUSAL));
                        if refused && !said {
                            let token = home.as_deref().and_then(token_in);
                            if let Some(found) = match token {
                                Some(token) => ask(&token).await,
                                None => None,
                            } {
                                said = true;
                                out.push(Ok(AgentEvent::Error { message: message(&found) }));
                            }
                        }
                        turn_text.clear();
                    }
                    _ => {}
                }
                out.push(event);
                Some((stream::iter(out), (events, turn_text, said)))
            }
        },
    )
    .flatten()
    .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_names_why_and_where() {
        let reply = serde_json::json!({
            "currentTier": { "id": "standard-tier", "name": "Antigravity" },
            "ineligibleTiers": [{
                "reasonCode": "VALIDATION_REQUIRED",
                "reasonMessage": "Your current account is not eligible for Antigravity. Verify your account to continue.\n\nAlternatively, try signing in with another personal Google account.",
                "tierId": "free-tier",
                "validationErrorMessage": "Verify your account to continue.",
                "validationUrl": "https://accounts.google.com/v3/signin/continue?plt=x&flowName=GlifWebSignIn"
            }]
        });
        let found = ineligible(&reply).unwrap();
        assert_eq!(found.url, "https://accounts.google.com/v3/signin/continue?plt=x&flowName=GlifWebSignIn");
        let said = message(&found);
        assert!(said.contains("not eligible for Antigravity") && said.contains(&found.url), "{said}");
        assert!(!said.contains("\n\n"));
        assert_eq!(ineligible(&serde_json::json!({ "currentTier": {} })), None);
        let no_link = serde_json::json!({ "ineligibleTiers": [{ "reasonCode": "INELIGIBLE_ACCOUNT", "reasonMessage": "No." }] });
        assert_eq!(ineligible(&no_link), None, "nothing to send the person to");
    }

    #[tokio::test]
    async fn only_a_refused_turn_with_a_readable_token_is_explained() {
        let done = || Ok(AgentEvent::Done { status: zeron_proto::DoneStatus::Completed, result: None, error: None, session_id: None });
        let text = |t: &str| Ok(AgentEvent::TextDelta { text: t.into() });
        let collect = |events: Vec<Result<AgentEvent, HarnessError>>, home| async move {
            explain_refusals(stream::iter(events).boxed(), home).collect::<Vec<_>>().await
        };
        let plain = collect(vec![text("OK"), done()], None).await;
        assert_eq!(plain.len(), 2);
        let refused = collect(vec![text("request failed (code 403): Verify your account to continue."), done()], None).await;
        assert_eq!(refused.len(), 2, "no token to ask google with");
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(token_in(empty.path()), None);
        std::fs::create_dir_all(empty.path().join("antigravity-acp")).unwrap();
        std::fs::write(
            empty.path().join("antigravity-acp/acp_token.json"),
            r#"{"token":"ya29.legacy","refresh_token":""}"#,
        )
        .unwrap();
        assert_eq!(token_in(empty.path()).as_deref(), Some("ya29.legacy"));
        std::fs::write(
            empty.path().join("antigravity-acp/acp_token.json"),
            r#"{"access_token":"ya29.legacy-access","refresh_token":""}"#,
        )
        .unwrap();
        assert_eq!(token_in(empty.path()).as_deref(), Some("ya29.legacy-access"));
        std::fs::write(
            empty.path().join("antigravity-acp/antigravity-oauth-token"),
            r#"{"token":{"access_token":"expired","token_type":"Bearer"},"auth_method":"consumer"}"#,
        )
        .unwrap();
        assert_eq!(
            token_in(empty.path()).as_deref(),
            Some("ya29.legacy-access"),
            "expired sentinel must fall back instead of being returned as a token"
        );
        std::fs::write(
            empty.path().join("antigravity-acp/antigravity-oauth-token"),
            r#"{"token":{"access_token":"ya29.unified","token_type":"Bearer"},"auth_method":"consumer"}"#,
        )
        .unwrap();
        assert_eq!(token_in(empty.path()).as_deref(), Some("ya29.unified"));
    }
}
