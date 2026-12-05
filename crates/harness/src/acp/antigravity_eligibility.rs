//! antigravity refuses an account google hasn't cleared for it with a bare
//! reply — "request failed (code 403): Verify your account to continue." in
//! older builds, just "⚠ Verification Required" in 1.5 — no link, no account,
//! no way out. signing in again doesn't clear it (the flag is on the google
//! account); verifying the account at google's link does, or using another
//! account. google gives the link in the 403 its code assist answers
//! `retrieveUserQuotaSummary` with (`VALIDATION_REQUIRED`, `validation_url`
//! in the error's details), or in older replies in `loadCodeAssist`'s
//! `ineligibleTiers` (`validationUrl`). so every turn whose reply says so is
//! followed by an error naming the account, the link and the other way out,
//! asked with the token antigravity runs on.

use std::path::Path;
use std::time::Duration;

use futures::StreamExt;
use futures::stream::{self, BoxStream};
use serde_json::Value;
use zeron_proto::AgentEvent;

use crate::HarnessError;

/// whether a whole turn's reply is antigravity's refusal when google wants
/// the account verified, and nothing else: 1.5's bare "⚠ Verification
/// Required", or older builds' "request failed (code 403): Verify your account
/// to continue." — never a reply that only mentions those words.
fn is_refusal(text: &str) -> bool {
    let text = text.trim().trim_start_matches('⚠').trim().to_lowercase();
    text == "verification required"
        || (text.starts_with("request failed (code 403)")
            && text.contains("verify your account to continue")
            && text.lines().count() <= 3)
}

/// how long a refused turn waits on google for the verify link; without it
/// the way out (signing in again) is still told.
const ASK_TIMEOUT: Duration = Duration::from_secs(3);

/// where google answers an account it wants verified with the link: the
/// consumer endpoint antigravity runs on, then the gcp one.
const ASKED: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary",
    "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist",
];

/// why google won't run antigravity on the account, and where it's fixed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ineligible {
    pub url: String,
}

/// the link google gives to verify the account: in a 403's error details
/// (`metadata.validation_url`), or in `loadCodeAssist`'s `ineligibleTiers`
/// (`validationUrl`).
pub(crate) fn ineligible(reply: &Value) -> Option<Ineligible> {
    let in_error = reply
        .pointer("/error/details")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|detail| detail.pointer("/metadata/validation_url"));
    let in_tiers = reply
        .get("ineligibleTiers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tier| tier.get("validationUrl"));
    in_error.chain(in_tiers).find_map(|url| {
        let url = url.as_str()?.trim();
        url.starts_with("https://").then(|| Ineligible { url: url.to_owned() })
    })
}

/// the error a refused turn gets: which account, google's link when there
/// is one, and the other way out (another account).
pub(crate) fn message(account: Option<&str>, ineligible: Option<&Ineligible>) -> String {
    let account = match account {
        Some(email) => format!("the Antigravity account {email}"),
        None => "this Antigravity account".to_owned(),
    };
    // (a markdown link: the chat draws the error as markdown, so it's one
    // click to google; parentheses escaped so the link can't end early.)
    let verify = match ineligible {
        Some(found) => format!(
            "[Verify account]({}) in a browser signed in as that account, then send again.",
            found.url.replace('(', "%28").replace(')', "%29").replace(' ', "%20")
        ),
        None => "Verify it with Google in a browser signed in as that account, then send again.".to_owned(),
    };
    format!(
        "Google wants {account} verified before it runs. {verify} Or switch to another account \
         in Settings → Providers → Antigravity. Signing in again doesn't clear it."
    )
}

/// the account antigravity's token file was signed in as.
fn account_in(home: &Path) -> Option<String> {
    let bytes = std::fs::read(home.join("antigravity-acp/antigravity-oauth-token")).ok()?;
    let doc = serde_json::from_slice::<Value>(&bytes).ok()?;
    doc.get("id_token_email")?
        .as_str()
        .map(str::trim)
        .filter(|e| e.contains('@'))
        .map(str::to_owned)
}

/// the access token antigravity runs on, when it keeps it as a file in
/// `home` (a cloud machine's, a sign-in zeron made): checks the unified CLI's
/// `antigravity-oauth-token` (`token.access_token`) first, then falls back to
/// legacy `acp_token.json`'s `token`.
fn token_in(home: &Path) -> Option<String> {
    let dir = home.join("antigravity-acp");
    if let Ok(bytes) = std::fs::read(dir.join("antigravity-oauth-token"))
        && let Ok(doc) = serde_json::from_slice::<Value>(&bytes)
        && let Some(token) = doc
            .get("token")
            .and_then(|t| t.get("access_token"))
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
    {
        return Some(token.to_owned());
    }
    let bytes = std::fs::read(dir.join("acp_token.json")).ok()?;
    let token = serde_json::from_slice::<Value>(&bytes).ok()?;
    token
        .get("token")?
        .as_str()
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}

/// google's link for the account, asked with its token (the reply is read
/// whatever its status: the link comes in a 403); within [`ASK_TIMEOUT`].
async fn ask(token: &str) -> Option<Ineligible> {
    let client = reqwest::Client::new();
    let asked = async {
        for url in ASKED {
            let body = if url.ends_with("loadCodeAssist") {
                serde_json::json!({ "metadata": { "ideType": "ANTIGRAVITY", "pluginType": "GEMINI" } })
            } else {
                serde_json::json!({})
            };
            let Ok(reply) = client.post(url).bearer_auth(token).json(&body).send().await else {
                continue;
            };
            if let Some(found) = reply.json::<Value>().await.ok().as_ref().and_then(ineligible) {
                return Some(found);
            }
        }
        None
    };
    tokio::time::timeout(ASK_TIMEOUT, asked).await.ok().flatten()
}

