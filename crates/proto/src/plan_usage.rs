use chrono::{DateTime, Utc};

use crate::{AgentUsageWindow, HarnessId};

pub fn from_reply(
    harness: HarnessId,
    body: &serde_json::Value,
) -> Option<(Vec<AgentUsageWindow>, Option<String>)> {
    match harness {
        HarnessId::ClaudeCode => claude_gateway(body).or_else(|| claude(body).map(|windows| (windows, None))),
        HarnessId::Codex => codex(body),
        HarnessId::Antigravity => antigravity(body),
        _ => None,
    }
}

pub fn antigravity(body: &serde_json::Value) -> Option<(Vec<AgentUsageWindow>, Option<String>)> {
    let data = body.pointer("/command/data").unwrap_or(body);
    let groups = data.get("groups")?.as_array()?;
    let mut ranked = Vec::new();
    for group in groups {
        let name = group
            .get("displayName")
            .or_else(|| group.get("display_name"))
            .or_else(|| group.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let (group_rank, group_label) = antigravity_group(name);
        for bucket in group.get("buckets").and_then(|b| b.as_array()).into_iter().flatten() {
            if bucket.get("disabled").and_then(|d| d.as_bool()) == Some(true) {
                continue;
            }
            let Some(remaining) = bucket
                .get("remainingFraction")
                .or_else(|| bucket.get("remaining_fraction"))
                .and_then(|v| v.as_f64())
            else {
                continue;
            };
            let (span_rank, span) = antigravity_span(bucket);
            ranked.push((
                (group_rank, group_label.clone(), span_rank),
                AgentUsageWindow {
                    label: format!("{group_label} {span}"),
                    used_fraction: (1.0 - remaining).clamp(0.0, 1.0) as f32,
                    resets_at: parse_when(
                        bucket.get("resetTime").or_else(|| bucket.get("reset_time")),
                    )
                    .filter(|t| t.timestamp() > 0),
                },
            ));
        }
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0));
    let plan = ["paidTier", "currentTier"]
        .iter()
        .filter_map(|tier| data.get(*tier).or_else(|| body.get(*tier)))
        .find(|tier| tier.get("id").and_then(|id| id.as_str()).is_some_and(|id| id != "free-tier"))
        .and_then(|tier| tier.get("name")?.as_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    Some((ranked.into_iter().map(|(_, window)| window).collect(), plan))
}

fn antigravity_group(name: &str) -> (u8, String) {
    let lower = name.to_ascii_lowercase();
    if lower.contains("gemini") {
        (0, crate::ANTIGRAVITY_USAGE_GEMINI.to_owned())
    } else if lower.contains("claude") || lower.contains("gpt") {
        (1, crate::ANTIGRAVITY_USAGE_OTHER.to_owned())
    } else {
        let short = name.trim().trim_end_matches(" models").trim_end_matches(" Models").trim();
        (2, if short.is_empty() { "Models".to_owned() } else { short.to_owned() })
    }
}

fn antigravity_span(bucket: &serde_json::Value) -> (u8, String) {
    let window = bucket.get("window").and_then(|w| w.as_str()).unwrap_or_default();
    match window.to_ascii_lowercase().as_str() {
        "5h" => (0, "Session".to_owned()),
        "daily" | "day" | "1d" => (1, "Day".to_owned()),
        "weekly" | "week" | "7d" => (2, "Week".to_owned()),
        "monthly" | "month" | "30d" => (3, "Month".to_owned()),
        _ => {
            let name = bucket
                .get("displayName")
                .or_else(|| bucket.get("display_name"))
                .or_else(|| bucket.get("name"))
                .and_then(|n| n.as_str())
                .map(|n| n.trim_end_matches(" Remaining").trim_end_matches(" Limit").trim())
                .filter(|n| !n.is_empty())
                .unwrap_or("Limit");
            (4, name.to_owned())
        }
    }
}

/// Summary of the gateway's active key. Credits track observed traffic across calendar months.
pub fn claude_gateway(body: &serde_json::Value) -> Option<(Vec<AgentUsageWindow>, Option<String>)> {
    if body.get("schema")?.as_str()? != "zeron.claude-usage.v1" {
        return None;
    }
    let keys = body.get("keys")?.as_array()?;
    if keys.is_empty() {
        return Some((vec![], Some("Gateway · No upstream keys configured".into())));
    }
    if body.get("active_key")?.is_null() {
        return Some((vec![], Some("Gateway · All keys out of credit".into())));
    }
    let active = body.get("active_key")?.as_str()?;
    let key = keys.iter().find(|k| k["label"].as_str() == Some(active))?;
    let requests = key["month"]["requests"].as_u64()?;
    let label: String = active.chars().filter(|c| !c.is_control()).take(48).collect();
    let mut plan = format!("{label} · {requests} requests this month");
    let mut windows = vec![];
    if let (Some(budget), Some(left)) = (key["starting_credit_usd"].as_f64(), key["estimated_remaining_usd"].as_f64())
        && budget.is_finite() && budget > 0. && left.is_finite() && left >= 0.
    {
        plan = format!("{label} · ${left:.2} est. left · {requests} requests this month");
        windows.push(AgentUsageWindow {
            label: "Credit used".into(),
            used_fraction: (1. - left / budget).clamp(0., 1.) as f32,
            resets_at: None,
        });
    }
    Some((windows, Some(plan)))
}

pub fn claude(body: &serde_json::Value) -> Option<Vec<AgentUsageWindow>> {
    let mut windows = Vec::new();
    for (key, label) in [("five_hour", "Session"), ("seven_day", "Week")] {
        if let Some(w) = body.get(key)
            && let Some(utilization) = w.get("utilization").and_then(|v| v.as_f64())
        {
            windows.push(AgentUsageWindow {
                label: label.to_string(),
                used_fraction: (utilization / 100.0) as f32,
                resets_at: parse_when(w.get("resets_at")),
            });
        }
    }
    (!windows.is_empty()).then_some(windows)
}

pub fn codex(body: &serde_json::Value) -> Option<(Vec<AgentUsageWindow>, Option<String>)> {
    let rl = body.get("rate_limit")?;
    let mut windows = Vec::new();
    for key in ["primary_window", "secondary_window"] {
        if let Some(w) = rl.get(key)
            && let Some(used) = w.get("used_percent").and_then(|v| v.as_f64())
        {
            let span = w
                .get("limit_window_seconds")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            windows.push(AgentUsageWindow {
                label: codex_window_label(span).to_string(),
                used_fraction: (used / 100.0) as f32,
                resets_at: parse_when(w.get("reset_at")),
            });
        }
    }
    if windows.is_empty() {
        return None;
    }
    let plan = body
        .get("plan_type")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    Some((windows, codex_plan(plan)))
}

pub fn codex_plan(plan: Option<&str>) -> Option<String> {
    let plan = plan?;
    let mut chars = plan.chars();
    let first = chars.next()?;
    Some(format!(
        "ChatGPT {}{}",
        first.to_uppercase(),
        chars.as_str()
    ))
}

pub fn codex_window_label(span_seconds: i64) -> &'static str {
    const DAY: i64 = 86_400;
    if span_seconds >= 28 * DAY {
        "Month"
    } else if span_seconds >= 5 * DAY {
        "Week"
    } else {
        "Session"
    }
}

