use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::host::{Host, Mode};
use super::rpc::Inbound;
use crate::HarnessError;

const LOGIN_WAIT: Duration = Duration::from_secs(15 * 60);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuseAccount {
    pub state: String,
    pub label: Option<String>,
    pub avatar_url: Option<String>,
    pub credential_required: bool,
}

impl MuseAccount {
    fn parse(value: &Value) -> Self {
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        Self {
            state: text("state").unwrap_or_else(|| "loggedOut".into()),
            label: text("label"),
            avatar_url: text("avatarUrl"),
            credential_required: value
                .get("credentialRequired")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }
    }

    pub fn signed_in(&self) -> bool {
        self.state != "loggedOut"
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MuseUsageWindow {
    pub used_percent: f64,
    pub resets_at_ms: Option<i64>,
    pub duration_mins: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MuseUsage {
    pub tier: String,
    pub window: MuseUsageWindow,
    pub weekly: MuseUsageWindow,
}

impl MuseUsage {
    pub fn windows(&self) -> Vec<zeron_proto::AgentUsageWindow> {
        let resets = |ms: Option<i64>| ms.and_then(chrono::DateTime::from_timestamp_millis);
        let fraction = |percent: f64| (percent / 100.0).clamp(0.0, 1.0) as f32;
        vec![
            zeron_proto::AgentUsageWindow {
                label: zeron_proto::plan_usage::codex_window_label(
                    self.window.duration_mins.unwrap_or(0) * 60,
                )
                .to_string(),
                used_fraction: fraction(self.window.used_percent),
                resets_at: resets(self.window.resets_at_ms),
            },
            zeron_proto::AgentUsageWindow {
                label: "Week".into(),
                used_fraction: fraction(self.weekly.used_percent),
                resets_at: resets(self.weekly.resets_at_ms),
            },
        ]
    }

    pub(super) fn parse(value: &Value) -> Option<Self> {
        let window = |v: &Value| {
            Some(MuseUsageWindow {
                used_percent: v.get("usedPercent")?.as_f64()?,
                resets_at_ms: v.get("resetsAtMs").and_then(Value::as_i64),
                duration_mins: v.get("windowDurationMins").and_then(Value::as_i64),
            })
        };
        Some(Self {
            tier: value.get("tier")?.as_str()?.to_owned(),
            window: window(value.get("window")?)?,
            weekly: window(value.get("weekly")?)?,
        })
    }
}

async fn open(exe: &std::path::Path, env: &BTreeMap<String, String>) -> Result<Host, HarnessError> {
    let cwd: PathBuf = std::env::temp_dir();
    let mut host = Host::spawn(exe, &cwd, Mode::ReadOnly, env)?;
    host.initialize_with(true, true).await?;
    Ok(host)
}

async fn ask(host: &mut Host, method: &str, params: Value) -> Result<Value, HarnessError> {
    host.call(method, params, &mut Vec::new())
        .await?
        .map_err(|failure| super::host::failed(method, &failure))
}

pub async fn read(
    exe: &std::path::Path,
    env: &BTreeMap<String, String>,
) -> Result<MuseAccount, HarnessError> {
    let mut host = open(exe, env).await?;
    let state = ask(&mut host, "account/read", json!({})).await;
    host.shutdown(SHUTDOWN_GRACE).await;
    Ok(MuseAccount::parse(&state?))
}

pub(super) const NO_MODELS: &str = "Muse returned no models; run `muse` and sign in with /login";

pub(super) fn says_signed_out(message: &str) -> bool {
    let message = message.trim_start().to_ascii_lowercase();
    message.starts_with("not logged in") || message.starts_with("missing meta credentials")
}

pub(super) async fn explain_no_models(
    exe: &std::path::Path,
    env: &BTreeMap<String, String>,
    said: &str,
) -> String {
    match tokio::time::timeout(Duration::from_secs(10), read(exe, env)).await {
        Ok(Ok(account)) => no_models_message(&account, said),
        _ => said.to_owned(),
    }
}

fn no_models_message(account: &MuseAccount, said: &str) -> String {
    if !account.signed_in() {
        return said.to_owned();
    }
    let who = account
        .label
        .as_deref()
        .map(|label| format!(" ({label})"))
        .unwrap_or_default();
    format!(
        "Muse is signed in{who}, but Meta offers that account no Muse models: it has no active \
         Muse plan. Check the account at dev.meta.ai, or sign in with another Meta account."
    )
}

pub async fn usage(
    exe: &std::path::Path,
    env: &BTreeMap<String, String>,
) -> Result<Option<MuseUsage>, HarnessError> {
    let mut host = open(exe, env).await?;
    let usage = ask(&mut host, "usage/read", json!({})).await;
    host.shutdown(SHUTDOWN_GRACE).await;
    Ok(usage?.get("usage").and_then(MuseUsage::parse))
}

pub async fn logout(
    exe: &std::path::Path,
    env: &BTreeMap<String, String>,
) -> Result<MuseAccount, HarnessError> {
    let mut host = open(exe, env).await?;
    let state = ask(&mut host, "account/logout", json!({})).await;
    host.shutdown(SHUTDOWN_GRACE).await;
    Ok(MuseAccount::parse(&state?))
}

pub struct DeviceLogin {
    pub verification_url: String,
    pub user_code: String,
    host: Option<Host>,
}

pub async fn start_device_login(
    exe: &std::path::Path,
    env: &BTreeMap<String, String>,
) -> Result<DeviceLogin, HarnessError> {
    let mut host = open(exe, env).await?;
    let started = ask(
        &mut host,
        "account/loginStart",
        json!({ "type": "deviceCode" }),
    )
    .await;
    let started = match started {
        Ok(started) => started,
        Err(error) => {
            host.shutdown(SHUTDOWN_GRACE).await;
            return Err(error);
        }
    };
    let text = |key: &str| {
        started
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let (Some(verification_url), Some(user_code)) = (text("verificationUrl"), text("userCode"))
    else {
        host.shutdown(SHUTDOWN_GRACE).await;
        return Err(HarnessError::Protocol(
            "Muse didn't return a sign-in code".into(),
        ));
    };
    Ok(DeviceLogin {
        verification_url,
        user_code,
        host: Some(host),
    })
}

impl DeviceLogin {
    pub async fn finish(mut self) -> Result<MuseAccount, String> {
        let mut host = self.host.take().expect("finished once");
        let outcome = tokio::time::timeout(LOGIN_WAIT, async {
            loop {
                match host.next().await {
                    Ok(Inbound::Notification { method, params })
                        if method == "account/loginCompleted" =>
                    {
                        tracing::info!(target: "zeron_harness::muse", outcome = ?params.get("outcome"), message = ?params.get("message"), "Muse sign-in completed");
                        return Ok(params);
                    }
                    Ok(Inbound::Notification { method, .. }) => {
                        tracing::info!(target: "zeron_harness::muse", %method, "Muse sign-in host notification");
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!(target: "zeron_harness::muse", %error, stderr = ?host.tail.snapshot(), "Muse sign-in host failed");
                        return Err(error.to_string());
                    }
                }
            }
        })
        .await
        .unwrap_or_else(|_| Err("The sign-in timed out.".into()));
        let result = match outcome {
            Ok(params) => {
                let outcome = params
                    .get("outcome")
                    .and_then(Value::as_str)
                    .unwrap_or("failed");
                if outcome == "granted" {
                    ask(&mut host, "account/read", json!({}))
                        .await
                        .map(|state| MuseAccount::parse(&state))
                        .map_err(|error| error.to_string())
                } else {
                    Err(params
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .unwrap_or_else(|| match outcome {
                            "denied" => "The sign-in was denied.".into(),
                            "expired" => "The sign-in code expired before it was approved.".into(),
                            "cancelled" => "The sign-in was cancelled.".into(),
                            _ => "The sign-in failed.".into(),
                        }))
                }
            }
            Err(error) => {
                let _ = ask(&mut host, "account/loginCancel", json!({})).await;
                Err(error)
            }
        };
        host.shutdown(SHUTDOWN_GRACE).await;
        result
    }
}

impl Drop for DeviceLogin {
    fn drop(&mut self) {
        self.host.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_models_with_a_sign_in_says_meta_offers_none() {
        let signed_in = MuseAccount {
            state: "accountLogin".into(),
            label: Some("someone@example.com".into()),
            avatar_url: None,
            credential_required: true,
        };
        let said = "not logged in: run /login to add an API key";
        assert!(says_signed_out(said));
        assert!(says_signed_out("missing meta credentials: run `muse login`"));
        assert!(!says_signed_out("API error 402: Billing verification failed"));
        let explained = no_models_message(&signed_in, said);
        assert!(explained.contains("signed in (someone@example.com)") && explained.contains("no Muse models"), "{explained}");
        let signed_out = MuseAccount { state: "loggedOut".into(), label: None, ..signed_in };
        assert_eq!(no_models_message(&signed_out, said), said);
    }

    #[test]
    fn account_and_usage_parse_the_schema_shapes() {
        let account = MuseAccount::parse(&json!({
            "state": "accountLogin", "label": "a@example.com",
            "avatarUrl": "https://x/y.png", "credentialRequired": true
        }));
        assert!(account.signed_in());
        assert_eq!(account.label.as_deref(), Some("a@example.com"));
        assert!(
            !MuseAccount::parse(&json!({"state": "loggedOut", "credentialRequired": true}))
                .signed_in()
        );

        let usage = MuseUsage::parse(&json!({
            "observedAtMs": 1, "tier": "pro",
            "window": {"usedPercent": 42, "resetsAtMs": 1000, "windowDurationMins": 300},
            "weekly": {"usedPercent": 105, "resetsAtMs": 2000}
        }))
        .unwrap();
        assert_eq!(usage.window.duration_mins, Some(300));
        assert_eq!(usage.weekly.used_percent, 105.0);
        assert!(MuseUsage::parse(&json!({"tier": "pro"})).is_none());
    }
}