/// `events`, with an error after every turn whose reply says google wants
/// the account verified, naming the account and the way out (`home`:
/// antigravity's home).
pub(crate) fn explain_refusals(
    events: BoxStream<'static, Result<AgentEvent, HarnessError>>,
    home: Option<std::path::PathBuf>,
) -> BoxStream<'static, Result<AgentEvent, HarnessError>> {
    stream::unfold(
        (events, String::new()),
        move |(mut events, mut turn_text)| {
            let home = home.clone();
            async move {
                let event = events.next().await?;
                let mut out = vec![];
                match &event {
                    Ok(AgentEvent::TextDelta { text }) => {
                        // (only enough of the turn to find the refusal in.)
                        if turn_text.len() < 4096 {
                            turn_text.push_str(text);
                        }
                    }
                    Ok(AgentEvent::Done { .. }) => {
                        if is_refusal(&turn_text) {
                            let account = home.as_deref().and_then(account_in);
                            let found = match home.as_deref().and_then(token_in) {
                                Some(token) => ask(&token).await,
                                None => None,
                            };
                            out.push(Ok(AgentEvent::Error {
                                message: message(account.as_deref(), found.as_ref()),
                            }));
                        }
                        turn_text.clear();
                    }
                    _ => {}
                }
                out.push(event);
                Some((stream::iter(out), (events, turn_text)))
            }
        },
    )
    .flatten()
    .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `loadCodeAssist` for an account google wants verified (live reply,
    /// shortened): the free tier ineligible, with its reason and link.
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
        let said = message(Some("a@gmail.com"), Some(&found));
        assert!(said.contains("a@gmail.com") && said.contains("another account"), "{said}");
        assert!(said.contains(&format!("[Verify account]({})", found.url)), "one click to google: {said}");
        let odd = message(None, Some(&Ineligible { url: "https://accounts.google.com/x?a=(b) c".into() }));
        assert!(odd.contains("[Verify account](https://accounts.google.com/x?a=%28b%29%20c)"), "{odd}");
        let bare = message(None, None);
        assert!(bare.contains("this Antigravity account") && bare.contains("Settings → Providers → Antigravity"), "{bare}");
        assert!(!bare.contains("https://"));
        // 1.5's 403 on retrieveUserQuotaSummary (live reply, shortened).
        let refused = serde_json::json!({ "error": {
            "code": 403, "status": "PERMISSION_DENIED", "message": "Verify your account to continue.",
            "details": [
                { "@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "VALIDATION_REQUIRED",
                  "metadata": { "validation_url": "https://accounts.google.com/v3/signin/continue?plt=y" } }
            ]
        }});
        assert_eq!(ineligible(&refused).unwrap().url, "https://accounts.google.com/v3/signin/continue?plt=y");
        let subscription = serde_json::json!({ "error": { "code": 403, "details": [{ "reason": "SUBSCRIPTION_REQUIRED", "metadata": {} }] } });
        assert_eq!(ineligible(&subscription), None);
        assert_eq!(ineligible(&serde_json::json!({ "currentTier": {} })), None);
        let no_link = serde_json::json!({ "ineligibleTiers": [{ "reasonCode": "INELIGIBLE_ACCOUNT", "reasonMessage": "No." }] });
        assert_eq!(ineligible(&no_link), None, "nothing to send the person to");
    }

    /// a turn without the refusal passes as it came; a refused turn always
    /// gets the way out, even when there's no token to ask google with.
    #[tokio::test]
    async fn every_refused_turn_is_explained_and_nothing_else() {
        let done = || Ok(AgentEvent::Done { status: zeron_proto::DoneStatus::Completed, result: None, error: None, session_id: None });
        let text = |t: &str| Ok(AgentEvent::TextDelta { text: t.into() });
        let collect = |events: Vec<Result<AgentEvent, HarnessError>>, home| async move {
            explain_refusals(stream::iter(events).boxed(), home).collect::<Vec<_>>().await
        };
        let plain = collect(vec![text("OK"), done()], None).await;
        assert_eq!(plain.len(), 2);
        // a normal reply that only talks about the words is not a refusal.
        for reply in [
            "Here's the doc: when the status is Verification Required, the user opens the link.",
            "## Verification required\n\nSteps to verify your account to continue:\n1. Open settings.",
            "⚠ Verification Required fields are marked with a star.",
        ] {
            let normal = collect(vec![text(reply), done()], None).await;
            assert_eq!(normal.len(), 2, "not a refusal: {reply}");
        }
        for reply in ["request failed (code 403): Verify your account to continue.", "\n⚠ Verification Required\n"] {
            let refused = collect(vec![text(reply), done(), text(reply), done()], None).await;
            assert_eq!(refused.len(), 6, "every refused turn is explained: {reply}");
            assert!(
                matches!(&refused[1], Ok(AgentEvent::Error { message }) if message.contains("another account")),
                "{:?}",
                refused[1]
            );
        }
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
            empty.path().join("antigravity-acp/antigravity-oauth-token"),
            r#"{"token":{"access_token":"ya29.unified","token_type":"Bearer"},"auth_method":"consumer","id_token_email":"a@gmail.com"}"#,
        )
        .unwrap();
        assert_eq!(token_in(empty.path()).as_deref(), Some("ya29.unified"));
        assert_eq!(account_in(empty.path()).as_deref(), Some("a@gmail.com"));
    }
}