pub fn parse_when(value: Option<&serde_json::Value>) -> Option<DateTime<Utc>> {
    match value? {
        serde_json::Value::Number(n) => DateTime::<Utc>::from_timestamp(n.as_i64()?, 0),
        serde_json::Value::String(s) => DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|t| t.with_timezone(&Utc)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn antigravity_limits_by_group_and_span() {
        let body = serde_json::json!({
            "groups": [{
                "displayName": "Claude and GPT models",
                "description": "Models within this group: Claude Opus, Claude Sonnet, GPT-OSS",
                "buckets": [
                    { "bucketId": "3p-weekly", "displayName": "Weekly Limit Remaining", "window": "weekly",
                      "resetTime": "2026-11-26T21:17:50Z", "remainingFraction": 0.75 },
                    { "bucketId": "3p-5h", "displayName": "Five Hour Limit Remaining", "window": "5h",
                      "resetTime": "2026-11-20T02:17:50Z", "remainingFraction": 1 }
                ]
            }],
            "currentTier": { "id": "free-tier", "name": "Antigravity" },
            "paidTier": { "id": "g1-ultra-tier", "name": "Google AI Ultra" }
        });
        let (windows, plan) = antigravity(&body).unwrap();
        let labels: Vec<&str> = windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["Claude & GPT Session", "Claude & GPT Week"]);
        assert_eq!(windows[0].used_fraction, 0.0);
        assert!((windows[1].used_fraction - 0.25).abs() < 1e-6);
        assert_eq!(windows[1].resets_at.unwrap().to_rfc3339(), "2026-11-26T21:17:50+00:00");
        assert_eq!(plan.as_deref(), Some("Google AI Ultra"));
        assert_eq!(from_reply(HarnessId::Antigravity, &body).unwrap().0.len(), 2);
    }

    #[test]
    fn antigravity_orders_gemini_first_and_skips_what_isnt_a_meter() {
        let body = serde_json::json!({
            "groups": [
                { "displayName": "Claude and GPT models", "buckets": [{ "window": "weekly", "remainingFraction": 0.5 }] },
                { "displayName": "Gemini Models", "buckets": [
                    { "window": "weekly", "remainingFraction": 0.9 },
                    { "window": "5h", "remainingFraction": 0.2 },
                    { "window": "daily", "disabled": true, "remainingFraction": 0.0 },
                    { "displayName": "Requests", "remainingAmount": "100" }
                ] },
                { "displayName": "Imagen models", "buckets": [{ "displayName": "Daily Limit Remaining", "remainingFraction": 1.4 }] }
            ],
            "currentTier": { "id": "free-tier", "name": "Antigravity" }
        });
        let (windows, plan) = antigravity(&body).unwrap();
        let labels: Vec<&str> = windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["Gemini Session", "Gemini Week", "Claude & GPT Week", "Imagen Daily"]);
        assert!((windows[0].used_fraction - 0.8).abs() < 1e-6);
        assert_eq!(windows[3].used_fraction, 0.0, "clamped");
        assert_eq!(plan, None);
        assert_eq!(antigravity(&serde_json::json!({ "error": "x" })), None);
        assert_eq!(antigravity(&serde_json::json!({ "groups": [] })), Some((Vec::new(), None)));
    }

    #[test]
    fn antigravity_parses_official_agy_cli_usage_json() {
        let body = serde_json::json!({
            "status": "SUCCESS",
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {
                                    "id": "gemini-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "remaining_fraction": 0.8,
                                    "reset_time": "2026-12-13T05:36:42Z"
                                },
                                {
                                    "id": "gemini-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 0.25,
                                    "reset_time": "2026-12-06T10:36:42Z"
                                }
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "buckets": [
                                {
                                    "id": "3p-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 1.0,
                                    "reset_time": "1970-01-01T00:00:00Z"
                                }
                            ]
                        }
                    ]
                }
            }
        });
        let (windows, plan) = antigravity(&body).unwrap();
        let labels: Vec<&str> = windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["Gemini Session", "Gemini Week", "Claude & GPT Session"]);
        assert!((windows[0].used_fraction - 0.75).abs() < 1e-6);
        assert!((windows[1].used_fraction - 0.2).abs() < 1e-6);
        assert_eq!(windows[2].used_fraction, 0.0);
        assert_eq!(windows[2].resets_at, None, "unix epoch placeholder is omitted");
        assert_eq!(plan, None);
    }
}
