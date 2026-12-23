use serde_json::Value;
use zeron_proto::{AgentEvent, SlashCommand, TodoItem, TodoStatus, ToolCall, ToolDiff};

pub(crate) const OUTPUT_CAP: usize = 16 * 1024;

pub(crate) const DIFF_TEXT_CAP: usize = 64 * 1024;

fn str_field(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_owned()
}

pub(crate) fn cap_text(text: &str, cap: usize) -> String {
    if text.len() <= cap {
        return text.to_owned();
    }
    let mut end = cap;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = text[..end].to_owned();
    out.push_str("\n… [truncated]");
    out
}

fn content_block_text(block: &Value) -> Option<&str> {
    (block.get("type").and_then(Value::as_str) == Some("text"))
        .then(|| block.get("text").and_then(Value::as_str))
        .flatten()
}

pub(crate) fn chunk_text(update: &Value) -> Option<String> {
    let text = content_block_text(update.get("content")?)?;
    (!text.is_empty()).then(|| text.to_owned())
}

fn tool_output(update: &Value) -> Option<String> {
    let parts: Vec<&str> = update
        .get("content")?
        .as_array()?
        .iter()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("content"))
        .filter_map(|c| content_block_text(c.get("content")?))
        .filter(|t| !t.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(cap_text(&parts.join("\n"), OUTPUT_CAP))
}

const DIFF_CONTEXT_LINES: usize = 3;

fn trim_unchanged_diff_edges<'a>(old: &'a str, new: &'a str) -> (&'a str, &'a str, Option<usize>) {
    if old.len() <= DIFF_TEXT_CAP && new.len() <= DIFF_TEXT_CAP {
        return (old, new, None);
    }
    let old_lines: Vec<&str> = old.split_inclusive('\n').collect();
    let new_lines: Vec<&str> = new.split_inclusive('\n').collect();
    if old_lines.len() <= 1 && new_lines.len() <= 1 {
        return (old, new, None);
    }
    let min_len = old_lines.len().min(new_lines.len());
    let mut prefix = 0;
    while prefix < min_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < min_len - prefix
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_changed_end = old_lines.len() - suffix;
    let new_changed_end = new_lines.len() - suffix;
    let old_changed_bytes: usize = old_lines[prefix..old_changed_end]
        .iter()
        .map(|l| l.len())
        .sum();
    let new_changed_bytes: usize = new_lines[prefix..new_changed_end]
        .iter()
        .map(|l| l.len())
        .sum();
    let mut remaining = DIFF_TEXT_CAP.saturating_sub(old_changed_bytes.max(new_changed_bytes));

    let mut start_line = prefix;
    let min_start = prefix.saturating_sub(DIFF_CONTEXT_LINES);
    while start_line > min_start {
        let candidate = start_line - 1;
        let line_bytes = old_lines[candidate].len();
        if line_bytes > remaining {
            break;
        }
        remaining -= line_bytes;
        start_line = candidate;
    }

    let mut trailing = 0;
    let max_trailing = DIFF_CONTEXT_LINES.min(suffix);
    while trailing < max_trailing {
        let line_bytes = old_lines[old_changed_end + trailing].len();
        if line_bytes > remaining {
            break;
        }
        remaining -= line_bytes;
        trailing += 1;
    }

    let old_end_line = old_changed_end + trailing;
    let new_end_line = new_changed_end + trailing;

    let slice_lines = |src: &'a str, lines: &[&str], start: usize, end: usize| -> &'a str {
        let start_byte: usize = lines[..start].iter().map(|l| l.len()).sum();
        let end_byte: usize = start_byte + lines[start..end].iter().map(|l| l.len()).sum::<usize>();
        &src[start_byte..end_byte]
    };

    (
        slice_lines(old, &old_lines, start_line, old_end_line),
        slice_lines(new, &new_lines, start_line, new_end_line),
        (start_line > 0).then_some(start_line + 1),
    )
}

