use serde_json::Value;
use zeron_proto::{
    AgentEvent, DoneStatus, TodoItem, TodoStatus, ToolCall, ToolDiff, ToolReview, ToolReviewStatus,
};

use crate::acp::normalize::file_diff;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Started,
    Completed,
}

fn field<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|k| v.get(*k))
}

fn str_field(v: &Value, keys: &[&str]) -> String {
    field(v, keys)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

pub(crate) fn delta_text(params: &Value) -> Option<String> {
    field(params, &["delta", "textDelta"])
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[derive(Default)]
pub(crate) struct ReasoningStream {
    last_part: Option<(String, bool, u64)>,
    announced_summary: Option<(String, u64)>,
    trailing_newlines: usize,
}

impl ReasoningStream {
    pub(crate) fn map(&mut self, method: &str, params: &Value) -> Vec<AgentEvent> {
        let id = item_id(params);
        let summary = method != "item/reasoning/textDelta";
        let index = field(
            params,
            if summary {
                &["summaryIndex", "summary_index"]
            } else {
                &["contentIndex", "content_index"]
            },
        )
        .and_then(Value::as_u64)
        .or_else(|| {
            self.announced_summary
                .as_ref()
                .filter(|(item, _)| summary && item == &id)
                .map(|(_, index)| *index)
        })
        .unwrap_or(0);
        if method == "item/reasoning/summaryPartAdded" {
            self.announced_summary = Some((id, index));
            return Vec::new();
        }
        let Some(text) = delta_text(params) else {
            return Vec::new();
        };
        let part = (id, summary, index);
        let mut events = Vec::new();
        if self.last_part.as_ref().is_some_and(|last| last != &part) {
            let leading_newlines = text.chars().take_while(|&c| c == '\n').count();
            let missing = 2usize.saturating_sub(self.trailing_newlines + leading_newlines);
            if missing > 0 {
                events.push(AgentEvent::ReasoningDelta {
                    text: "\n".repeat(missing),
                });
                self.trailing_newlines += missing;
            }
        }
        let trailing = text.chars().rev().take_while(|&c| c == '\n').count();
        self.trailing_newlines = if trailing == text.len() {
            self.trailing_newlines + trailing
        } else {
            trailing
        };
        self.last_part = Some(part);
        events.push(AgentEvent::ReasoningDelta { text });
        events
    }
}

pub(crate) fn auto_review_event(params: &Value) -> Option<AgentEvent> {
    let id = str_field(params, &["targetItemId", "target_item_id"]);
    if id.is_empty() {
        return None;
    }
    let review = params.get("review")?;
    let status = match str_field(review, &["status"]).as_str() {
        "inProgress" | "in_progress" => ToolReviewStatus::Reviewing,
        "approved" => ToolReviewStatus::Approved,
        "denied" => ToolReviewStatus::Denied,
        "timedOut" | "timed_out" => ToolReviewStatus::TimedOut,
        _ => return None,
    };
    let text = |keys: &[&str]| Some(str_field(review, keys)).filter(|s| !s.trim().is_empty());
    Some(AgentEvent::ToolReviewed {
        id,
        review: ToolReview {
            status,
            risk: text(&["riskLevel", "risk_level"]),
            reason: text(&["rationale"]),
        },
    })
}

pub(crate) fn item_id(params: &Value) -> String {
    str_field(params, &["itemId", "item_id"])
}

pub(crate) fn turn_id(params: &Value) -> String {
    params
        .get("turn")
        .map(|t| str_field(t, &["id"]))
        .unwrap_or_default()
}

pub(crate) fn turn_error_message(params: &Value, limits: Option<&Value>) -> Option<String> {
    params
        .get("turn")
        .and_then(|t| t.get("error"))
        .filter(|e| !e.is_null())
        .map(|e| codex_error_text(e, limits))
}

pub(crate) const SIGNED_OUT_MESSAGE: &str = "Codex's credentials were rejected. Run codex login \
     (or check the API key for your model provider), then send again.";

pub(crate) fn codex_error_text(error: &Value, limits: Option<&Value>) -> String {
    let message = str_field(error, &["message"]);
    let details = error
        .get("additionalDetails")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|d| !d.is_empty());
    let info = error.get("codexErrorInfo").unwrap_or(&Value::Null);
    let code = match info {
        Value::String(code) => Some(code.as_str()),
        Value::Object(variant) => variant.keys().next().map(String::as_str),
        _ => None,
    };
    let http_status = info
        .as_object()
        .and_then(|variant| variant.values().next())
        .and_then(|detail| detail.get("httpStatusCode"))
        .and_then(Value::as_u64);
    let limit = match (code, http_status) {
        (Some("unauthorized"), _) | (_, Some(401)) => return SIGNED_OUT_MESSAGE.to_owned(),
        (Some("usageLimitExceeded"), _) => Some("Codex usage limit reached"),
        (Some("rateLimitExceeded"), _) | (_, Some(429)) => Some("Codex rate limit reached"),
        _ => None,
    };
    let text = details.map(str::to_owned).unwrap_or_else(|| {
        if message.is_empty() {
            error.to_string()
        } else {
            message
        }
    });
    let Some(limit) = limit else {
        return text;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    match limits.and_then(|limits| limit_reset_in(limits, now)) {
        Some(wait) => format!("{limit} — it resets in {}.", describe_wait(wait)),
        None if text.is_empty() => format!("{limit}."),
        None => format!("{limit}. {text}"),
    }
}

fn limit_reset_in(limits: &Value, now: i64) -> Option<i64> {
    ["primary", "secondary"]
        .iter()
        .filter_map(|key| limits.get(*key))
        .filter(|window| {
            window
                .get("usedPercent")
                .and_then(Value::as_f64)
                .is_some_and(|used| used >= 100.0)
        })
        .filter_map(|window| window.get("resetsAt").and_then(Value::as_i64))
        .max()
        .map(|at| (at - now).max(0))
}

fn describe_wait(secs: i64) -> String {
    let minutes = (secs + 59) / 60;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => "under a minute".into(),
        (0, 0, m) => format!("{m}m"),
        (0, h, 0) => format!("{h}h"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, 0, _) => format!("{d}d"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

pub(crate) fn merge_rate_limits(held: &mut Option<Value>, params: &Value) {
    let Some(update) = params.get("rateLimits").and_then(Value::as_object) else {
        return;
    };
    let held = held.get_or_insert_with(|| Value::Object(Default::default()));
    if let Some(held) = held.as_object_mut() {
        for (key, value) in update {
            if !value.is_null() {
                held.insert(key.clone(), value.clone());
            }
        }
    }
}

pub(crate) struct ErrorNotice {
    pub(crate) message: String,
    pub(crate) will_retry: bool,
}

pub(crate) fn error_notice(params: &Value, limits: Option<&Value>) -> ErrorNotice {
    let message = match params.get("error").filter(|e| e.is_object()) {
        Some(error) => codex_error_text(error, limits),
        None => str_field(params, &["message"]),
    };
    ErrorNotice {
        message: if message.is_empty() {
            "Codex error".into()
        } else {
            message
        },
        will_retry: params
            .get("willRetry")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

pub(crate) fn settle_turn_error(
    params: &Value,
    held: Option<String>,
    limits: Option<&Value>,
) -> (Option<String>, Option<String>) {
    let failed = params.pointer("/turn/status").and_then(Value::as_str) == Some("failed");
    match turn_error_message(params, limits) {
        Some(error) => (Some(error), None),
        None if failed => (
            Some(held.unwrap_or_else(|| "Codex turn failed".to_owned())),
            None,
        ),
        None => (None, held),
    }
}

pub(crate) fn usage_event(params: &Value) -> Option<AgentEvent> {
    let last = field(params, &["tokenUsage", "token_usage"])?.get("last")?;
    let count = |keys: &[&str]| {
        field(last, keys)
            .and_then(Value::as_u64)
            .unwrap_or_default()
    };
    Some(AgentEvent::Usage {
        input_tokens: count(&["inputTokens", "input_tokens"]),
        output_tokens: count(&["outputTokens", "output_tokens"]),
    })
}

pub(crate) fn context_usage_event(params: &Value) -> Option<AgentEvent> {
    let usage = field(params, &["tokenUsage", "token_usage"])?;
    let last = usage.get("last");
    let tokens = last
        .and_then(|last| field(last, &["totalTokens", "total_tokens"]).and_then(Value::as_u64))
        .or_else(|| {
            let last = last?;
            let input = field(last, &["inputTokens", "input_tokens"])?.as_u64()?;
            Some(
                input.saturating_add(
                    field(last, &["outputTokens", "output_tokens"])
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                ),
            )
        });
    let window = field(usage, &["modelContextWindow", "model_context_window"])
        .and_then(Value::as_u64)
        .filter(|n| *n > 0);
    (tokens.is_some() || window.is_some()).then_some(AgentEvent::ContextUsage { tokens, window })
}

fn tool_lifecycle(phase: Phase, id: String, call: ToolCall, is_error: bool) -> Vec<AgentEvent> {
    match phase {
        Phase::Started => vec![AgentEvent::ToolCall { id, call }],
        Phase::Completed => vec![
            AgentEvent::ToolCall {
                id: id.clone(),
                call,
            },
            AgentEvent::ToolResult {
                id,
                is_error,
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            },
        ],
    }
}

fn file_change_call(changes: &[(String, String)]) -> ToolCall {
    match changes {
        [(path, kind)] if kind == "add" => ToolCall::WriteFile {
            path: path.clone(),
            content: None,
        },
        [(path, kind)] if kind == "update" => ToolCall::EditFile {
            path: path.clone(),
            old_string: None,
            new_string: None,
        },
        [(path, _)] => ToolCall::ApplyPatch {
            path: Some(path.clone()),
        },
        _ => ToolCall::ApplyPatch { path: None },
    }
}

fn change_kind(change: &Value) -> &str {
    change
        .get("kind")
        .and_then(|k| k.as_str().or_else(|| k.get("type")?.as_str()))
        .filter(|k| matches!(*k, "add" | "delete" | "update"))
        .unwrap_or("update")
}

fn file_change_diff(item: &Value) -> Option<ToolDiff> {
    let [change] = item.get("changes")?.as_array()?.as_slice() else {
        return None;
    };
    let path = str_field(change, &["path"]);
    let text = change.get("diff")?.as_str()?;
    if path.is_empty() {
        return None;
    }
    match change_kind(change) {
        "add" => file_diff(path, None, text),
        "delete" => file_diff(path, Some(text), ""),
        _ => {
            let mut lines = text.lines().skip_while(|l| !l.starts_with("@@"));
            lines.next()?;
            let (mut old, mut new) = (String::new(), String::new());
            for line in lines {
                let (sides, text): (&mut [&mut String], &str) = match line.split_at_checked(1) {
                    Some(("@", _)) => return None,
                    Some((" ", text)) => (&mut [&mut old, &mut new], text),
                    Some(("-", text)) => (&mut [&mut old], text),
                    Some(("+", text)) => (&mut [&mut new], text),
                    _ => continue,
                };
                for side in sides {
                    side.push_str(text);
                    side.push('\n');
                }
            }
            file_diff(path, Some(&old), &new)
        }
    }
}

pub(crate) fn plan_update_events(params: &Value) -> Vec<AgentEvent> {
    let Some(plan) = params.get("plan").and_then(Value::as_array) else {
        return Vec::new();
    };
    let items = plan
        .iter()
        .map(|step| {
            TodoItem::new(
                str_field(step, &["step"]),
                TodoStatus::parse(&str_field(step, &["status"])),
            )
        })
        .collect();
    tool_lifecycle(
        Phase::Completed,
        zeron_proto::LIVE_PLAN_TOOL_ID.into(),
        ToolCall::Todo { items },
        false,
    )
}

pub(crate) fn item_type(item: &Value) -> &str {
    item.get("type").and_then(Value::as_str).unwrap_or("")
}

pub(super) fn is_collab_spawn(item: &Value) -> bool {
    matches!(
        item_type(item),
        "collabAgentToolCall" | "collab_agent_tool_call"
    ) && matches!(
        item.get("tool").and_then(Value::as_str),
        Some("spawnAgent" | "spawn_agent")
    )
}

pub(super) fn collab_spawn_child(item: &Value) -> Option<&str> {
    if !is_collab_spawn(item)
        || matches!(
            item.get("status").and_then(Value::as_str),
            Some("failed" | "errored")
        )
    {
        return None;
    }
    let receivers = field(item, &["receiverThreadIds", "receiver_thread_ids"])?.as_array()?;
    match receivers.as_slice() {
        [child] => child.as_str().filter(|id| !id.is_empty()),
        _ => None,
    }
}

pub(crate) fn map_item(phase: Phase, item: &Value) -> Vec<AgentEvent> {
    let id = str_field(item, &["id"]);
    let status = str_field(item, &["status"]);
    match item_type(item) {
        "imageGeneration" | "image_generation" => {
            let call = ToolCall::Unknown {
                name: "Generate image".into(),
                input: None,
            };
            if phase == Phase::Started {
                return vec![AgentEvent::ToolCall { id, call }];
            }
            let path = str_field(item, &["savedPath", "saved_path"]);
            let failure = item.get("failure").filter(|v| !v.is_null());
            let error = if let Some(failure) = failure {
                Some(
                    if matches!(
                        failure.get("type").and_then(Value::as_str),
                        Some("usageLimitExceeded" | "usage_limit_exceeded")
                    ) {
                        "Image generation usage limit exceeded"
                    } else {
                        "Image generation failed"
                    },
                )
            } else if matches!(status.as_str(), "failed" | "cancelled" | "canceled") {
                Some("Image generation failed")
            } else if path.trim().is_empty() {
                Some("Image generation completed without a saved file")
            } else {
                None
            };
            let mut events = vec![
                AgentEvent::ToolCall {
                    id: id.clone(),
                    call,
                },
                AgentEvent::ToolResult {
                    id: id.clone(),
                    is_error: error.is_some(),
                    output: None,
                    diff: None,
                    preview_paths: Vec::new(),
                    image_payloads: Vec::new(),
                    exit_code: None,
                },
            ];
            if let Some(message) = error {
                events.push(AgentEvent::Error {
                    message: message.into(),
                });
            } else {
                let name = std::path::Path::new(&path)
                    .file_name()
                    .and_then(|v| v.to_str())
                    .unwrap_or("generated.png")
                    .to_owned();
                events.push(AgentEvent::GeneratedImage {
                    id: format!("{id}:image"),
                    path,
                    name,
                    mime_type: String::new(),
                });
            }
            events
        }
        "commandExecution" | "command_execution" => match phase {
            Phase::Started => vec![AgentEvent::ToolCall {
                id,
                call: ToolCall::Exec {
                    command: str_field(item, &["command"]),
                },
            }],
            Phase::Completed => {
                let exit_code = field(item, &["exitCode", "exit_code"])
                    .and_then(Value::as_i64)
                    .and_then(|code| i32::try_from(code).ok());
                let output = field(item, &["aggregatedOutput", "aggregated_output"])
                    .and_then(Value::as_str)
                    .and_then(zeron_proto::command_output_cap);
                vec![AgentEvent::ToolResult {
                    id,
                    is_error: status == "failed" || exit_code.is_some_and(|code| code != 0),
                    output,
                    diff: None,
                    preview_paths: Vec::new(),
                    image_payloads: Vec::new(),
                    exit_code,
                }]
            }
        },
        "fileChange" | "file_change" => {
            let changes: Vec<(String, String)> = item
                .get("changes")
                .and_then(Value::as_array)
                .map(|a| a.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|c| (str_field(c, &["path"]), change_kind(c).to_owned()))
                .collect();
            let mut events = tool_lifecycle(
                phase,
                id,
                file_change_call(&changes),
                status == "failed" || status == "declined",
            );
            if let Some(AgentEvent::ToolResult {
                is_error: false,
                diff,
                ..
            }) = events.last_mut()
            {
                *diff = file_change_diff(item);
            }
            events
        }
        "imageView" | "image_view" => tool_lifecycle(
            phase,
            id,
            ToolCall::ReadFile {
                path: str_field(item, &["path"]),
            },
            false,
        ),
        "mcpToolCall" | "mcp_tool_call" => match phase {
            Phase::Started => {
                let input = item.get("arguments").filter(|v| !v.is_null()).cloned();
                vec![AgentEvent::ToolCall {
                    id,
                    call: ToolCall::Mcp {
                        server: str_field(item, &["server"]),
                        tool: str_field(item, &["tool"]),
                        input,
                    },
                }]
            }
            Phase::Completed => vec![AgentEvent::ToolResult {
                id,
                is_error: status == "failed",
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            }],
        },
        "webSearch" | "web_search" => tool_lifecycle(
            phase,
            id,
            ToolCall::WebSearch {
                query: str_field(item, &["query"]),
            },
            false,
        ),
        "todoList" | "todo_list" => {
            let items = item
                .get("items")
                .and_then(Value::as_array)
                .map(|a| a.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|t| {
                    let done =
                        field(t, &["completed", "done"]).and_then(Value::as_bool) == Some(true);
                    TodoItem::new(
                        str_field(t, &["text"]),
                        if done {
                            TodoStatus::Completed
                        } else {
                            TodoStatus::Pending
                        },
                    )
                })
                .collect();
            tool_lifecycle(phase, id, ToolCall::Todo { items }, false)
        }
        "error" => vec![AgentEvent::Error {
            message: str_field(item, &["message"]),
        }],
        "collabAgentToolCall" | "collab_agent_tool_call" => {
            let tool = str_field(item, &["tool"]);
            let name = if is_collab_spawn(item) {
                "Agent".to_owned()
            } else {
                match tool.as_str() {
                    "sendInput" | "send_input" => "Send agent message".to_owned(),
                    "wait" => "Wait for agents".to_owned(),
                    "closeAgent" | "close_agent" => "Close agent".to_owned(),
                    "resumeAgent" | "resume_agent" => "Resume agent".to_owned(),
                    _ => format!("Agent control: {tool}"),
                }
            };
            tool_lifecycle(
                phase,
                id,
                ToolCall::Unknown {
                    name,
                    input: Some(item.clone()),
                },
                matches!(status.as_str(), "failed" | "errored"),
            )
        }
        "subAgentActivity" | "sub_agent_activity" => {
            if !matches!(
                item.get("kind").and_then(Value::as_str),
                Some("started" | "spawned")
            ) {
                return Vec::new();
            }
            let name = str_field(item, &["agentPath"])
                .rsplit('/')
                .find(|s| !s.is_empty())
                .map(|leaf| format!("Agent: {leaf}"))
                .unwrap_or_else(|| "Agent".to_owned());
            tool_lifecycle(
                phase,
                id,
                ToolCall::Unknown {
                    name,
                    input: Some(item.clone()),
                },
                matches!(str_field(item, &["kind"]).as_str(), "failed" | "errored"),
            )
        }
        _ => Vec::new(),
    }
}

pub(crate) fn user_message_text(item: &Value) -> Option<String> {
    let text = str_field(item, &["text"]);
    if !text.trim().is_empty() {
        return Some(text);
    }
    let joined: String = item
        .get("content")
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n\n");
    (!joined.trim().is_empty()).then_some(joined)
}

#[derive(Default)]
pub(super) struct ChildStream {
    reasoning: ReasoningStream,
    streamed_text: std::collections::HashSet<String>,
    completed_items: std::collections::VecDeque<String>,
    completed_turns: std::collections::VecDeque<String>,
    settled: bool,
    held_error: Option<String>,
}

fn remember(ids: &mut std::collections::VecDeque<String>, id: String) -> bool {
    if id.is_empty() {
        return true;
    }
    if ids.contains(&id) {
        return false;
    }
    if ids.len() == 256 {
        ids.pop_front();
    }
    ids.push_back(id);
    true
}

impl ChildStream {
    pub(super) fn map(&mut self, child: &str, method: &str, params: &Value) -> Vec<AgentEvent> {
        if method == "turn/started" {
            let id = turn_id(params);
            if !id.is_empty() && self.completed_turns.contains(&id) {
                return Vec::new();
            }
            if self.settled {
                self.settled = false;
                return vec![AgentEvent::Steered {
                    assistant_message_id: None,
                    next_assistant_message_id: None,
                }];
            }
            return Vec::new();
        }
        if matches!(method, "item/started" | "item/completed") {
            let item = params.get("item").unwrap_or(&Value::Null);
            let phase = if method == "item/started" {
                Phase::Started
            } else {
                Phase::Completed
            };
            if phase == Phase::Completed
                && !remember(&mut self.completed_items, str_field(item, &["id"]))
            {
                return Vec::new();
            }
            if matches!(item_type(item), "userMessage" | "user_message") {
                return if phase == Phase::Completed {
                    user_message_text(item)
                        .map(|text| {
                            self.settled = false;
                            AgentEvent::UserMessage { text }
                        })
                        .into_iter()
                        .collect()
                } else {
                    Vec::new()
                };
            }
            if self.settled {
                return Vec::new();
            }
            if matches!(item_type(item), "agentMessage" | "agent_message") {
                if phase == Phase::Started {
                    return Vec::new();
                }
                let mut events = Vec::new();
                if !self.streamed_text.remove(&str_field(item, &["id"])) {
                    let text = str_field(item, &["text"]);
                    if !text.is_empty() {
                        events.push(AgentEvent::TextDelta { text });
                    }
                }
                events.push(AgentEvent::TextDelta {
                    text: "\n\n".into(),
                });
                return events;
            }
            return map_item(phase, item);
        }
        if self.settled {
            return Vec::new();
        }
        match method {
            "item/agentMessage/delta" => {
                let id = item_id(params);
                if !id.is_empty() && self.completed_items.contains(&id) {
                    return Vec::new();
                }
                self.streamed_text.insert(id);
                delta_text(params)
                    .map(|text| AgentEvent::TextDelta { text })
                    .into_iter()
                    .collect()
            }
            "item/reasoning/textDelta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/summaryPartAdded" => self.reasoning.map(method, params),
            "turn/completed" | "turn/failed" | "turn/aborted" | "thread/closed" => {
                if method != "thread/closed"
                    && !remember(&mut self.completed_turns, turn_id(params))
                {
                    return Vec::new();
                }
                self.settled = true;
                self.streamed_text.clear();
                let (error, notice) = match settle_turn_error(params, self.held_error.take(), None)
                {
                    (None, held) if method == "turn/failed" => (held, None),
                    settled => settled,
                };
                let status = if method == "turn/failed"
                    || error.is_some()
                    || params.pointer("/turn/status").and_then(Value::as_str) == Some("failed")
                {
                    DoneStatus::Errored
                } else if method == "turn/aborted"
                    || params.pointer("/turn/status").and_then(Value::as_str) == Some("interrupted")
                {
                    DoneStatus::Interrupted
                } else {
                    DoneStatus::Completed
                };
                notice
                    .map(|message| AgentEvent::Error { message })
                    .into_iter()
                    .chain([AgentEvent::Done {
                        status,
                        result: None,
                        error,
                        session_id: Some(child.to_owned()),
                    }])
                    .collect()
            }
            "error" => {
                let notice = error_notice(params, None);
                if notice.will_retry {
                    tracing::debug!(
                        target: "zeron_harness::codex",
                        child, "subagent retrying: {}", notice.message
                    );
                } else {
                    self.held_error = Some(notice.message);
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

pub(crate) fn notification_thread_id(method: &str, params: &Value) -> Option<String> {
    if method == "thread/started" {
        return params
            .get("thread")
            .and_then(|t| t.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    field(params, &["threadId", "thread_id"])
        .and_then(Value::as_str)
        .map(str::to_owned)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChildRoute {
    Subagent,
    Consumed,
    Parent,
}

pub(crate) fn route_child_notification(method: &str) -> ChildRoute {
    match method {
        "item/started"
        | "item/completed"
        | "item/agentMessage/delta"
        | "item/reasoning/textDelta"
        | "item/reasoning/summaryTextDelta"
        | "item/reasoning/summaryPartAdded"
        | "turn/started"
        | "turn/completed"
        | "turn/failed"
        | "turn/aborted"
        | "error"
        | "thread/closed" => ChildRoute::Subagent,
        "thread/status/changed"
        | "thread/tokenUsage/updated"
        | "item/commandExecution/outputDelta"
        | "item/fileChange/outputDelta"
        | "item/fileChange/patchUpdated"
        | "item/plan/delta"
        | "turn/plan/updated"
        | "turn/diff/updated"
        | "thread/name/updated"
        | "thread/settings/updated"
        | "rawResponseItem/completed"
        | "thread/archived"
        | "thread/unarchived"
        | "thread/compacted"
        | "thread/started" => ChildRoute::Consumed,
        _ => ChildRoute::Parent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn auto_review_notifications_become_reviews_on_their_call() {
        let completed = json!({
            "threadId": "t", "turnId": "u", "reviewId": "r", "targetItemId": "call_1",
            "review": { "status": "denied", "riskLevel": "high", "rationale": "Deletes files outside the workspace." },
            "action": { "type": "command", "command": "rm -rf ~/x", "cwd": "/w", "source": "shell" }
        });
        assert_eq!(
            auto_review_event(&completed),
            Some(AgentEvent::ToolReviewed {
                id: "call_1".into(),
                review: ToolReview {
                    status: ToolReviewStatus::Denied,
                    risk: Some("high".into()),
                    reason: Some("Deletes files outside the workspace.".into()),
                },
            })
        );
        let started = json!({ "targetItemId": "call_1", "review": { "status": "inProgress" } });
        assert!(matches!(
            auto_review_event(&started),
            Some(AgentEvent::ToolReviewed {
                review: ToolReview {
                    status: ToolReviewStatus::Reviewing,
                    risk: None,
                    reason: None
                },
                ..
            })
        ));
        assert_eq!(
            auto_review_event(&json!({ "targetItemId": null, "review": { "status": "approved" } })),
            None
        );
        assert_eq!(
            auto_review_event(&json!({ "targetItemId": "c", "review": { "status": "aborted" } })),
            None
        );
    }

    #[test]
    fn reasoning_parts_preserve_chunking_and_existing_paragraph_breaks() {
        let mut stream = ReasoningStream::default();
        let mut text = String::new();
        for params in [
            json!({"itemId":"r1", "contentIndex":0, "textDelta":"**First"}),
            json!({"itemId":"r1", "contentIndex":0, "textDelta":" heading**\n"}),
            json!({"itemId":"r1", "contentIndex":1, "delta":"\nSecond paragraph.\n\n"}),
            json!({"itemId":"r2", "contentIndex":0, "delta":""}),
            json!({"item_id":"r2", "content_index":0, "delta":"Third paragraph."}),
        ] {
            for event in stream.map("item/reasoning/textDelta", &params) {
                if let AgentEvent::ReasoningDelta { text: delta } = event {
                    text.push_str(&delta);
                }
            }
        }
        assert_eq!(
            text,
            "**First heading**\n\nSecond paragraph.\n\nThird paragraph."
        );
    }

    #[test]
    fn user_message_text_accepts_both_shapes() {
        assert_eq!(
            user_message_text(&json!({"text": "steer"})),
            Some("steer".into())
        );
        assert_eq!(
            user_message_text(&json!({"content": [
                {"type": "text", "text": "a"},
                {"type": "text", "text": "b"},
            ]})),
            Some("a\n\nb".into())
        );
        assert_eq!(user_message_text(&json!({"text": "  "})), None);
        assert_eq!(user_message_text(&json!({})), None);
    }

    #[test]
    fn delta_accepts_both_spellings() {
        assert_eq!(delta_text(&json!({"delta": "a"})), Some("a".into()));
        assert_eq!(delta_text(&json!({"textDelta": "b"})), Some("b".into()));
        assert_eq!(delta_text(&json!({"delta": ""})), None);
        assert_eq!(delta_text(&json!({})), None);
    }

    #[test]
    fn command_execution_output_folds_to_a_short_tail() {
        let output: String = (1..=400)
            .map(|i| format!("line {i}: compiling crate-{i}\n"))
            .collect::<String>()
            + "error: GITHUB_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789 rejected\n";
        let mut parts = Vec::new();
        for event in map_item(
            Phase::Started,
            &json!({"type": "commandExecution", "id": "c1", "command": "cargo build"}),
        )
        .into_iter()
        .chain(map_item(
            Phase::Completed,
            &json!({"type": "commandExecution", "id": "c1", "status": "failed",
                    "exitCode": 101, "aggregatedOutput": output}),
        )) {
            zeron_doc::fold_event_into_parts(&mut parts, &event);
        }
        let zeron_doc::MessagePart::Tool {
            is_error,
            output: Some(tail),
            output_bytes,
            output_truncated,
            exit_code,
            ..
        } = &parts[0]
        else {
            panic!("no tail: {parts:?}");
        };
        assert!(*is_error);
        assert_eq!(*exit_code, Some(101));
        assert!(*output_truncated);
        assert_eq!(*output_bytes, Some(output.len() as u64));
        assert!(tail.lines().count() <= 10, "{} lines", tail.lines().count());
        assert!(tail.len() <= 1024, "{} bytes", tail.len());
        assert!(tail.contains("line 400: compiling crate-400"));
        assert!(!tail.contains("line 300:"));
        assert!(!tail.contains("ghp_abcdef"), "token survived: {tail}");
        assert!(tail.contains("[redacted]"));
    }

    #[test]
    fn a_non_command_tool_keeps_no_output() {
        let mut parts = Vec::new();
        for event in [
            AgentEvent::ToolCall {
                id: "m1".into(),
                call: ToolCall::Mcp {
                    server: "s".into(),
                    tool: "t".into(),
                    input: None,
                },
            },
            AgentEvent::ToolResult {
                image_payloads: Vec::new(),
                preview_paths: Vec::new(),
                id: "m1".into(),
                is_error: false,
                output: Some("secret file contents\n".repeat(10)),
                diff: None,
                exit_code: Some(0),
            },
        ] {
            zeron_doc::fold_event_into_parts(&mut parts, &event);
        }
        assert!(matches!(
            &parts[0],
            zeron_doc::MessagePart::Tool {
                output: None,
                output_bytes: None,
                exit_code: None,
                output_truncated: false,
                resolved: true,
                ..
            }
        ));
    }

    #[test]
    fn command_execution_maps_exit_code_to_error() {
        let started = map_item(
            Phase::Started,
            &json!({"type": "commandExecution", "id": "c1", "command": "ls"}),
        );
        assert_eq!(
            started,
            vec![AgentEvent::ToolCall {
                id: "c1".into(),
                call: ToolCall::Exec {
                    command: "ls".into()
                },
            }]
        );
        let completed = map_item(
            Phase::Completed,
            &json!({"type": "command_execution", "id": "c1", "status": "completed", "exit_code": 2}),
        );
        assert_eq!(
            completed,
            vec![AgentEvent::ToolResult {
                id: "c1".into(),
                is_error: true,
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: Some(2),
            }]
        );
    }

    #[test]
    fn file_change_variants_map_to_typed_calls() {
        let add = map_item(
            Phase::Started,
            &json!({"type": "fileChange", "id": "f1", "changes": [{"path": "/a.rs", "kind": "add"}]}),
        );
        assert_eq!(
            add,
            vec![AgentEvent::ToolCall {
                id: "f1".into(),
                call: ToolCall::WriteFile {
                    path: "/a.rs".into(),
                    content: None
                },
            }]
        );
        let update = map_item(
            Phase::Completed,
            &json!({"type": "fileChange", "id": "f2", "status": "declined",
                    "changes": [{"path": "/b.rs", "kind": "update"}]}),
        );
        assert_eq!(
            update,
            vec![
                AgentEvent::ToolCall {
                    id: "f2".into(),
                    call: ToolCall::EditFile {
                        path: "/b.rs".into(),
                        old_string: None,
                        new_string: None
                    },
                },
                AgentEvent::ToolResult {
                    id: "f2".into(),
                    is_error: true,
                    output: None,
                    diff: None,
                    preview_paths: Vec::new(),
                    image_payloads: Vec::new(),
                    exit_code: None,
                },
            ]
        );
        let multi = map_item(
            Phase::Started,
            &json!({"type": "fileChange", "id": "f3",
                    "changes": [{"path": "/a"}, {"path": "/b", "kind": "delete"}]}),
        );
        assert_eq!(
            multi,
            vec![AgentEvent::ToolCall {
                id: "f3".into(),
                call: ToolCall::ApplyPatch { path: None },
            }]
        );
    }

    fn completed_change_diff(item: Value) -> Option<ToolDiff> {
        match map_item(Phase::Completed, &item).as_slice() {
            [
                AgentEvent::ToolCall { .. },
                AgentEvent::ToolResult { diff, .. },
            ] => diff.clone(),
            other => panic!("expected a call and its result, got {other:?}"),
        }
    }

    fn counts(diff: &ToolDiff) -> (String, u64, u64) {
        let stat = zeron_doc::diff_stat(diff);
        (stat.path, stat.additions, stat.deletions)
    }

    #[test]
    fn completed_file_changes_carry_their_diff() {
        let add = completed_change_diff(json!({"type": "fileChange", "id": "f1", "status": "completed",
            "changes": [{"path": "/w/new.rs", "kind": {"type": "add"}, "diff": "fn a() {}\nfn b() {}\n"}]}))
        .expect("add diff");
        assert_eq!(add.old_text, None);
        assert_eq!(counts(&add), ("/w/new.rs".into(), 2, 0));

        let update = completed_change_diff(json!({"type": "fileChange", "id": "f2", "status": "completed",
            "changes": [{"path": "/w/lib.rs", "kind": {"type": "update", "move_path": null},
                "diff": "@@ -1,4 +1,4 @@\n fn a() {\n-    old();\n-    gone();\n+    new();\n+    more();\n }\n"}]}))
        .expect("update diff");
        assert_eq!(counts(&update), ("/w/lib.rs".into(), 2, 2));

        let delete = completed_change_diff(
            json!({"type": "fileChange", "id": "f3", "status": "completed",
            "changes": [{"path": "/w/old.rs", "kind": "delete", "diff": "one\ntwo\nthree\n"}]}),
        )
        .expect("delete diff");
        assert_eq!(delete.new_text, "");
        assert_eq!(counts(&delete), ("/w/old.rs".into(), 0, 3));

        assert_eq!(
            map_item(
                Phase::Started,
                &json!({"type": "fileChange", "id": "f1",
                "changes": [{"path": "/w/new.rs", "kind": {"type": "add"}, "diff": "x\n"}]})
            ),
            vec![AgentEvent::ToolCall {
                id: "f1".into(),
                call: ToolCall::WriteFile {
                    path: "/w/new.rs".into(),
                    content: None
                },
            }]
        );
    }

    #[test]
    fn declined_or_multi_file_changes_carry_no_diff() {
        assert_eq!(
            completed_change_diff(
                json!({"type": "fileChange", "id": "f1", "status": "declined",
                "changes": [{"path": "/w/a.rs", "kind": {"type": "add"}, "diff": "x\n"}]})
            ),
            None
        );
        assert_eq!(
            completed_change_diff(
                json!({"type": "fileChange", "id": "f2", "status": "completed",
                "changes": [
                    {"path": "/w/a.rs", "kind": {"type": "add"}, "diff": "x\n"},
                    {"path": "/w/b.rs", "kind": {"type": "delete"}, "diff": "y\n"},
                ]})
            ),
            None
        );
        assert_eq!(
            completed_change_diff(
                json!({"type": "fileChange", "id": "f3", "status": "completed",
                "changes": [{"path": "/w/lib.rs", "kind": {"type": "update", "move_path": null},
                    "diff": "@@ -1,3 +1,3 @@\n a\n-b\n+c\n@@ -20,2 +20,3 @@\n x\n+y\n z\n"}]})
            ),
            None
        );
        assert_eq!(
            completed_change_diff(
                json!({"type": "fileChange", "id": "f4", "status": "completed",
                "changes": [{"path": "/w/old.rs", "kind": {"type": "update", "move_path": "/w/new.rs"},
                    "diff": "\n\nMoved to: /w/new.rs"}]})
            ),
            None
        );
    }

    #[test]
    fn image_view_maps_to_a_file_read() {
        let read = ToolCall::ReadFile {
            path: "/Users/me/Documents/Codex/mockup.png".into(),
        };
        for kind in ["imageView", "image_view"] {
            let item =
                json!({"type": kind, "id": "v1", "path": "/Users/me/Documents/Codex/mockup.png"});
            assert_eq!(
                map_item(Phase::Started, &item),
                vec![AgentEvent::ToolCall {
                    id: "v1".into(),
                    call: read.clone(),
                }]
            );
            assert_eq!(
                map_item(Phase::Completed, &item),
                vec![
                    AgentEvent::ToolCall {
                        id: "v1".into(),
                        call: read.clone(),
                    },
                    AgentEvent::ToolResult {
                        id: "v1".into(),
                        is_error: false,
                        output: None,
                        diff: None,
                        preview_paths: Vec::new(),
                        image_payloads: Vec::new(),
                        exit_code: None,
                    },
                ]
            );
        }
    }

    #[test]
    fn plan_update_maps_to_the_live_checklist_with_in_progress() {
        let events = plan_update_events(&json!({
            "threadId": "t", "turnId": "u", "explanation": null,
            "plan": [
                { "step": "read", "status": "completed" },
                { "step": "fix", "status": "inProgress" },
                { "step": "test", "status": "pending" },
            ],
        }));
        assert_eq!(
            events,
            vec![
                AgentEvent::ToolCall {
                    id: zeron_proto::LIVE_PLAN_TOOL_ID.into(),
                    call: ToolCall::Todo {
                        items: vec![
                            TodoItem::new("read", TodoStatus::Completed),
                            TodoItem::new("fix", TodoStatus::InProgress),
                            TodoItem::new("test", TodoStatus::Pending),
                        ]
                    },
                },
                AgentEvent::ToolResult {
                    id: zeron_proto::LIVE_PLAN_TOOL_ID.into(),
                    is_error: false,
                    output: None,
                    diff: None,
                    preview_paths: Vec::new(),
                    image_payloads: Vec::new(),
                    exit_code: None,
                },
            ]
        );
        assert!(plan_update_events(&json!({ "threadId": "t" })).is_empty());
    }

    #[test]
    fn usage_reads_last_snapshot_under_both_spellings() {
        assert_eq!(
            usage_event(&json!({"tokenUsage": {"last": {"inputTokens": 42, "outputTokens": 7}}})),
            Some(AgentEvent::Usage {
                input_tokens: 42,
                output_tokens: 7
            })
        );
        assert_eq!(
            usage_event(&json!({"token_usage": {"last": {"input_tokens": 1, "output_tokens": 2}}})),
            Some(AgentEvent::Usage {
                input_tokens: 1,
                output_tokens: 2
            })
        );
        assert_eq!(usage_event(&json!({})), None);
    }

    #[test]
    fn v1_spawns_and_controls_have_distinct_roles() {
        for tool in ["spawnAgent", "spawn_agent"] {
            let mut item = json!({"type":"collabAgentToolCall", "id":"spawn", "tool":tool,
                "status":"completed", "receiverThreadIds":["child"], "model":"child-model"});
            assert_eq!(collab_spawn_child(&item), Some("child"));
            let events = map_item(Phase::Completed, &item);
            assert!(matches!(&events[0], AgentEvent::ToolCall { call, .. }
                if call.is_subagent_spawn() && call.subagent_model() == Some("child-model")));
            assert!(matches!(
                &events[1],
                AgentEvent::ToolResult {
                    is_error: false,
                    ..
                }
            ));
            item["status"] = "failed".into();
            assert_eq!(collab_spawn_child(&item), None);
            assert!(matches!(
                map_item(Phase::Completed, &item).last(),
                Some(AgentEvent::ToolResult { is_error: true, .. })
            ));
        }
        for tool in [
            "sendInput",
            "send_input",
            "wait",
            "closeAgent",
            "resumeAgent",
            "futureControl",
        ] {
            let item = json!({"type":"collabAgentToolCall", "id":"control", "tool":tool,
                "receiverThreadIds":["child"]});
            assert_eq!(collab_spawn_child(&item), None);
            assert!(
                matches!(&map_item(Phase::Started, &item)[0], AgentEvent::ToolCall { call, .. } if !call.is_subagent_spawn())
            );
        }
        for receivers in [json!([]), json!(["one", "two"]), json!([""])] {
            assert_eq!(
                collab_spawn_child(
                    &json!({"type":"collabAgentToolCall", "tool":"spawnAgent", "receiverThreadIds":receivers})
                ),
                None
            );
        }
    }

    #[test]
    fn activity_updates_are_not_spawns_in_either_item_phase() {
        for kind in [
            "interacted",
            "completed",
            "failed",
            "errored",
            "futureActivity",
        ] {
            let item = json!({"type":"subAgentActivity", "id":"activity", "kind":kind,
                "agentThreadId":"child", "agentPath":"/root/alpha"});
            assert!(map_item(Phase::Started, &item).is_empty());
            assert!(map_item(Phase::Completed, &item).is_empty());
        }
    }

    #[test]
    fn sub_agent_activity_maps_to_a_named_parent_chip() {
        let started = map_item(
            Phase::Started,
            &json!({"type": "subAgentActivity", "id": "call_1", "kind": "started",
                    "agentThreadId": "child-1", "agentPath": "/root/alpha"}),
        );
        assert_eq!(started.len(), 1);
        assert!(matches!(
            &started[0],
            AgentEvent::ToolCall { id, call: ToolCall::Unknown { name, .. } }
                if id == "call_1" && name == "Agent: alpha"
        ));
        let completed = map_item(
            Phase::Completed,
            &json!({"type": "subAgentActivity", "id": "call_1", "kind": "started",
                    "agentThreadId": "child-1", "agentPath": "/root/alpha"}),
        );
        assert!(matches!(
            completed.last(),
            Some(AgentEvent::ToolResult { id, is_error: false, .. }) if id == "call_1"
        ));
    }

    #[test]
    fn child_routing_table_fails_open_to_parent() {
        for m in [
            "item/started",
            "item/completed",
            "item/agentMessage/delta",
            "item/reasoning/textDelta",
            "error",
            "thread/closed",
        ] {
            assert_eq!(route_child_notification(m), ChildRoute::Subagent, "{m}");
        }
        for m in ["turn/completed", "turn/aborted", "turn/failed"] {
            assert_eq!(route_child_notification(m), ChildRoute::Subagent, "{m}");
        }
        assert_eq!(
            route_child_notification("turn/started"),
            ChildRoute::Subagent
        );
        for m in ["thread/archived", "thread/compacted", "thread/started"] {
            assert_eq!(route_child_notification(m), ChildRoute::Consumed, "{m}");
        }
        for m in [
            "serverRequest/resolved",
            "thread/somethingBrandNew",
            "account/rateLimits/updated",
        ] {
            assert_eq!(route_child_notification(m), ChildRoute::Parent, "{m}");
        }
    }

    #[test]
    fn notification_thread_ids_read_both_shapes() {
        assert_eq!(
            notification_thread_id("thread/started", &json!({"thread": {"id": "th-c"}})),
            Some("th-c".into())
        );
        assert_eq!(
            notification_thread_id(
                "turn/completed",
                &json!({"threadId": "th-1", "turn": {"id": "t"}})
            ),
            Some("th-1".into())
        );
        assert_eq!(
            notification_thread_id("error", &json!({"message": "x"})),
            None
        );
    }

    #[test]
    fn turn_error_extraction() {
        assert_eq!(
            turn_error_message(
                &json!({"turn": {"id": "t", "error": {"message": "boom"}}}),
                None
            ),
            Some("boom".into())
        );
        assert_eq!(
            turn_error_message(&json!({"turn": {"id": "t"}}), None),
            None
        );
        assert_eq!(
            turn_error_message(&json!({"turn": {"error": null}}), None),
            None
        );
        assert_eq!(
            turn_error_message(
                &json!({"turn": {"error": {"message": "stream error", "additionalDetails": "  upstream 502 from the model  "}}}),
                None
            ),
            Some("upstream 502 from the model".into())
        );
    }

    #[test]
    fn structured_error_info_decides_sign_in_and_limit_text() {
        use zeron_proto::run_errors::{ProviderProblem, provider_problem};
        let signed_out = codex_error_text(
            &json!({"message": "401 Unauthorized: token_expired", "codexErrorInfo": "unauthorized"}),
            None,
        );
        assert_eq!(signed_out, SIGNED_OUT_MESSAGE);
        assert_eq!(
            codex_error_text(
                &json!({"message": "unexpected status 401 Unauthorized: Missing bearer or basic authentication in header", "codexErrorInfo": {"httpConnectionFailed": {"httpStatusCode": 401}}, "additionalDetails": null}),
                None
            ),
            SIGNED_OUT_MESSAGE
        );
        assert_eq!(
            provider_problem(&signed_out),
            Some(ProviderProblem::SignedOut)
        );
        assert!(signed_out.contains("API key"), "{signed_out}");

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let limits = json!({
            "primary": {"usedPercent": 100, "resetsAt": now + 2 * 3600 + 14 * 60 - 5},
            "secondary": {"usedPercent": 40, "resetsAt": now + 6 * 86400},
        });
        let limited = codex_error_text(
            &json!({"message": "You've hit your usage limit.", "codexErrorInfo": "usageLimitExceeded"}),
            Some(&limits),
        );
        assert_eq!(limited, "Codex usage limit reached — it resets in 2h 14m.");
        assert_eq!(
            provider_problem(&limited),
            Some(ProviderProblem::LimitReached)
        );
        assert_eq!(
            codex_error_text(
                &json!({"message": "Slow down", "codexErrorInfo": "rateLimitExceeded"}),
                None
            ),
            "Codex rate limit reached. Slow down"
        );
        assert!(
            codex_error_text(
                &json!({"message": "exceeded retry limit", "codexErrorInfo": {"responseTooManyFailedAttempts": {"httpStatusCode": 429}}}),
                None
            )
            .starts_with("Codex rate limit reached")
        );
        assert_eq!(
            codex_error_text(
                &json!({"message": "internal error near rate limit middleware", "codexErrorInfo": {"responseTooManyFailedAttempts": {"httpStatusCode": 500}}}),
                None
            ),
            "internal error near rate limit middleware"
        );
    }

    #[test]
    fn rate_limit_updates_merge_sparsely() {
        let mut held = None;
        merge_rate_limits(
            &mut held,
            &json!({"rateLimits": {"primary": {"usedPercent": 10, "resetsAt": 5}, "secondary": {"usedPercent": 1}}}),
        );
        merge_rate_limits(
            &mut held,
            &json!({"rateLimits": {"primary": {"usedPercent": 100, "resetsAt": 7}, "secondary": null}}),
        );
        let held = held.unwrap();
        assert_eq!(held["primary"]["usedPercent"], 100);
        assert_eq!(held["secondary"]["usedPercent"], 1);
        assert_eq!(limit_reset_in(&held, 0), Some(7));
        assert_eq!(describe_wait(0), "under a minute");
        assert_eq!(describe_wait(3600), "1h");
        assert_eq!(describe_wait(3 * 86400 + 5 * 3600), "3d 5h");
    }

    #[test]
    fn error_notices_separate_retries_from_final_errors() {
        let retry = error_notice(
            &json!({"error": {"message": "Reconnecting... 2/5 (rate limit)"}, "willRetry": true, "threadId": "t", "turnId": "u"}),
            None,
        );
        assert!(retry.will_retry);
        let last = error_notice(&json!({"message": "flat legacy error"}), None);
        assert!(!last.will_retry);
        assert_eq!(last.message, "flat legacy error");

        let failed = json!({"turn": {"id": "t", "status": "failed", "error": {"message": "boom"}}});
        assert_eq!(
            settle_turn_error(&failed, Some("held".into()), None),
            (Some("boom".into()), None)
        );
        let bare = json!({"turn": {"id": "t", "status": "failed"}});
        assert_eq!(
            settle_turn_error(&bare, Some("held".into()), None),
            (Some("held".into()), None)
        );
        assert_eq!(
            settle_turn_error(&bare, None, None),
            (Some("Codex turn failed".into()), None)
        );
        let done = json!({"turn": {"id": "t", "status": "completed"}});
        assert_eq!(
            settle_turn_error(&done, Some("held".into()), None),
            (None, Some("held".into()))
        );
    }

    #[test]
    fn child_retry_notices_vanish_and_final_errors_report_once() {
        let mut stream = ChildStream::default();
        assert!(
            stream
                .map(
                    "c",
                    "error",
                    &json!({"error": {"message": "Reconnecting... 1/5"}, "willRetry": true})
                )
                .is_empty()
        );
        assert!(
            stream
                .map(
                    "c",
                    "error",
                    &json!({"error": {"message": "stream failed"}, "willRetry": false})
                )
                .is_empty()
        );
        let events = stream.map(
            "c",
            "turn/completed",
            &json!({"turn": {"id": "ct", "status": "failed", "error": {"message": "stream failed"}}}),
        );
        assert_eq!(
            events,
            vec![AgentEvent::Done {
                status: DoneStatus::Errored,
                result: None,
                error: Some("stream failed".into()),
                session_id: Some("c".into()),
            }]
        );
    }
}

#[cfg(test)]
mod context_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn context_uses_latest_call_not_thread_total() {
        assert_eq!(
            context_usage_event(&json!({"tokenUsage": {
                "last": {"totalTokens": 42000}, "total": {"totalTokens": 900000}, "modelContextWindow": 200000
            }})),
            Some(AgentEvent::ContextUsage {
                tokens: Some(42000),
                window: Some(200000)
            })
        );
        assert_eq!(
            context_usage_event(&json!({"token_usage": {
                "last": {"input_tokens": 0, "output_tokens": 0}, "model_context_window": 0
            }})),
            Some(AgentEvent::ContextUsage {
                tokens: Some(0),
                window: None
            })
        );
        assert_eq!(
            context_usage_event(&json!({"tokenUsage": {"total": {"totalTokens": 100}}})),
            None
        );
    }
}

#[cfg(test)]
mod generated_image_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn image_generation_lifecycle_ignores_inline_result_and_preserves_ids() {
        for (kind, path_key) in [
            ("imageGeneration", "savedPath"),
            ("image_generation", "saved_path"),
        ] {
            let mut item = json!({"id":"img-1", "type":kind, "status":"completed", "result":"INLINE_IMAGE_SENTINEL".repeat(200_000), "revisedPrompt":"private prompt", "failure":null});
            item[path_key] = json!("/codex/generated_images/picture.png");
            let started = map_item(Phase::Started, &item);
            assert_eq!(
                started,
                vec![AgentEvent::ToolCall {
                    id: "img-1".into(),
                    call: ToolCall::Unknown {
                        name: "Generate image".into(),
                        input: None
                    }
                }]
            );
            let completed = map_item(Phase::Completed, &item);
            assert_eq!(completed.len(), 3);
            assert_eq!(completed[0], started[0]);
            assert!(
                matches!(&completed[1], AgentEvent::ToolResult { id, is_error: false, output: None, .. } if id == "img-1")
            );
            assert!(
                matches!(&completed[2], AgentEvent::GeneratedImage { id, path, name, .. } if id == "img-1:image" && path == "/codex/generated_images/picture.png" && name == "picture.png")
            );
            assert_eq!(map_item(Phase::Completed, &item), completed);
            let wire = serde_json::to_string(&completed).unwrap();
            assert!(wire.len() < 500);
            assert!(!wire.contains("INLINE_IMAGE_SENTINEL"));
            assert!(!wire.contains("private prompt"));
        }
    }

    #[test]
    fn image_generation_errors_resolve_the_chip_without_an_image() {
        for (extra, expected) in [
            (
                json!({"failure":{"type":"usageLimitExceeded"}, "savedPath":"/must/not/use.png"}),
                "Image generation usage limit exceeded",
            ),
            (
                json!({"failure":{"type":"futureFailure","message":"untrusted payload"}}),
                "Image generation failed",
            ),
            (
                json!({"status":"failed", "savedPath":"/must/not/use.png"}),
                "Image generation failed",
            ),
            (
                json!({"savedPath":null}),
                "Image generation completed without a saved file",
            ),
            (
                json!({"savedPath":"  "}),
                "Image generation completed without a saved file",
            ),
            (json!({}), "Image generation completed without a saved file"),
        ] {
            let mut item = json!({"type":"imageGeneration", "id":"i", "status":"completed", "result":"INLINE_SENTINEL"});
            item.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let events = map_item(Phase::Completed, &item);
            assert_eq!(events.len(), 3);
            assert!(matches!(events[0], AgentEvent::ToolCall { .. }));
            assert!(matches!(
                events[1],
                AgentEvent::ToolResult { is_error: true, .. }
            ));
            assert_eq!(
                events[2],
                AgentEvent::Error {
                    message: expected.into()
                }
            );
        }
    }
}