fn slice_utf8_cap(text: &str, cap: usize) -> &str {
    if text.len() <= cap {
        return text;
    }
    let mut end = cap;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn slice_line_cap(text: &str, cap: usize) -> &str {
    let capped = slice_utf8_cap(text, cap);
    if capped.len() == text.len() {
        return capped;
    }
    match capped.rfind(['\n', '\r']) {
        Some(pos) if pos > 0 => &capped[..=pos],
        _ => capped,
    }
}

fn take_slices_within_budget(slices: &[&str], budget: usize) -> String {
    let mut out = String::new();
    for s in slices {
        if out.len() + s.len() > budget {
            break;
        }
        out.push_str(s);
    }
    if out.is_empty() && !slices.is_empty() && budget > 0 {
        out.push_str(slice_line_cap(slices[0], budget));
    }
    out
}

fn cap_diff_window(
    old_win: &str,
    new_win: &str,
) -> (String, String, bool, Option<u64>, Option<u64>) {
    if old_win.len() <= DIFF_TEXT_CAP && new_win.len() <= DIFF_TEXT_CAP {
        return (old_win.to_owned(), new_win.to_owned(), false, None, None);
    }
    let text_diff = similar::TextDiff::configure()
        .timeout(std::time::Duration::from_millis(100))
        .diff_lines(old_win, new_win);
    let mut total_additions = 0u64;
    let mut total_deletions = 0u64;
    for change in text_diff.iter_all_changes() {
        match change.tag() {
            similar::ChangeTag::Insert => total_additions += 1,
            similar::ChangeTag::Delete => total_deletions += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    // Use similar's own line slices so op ranges stay 1-to-1 even on bare `\r` line endings.
    let old_slices = text_diff.old_slices();
    let new_slices = text_diff.new_slices();
    let mut fit_old_bytes = 0usize;
    let mut fit_new_bytes = 0usize;
    let mut kept_change = false;
    let mut oversized_op: Option<similar::DiffOp> = None;
    for op in text_diff.ops() {
        let old_range = op.old_range();
        let new_range = op.new_range();
        let op_old_bytes: usize = old_slices[old_range.clone()].iter().map(|l| l.len()).sum();
        let op_new_bytes: usize = new_slices[new_range.clone()].iter().map(|l| l.len()).sum();
        if fit_old_bytes + op_old_bytes <= DIFF_TEXT_CAP
            && fit_new_bytes + op_new_bytes <= DIFF_TEXT_CAP
        {
            fit_old_bytes += op_old_bytes;
            fit_new_bytes += op_new_bytes;
            if op.tag() != similar::DiffTag::Equal {
                kept_change = true;
            }
        } else {
            if kept_change && op.tag() == similar::DiffTag::Equal {
                for (ol, nl) in old_slices[old_range]
                    .iter()
                    .zip(new_slices[new_range].iter())
                    .take(DIFF_CONTEXT_LINES)
                {
                    if fit_old_bytes + ol.len() > DIFF_TEXT_CAP
                        || fit_new_bytes + nl.len() > DIFF_TEXT_CAP
                    {
                        break;
                    }
                    fit_old_bytes += ol.len();
                    fit_new_bytes += nl.len();
                }
            } else if !kept_change {
                oversized_op = Some(*op);
            }
            break;
        }
    }
    let (old_excerpt, new_excerpt) = if kept_change {
        (
            old_win[..fit_old_bytes].to_owned(),
            new_win[..fit_new_bytes].to_owned(),
        )
    } else if let Some(op) = oversized_op
        && op.tag() != similar::DiffTag::Equal
    {
        // Build the partial preview strictly from the aligned oversized op so we never
        // clip unrelated subsequent lines (e.g., showing unchanged lines as deleted).
        let rem_old = DIFF_TEXT_CAP.saturating_sub(fit_old_bytes);
        let rem_new = DIFF_TEXT_CAP.saturating_sub(fit_new_bytes);
        let mut old_out = old_win[..fit_old_bytes].to_owned();
        let mut new_out = new_win[..fit_new_bytes].to_owned();
        if !op.old_range().is_empty() {
            old_out.push_str(&take_slices_within_budget(
                &old_slices[op.old_range()],
                rem_old,
            ));
        }
        if !op.new_range().is_empty() {
            new_out.push_str(&take_slices_within_budget(
                &new_slices[op.new_range()],
                rem_new,
            ));
        }
        (old_out, new_out)
    } else {
        (String::new(), String::new())
    };
    (
        old_excerpt,
        new_excerpt,
        true,
        Some(total_additions),
        Some(total_deletions),
    )
}

fn tool_diff(update: &Value) -> Option<ToolDiff> {
    let diff = update
        .get("content")?
        .as_array()?
        .iter()
        .find(|c| c.get("type").and_then(Value::as_str) == Some("diff"))?;
    let path = str_field(diff, "path");
    if path.is_empty() {
        return None;
    }
    let raw_old = diff.get("oldText").and_then(Value::as_str);
    let raw_new = diff.get("newText").and_then(Value::as_str).unwrap_or("");
    Some(windowed_diff(path, raw_old, raw_new))
}

fn windowed_diff(path: String, raw_old: Option<&str>, raw_new: &str) -> ToolDiff {
    let (old_text, new_text, start_line, truncated, total_additions, total_deletions) =
        match raw_old {
            Some(old) => {
                let (old_win, new_win, start_line) = trim_unchanged_diff_edges(old, raw_new);
                let (old_out, new_out, truncated, total_additions, total_deletions) =
                    cap_diff_window(old_win, new_win);
                (
                    Some(old_out),
                    new_out,
                    start_line,
                    truncated,
                    total_additions,
                    total_deletions,
                )
            }
            None => {
                if raw_new.len() > DIFF_TEXT_CAP {
                    let total_additions = raw_new.lines().count() as u64;
                    let capped = slice_utf8_cap(raw_new, DIFF_TEXT_CAP);
                    let capped = match capped.rfind('\n') {
                        Some(pos) if pos > 0 => &capped[..=pos],
                        _ => capped,
                    };
                    (
                        None,
                        capped.to_owned(),
                        None,
                        true,
                        Some(total_additions),
                        Some(0),
                    )
                } else {
                    (None, raw_new.to_owned(), None, false, None, None)
                }
            }
        };
    ToolDiff {
        path,
        old_text,
        new_text,
        start_line,
        truncated,
        total_additions,
        total_deletions,
    }
}

pub(crate) fn file_diff(path: String, old_text: Option<&str>, new_text: &str) -> Option<ToolDiff> {
    if old_text.unwrap_or("") == new_text {
        return None;
    }
    Some(windowed_diff(path, old_text, new_text))
}

pub(crate) fn xai_tool_name(update: &Value) -> Option<&str> {
    update.get("_meta")?.get("x.ai/tool")?.get("name")?.as_str()
}

fn first_location(update: &Value) -> Option<String> {
    let path = update.get("locations")?.as_array()?.first()?.get("path")?;
    path.as_str().filter(|p| !p.is_empty()).map(str::to_owned)
}

fn is_placeholder_title(title: &str) -> bool {
    matches!(
        title.trim(),
        "grep"
            | "Find"
            | "Terminal"
            | "Read File"
            | "Edit File"
            | "Delete File"
            | "Web Search"
            | "Web Fetch"
            | "Codebase Search"
            | "Read TODOs"
            | "Update TODOs"
            | "Read Lints"
            | "Task: Subagent task"
            | "Subagent task"
            | "List MCP Resources"
            | "Fetch MCP Resource"
    )
}

fn unwrap_command_title(title: &str) -> Option<String> {
    let inner = title.trim().strip_prefix('`')?.strip_suffix('`')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'`') {
            chars.next();
            out.push('`');
        } else {
            out.push(c);
        }
    }
    let out = out.trim();
    if out.is_empty() || is_placeholder_title(out) {
        None
    } else {
        Some(out.to_owned())
    }
}

fn arg_from_title(title: &str) -> Option<String> {
    let t = title.trim();
    if t.is_empty() || is_placeholder_title(t) {
        None
    } else {
        Some(t.to_owned())
    }
}

pub(super) fn typed_call(update: &Value) -> ToolCall {
    typed_call_with_kind(update, None)
}

fn typed_call_with_kind(update: &Value, remembered_kind: Option<&str>) -> ToolCall {
    let kind = update
        .get("kind")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or(remembered_kind)
        .unwrap_or("other");
    let title = str_field(update, "title");
    let raw = update.get("rawInput").filter(|v| !v.is_null());
    let raw_str = |key: &str| -> Option<String> {
        raw.and_then(|r| r.get(key))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    if title.trim() == "Run update_steps"
        || title.trim() == "update_steps"
        || raw_str("_toolName").as_deref() == Some("update_steps")
    {
        if let Some(steps) = raw.and_then(|r| r.get("steps")).and_then(Value::as_array) {
            let items = steps
                .iter()
                .filter_map(|s| {
                    let text = str_field(s, "title");
                    if text.is_empty() {
                        return None;
                    }
                    let status = s.get("status").and_then(Value::as_str).unwrap_or("");
                    Some(TodoItem::new(text, TodoStatus::parse(status)))
                })
                .collect();
            return ToolCall::Todo { items };
        }
    }
    match kind {
        "execute" => ToolCall::Exec {
            command: raw_str("command")
                .or_else(|| raw_str("CommandLine"))
                .or_else(|| unwrap_command_title(&title))
                .or_else(|| arg_from_title(&title))
                .unwrap_or_default(),
        },
        "read" => ToolCall::ReadFile {
            path: raw_str("path")
                .or_else(|| raw_str("file_path"))
                .or_else(|| raw_str("filePath"))
                .or_else(|| raw_str("AbsolutePath"))
                .or_else(|| first_location(update))
                .or_else(|| arg_from_title(&title))
                .unwrap_or_default(),
        },
        "edit" | "delete" | "move" => {
            if let Some(diff) = tool_diff(update) {
                if diff.old_text.is_none() {
                    ToolCall::WriteFile {
                        path: diff.path,
                        content: None,
                    }
                } else {
                    ToolCall::EditFile {
                        path: diff.path,
                        old_string: None,
                        new_string: None,
                    }
                }
            } else {
                match raw_str("path")
                    .or_else(|| raw_str("file_path"))
                    .or_else(|| raw_str("filePath"))
                    .or_else(|| raw_str("TargetFile"))
                    .or_else(|| raw_str("AbsolutePath"))
                    .or_else(|| first_location(update))
                {
                    Some(path) if kind == "edit" => ToolCall::EditFile {
                        path,
                        old_string: None,
                        new_string: None,
                    },
                    path => ToolCall::ApplyPatch { path },
                }
            }
        }
        "search" => {
            if let Some(query) = raw_str("searchTerm") {
                ToolCall::WebSearch { query }
            } else {
                ToolCall::Search {
                    pattern: raw_str("pattern")
                        .or_else(|| raw_str("Pattern"))
                        .or_else(|| raw_str("globPattern"))
                        .or_else(|| raw_str("query"))
                        .or_else(|| raw_str("Query"))
                        .or_else(|| arg_from_title(&title))
                        .unwrap_or_default(),
                    path: raw_str("path")
                        .or_else(|| raw_str("SearchPath"))
                        .or_else(|| raw_str("SearchDirectory")),
                }
            }
        }
        "fetch" => match raw_str("url").or_else(|| raw_str("Url")) {
            Some(url) => ToolCall::WebFetch { url, prompt: None },
            None => ToolCall::WebSearch {
                query: raw_str("searchTerm")
                    .or_else(|| raw_str("query"))
                    .or_else(|| raw_str("Query"))
                    .or_else(|| arg_from_title(&title))
                    .unwrap_or_default(),
            },
        },
        _ if tool_diff(update).is_some() => {
            let diff = tool_diff(update).expect("guarded");
            if diff.old_text.is_none() {
                ToolCall::WriteFile {
                    path: diff.path,
                    content: None,
                }
            } else {
                ToolCall::EditFile {
                    path: diff.path,
                    old_string: None,
                    new_string: None,
                }
            }
        }
        _ if xai_tool_name(update) == Some("spawn_subagent") => ToolCall::Unknown {
            name: raw_str("description")
                .map(|d| format!("Agent: {d}"))
                .unwrap_or_else(|| "Agent".into()),
            input: raw.cloned(),
        },
        _ if update
            .get("_meta")
            .and_then(|m| m.get("cognition.ai/inferenceToolName"))
            .and_then(Value::as_str)
            == Some("run_subagent") =>
        {
            ToolCall::Unknown {
                name: raw_str("title")
                    .map(|d| format!("Agent: {d}"))
                    .unwrap_or_else(|| "Agent".into()),
                input: raw.cloned(),
            }
        }
        _ if raw.is_some_and(|r| r.get("subagent_type").is_some() && r.get("prompt").is_some()) => {
            ToolCall::Unknown {
                name: raw_str("description")
                    .map(|d| format!("Agent: {d}"))
                    .unwrap_or_else(|| "Agent".into()),
                input: raw.cloned(),
            }
        }
        _ if update
            .get("rawOutput")
            .and_then(|r| r.get("metadata"))
            .is_some_and(|m| {
                m.get("sessionId").is_some() && m.get("parentSessionId").is_some()
            }) =>
        {
            ToolCall::Unknown {
                name: if title.is_empty() {
                    "Agent".into()
                } else {
                    format!("Agent: {title}")
                },
                input: raw.cloned(),
            }
        }
        _ if raw_str("_toolName").as_deref() == Some("task") => ToolCall::Unknown {
            name: raw_str("description")
                .filter(|d| d != "Subagent task")
                .map(|d| format!("Task: {d}"))
                .or_else(|| arg_from_title(&title))
                .unwrap_or_else(|| {
                    if title.is_empty() {
                        "Task".into()
                    } else {
                        title
                    }
                }),
            input: raw.cloned(),
        },
        _ => ToolCall::Unknown {
            name: if title.is_empty() { kind.into() } else { title },
            input: raw.cloned(),
        },
    }
}

#[cfg(test)]
pub(crate) fn map_update(update: &Value) -> Vec<AgentEvent> {
    map_update_with_kinds(update, &mut std::collections::HashMap::new())
}

pub(crate) fn map_update_with_kinds(
    update: &Value,
    tool_kinds: &mut std::collections::HashMap<String, String>,
) -> Vec<AgentEvent> {
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");
    match kind {
        "agent_message_chunk" => chunk_text(update)
            .map(|text| vec![AgentEvent::TextDelta { text }])
            .unwrap_or_default(),
        "agent_thought_chunk" => chunk_text(update)
            .map(|text| vec![AgentEvent::ReasoningDelta { text }])
            .unwrap_or_default(),
        "user_message_chunk" => Vec::new(),
        "tool_call" => {
            let id = str_field(update, "toolCallId");
            if !id.is_empty()
                && let Some(tool_kind) = update
                    .get("kind")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            {
                tool_kinds.insert(id.clone(), tool_kind.to_owned());
            }
            let mut events = vec![AgentEvent::ToolCall {
                id: id.clone(),
                call: typed_call(update),
            }];
            if let Some(resolved) = resolved_result(update, id.clone()) {
                tool_kinds.remove(&id);
                events.push(resolved);
            }
            events
        }
        "tool_call_update" => {
            let id = str_field(update, "toolCallId");
            if !id.is_empty()
                && let Some(tool_kind) = update
                    .get("kind")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            {
                tool_kinds.insert(id.clone(), tool_kind.to_owned());
            }
            let remembered_kind = (!id.is_empty())
                .then(|| tool_kinds.get(&id).map(String::as_str))
                .flatten();
            let mut events = Vec::new();
            if update.get("kind").is_some()
                || update.get("title").is_some()
                || update.get("rawInput").is_some()
                || tool_diff(update).is_some()
            {
                events.push(AgentEvent::ToolCall {
                    id: id.clone(),
                    call: typed_call_with_kind(update, remembered_kind),
                });
            }
            if let Some(resolved) = resolved_result(update, id.clone()) {
                tool_kinds.remove(&id);
                events.push(resolved);
            }
            events
        }
        "plan" => {
            let items = update
                .get("entries")
                .and_then(Value::as_array)
                .map(|a| a.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|e| {
                    TodoItem::new(
                        str_field(e, "content"),
                        TodoStatus::parse(e.get("status").and_then(Value::as_str).unwrap_or("")),
                    )
                })
                .collect();
            vec![
                AgentEvent::ToolCall {
                    id: zeron_proto::LIVE_PLAN_TOOL_ID.into(),
                    call: ToolCall::Todo { items },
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
        }
        "available_commands_update" => {
            let commands = parse_commands(update.get("availableCommands"));
            vec![AgentEvent::AvailableCommands { commands }]
        }
        "usage_update" => {
            let tokens = update.get("used").and_then(Value::as_u64);
            let window = ["max", "limit", "size", "contextWindow", "context_window"]
                .iter()
                .find_map(|key| update.get(*key).and_then(Value::as_u64))
                .filter(|n| *n > 0);
            if tokens.is_some() || window.is_some() {
                vec![AgentEvent::ContextUsage { tokens, window }]
            } else {
                Vec::new()
            }
        }
        "current_mode_update" | "config_option_update" | "session_info_update" => Vec::new(),
        _ => Vec::new(),
    }
}

fn resolved_result(update: &Value, id: String) -> Option<AgentEvent> {
    let status = update.get("status").and_then(Value::as_str)?;
    let is_error = match status {
        "completed" => false,
        "failed"
        | "error"
        | "errored"
        | "cancelled"
        | "canceled"
        | "rejected"
        | "stopped"
        | "interrupted" => true,
        _ => return None,
    };
    Some(AgentEvent::ToolResult {
        id,
        is_error,
        output: tool_output(update),
        diff: tool_diff(update),
        preview_paths: Vec::new(),
        image_payloads: Vec::new(),
        exit_code: None,
    })
}

pub(crate) fn parse_commands(value: Option<&Value>) -> Vec<SlashCommand> {
    value
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            let name = str_field(c, "name");
            (!name.is_empty()).then(|| SlashCommand {
                name,
                description: str_field(c, "description"),
                input_hint: c
                    .get("input")
                    .and_then(|i| i.get("hint"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}

pub(crate) fn preferred_allow_option(options: &[Value]) -> Option<String> {
    let by_kind = |kind: &str| {
        options
            .iter()
            .find(|o| o.get("kind").and_then(Value::as_str) == Some(kind))
    };
    by_kind("allow_always")
        .or_else(|| by_kind("allow_once"))
        .or_else(|| options.first())
        .map(|o| str_field(o, "optionId"))
        .filter(|id| !id.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn message_and_thought_chunks_map_to_deltas() {
        let update = json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": "hello" },
        });
        assert_eq!(
            map_update(&update),
            vec![AgentEvent::TextDelta {
                text: "hello".into()
            }]
        );
        let thought = json!({
            "sessionUpdate": "agent_thought_chunk",
            "content": { "type": "text", "text": "hmm" },
        });
        assert_eq!(
            map_update(&thought),
            vec![AgentEvent::ReasoningDelta { text: "hmm".into() }]
        );
        let image = json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "image", "data": "...", "mimeType": "image/png" },
        });
        assert_eq!(map_update(&image), Vec::new());
    }

    #[test]
    fn execute_tool_call_with_terminal_status_resolves_inline() {
        let update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t1",
            "title": "ls -la",
            "kind": "execute",
            "status": "completed",
            "rawInput": { "command": "ls -la" },
            "content": [
                { "type": "content", "content": { "type": "text", "text": "total 0" } },
            ],
        });
        assert_eq!(
            map_update(&update),
            vec![
                AgentEvent::ToolCall {
                    id: "t1".into(),
                    call: ToolCall::Exec {
                        command: "ls -la".into()
                    },
                },
                AgentEvent::ToolResult {
                    id: "t1".into(),
                    is_error: false,
                    output: Some("total 0".into()),
                    diff: None,
                    preview_paths: Vec::new(),
                    image_payloads: Vec::new(),
                    exit_code: None,
                },
            ]
        );
    }

    #[test]
    fn edit_with_diff_content_maps_to_edit_file_and_carries_diff() {
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t2",
            "kind": "edit",
            "status": "completed",
            "content": [{
                "type": "diff",
                "path": "/w/src/main.rs",
                "oldText": "fn old() {}",
                "newText": "fn new() {}",
            }],
        });
        let events = map_update(&update);
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[0],
            AgentEvent::ToolCall {
                id: "t2".into(),
                call: ToolCall::EditFile {
                    path: "/w/src/main.rs".into(),
                    old_string: None,
                    new_string: None,
                },
            }
        );
        assert_eq!(
            events[1],
            AgentEvent::ToolResult {
                id: "t2".into(),
                is_error: false,
                output: None,
                diff: Some(ToolDiff {
                    path: "/w/src/main.rs".into(),
                    old_text: Some("fn old() {}".into()),
                    new_text: "fn new() {}".into(),
                    start_line: None,
                    truncated: false,
                    total_additions: None,
                    total_deletions: None,
                }),
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            }
        );
    }

    #[test]
    fn new_file_diff_maps_to_write_file() {
        let update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t3",
            "kind": "edit",
            "content": [{ "type": "diff", "path": "/w/new.rs", "newText": "x" }],
        });
        assert_eq!(
            map_update(&update),
            vec![AgentEvent::ToolCall {
                id: "t3".into(),
                call: ToolCall::WriteFile {
                    path: "/w/new.rs".into(),
                    content: None
                },
            }]
        );
    }

    #[test]
    fn status_only_update_resolves_without_refreshing_call() {
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t4",
            "status": "failed",
        });
        assert_eq!(
            map_update(&update),
            vec![AgentEvent::ToolResult {
                id: "t4".into(),
                is_error: true,
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            }]
        );
    }

    #[test]
    fn plan_maps_to_stable_todo_chip() {
        let update = json!({
            "sessionUpdate": "plan",
            "entries": [
                { "content": "read code", "priority": "high", "status": "completed" },
                { "content": "write fix", "priority": "high", "status": "in_progress" },
            ],
        });
        let events = map_update(&update);
        assert_eq!(
            events[0],
            AgentEvent::ToolCall {
                id: zeron_proto::LIVE_PLAN_TOOL_ID.into(),
                call: ToolCall::Todo {
                    items: vec![
                        TodoItem::new("read code", TodoStatus::Completed),
                        TodoItem::new("write fix", TodoStatus::InProgress),
                    ]
                },
            }
        );
    }

    #[test]
    fn update_steps_maps_to_todo_call() {
        let update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "tc-1",
            "kind": "other",
            "title": "Run update_steps",
            "rawInput": {
                "steps": [
                    { "title": "Read file", "status": "done" },
                    { "title": "Edit code", "status": "in_progress" },
                    { "title": "Run tests", "status": "pending" },
                ],
            },
        });
        let events = map_update(&update);
        assert_eq!(
            events[0],
            AgentEvent::ToolCall {
                id: "tc-1".into(),
                call: ToolCall::Todo {
                    items: vec![
                        TodoItem::new("Read file", TodoStatus::Completed),
                        TodoItem::new("Edit code", TodoStatus::InProgress),
                        TodoItem::new("Run tests", TodoStatus::Pending),
                    ]
                },
            }
        );
    }

    #[test]
    fn available_commands_parse_with_hint() {
        let update = json!({
            "sessionUpdate": "available_commands_update",
            "availableCommands": [
                { "name": "compact", "description": "Compact the session" },
                { "name": "goal", "description": "Set a goal", "input": { "hint": "the goal" } },
                { "description": "nameless is dropped" },
            ],
        });
        assert_eq!(
            map_update(&update),
            vec![AgentEvent::AvailableCommands {
                commands: vec![
                    SlashCommand {
                        name: "compact".into(),
                        description: "Compact the session".into(),
                        input_hint: None,
                    },
                    SlashCommand {
                        name: "goal".into(),
                        description: "Set a goal".into(),
                        input_hint: Some("the goal".into()),
                    },
                ]
            }]
        );
    }

    #[test]
    fn output_and_diff_caps_apply() {
        let big = "x".repeat(OUTPUT_CAP + 100);
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t5",
            "status": "completed",
            "content": [
                { "type": "content", "content": { "type": "text", "text": big } },
            ],
        });
        let events = map_update(&update);
        let Some(AgentEvent::ToolResult {
            output: Some(output),
            ..
        }) = events.last()
        else {
            panic!("expected resolved result, got {events:?}");
        };
        assert!(output.len() < OUTPUT_CAP + 32);
        assert!(output.ends_with("… [truncated]"));
    }

    #[test]
    fn permission_options_prefer_allow_always() {
        let options = vec![
            json!({ "optionId": "once", "name": "Allow once", "kind": "allow_once" }),
            json!({ "optionId": "always", "name": "Always", "kind": "allow_always" }),
            json!({ "optionId": "no", "name": "Reject", "kind": "reject_once" }),
        ];
        assert_eq!(preferred_allow_option(&options), Some("always".into()));
        let only_reject = vec![json!({ "optionId": "no", "kind": "reject_once" })];
        assert_eq!(preferred_allow_option(&only_reject), Some("no".into()));
        assert_eq!(preferred_allow_option(&[]), None);
    }

    #[test]
    fn cursor_placeholder_titles_are_not_typed_args() {
        let grep = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t1",
            "title": "grep",
            "kind": "search",
            "rawInput": {},
        });
        assert_eq!(
            map_update(&grep),
            vec![AgentEvent::ToolCall {
                id: "t1".into(),
                call: ToolCall::Search {
                    pattern: String::new(),
                    path: None,
                },
            }]
        );

        let read = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t2",
            "title": "Read File",
            "kind": "read",
            "rawInput": {},
        });
        assert_eq!(
            map_update(&read),
            vec![AgentEvent::ToolCall {
                id: "t2".into(),
                call: ToolCall::ReadFile {
                    path: String::new(),
                },
            }]
        );

        let fetch = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t3",
            "title": "Web Fetch",
            "kind": "fetch",
            "rawInput": {},
        });
        assert_eq!(
            map_update(&fetch),
            vec![AgentEvent::ToolCall {
                id: "t3".into(),
                call: ToolCall::WebSearch {
                    query: String::new(),
                },
            }]
        );

        let web = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t4",
            "title": "Web Search",
            "kind": "search",
            "rawInput": {},
        });
        assert_eq!(
            map_update(&web),
            vec![AgentEvent::ToolCall {
                id: "t4".into(),
                call: ToolCall::Search {
                    pattern: String::new(),
                    path: None,
                },
            }]
        );
    }

    #[test]
    fn cursor_search_term_maps_to_web_search() {
        let update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t1",
            "title": "Web Search: \"multitask cli\"",
            "kind": "search",
            "rawInput": { "searchTerm": "multitask cli" },
        });
        assert_eq!(
            map_update(&update),
            vec![AgentEvent::ToolCall {
                id: "t1".into(),
                call: ToolCall::WebSearch {
                    query: "multitask cli".into(),
                },
            }]
        );
    }

    #[test]
    fn cursor_exec_title_unwraps_markdown_backtick_escapes() {
        let update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t1",
            "title": "`echo \\`hi\\``",
            "kind": "execute",
            "rawInput": {},
        });
        assert_eq!(
            map_update(&update),
            vec![AgentEvent::ToolCall {
                id: "t1".into(),
                call: ToolCall::Exec {
                    command: "echo `hi`".into(),
                },
            }]
        );
    }

    #[test]
    fn cursor_task_uses_description_not_placeholder_title() {
        let update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t1",
            "title": "Task: Subagent task",
            "kind": "other",
            "rawInput": {
                "_toolName": "task",
                "description": "Look up multitask docs",
                "prompt": "find the reminder",
            },
        });
        assert_eq!(
            map_update(&update),
            vec![AgentEvent::ToolCall {
                id: "t1".into(),
                call: ToolCall::Unknown {
                    name: "Task: Look up multitask docs".into(),
                    input: Some(json!({
                        "_toolName": "task",
                        "description": "Look up multitask docs",
                        "prompt": "find the reminder",
                    })),
                },
            }]
        );
    }

    #[test]
    fn opencode_task_keeps_agent_naming_across_frames() {
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "status": "in_progress",
            "kind": "think",
            "title": "Viz probe",
            "rawInput": {
                "description": "Viz probe",
                "prompt": "run the probe",
                "subagent_type": "general",
            },
        });
        assert!(matches!(
            map_update(&update).as_slice(),
            [AgentEvent::ToolCall { call: ToolCall::Unknown { name, .. }, .. }]
                if name == "Agent: Viz probe"
        ));
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "status": "completed",
            "title": "Viz probe",
            "content": [{"type": "content", "content": {"type": "text",
                "text": "<task id=\"ses_c\" state=\"completed\">\n<task_result>\nfinished\n</task_result>\n</task>"}}],
            "rawOutput": {
                "output": "<task id=\"ses_c\" state=\"completed\">\n<task_result>\nfinished\n</task_result>\n</task>",
                "metadata": {"parentSessionId": "ses_p", "sessionId": "ses_c"},
            },
        });
        assert!(matches!(
            map_update(&update).as_slice(),
            [
                AgentEvent::ToolCall { call: ToolCall::Unknown { name, .. }, .. },
                AgentEvent::ToolResult { is_error: false, .. },
            ] if name == "Agent: Viz probe"
        ));
    }

    #[test]
    fn partial_tool_call_update_without_kind_preserves_remembered_tool_kind() {
        let mut kinds = std::collections::HashMap::new();
        let opened = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-exec-1",
            "kind": "execute",
            "title": "cargo test",
        });
        assert_eq!(
            map_update_with_kinds(&opened, &mut kinds),
            vec![AgentEvent::ToolCall {
                id: "call-exec-1".into(),
                call: ToolCall::Exec {
                    command: "cargo test".into(),
                },
            }]
        );
        let partial = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-exec-1",
            "title": "cargo test --lib",
            "status": "in_progress",
        });
        assert_eq!(
            map_update_with_kinds(&partial, &mut kinds),
            vec![AgentEvent::ToolCall {
                id: "call-exec-1".into(),
                call: ToolCall::Exec {
                    command: "cargo test --lib".into(),
                },
            }]
        );
        let completed = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-exec-1",
            "status": "completed",
        });
        assert_eq!(
            map_update_with_kinds(&completed, &mut kinds),
            vec![AgentEvent::ToolResult {
                id: "call-exec-1".into(),
                is_error: false,
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            }]
        );
        assert!(kinds.is_empty(), "completed tool should be evicted from kind cache");
    }

    #[test]
    fn large_file_diff_past_cap_preserves_changed_window_instead_of_truncating_to_zero() {
        let mut prefix = String::new();
        for i in 0..2500 {
            prefix.push_str(&format!("// line {i:04} padding padding padding padding\n"));
        }
        assert!(prefix.len() > DIFF_TEXT_CAP);
        let suffix = "// tail 1\n// tail 2\n// tail 3\n// tail 4\n// tail 5\n";
        let old = format!("{prefix}let before = 1;\n{suffix}");
        let new = format!("{prefix}let after = 2;\nlet extra = 3;\n{suffix}");

        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "edit-large-1",
            "kind": "edit",
            "status": "completed",
            "content": [{
                "type": "diff",
                "path": "/repo/crates/engine/src/agent_accounts.rs",
                "oldText": old,
                "newText": new,
            }],
        });
        let events = map_update(&update);
        let Some(AgentEvent::ToolResult {
            diff: Some(diff),
            ..
        }) = events.last()
        else {
            panic!("expected resolved diff, got {events:?}");
        };
        let old_win = diff.old_text.as_deref().expect("old_text present");
        assert_eq!(diff.start_line, Some(2498));
        assert!(old_win.len() < DIFF_TEXT_CAP);
        assert!(diff.new_text.len() < DIFF_TEXT_CAP);
        assert_ne!(old_win, diff.new_text);
        assert!(old_win.contains("let before = 1;"));
        assert!(!old_win.contains("let after = 2;"));
        assert!(diff.new_text.contains("let after = 2;\nlet extra = 3;\n"));
        assert!(old_win.contains("// line 2497"));
        assert!(old_win.contains("// tail 3\n"));
        assert!(!old_win.contains("// line 0000"));
        assert!(!old_win.contains("// tail 5\n"));

        // Pure insertion past DIFF_TEXT_CAP preserves the inserted lines, context, and start line.
        let base = format!("{prefix}{suffix}");
        let inserted = format!("{prefix}let brand_new = true;\n{suffix}");
        let (ins_old, ins_new, ins_start) = trim_unchanged_diff_edges(&base, &inserted);
        assert_eq!(ins_start, Some(2498));
        assert_ne!(ins_old, ins_new);
        assert!(ins_new.contains("let brand_new = true;\n"));
        assert!(!ins_old.contains("let brand_new = true;\n"));

        // Pure deletion past DIFF_TEXT_CAP preserves the deleted lines, context, and start line.
        let (del_old, del_new, del_start) = trim_unchanged_diff_edges(&inserted, &base);
        assert_eq!(del_start, Some(2498));
        assert_ne!(del_old, del_new);
        assert!(del_old.contains("let brand_new = true;\n"));
        assert!(!del_new.contains("let brand_new = true;\n"));

        // Identical large files still trim to a small identical window.
        let (same_old, same_new, _) = trim_unchanged_diff_edges(&old, &old);
        assert_eq!(same_old, same_new);
        assert!(same_old.len() < 256);

        // Small files (<= DIFF_TEXT_CAP) remain verbatim with start_line = None.
        let small_old = "a\nb\nc\nd\ne\nf\ng\n";
        let small_new = "a\nb\nc\nd\ne\nf\nh\n";
        assert_eq!(
            trim_unchanged_diff_edges(small_old, small_new),
            (small_old, small_new, None)
        );
    }

    #[test]
    fn oversized_unchanged_context_lines_never_crowd_out_short_edit() {
        // Three unchanged 24 KiB leading lines (72 KiB > 64 KiB cap) followed by one short edit.
        let big_line = format!("{}\n", "x".repeat(24 * 1024));
        let old = format!("{big_line}{big_line}{big_line}let before = 1;\n// tail\n");
        let new = format!("{big_line}{big_line}{big_line}let after = 2;\n// tail\n");

        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "edit-huge-ctx",
            "kind": "edit",
            "status": "completed",
            "content": [{
                "type": "diff",
                "path": "/repo/generated.ts",
                "oldText": old,
                "newText": new,
            }],
        });
        let events = map_update(&update);
        let Some(AgentEvent::ToolResult {
            diff: Some(diff),
            ..
        }) = events.last()
        else {
            panic!("expected resolved diff, got {events:?}");
        };
        let old_win = diff.old_text.as_deref().expect("old_text present");
        assert!(old_win.len() <= DIFF_TEXT_CAP);
        assert!(diff.new_text.len() <= DIFF_TEXT_CAP);
        assert_ne!(old_win, diff.new_text, "edit must not be truncated away by huge context");
        assert!(old_win.contains("let before = 1;"));
        assert!(diff.new_text.contains("let after = 2;"));
        // 2 leading 24 KiB lines (48 KiB) + edit + tail fit inside 64 KiB, so start_line = 2.
        assert_eq!(diff.start_line, Some(2));

        // Even when a SINGLE leading unchanged line exceeds DIFF_TEXT_CAP (70 KiB),
        // zero leading context is included, start_line points directly to the edited line,
        // and the edit is preserved verbatim.
        let giant_line = format!("{}\n", "y".repeat(70 * 1024));
        let old2 = format!("{giant_line}{giant_line}{giant_line}old_val();\n");
        let new2 = format!("{giant_line}{giant_line}{giant_line}new_val();\n");
        let (w_old, w_new, start2) = trim_unchanged_diff_edges(&old2, &new2);
        assert_eq!(start2, Some(4));
        assert_eq!(w_old, "old_val();\n");
        assert_eq!(w_new, "new_val();\n");
    }

    #[test]
    fn capped_multi_edit_diff_signals_truncation_and_preserves_full_totals() {
        let mut middle = String::new();
        for i in 0..2000 {
            middle.push_str(&format!("// unchanged middle line {i:04} padding padding\n"));
        }
        assert!(middle.len() > DIFF_TEXT_CAP);
        let old = format!(
            "// hdr 1\n// hdr 2\nlet first_old = 1;\n{middle}let second_old = 2;\n// tail\n"
        );
        let new = format!(
            "// hdr 1\n// hdr 2\nlet first_new = 10;\n{middle}let second_new = 20;\nlet second_extra = 21;\n// tail\n"
        );
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "edit-multi-capped",
            "kind": "edit",
            "status": "completed",
            "content": [{
                "type": "diff",
                "path": "/repo/src/big.rs",
                "oldText": old,
                "newText": new,
            }],
        });
        let events = map_update(&update);
        let Some(AgentEvent::ToolResult {
            diff: Some(diff),
            ..
        }) = events.last()
        else {
            panic!("expected resolved diff, got {events:?}");
        };
        assert!(diff.truncated, "multi-edit diff exceeding 64 KiB must be flagged truncated");
        assert_eq!(diff.total_additions, Some(3), "totals must count both edits");
        assert_eq!(diff.total_deletions, Some(2), "totals must count both edits");
        let old_excerpt = diff.old_text.as_deref().unwrap();
        assert!(old_excerpt.len() <= DIFF_TEXT_CAP);
        assert!(diff.new_text.len() <= DIFF_TEXT_CAP);
        assert!(old_excerpt.contains("let first_old = 1;"));
        assert!(diff.new_text.contains("let first_new = 10;"));
        assert!(!old_excerpt.contains("… [truncated]"));
        assert!(!diff.new_text.contains("… [truncated]"));

        // Shared change summary (zeron_doc::diff_stat) must report full-file totals, not just excerpt.
        let stat = zeron_doc::diff_stat(diff);
        assert_eq!(stat.additions, 3);
        assert_eq!(stat.deletions, 2);
    }

    #[test]
    fn capped_diff_handles_bare_cr_line_endings_and_single_oversized_change_without_panicking() {
        // 1. Bare `\r` (CR-only) file > 64 KiB must not panic when similar splits on `\r`.
        let mut cr_middle = String::new();
        for i in 0..2500 {
            cr_middle.push_str(&format!("// cr line {i:04} padding padding padding\r"));
        }
        assert!(cr_middle.len() > DIFF_TEXT_CAP);
        let cr_old = format!("let first = 1;\r{cr_middle}let last = 2;\r");
        let cr_new = format!("let first = 10;\r{cr_middle}let last = 20;\r");
        let (cr_old_out, cr_new_out, cr_trunc, cr_adds, cr_dels) =
            cap_diff_window(&cr_old, &cr_new);
        assert!(cr_trunc);
        assert_eq!(cr_adds, Some(2));
        assert_eq!(cr_dels, Some(2));
        assert!(cr_old_out.len() <= DIFF_TEXT_CAP);
        assert!(cr_new_out.len() <= DIFF_TEXT_CAP);
        assert!(cr_old_out.contains("let first = 1;"));
        assert!(cr_new_out.contains("let first = 10;"));

        // 2. A single > 64 KiB change preceded by leading equal lines still shows the first
        // 64 KiB of the change rather than identical context-only excerpts.
        let mut big_old_block = String::new();
        let mut big_new_block = String::new();
        for i in 0..2000 {
            big_old_block.push_str(&format!("old_line_{i:04}_padding_padding_padding_padding\n"));
            big_new_block.push_str(&format!("new_line_{i:04}_padding_padding_padding_padding\n"));
        }
        assert!(big_old_block.len() > DIFF_TEXT_CAP);
        let single_old = format!("// ctx 1\n// ctx 2\n{big_old_block}");
        let single_new = format!("// ctx 1\n// ctx 2\n{big_new_block}");
        let (s_old, s_new, s_trunc, s_adds, s_dels) = cap_diff_window(&single_old, &single_new);
        assert!(s_trunc);
        assert_eq!(s_adds, Some(2000));
        assert_eq!(s_dels, Some(2000));
        assert!(s_old.len() <= DIFF_TEXT_CAP);
        assert!(s_new.len() <= DIFF_TEXT_CAP);
        assert_ne!(s_old, s_new, "oversized single change must not collapse to identical context");
        assert!(s_old.contains("old_line_0000"));
        assert!(s_new.contains("new_line_0000"));

        // 3. Oversized (> 64 KiB) leading insertion before unchanged `keep` and `before -> after`
        // must keep old/new excerpts aligned (never fabricating deletions of unchanged `keep`).
        let mut big_insert = String::new();
        for i in 0..2000 {
            big_insert.push_str(&format!("// inserted line {i:04} padding padding padding\n"));
        }
        assert!(big_insert.len() > DIFF_TEXT_CAP);
        let ins_old = "keep\nbefore\n";
        let ins_new = format!("{big_insert}keep\nafter\n");
        let (i_old, i_new, i_trunc, i_adds, i_dels) = cap_diff_window(ins_old, &ins_new);
        assert!(i_trunc);
        assert_eq!(i_adds, Some(2001));
        assert_eq!(i_dels, Some(1));
        assert!(i_old.is_empty(), "oversized leading insertion must not include `keep` in old excerpt: {i_old:?}");
        assert!(i_new.len() <= DIFF_TEXT_CAP && i_new.contains("// inserted line 0000"));
        let preview_diff = similar::TextDiff::from_lines(&i_old, &i_new);
        let fabricated_deletions = preview_diff
            .iter_all_changes()
            .filter(|c| c.tag() == similar::ChangeTag::Delete)
            .count();
        assert_eq!(
            fabricated_deletions, 0,
            "capped insertion preview must not fabricate deletions of unchanged lines"
        );
    }
}

#[cfg(test)]
#[test]
fn empty_assistant_delta_does_not_open_a_segment() {
    assert!(
        map_update(&serde_json::json!({
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": ""},
        }))
        .is_empty()
    );
}

#[cfg(test)]
#[test]
fn terminal_tool_statuses_resolve_as_errors() {
    for status in [
        "failed",
        "error",
        "errored",
        "cancelled",
        "canceled",
        "rejected",
        "stopped",
        "interrupted",
    ] {
        let events = map_update(&serde_json::json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": format!("tc-{status}"),
            "status": status,
        }));
        assert_eq!(
            events,
            vec![AgentEvent::ToolResult {
                id: format!("tc-{status}"),
                is_error: true,
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            }],
            "status={status}"
        );
    }
}
