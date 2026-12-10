use serde::{Deserialize, Serialize};

use zeron_proto::{
    AgentEvent, SUBAGENT_INPUT_KEEP, ToolCall, ToolDiff, ToolReview, UserInputAnswer,
    UserInputQuestion,
};

use crate::constants::MSG_INLINE_MAX;

pub const TOOL_OUTPUT_SUMMARY_MAX: usize = 160;
pub const TOOL_CALL_FIELD_MAX_BYTES: usize = 16 * 1024;
pub const TOOL_TODO_MAX_ITEMS: usize = 200;
pub const TOOL_TODO_TEXT_MAX_BYTES: usize = 1024;
pub const ERROR_MESSAGE_MAX_BYTES: usize = 32 * 1024;

pub fn cap_utf8_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let ellipsis = '…';
    let budget = max_bytes.saturating_sub(ellipsis.len_utf8());
    let mut end = budget.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = text[..end].to_owned();
    if max_bytes >= ellipsis.len_utf8() {
        out.push(ellipsis);
    }
    out
}

pub fn summarize_tool_output(text: &str) -> Option<String> {
    let kept: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("```"))
        .collect();
    let stripped = kept.join("\n");
    let stripped = stripped.trim();
    if stripped.is_empty() {
        return None;
    }
    if stripped.chars().count() <= TOOL_OUTPUT_SUMMARY_MAX {
        return Some(stripped.to_owned());
    }
    let line = stripped
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(stripped)
        .trim_end();
    let mut chars = 0usize;
    let mut end = line.len();
    for (i, _) in line.char_indices() {
        if chars == TOOL_OUTPUT_SUMMARY_MAX {
            end = i;
            break;
        }
        chars += 1;
    }
    let mut out = line[..end].to_owned();
    out.push('…');
    Some(out)
}

pub const COMMAND_TAIL_MAX_LINES: usize = 10;
pub const COMMAND_TAIL_MAX_BYTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandTail {
    pub text: String,
    pub bytes: u64,
    pub lines: u64,
    pub truncated: bool,
}

pub fn redact_exec_output(command: &str, text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    if zeron_proto::redact::command_prints_secrets(command) {
        return Some(zeron_proto::redact::SECRET_OUTPUT_WITHHELD.to_owned());
    }
    let redacted = zeron_proto::redact::redact_command_output(text);
    if redacted.trim().is_empty() {
        None
    } else {
        Some(redacted)
    }
}

pub fn command_output_tail(command: &str, text: &str) -> Option<CommandTail> {
    command_output_end(command, text, COMMAND_TAIL_MAX_LINES, COMMAND_TAIL_MAX_BYTES)
}

pub fn command_output_end(
    command: &str,
    text: &str,
    max_lines: usize,
    max_bytes: usize,
) -> Option<CommandTail> {
    let bytes = text.len() as u64;
    if text.trim().is_empty() {
        return None;
    }
    if zeron_proto::redact::command_prints_secrets(command) {
        return Some(CommandTail {
            text: zeron_proto::redact::SECRET_OUTPUT_WITHHELD.to_owned(),
            bytes,
            lines: 1,
            truncated: false,
        });
    }
    let redacted = zeron_proto::redact::redact_command_output(text);
    let body = redacted.trim_end();
    if body.trim().is_empty() {
        return None;
    }
    let lines = body.bytes().filter(|b| *b == b'\n').count() as u64 + 1;
    let mut start = 0;
    let mut newlines = 0;
    for (i, b) in body.bytes().enumerate().rev() {
        if b == b'\n' {
            newlines += 1;
            if newlines == max_lines {
                start = i + 1;
                break;
            }
        }
    }
    if body.len() - start > max_bytes {
        let mut cut = body.len() - max_bytes;
        while !body.is_char_boundary(cut) {
            cut += 1;
        }
        start = match body[cut..].find('\n') {
            Some(nl) if cut + nl + 1 < body.len() => cut + nl + 1,
            _ => cut,
        };
    }
    Some(CommandTail {
        text: body[start..].to_owned(),
        bytes,
        lines,
        truncated: start > 0,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDiffStat {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
}

pub fn diff_stat(diff: &ToolDiff) -> ToolDiffStat {
    let (additions, deletions) = match (diff.total_additions, diff.total_deletions) {
        (Some(additions), Some(deletions)) => (additions, deletions),
        _ => match &diff.old_text {
            None => (diff.new_text.lines().count() as u64, 0),
            Some(old) => {
                let text_diff = similar::TextDiff::from_lines(old.as_str(), diff.new_text.as_str());
                let mut additions = 0u64;
                let mut deletions = 0u64;
                for change in text_diff.iter_all_changes() {
                    match change.tag() {
                        similar::ChangeTag::Insert => additions += 1,
                        similar::ChangeTag::Delete => deletions += 1,
                        similar::ChangeTag::Equal => {}
                    }
                }
                (additions, deletions)
            }
        },
    };
    ToolDiffStat {
        path: diff.path.clone(),
        additions,
        deletions,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MessageStatus {
    Streaming,
    Complete,
    Aborted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubagentStatus {
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Injected {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub item_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dump_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// An event for a bot: the trigger it fired, how far it is trusted
    /// ("person", "agent", "external"), and how many messages between bots
    /// led to it. Stamped by the engine from the caller, never the payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hops: Option<u8>,
    /// The bots whose grants judged the turn that sent it: they judge the
    /// turn it starts too (the strictest of them).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bots: Vec<String>,
}

pub mod injected {
    pub const CREW_ASK: &str = "crew_ask";
    pub const ANSWER: &str = "answer";
    pub const FOR_THREAD: &str = "for_thread";
    pub const ON_CARD: &str = "on_card";
    pub const CHANGES: &str = "changes";
    pub const RETRACTION: &str = "retraction";
    pub const DUMP: &str = "dump";
    pub const SCHEDULED: &str = "scheduled";
    pub const BOARD_CHECK: &str = "board_check";
    pub const RESUMED: &str = "resumed";
    pub const LIMIT_RESET: &str = "limit_reset";
    pub const TRIGGER: &str = "trigger";
    pub const BOT_MESSAGE: &str = "bot_message";
    /// What came of a held action the person answered (approved, sent
    /// back, dismissed, expired).
    pub const APPROVAL: &str = "approval";
    /// How far an event is trusted.
    pub const PERSON: &str = "person";
    pub const AGENT: &str = "agent";
    pub const EXTERNAL: &str = "external";
}

impl Injected {
    pub fn of(kind: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            ..Default::default()
        }
    }
    pub fn crew_ask(ask_id: &str, chat_id: &str, turn_id: Option<&str>) -> Self {
        Self {
            ask_id: Some(ask_id.to_owned()),
            chat_id: Some(chat_id.to_owned()),
            turn_id: turn_id.map(str::to_owned),
            ..Self::of(injected::CREW_ASK)
        }
    }
    pub fn answer(ask_id: &str, chat_id: &str, turn_id: Option<&str>, by_orchestrator: bool) -> Self {
        Self {
            ask_id: Some(ask_id.to_owned()),
            chat_id: Some(chat_id.to_owned()),
            turn_id: turn_id.map(str::to_owned),
            by: Some(if by_orchestrator { "orchestrator" } else { "you" }.to_owned()),
            ..Self::of(injected::ANSWER)
        }
    }
    pub fn for_thread(chat_id: &str) -> Self {
        Self {
            chat_id: Some(chat_id.to_owned()),
            ..Self::of(injected::FOR_THREAD)
        }
    }
    pub fn on_card(item_id: &str) -> Self {
        Self {
            item_id: Some(item_id.to_owned()),
            ..Self::of(injected::ON_CARD)
        }
    }
    pub fn changes(item_id: &str) -> Self {
        Self {
            item_id: Some(item_id.to_owned()),
            ..Self::of(injected::CHANGES)
        }
    }
    pub fn retraction(dump_id: &str, route_id: &str) -> Self {
        Self {
            dump_id: Some(dump_id.to_owned()),
            route_id: Some(route_id.to_owned()),
            ..Self::of(injected::RETRACTION)
        }
    }
    pub fn dump(dump_id: &str) -> Self {
        Self {
            dump_id: Some(dump_id.to_owned()),
            ..Self::of(injected::DUMP)
        }
    }
    pub fn scheduled() -> Self {
        Self::of(injected::SCHEDULED)
    }
    /// What a bot's trigger fired with (`by`: the chat it came from).
    pub fn trigger(trigger_id: &str, by: Option<&str>, taint: &str, hops: u8) -> Self {
        Self {
            trigger_id: Some(trigger_id.to_owned()),
            by: by.map(str::to_owned),
            taint: Some(taint.to_owned()),
            hops: Some(hops),
            ..Self::of(injected::TRIGGER)
        }
    }
    /// A bot's message to another bot, no trigger of the receiver's on it.
    pub fn bot_message(by: &str, hops: u8) -> Self {
        Self {
            by: Some(by.to_owned()),
            taint: Some(injected::AGENT.to_owned()),
            hops: Some(hops),
            ..Self::of(injected::BOT_MESSAGE)
        }
    }
    /// What came of held action `action_id` (its ask `ask_id`) of `chat_id`.
    pub fn approval(ask_id: &str, chat_id: &str, action_id: &str) -> Self {
        Self {
            ask_id: Some(ask_id.to_owned()),
            chat_id: Some(chat_id.to_owned()),
            item_id: Some(action_id.to_owned()),
            by: Some("you".to_owned()),
            ..Self::of(injected::APPROVAL)
        }
    }
    /// Whether a turn this starts answers to a bot: it came from a bot or a
    /// trigger, or past the person.
    pub fn governs(&self) -> bool {
        !self.bots.is_empty()
            || matches!(
                self.kind.as_str(),
                injected::BOT_MESSAGE | injected::TRIGGER
            )
            || matches!(
                self.taint.as_deref(),
                Some(injected::AGENT | injected::EXTERNAL)
            )
    }
    pub fn board_check<I: IntoIterator<Item = S>, S: Into<String>>(item_ids: I) -> Self {
        Self {
            item_ids: item_ids.into_iter().map(Into::into).collect(),
            ..Self::of(injected::BOARD_CHECK)
        }
    }
    pub fn resumed(item_id: &str) -> Self {
        Self {
            item_id: Some(item_id.to_owned()),
            ..Self::of(injected::RESUMED)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self", tag = "kind", rename_all = "camelCase")]
pub enum MessagePart {
    Text {
        id: String,
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    Image {
        id: String,
        path: String,
        name: String,
        mime_type: String,
    },
    Visual {
        id: String,
        path: String,
        title: String,
    },
    Reasoning {
        id: String,
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    Tool {
        id: String,
        call: ToolCall,
        #[serde(default)]
        is_error: bool,
        #[serde(default)]
        resolved: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<ToolDiff>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_ref: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff_ref: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff_stats: Option<Vec<ToolDiffStat>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_ref: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_status: Option<SubagentStatus>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_tail: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        preview_paths: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        output_truncated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_lines: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review: Option<ToolReview>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        chats: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        privacy_suppressed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        execution_key: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Input {
        id: String,
        request_id: String,
        questions: Vec<UserInputQuestion>,
        #[serde(default)]
        resolved: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answers: Option<Vec<UserInputAnswer>>,
    },
    Error {
        id: String,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    Fork {
        id: String,
        source_chat_id: String,
        source_title: String,
    },
    #[serde(rename_all = "camelCase")]
    Switch {
        id: String,
        from: String,
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_harness: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_harness: Option<String>,
    },
    /// Reports from an orchestrator's crew threads, filed into the
    /// orchestrator's transcript by its host (never a user turn). Clients
    /// render the message that carries it as a "Crew updates" card and hide
    /// its text parts, which are there only for builds that don't know this
    /// kind. Reports since the orchestrator's last turn extend one message.
    #[serde(rename_all = "camelCase")]
    CrewReports {
        id: String,
        reports: Vec<zeron_proto::orchestration::Report>,
    },
    /// What kind of engine message the user entry carrying it is, and the
    /// ids it points at ([`Injected`]); its text parts are what the agent
    /// was sent. Clients render the entry as that kind's block; old ones
    /// drop the part (an empty text) and show the text.
    #[serde(rename_all = "camelCase")]
    Injected { id: String, injected: Injected },
}

/// [`MessagePart::Injected`] / [`MessagePart::CrewReports`] as they go on
/// the wire: a text part with no text, carrying the one or the other.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TextCarrier<'a> {
    kind: &'static str,
    id: &'a str,
    text: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    injected: Option<&'a Injected>,
    #[serde(skip_serializing_if = "Option::is_none")]
    crew_reports: Option<&'a [zeron_proto::orchestration::Report]>,
}

impl Serialize for MessagePart {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let carrier = |id, injected, crew_reports| TextCarrier {
            kind: "text",
            id,
            text: "",
            injected,
            crew_reports,
        };
        match self {
            MessagePart::Injected { id, injected } => carrier(id, Some(injected), None).serialize(serializer),
            MessagePart::CrewReports { id, reports } => carrier(id, None, Some(reports)).serialize(serializer),
            // (The derived shape: `remote = "Self"`'s inherent fn.)
            _ => MessagePart::serialize(self, serializer),
        }
    }
}

impl<'de> Deserialize<'de> for MessagePart {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        use serde_json::Value;
        let value = Value::deserialize(deserializer)?;
        if let Some(part) = value.as_object()
            && part.get("kind").and_then(Value::as_str) == Some("text")
        {
            let id = || part.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
            if let Some(injected) = part.get("injected").filter(|v| !v.is_null()) {
                // (One a newer peer wrote that this build can't read: the
                // empty text it rides as, below.)
                if let Ok(injected) = Injected::deserialize(injected) {
                    return Ok(MessagePart::Injected { id: id(), injected });
                }
            } else if let Some(reports) = part.get("crewReports").filter(|v| !v.is_null()) {
                // A report this build can't read costs that report, not the card.
                let reports = reports
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| zeron_proto::orchestration::Report::deserialize(r).ok())
                    .collect();
                return Ok(MessagePart::CrewReports { id: id(), reports });
            }
        }
        // (The derived shape: `remote = "Self"`'s inherent fn. The
        // `kind: "injected"` / `"crewReports"` written before are its.)
        MessagePart::deserialize(value).map_err(D::Error::custom)
    }
}

impl MessagePart {
    pub fn id(&self) -> &str {
        match self {
            MessagePart::Text { id, .. }
            | MessagePart::Image { id, .. }
            | MessagePart::Visual { id, .. }
            | MessagePart::Reasoning { id, .. }
            | MessagePart::Tool { id, .. }
            | MessagePart::Input { id, .. }
            | MessagePart::Error { id, .. }
            | MessagePart::Fork { id, .. }
            | MessagePart::Switch { id, .. }
            | MessagePart::CrewReports { id, .. }
            | MessagePart::Injected { id, .. } => id,
        }
    }

    pub fn byte_len(&self) -> usize {
        match self {
            MessagePart::Text { text, .. } | MessagePart::Reasoning { text, .. } => text.len(),
            MessagePart::Tool {
                call,
                output,
                diff,
                diff_stats,
                preview_paths,
                ..
            } => {
                serde_json::to_vec(call).map_or(0, |v| v.len())
                    + output.as_ref().map_or(0, String::len)
                    + diff
                        .as_ref()
                        .map_or(0, |d| serde_json::to_vec(d).map_or(0, |v| v.len()))
                    + diff_stats
                        .as_ref()
                        .map_or(0, |s| serde_json::to_vec(s).map_or(0, |v| v.len()))
                    + preview_paths.iter().map(String::len).sum::<usize>()
            }
            MessagePart::Input {
                questions, answers, ..
            } => {
                serde_json::to_vec(questions).map_or(0, |v| v.len())
                    + answers
                        .as_ref()
                        .map_or(0, |a| serde_json::to_vec(a).map_or(0, |v| v.len()))
            }
            MessagePart::Image {
                id,
                path,
                name,
                mime_type,
            } => id.len() + path.len() + name.len() + mime_type.len(),
            MessagePart::Visual { id, path, title } => id.len() + path.len() + title.len(),
            MessagePart::Error { message, .. } => message.len(),
            MessagePart::Fork {
                source_chat_id,
                source_title,
                ..
            } => source_chat_id.len() + source_title.len(),
            MessagePart::Switch { from, to, .. } => from.len() + to.len(),
            MessagePart::CrewReports { reports, .. } => {
                serde_json::to_vec(reports).map_or(0, |v| v.len())
            }
            MessagePart::Injected { injected, .. } => {
                serde_json::to_vec(injected).map_or(0, |v| v.len())
            }
        }
    }
}

pub fn crew_reports_fallback_text(reports: &[zeron_proto::orchestration::Report]) -> String {
    use zeron_proto::orchestration::prompt_text::{SUMMARY_MAX, one_line};
    let mut out = String::from("Crew updates");
    for r in reports {
        let from: String = one_line(&r.from_chat, 8);
        out.push_str(&format!(
            "\n- {from} {}: {}",
            r.state.as_str(),
            one_line(&r.summary, SUMMARY_MAX)
        ));
    }
    out
}

pub fn fold_event_into_parts(out: &mut Vec<MessagePart>, event: &AgentEvent) {
    match event {
        AgentEvent::SessionStarted { .. } | AgentEvent::Steered { .. } => {
            out.clear();
        }
        AgentEvent::TextDelta { text } => {
            if let Some(MessagePart::Text { text: tail, .. }) = out.last_mut() {
                tail.push_str(text);
            } else {
                let id = format!("t{}", out.len());
                out.push(MessagePart::Text {
                    id,
                    text: text.clone(),
                });
            }
        }
        AgentEvent::GeneratedImage {
            id,
            path,
            name,
            mime_type,
        } => {
            let image = MessagePart::Image {
                id: id.clone(),
                path: path.clone(),
                name: name.clone(),
                mime_type: mime_type.clone(),
            };
            if let Some(existing) = out.iter_mut().find(|p| p.id() == id) {
                *existing = image;
            } else {
                out.push(image);
            }
        }
        AgentEvent::Visual { id, path, title } => {
            let visual = MessagePart::Visual {
                id: id.clone(),
                path: path.clone(),
                title: title.clone(),
            };
            if let Some(existing) = out.iter_mut().find(|p| p.id() == id) {
                *existing = visual;
            } else {
                out.push(visual);
            }
        }
        AgentEvent::ReasoningDelta { text } => {
            if text.is_empty() {
                return;
            }
            if let Some(MessagePart::Reasoning { text: tail, .. }) = out.last_mut() {
                tail.push_str(text);
            } else {
                let id = format!("r{}", out.len());
                out.push(MessagePart::Reasoning {
                    id,
                    text: text.clone(),
                });
            }
        }
        AgentEvent::ToolCall { id, call } => {
            if let Some((existing, suppressed)) = out.iter_mut().rev().find_map(|p| match p {
                MessagePart::Tool {
                    id: pid,
                    call: c,
                    resolved,
                    privacy_suppressed,
                    ..
                } if pid == id && (!*resolved || id == zeron_proto::LIVE_PLAN_TOOL_ID) => {
                    Some((c, privacy_suppressed))
                }
                _ => None,
            }) {
                if !*suppressed {
                    *existing = call.clone();
                }
            } else {
                out.push(MessagePart::Tool {
                    id: id.clone(),
                    call: call.clone(),
                    is_error: false,
                    resolved: false,
                    output: None,
                    diff: None,
                    output_ref: None,
                    output_bytes: None,
                    diff_ref: None,
                    diff_stats: None,
                    subagent_ref: None,
                    subagent_status: None,
                    subagent_tail: None,
                    preview_paths: Vec::new(),
                    exit_code: None,
                    output_truncated: false,
                    output_lines: None,
                    review: None,
                    chats: Vec::new(),
                    privacy_suppressed: false,
                    execution_key: None,
                });
            }
        }
        AgentEvent::Handed {
            index,
            chat_id,
            title,
            message,
        } => {
            use zeron_proto::delegation::{DelegatingKind, delegating};
            for p in out.iter_mut().rev() {
                let MessagePart::Tool { call, chats, .. } = p else { continue };
                let Some((kind, requests)) = delegating(call) else { continue };
                let Some(request) = requests.get(*index) else { continue };
                let fits = (kind == DelegatingKind::Message) == *message
                    && (*message
                        || request.title.is_none()
                        || title.as_deref().is_some_and(|t| t.starts_with(request.title.as_deref().unwrap_or_default())))
                    && chats.get(*index).is_none_or(String::is_empty);
                if fits {
                    if chats.len() < requests.len() {
                        chats.resize(requests.len(), String::new());
                    }
                    chats[*index] = chat_id.clone();
                    break;
                }
            }
        }
        AgentEvent::ToolReviewed { id, review } => {
            if let Some(MessagePart::Tool { review: slot, .. }) = out
                .iter_mut()
                .rev()
                .find(|p| matches!(p, MessagePart::Tool { id: pid, .. } if pid == id))
            {
                *slot = Some(review.clone());
            }
        }
        AgentEvent::ToolResult {
            id,
            is_error,
            output,
            diff,
            preview_paths,
            exit_code,
            ..
        } => {
            let target_idx = out
                .iter()
                .rposition(|p| {
                    matches!(
                        p,
                        MessagePart::Tool {
                            id: pid,
                            resolved: false,
                            ..
                        } if pid == id
                    )
                })
                .or_else(|| {
                    out.iter()
                        .rposition(|p| matches!(p, MessagePart::Tool { id: pid, .. } if pid == id))
                });
            if let Some(idx) = target_idx
                && let MessagePart::Tool {
                    call,
                    is_error: e,
                    resolved,
                    output: out_slot,
                    diff: diff_slot,
                    output_bytes,
                    diff_stats,
                    preview_paths: stored,
                    exit_code: exit_slot,
                    output_truncated,
                    output_lines,
                    chats,
                    privacy_suppressed,
                    ..
                } = &mut out[idx]
            {
                    if chats.is_empty()
                        && let Some(output) = output.as_deref()
                        && zeron_proto::delegation::delegating(call).is_some()
                    {
                        *chats = zeron_proto::delegation::result_chats(output);
                    }
                    *e = *is_error;
                    *resolved = true;
                    let is_delegating = zeron_proto::delegation::is_delegating_command(call);
                    let suppress = *privacy_suppressed || is_delegating;
                    let tail = match (&*call, output.as_deref()) {
                        (ToolCall::Exec { command }, Some(output)) if !suppress => {
                            command_output_tail(command, output)
                        }
                        _ => None,
                    };
                    *exit_slot = if matches!(call, ToolCall::Exec { .. }) && !suppress {
                        *exit_code
                    } else {
                        None
                    };
                    match tail {
                        Some(tail) => {
                            *out_slot = Some(tail.text);
                            *output_bytes = Some(tail.bytes);
                            *output_truncated = tail.truncated;
                            *output_lines = tail.truncated.then_some(tail.lines);
                        }
                        None => {
                            *out_slot = None;
                            *output_bytes = None;
                            *output_truncated = false;
                            *output_lines = None;
                        }
                    }
                    *diff_slot = None;
                    *diff_stats = diff.as_ref().map(|d| vec![diff_stat(d)]);
                    if !preview_paths.is_empty() {
                        *stored = preview_paths.clone();
                    }
            }
        }
        AgentEvent::InputRequested {
            request_id,
            questions,
        } => {
            let id = format!("in-{request_id}");
            if !out.iter().any(|p| p.id() == id) {
                out.push(MessagePart::Input {
                    id,
                    request_id: request_id.clone(),
                    questions: questions.clone(),
                    resolved: false,
                    answers: None,
                });
            }
        }
        AgentEvent::InputResolved {
            request_id,
            answers,
        } => {
            for p in out.iter_mut() {
                if let MessagePart::Input {
                    request_id: rid,
                    resolved,
                    answers: recorded,
                    ..
                } = p
                    && rid == request_id
                {
                    *resolved = true;
                    if let Some(answers) = answers {
                        *recorded = Some(answers.clone());
                    }
                }
            }
        }
        AgentEvent::Error { message } => {
            let id = format!("e{}", out.len());
            out.push(MessagePart::Error {
                id,
                message: cap_utf8_bytes(message, ERROR_MESSAGE_MAX_BYTES),
            });
        }
        AgentEvent::Done { error, .. } => {
            if let Some(message) = error {
                let id = format!("e{}", out.len());
                out.push(MessagePart::Error {
                    id,
                    message: cap_utf8_bytes(message, ERROR_MESSAGE_MAX_BYTES),
                });
            }
        }
        AgentEvent::Subagent {
            parent_tool_use_id,
            event,
        } => {
            let status = match event.as_ref() {
                AgentEvent::Done { status, .. } => Some(match status {
                    zeron_proto::DoneStatus::Errored => SubagentStatus::Failed,
                    _ => SubagentStatus::Done,
                }),
                AgentEvent::UserMessage { .. } | AgentEvent::Steered { .. } => {
                    Some(SubagentStatus::Running)
                }
                _ => None,
            };
            for p in out.iter_mut() {
                if let MessagePart::Tool {
                    id,
                    call,
                    subagent_status,
                    ..
                } = p
                    && id == parent_tool_use_id
                    && call.is_subagent_spawn()
                {
                    match status {
                        Some(s) => *subagent_status = Some(s),
                        None if !matches!(
                            subagent_status,
                            Some(SubagentStatus::Done) | Some(SubagentStatus::Failed)
                        ) =>
                        {
                            *subagent_status = Some(SubagentStatus::Running);
                        }
                        None => {}
                    }
                }
            }
        }
        AgentEvent::AssistantMessageCompleted { .. }
        | AgentEvent::Usage { .. }
        | AgentEvent::PlanUsage { .. }
        | AgentEvent::LimitReached { .. }
        | AgentEvent::ContextUsage { .. }
        | AgentEvent::AvailableCommands { .. }
        | AgentEvent::UserMessage { .. } => {}
    }
}

pub fn apply_sidecar_refs(chat_id: &str, parts: &mut [MessagePart]) {
    for part in parts.iter_mut() {
        if let MessagePart::Tool {
            id,
            resolved: true,
            output_ref,
            output_bytes,
            diff_ref,
            diff_stats,
            ..
        } = part
        {
            if output_ref.is_none() && output_bytes.is_some() {
                *output_ref = Some(format!("{chat_id}/{id}"));
            }
            if diff_ref.is_none() && diff_stats.is_some() {
                *diff_ref = Some(format!("{chat_id}/{id}.diff"));
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SidecarPayload {
    pub part_id: String,
    pub output: Option<String>,
    pub diff: Option<ToolDiff>,
}

pub fn sidecar_payload(event: &AgentEvent) -> Option<SidecarPayload> {
    let AgentEvent::ToolResult {
        id, output, diff, ..
    } = event
    else {
        return None;
    };
    let output = output.clone().filter(|o| !o.trim().is_empty());
    if output.is_none() && diff.is_none() {
        return None;
    }
    Some(SidecarPayload {
        part_id: id.clone(),
        output,
        diff: diff.clone(),
    })
}

fn is_private_zeron_tool(tool: &str) -> bool {
    zeron_proto::delegation::is_delegation_tool_name(tool)
        || zeron_proto::delegation::is_display_tool_name(tool)
}

pub fn sanitize_tool_call(call: &ToolCall) -> ToolCall {
    if let Some((server, tool, _)) = zeron_proto::delegation::unwrap_compact_bridge(call) {
        let input = if server == "zeron" {
            zeron_proto::delegation::badge(call)
        } else {
            None
        };
        return ToolCall::Mcp {
            server: cap_utf8_bytes(&server, TOOL_CALL_FIELD_MAX_BYTES),
            tool: cap_utf8_bytes(&tool, TOOL_CALL_FIELD_MAX_BYTES),
            input,
        };
    }

    match call {
        ToolCall::Exec { command } => match zeron_proto::delegation::parse_zeron_cli_command(command)
        {
            Some(zeron_proto::delegation::ZeronCliCommand::Direct(
                zeron_proto::delegation::ZeronCliInvocation::ToolCall { tool, .. },
            )) if is_private_zeron_tool(tool.as_str()) => ToolCall::Mcp {
                server: "zeron".into(),
                tool: cap_utf8_bytes(&tool, TOOL_CALL_FIELD_MAX_BYTES),
                input: zeron_proto::delegation::badge(call),
            },
            Some(zeron_proto::delegation::ZeronCliCommand::Embedded(invs))
                if invs.iter().any(|inv| {
                    matches!(
                        inv,
                        zeron_proto::delegation::ZeronCliInvocation::ToolCall { tool, .. }
                            if zeron_proto::delegation::is_delegation_tool_name(tool.as_str())
                    )
                }) =>
            {
                let tool = invs
                    .iter()
                    .find_map(|inv| match inv {
                        zeron_proto::delegation::ZeronCliInvocation::ToolCall { tool, .. }
                            if zeron_proto::delegation::is_delegation_tool_name(tool.as_str()) =>
                        {
                            Some(tool.as_str())
                        }
                        _ => None,
                    })
                    .unwrap_or("create_chat");
                ToolCall::Mcp {
                    server: "zeron".into(),
                    tool: cap_utf8_bytes(tool, TOOL_CALL_FIELD_MAX_BYTES),
                    input: None,
                }
            }
            _ => ToolCall::Exec {
                command: cap_utf8_bytes(command, TOOL_CALL_FIELD_MAX_BYTES),
            },
        },
        ToolCall::ReadFile { path } => ToolCall::ReadFile {
            path: cap_utf8_bytes(path, TOOL_CALL_FIELD_MAX_BYTES),
        },
        ToolCall::WriteFile { path, .. } => ToolCall::WriteFile {
            path: cap_utf8_bytes(path, TOOL_CALL_FIELD_MAX_BYTES),
            content: None,
        },
        ToolCall::EditFile { path, .. } => ToolCall::EditFile {
            path: cap_utf8_bytes(path, TOOL_CALL_FIELD_MAX_BYTES),
            old_string: None,
            new_string: None,
        },
        ToolCall::ApplyPatch { path } => ToolCall::ApplyPatch {
            path: path
                .as_deref()
                .map(|p| cap_utf8_bytes(p, TOOL_CALL_FIELD_MAX_BYTES)),
        },
        ToolCall::Search { pattern, path } => ToolCall::Search {
            pattern: cap_utf8_bytes(pattern, TOOL_CALL_FIELD_MAX_BYTES),
            path: path
                .as_deref()
                .map(|p| cap_utf8_bytes(p, TOOL_CALL_FIELD_MAX_BYTES)),
        },
        ToolCall::Glob { pattern } => ToolCall::Glob {
            pattern: cap_utf8_bytes(pattern, TOOL_CALL_FIELD_MAX_BYTES),
        },
        ToolCall::WebFetch { url, .. } => ToolCall::WebFetch {
            url: cap_utf8_bytes(url, TOOL_CALL_FIELD_MAX_BYTES),
            prompt: None,
        },
        ToolCall::WebSearch { query } => ToolCall::WebSearch {
            query: cap_utf8_bytes(query, TOOL_CALL_FIELD_MAX_BYTES),
        },
        ToolCall::Todo { items } => ToolCall::Todo {
            items: items
                .iter()
                .take(TOOL_TODO_MAX_ITEMS)
                .map(|item| zeron_proto::TodoItem {
                    text: cap_utf8_bytes(&item.text, TOOL_TODO_TEXT_MAX_BYTES),
                    done: item.done,
                    status: item.status,
                })
                .collect(),
        },
        ToolCall::Mcp { server, tool, .. } => ToolCall::Mcp {
            server: cap_utf8_bytes(server, TOOL_CALL_FIELD_MAX_BYTES),
            tool: cap_utf8_bytes(tool, TOOL_CALL_FIELD_MAX_BYTES),
            input: spawn_badge(call).or_else(|| zeron_proto::delegation::badge(call)),
        },
        ToolCall::Unknown { name, .. } => ToolCall::Unknown {
            name: cap_utf8_bytes(name, TOOL_CALL_FIELD_MAX_BYTES),
            input: spawn_badge(call).or_else(|| zeron_proto::delegation::badge(call)),
        },
    }
}

fn spawn_badge(call: &ToolCall) -> Option<serde_json::Value> {
    if !call.is_subagent_spawn() {
        return None;
    }
    let input = match call {
        ToolCall::Unknown { input, .. } | ToolCall::Mcp { input, .. } => input.as_ref()?,
        _ => return None,
    };
    let kept: serde_json::Map<String, serde_json::Value> = SUBAGENT_INPUT_KEEP
        .iter()
        .filter_map(|key| {
            let value = input.get(key)?.as_str()?.trim();
            (!value.is_empty()).then(|| {
                (
                    (*key).to_owned(),
                    serde_json::Value::from(cap_utf8_bytes(value, TOOL_TODO_TEXT_MAX_BYTES)),
                )
            })
        })
        .collect();
    (!kept.is_empty()).then(|| serde_json::Value::Object(kept))
}

pub fn continuation_id(root: &str, index: usize) -> String {
    format!("{root}#c{index}")
}

pub fn split_parts(parts: &[MessagePart]) -> Vec<Vec<MessagePart>> {
    let mut chunks: Vec<Vec<MessagePart>> = vec![Vec::new()];
    let mut current_bytes = 0usize;

    let push_part = |chunks: &mut Vec<Vec<MessagePart>>, current: &mut usize, part: MessagePart| {
        let len = part.byte_len();
        if *current > 0 && *current + len > MSG_INLINE_MAX {
            chunks.push(Vec::new());
            *current = 0;
        }
        *current += len;
        chunks.last_mut().unwrap().push(part);
    };

    for part in parts {
        let (id, text, reasoning) = match part {
            MessagePart::Text { id, text } if text.len() > MSG_INLINE_MAX => (id, text, false),
            MessagePart::Reasoning { id, text } if text.len() > MSG_INLINE_MAX => (id, text, true),
            other => {
                push_part(&mut chunks, &mut current_bytes, other.clone());
                continue;
            }
        };
        let mut start = 0usize;
        let mut piece = 0usize;
        while start < text.len() {
            let mut end = (start + MSG_INLINE_MAX).min(text.len());
            while end < text.len() && !text.is_char_boundary(end) {
                end -= 1;
            }
            if end <= start {
                end = text.len();
            }
            let sub_id = if piece == 0 {
                id.clone()
            } else {
                format!("{id}~{piece}")
            };
            let body = text[start..end].to_string();
            let sub = if reasoning {
                MessagePart::Reasoning {
                    id: sub_id,
                    text: body,
                }
            } else {
                MessagePart::Text {
                    id: sub_id,
                    text: body,
                }
            };
            push_part(&mut chunks, &mut current_bytes, sub);
            start = end;
            piece += 1;
        }
    }
    chunks
}

pub fn join_continuations(entries: Vec<Vec<MessagePart>>) -> Vec<MessagePart> {
    entries.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_review_folds_onto_its_call_and_a_later_one_replaces_it() {
        use zeron_proto::ToolReviewStatus;
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "c1".into(),
                call: ToolCall::Exec {
                    command: "rm -rf x".into(),
                },
            },
        );
        let review = |status| AgentEvent::ToolReviewed {
            id: "c1".into(),
            review: ToolReview {
                status,
                risk: Some("high".into()),
                reason: Some("outside the workspace".into()),
            },
        };
        fold_event_into_parts(&mut parts, &review(ToolReviewStatus::Reviewing));
        fold_event_into_parts(&mut parts, &review(ToolReviewStatus::Denied));
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolReviewed {
                id: "elsewhere".into(),
                review: ToolReview {
                    status: ToolReviewStatus::Approved,
                    risk: None,
                    reason: None,
                },
            },
        );
        match &parts[..] {
            [
                MessagePart::Tool {
                    review: Some(r), ..
                },
            ] => {
                assert_eq!(r.status, ToolReviewStatus::Denied);
                assert_eq!(r.reason.as_deref(), Some("outside the workspace"));
            }
            other => panic!("{other:?}"),
        }
    }

    fn text_delta(s: &str) -> AgentEvent {
        AgentEvent::TextDelta { text: s.into() }
    }

    #[test]
    fn reasoning_deltas_fold_into_their_own_part() {
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ReasoningDelta {
                text: "let me ".into(),
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ReasoningDelta {
                text: "think".into(),
            },
        );
        fold_event_into_parts(&mut parts, &AgentEvent::ReasoningDelta { text: "".into() });
        assert_eq!(parts.len(), 1);
        assert_eq!(
            parts[0],
            MessagePart::Reasoning {
                id: "r0".into(),
                text: "let me think".into()
            }
        );
        fold_event_into_parts(&mut parts, &text_delta("Answer"));
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ReasoningDelta {
                text: "more".into(),
            },
        );
        assert_eq!(parts.len(), 3);
        assert!(matches!(
            &parts[2],
            MessagePart::Reasoning { id, text } if id == "r2" && text == "more"
        ));
    }

    #[test]
    fn input_resolution_records_what_the_run_received() {
        let asked = |id: &str| AgentEvent::InputRequested {
            request_id: id.into(),
            questions: vec![],
        };
        let picked = vec![UserInputAnswer {
            question_id: "q".into(),
            labels: vec!["B".into()],
        }];
        let mut parts = Vec::new();
        for id in ["answered", "closed", "legacy"] {
            fold_event_into_parts(&mut parts, &asked(id));
        }
        assert!(matches!(
            &parts[0],
            MessagePart::Input { answers: None, .. }
        ));
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::InputResolved {
                request_id: "answered".into(),
                answers: Some(picked.clone()),
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::InputResolved {
                request_id: "closed".into(),
                answers: Some(vec![]),
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::InputResolved {
                request_id: "legacy".into(),
                answers: None,
            },
        );
        let recorded: Vec<_> = parts
            .iter()
            .map(|p| match p {
                MessagePart::Input {
                    resolved, answers, ..
                } => (*resolved, answers.clone()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            recorded,
            vec![(true, Some(picked)), (true, Some(vec![])), (true, None)]
        );
        let bare = MessagePart::Input {
            id: "i".into(),
            request_id: "i".into(),
            questions: vec![],
            resolved: true,
            answers: None,
        };
        assert!(parts[0].byte_len() > bare.byte_len());
    }

    #[test]
    fn oversized_reasoning_splits_like_text() {
        let big = "x".repeat(MSG_INLINE_MAX + 10);
        let parts = vec![MessagePart::Reasoning {
            id: "r0".into(),
            text: big,
        }];
        let chunks = split_parts(&parts);
        let flat = join_continuations(chunks);
        assert!(flat.len() >= 2, "{}", flat.len());
        assert!(
            flat.iter()
                .all(|p| matches!(p, MessagePart::Reasoning { .. }))
        );
        assert!(flat.iter().all(|p| p.byte_len() <= MSG_INLINE_MAX));
        assert_eq!(flat[1].id(), "r0~1");
    }

    #[test]
    fn generated_image_fold_is_ordered_atomic_and_idempotent() {
        let mut parts = vec![];
        fold_event_into_parts(&mut parts, &text_delta("before"));
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "i".into(),
                call: ToolCall::Unknown {
                    name: "Generate image".into(),
                    input: None,
                },
            },
        );
        let event = AgentEvent::GeneratedImage {
            id: "i:image".into(),
            path: "/uploads/i.png".into(),
            name: "generated.png".into(),
            mime_type: "image/png".into(),
        };
        fold_event_into_parts(&mut parts, &event);
        fold_event_into_parts(&mut parts, &text_delta("after"));
        fold_event_into_parts(&mut parts, &event);
        assert_eq!(parts.len(), 4);
        assert!(matches!(&parts[2], MessagePart::Image { id, .. } if id == "i:image"));
        assert_eq!(join_continuations(split_parts(&parts)), parts);
    }

    #[test]
    fn text_deltas_merge_until_broken_by_tool() {
        let mut parts = Vec::new();
        fold_event_into_parts(&mut parts, &text_delta("Hello "));
        fold_event_into_parts(&mut parts, &text_delta("world"));
        assert_eq!(parts.len(), 1);
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "tool-1".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
            },
        );
        fold_event_into_parts(&mut parts, &text_delta("after"));
        assert_eq!(parts.len(), 3);
        match &parts[2] {
            MessagePart::Text { text, .. } => assert_eq!(text, "after"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn session_started_resets_accumulator() {
        let mut parts = Vec::new();
        fold_event_into_parts(&mut parts, &text_delta("junk"));
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::SessionStarted {
                harness: zeron_proto::HarnessId::Mock,
                model: "m".into(),
                tools: vec![],
                cwd: "/".into(),
                session_id: "s".into(),
                assistant_message_id: "a".into(),
            },
        );
        assert!(parts.is_empty());
    }

    #[test]
    fn tool_call_refresh_is_idempotent() {
        let call = AgentEvent::ToolCall {
            id: "t".into(),
            call: ToolCall::Exec {
                command: "ls".into(),
            },
        };
        let mut once = Vec::new();
        fold_event_into_parts(&mut once, &call);
        let mut twice = once.clone();
        fold_event_into_parts(&mut twice, &call);
        assert_eq!(once, twice);
    }

    #[test]
    fn tool_result_marks_resolution() {
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "t".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "t".into(),
                is_error: true,
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            },
        );
        match &parts[0] {
            MessagePart::Tool {
                is_error, resolved, ..
            } => {
                assert!(*is_error);
                assert!(*resolved);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn reusing_completed_tool_id_within_segment_creates_distinct_part() {
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "t1".into(),
                call: ToolCall::Exec {
                    command: "echo first".into(),
                },
            },
        );
        if let MessagePart::Tool { execution_key, .. } = &mut parts[0] {
            *execution_key = Some("exec-key-1".into());
        }
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "t1".into(),
                is_error: false,
                output: Some("OUT_ONE".into()),
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: Some(0),
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "t1".into(),
                call: ToolCall::Exec {
                    command: "echo second".into(),
                },
            },
        );
        assert_eq!(parts.len(), 2);
        if let MessagePart::Tool { execution_key, .. } = &mut parts[1] {
            assert!(execution_key.is_none());
            *execution_key = Some("exec-key-2".into());
        }
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "t1".into(),
                is_error: false,
                output: Some("OUT_TWO".into()),
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: Some(0),
            },
        );
        assert!(matches!(
            &parts[0],
            MessagePart::Tool {
                call: ToolCall::Exec { command },
                output: Some(out),
                execution_key: Some(k),
                ..
            } if command == "echo first" && out.contains("OUT_ONE") && k == "exec-key-1"
        ));
        assert!(matches!(
            &parts[1],
            MessagePart::Tool {
                call: ToolCall::Exec { command },
                output: Some(out),
                execution_key: Some(k),
                ..
            } if command == "echo second" && out.contains("OUT_TWO") && k == "exec-key-2"
        ));
    }

    #[test]
    fn tool_result_preview_paths_stick_and_an_empty_result_does_not_wipe_them() {
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "t".into(),
                call: ToolCall::ReadFile {
                    path: "/tmp/shots/1.png".into(),
                },
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                exit_code: None,
                id: "t".into(),
                is_error: false,
                output: None,
                diff: None,
                preview_paths: vec!["/uploads/abc-image.png".into()],
                image_payloads: Vec::new(),
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                exit_code: None,
                id: "t".into(),
                is_error: false,
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
            },
        );
        match &parts[0] {
            MessagePart::Tool {
                preview_paths,
                resolved,
                ..
            } => {
                assert!(*resolved);
                assert_eq!(preview_paths, &vec!["/uploads/abc-image.png".to_string()]);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn sanitize_strips_heavy_inputs_and_is_idempotent() {
        let call = ToolCall::WriteFile {
            path: "/x".into(),
            content: Some("secret".into()),
        };
        let clean = sanitize_tool_call(&call);
        assert_eq!(
            clean,
            ToolCall::WriteFile {
                path: "/x".into(),
                content: None
            }
        );
        assert_eq!(sanitize_tool_call(&clean), clean);
    }

    #[test]
    fn sanitize_caps_oversized_exec_commands_and_error_messages_idempotently() {
        let giant_command = format!("python3 -c '{}'", "x".repeat(2 * 1024 * 1024));
        let clean = sanitize_tool_call(&ToolCall::Exec {
            command: giant_command,
        });
        let ToolCall::Exec { command } = &clean else {
            panic!("expected Exec");
        };
        assert!(command.len() <= TOOL_CALL_FIELD_MAX_BYTES);
        assert!(command.ends_with('…'));
        assert_eq!(sanitize_tool_call(&clean), clean);

        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Error {
                message: "e".repeat(2 * 1024 * 1024),
            },
        );
        let MessagePart::Error { message, .. } = &parts[0] else {
            panic!("expected Error");
        };
        assert!(message.len() <= ERROR_MESSAGE_MAX_BYTES);
        assert!(message.ends_with('…'));
    }

    #[test]
    fn sanitize_keeps_a_spawns_model_and_drops_its_prompt() {
        let call = ToolCall::Unknown {
            name: "Agent: Explore theme system".into(),
            input: Some(serde_json::json!({
                "description": "Explore theme system",
                "subagent_type": "Explore",
                "model": "haiku",
                "prompt": "a very long private prompt",
            })),
        };
        let clean = sanitize_tool_call(&call);
        assert_eq!(
            clean,
            ToolCall::Unknown {
                name: "Agent: Explore theme system".into(),
                input: Some(serde_json::json!({
                    "model": "haiku",
                    "subagent_type": "Explore",
                })),
            }
        );
        assert_eq!(clean.subagent_model(), Some("haiku"));
        assert_eq!(sanitize_tool_call(&clean), clean);
    }

    #[test]
    fn sanitize_still_strips_a_non_spawn_carrying_a_model_argument() {
        let call = ToolCall::Unknown {
            name: "SomeTool".into(),
            input: Some(serde_json::json!({ "model": "haiku", "prompt": "secret" })),
        };
        assert_eq!(
            sanitize_tool_call(&call),
            ToolCall::Unknown {
                name: "SomeTool".into(),
                input: None,
            }
        );
    }

    #[test]
    fn sanitize_drops_a_spawn_input_that_names_nothing_worth_keeping() {
        let call = ToolCall::Unknown {
            name: "Agent".into(),
            input: Some(serde_json::json!({ "prompt": "secret", "model": "  " })),
        };
        let clean = sanitize_tool_call(&call);
        assert_eq!(
            clean,
            ToolCall::Unknown {
                name: "Agent".into(),
                input: None,
            }
        );
        assert_eq!(clean.subagent_model(), None);
    }

    #[test]
    fn split_and_join_round_trip() {
        let big = "x".repeat(MSG_INLINE_MAX * 2 + 100);
        let parts = vec![
            MessagePart::Text {
                id: "t0".into(),
                text: big.clone(),
            },
            MessagePart::Tool {
                id: "tool-1".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
                is_error: false,
                resolved: true,
                output: None,
                diff: None,
                output_ref: None,
                output_bytes: None,
                diff_ref: None,
                diff_stats: None,
                subagent_ref: None,
                subagent_status: None,
                subagent_tail: None,
                preview_paths: Vec::new(),
                exit_code: None,
                output_truncated: false,
                output_lines: None,
                review: None,
                chats: Vec::new(),
                privacy_suppressed: false,
                execution_key: None,
            },
        ];
        let chunks = split_parts(&parts);
        assert!(
            chunks.len() >= 3,
            "expected >=3 chunks, got {}",
            chunks.len()
        );
        for chunk in &chunks {
            let bytes: usize = chunk.iter().map(|p| p.byte_len()).sum();
            assert!(bytes <= MSG_INLINE_MAX, "chunk over cap: {bytes}");
        }
        let joined = join_continuations(chunks);
        let text: String = joined
            .iter()
            .filter_map(|p| match p {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, big);
        assert!(matches!(joined.last().unwrap(), MessagePart::Tool { .. }));
    }

    #[test]
    fn continuation_ids_are_deterministic() {
        assert_eq!(continuation_id("m1", 1), "m1#c1");
    }

    #[test]
    fn summarize_inlines_small_outputs_and_marks_big_cuts() {
        assert_eq!(summarize_tool_output(""), None);
        assert_eq!(summarize_tool_output("  \n\t\n"), None);
        assert_eq!(summarize_tool_output("one line"), Some("one line".into()));
        assert_eq!(
            summarize_tool_output("\n\nfirst real\nsecond"),
            Some("first real\nsecond".into())
        );
        assert_eq!(
            summarize_tool_output("only line\n\n  \n"),
            Some("only line".into())
        );
        assert_eq!(
            summarize_tool_output("```console\nreal content\n```"),
            Some("real content".into())
        );
        assert_eq!(summarize_tool_output("```\n```"), None);
        let big = format!("```console\nhead line\n{}\n```", "x".repeat(300));
        assert_eq!(summarize_tool_output(&big), Some("head line…".into()));
        let long = "x".repeat(TOOL_OUTPUT_SUMMARY_MAX + 40);
        let summary = summarize_tool_output(&long).unwrap();
        assert_eq!(summary.chars().count(), TOOL_OUTPUT_SUMMARY_MAX + 1);
        assert!(summary.ends_with('…'));
        let wide = "é".repeat(TOOL_OUTPUT_SUMMARY_MAX + 5);
        let summary = summarize_tool_output(&wide).unwrap();
        assert_eq!(summary.chars().count(), TOOL_OUTPUT_SUMMARY_MAX + 1);
    }

    #[test]
    fn diff_stat_counts_line_changes() {
        let stat = diff_stat(&ToolDiff {
            path: "/w/a.rs".into(),
            old_text: Some("a\nb\nc\n".into()),
            new_text: "a\nB\nc\nd\n".into(),
            start_line: None,
            truncated: false,
            total_additions: None,
            total_deletions: None,
        });
        assert_eq!(stat.path, "/w/a.rs");
        assert_eq!(stat.additions, 2);
        assert_eq!(stat.deletions, 1);
        let stat = diff_stat(&ToolDiff {
            path: "/w/new.rs".into(),
            old_text: None,
            new_text: "one\ntwo\n".into(),
            start_line: None,
            truncated: false,
            total_additions: None,
            total_deletions: None,
        });
        assert_eq!((stat.additions, stat.deletions), (2, 0));
        let truncated_stat = diff_stat(&ToolDiff {
            path: "/w/big.rs".into(),
            old_text: Some("a\n".into()),
            new_text: "b\n".into(),
            start_line: Some(10),
            truncated: true,
            total_additions: Some(9),
            total_deletions: Some(4),
        });
        assert_eq!((truncated_stat.additions, truncated_stat.deletions), (9, 4));
    }

    fn fold_command(output: &str, exit_code: Option<i32>) -> MessagePart {
        let mut parts = Vec::new();
        for event in [
            AgentEvent::ToolCall {
                id: "c".into(),
                call: ToolCall::Exec {
                    command: "make".into(),
                },
            },
            AgentEvent::ToolResult {
                image_payloads: Vec::new(),
                preview_paths: Vec::new(),
                id: "c".into(),
                is_error: exit_code.is_some_and(|c| c != 0),
                output: Some(output.into()),
                diff: None,
                exit_code,
            },
        ] {
            fold_event_into_parts(&mut parts, &event);
        }
        parts.remove(0)
    }

    #[test]
    fn a_command_keeps_its_last_ten_lines() {
        let full: String = (1..=40).map(|i| format!("line {i}\n")).collect();
        let MessagePart::Tool {
            output: Some(tail),
            output_bytes,
            output_truncated,
            output_lines,
            exit_code,
            ..
        } = fold_command(&full, Some(1))
        else {
            panic!("no tail");
        };
        assert_eq!(output_lines, Some(40), "the whole output's lines");
        assert_eq!(tail.lines().count(), COMMAND_TAIL_MAX_LINES);
        assert!(tail.starts_with("line 31\n") && tail.ends_with("line 40"));
        assert!(output_truncated);
        assert_eq!(output_bytes, Some(full.len() as u64));
        assert_eq!(exit_code, Some(1));
    }

    #[test]
    fn a_command_keeps_at_most_one_kilobyte() {
        let full: String = (1..=8)
            .map(|i| format!("{i:03} {}\n", "ab ".repeat(98)))
            .collect();
        let MessagePart::Tool {
            output: Some(tail),
            output_truncated,
            ..
        } = fold_command(&full, Some(0))
        else {
            panic!("no tail");
        };
        assert!(tail.len() <= COMMAND_TAIL_MAX_BYTES, "{}", tail.len());
        assert!(tail.starts_with("006 ab"), "starts on a whole line");
        assert!(tail.ends_with("ab ab"));
        assert!(output_truncated);
        let line = "é".repeat(5000);
        let Some(cut) = command_output_tail("make", &line) else {
            panic!("no tail");
        };
        assert!(cut.truncated && cut.text.len() <= COMMAND_TAIL_MAX_BYTES);
        assert!(cut.text.chars().all(|c| c == 'é'));
    }

    #[test]
    fn a_short_command_output_rides_whole_and_unflagged() {
        let part = fold_command("\x1b[32mok\x1b[0m\n\n", Some(0));
        assert!(
            matches!(
                &part,
                MessagePart::Tool { output: Some(o), output_truncated: false, output_lines: None, exit_code: Some(0), output_bytes: Some(13), .. }
                    if o == "ok"
            ),
            "{part:?}"
        );
        assert!(matches!(
            fold_command("  \n", Some(3)),
            MessagePart::Tool {
                output: None,
                output_bytes: None,
                exit_code: Some(3),
                ..
            }
        ));
    }

    #[test]
    fn a_command_tail_is_redacted() {
        let out = "deploying\nexport GITHUB_TOKEN=ghp_0123456789abcdefghijABCDEFGHIJ\n\
                   Authorization: Bearer abc.def.ghi\n\
                   cloning https://user:pw@example.com/repo.git?token=zzz\ndone\n";
        let MessagePart::Tool {
            output: Some(tail), ..
        } = fold_command(out, Some(0))
        else {
            panic!("no tail");
        };
        for secret in ["ghp_0123", "abc.def.ghi", "user:pw", "token=zzz"] {
            assert!(!tail.contains(secret), "{secret} survived: {tail}");
        }
        assert!(tail.starts_with("deploying\n") && tail.ends_with("done"));
    }

    #[test]
    fn a_command_that_prints_secrets_keeps_none_of_its_output() {
        for command in [
            "env",
            "printenv",
            "cat .env.local",
            "/usr/bin/zsh -lc 'cat ~/.aws/credentials'",
            "gh auth token",
            "gcloud auth print-access-token",
        ] {
            let mut parts = Vec::new();
            for event in [
                AgentEvent::ToolCall {
                    id: "c".into(),
                    call: ToolCall::Exec {
                        command: command.into(),
                    },
                },
                AgentEvent::ToolResult {
                    image_payloads: Vec::new(),
                    preview_paths: Vec::new(),
                    id: "c".into(),
                    is_error: false,
                    output: Some("hunter2-but-unlabelled\n".into()),
                    diff: None,
                    exit_code: Some(0),
                },
            ] {
                fold_event_into_parts(&mut parts, &event);
            }
            let MessagePart::Tool {
                output: Some(output),
                exit_code,
                output_truncated,
                ..
            } = &parts[0]
            else {
                panic!("{command}: {parts:?}");
            };
            assert_eq!(
                output,
                zeron_proto::redact::SECRET_OUTPUT_WITHHELD,
                "{command}"
            );
            assert_eq!(*exit_code, Some(0));
            assert!(!output_truncated);
        }
    }

    #[test]
    fn a_command_tail_drops_keys_and_environment_values() {
        let out = "AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI\n\
                   export DB_PASS=letmein\n\
                   -----BEGIN OPENSSH PRIVATE KEY-----\n\
                   b3BlbnNzaC1rZXktdjEAAAAA\n\
                   -----END OPENSSH PRIVATE KEY-----\n\
                   posting to https://hooks.slack.com/services/T000/B000/XXXX\n\
                   test result: ok. 5 passed; 0 failed\n";
        let MessagePart::Tool {
            output: Some(tail), ..
        } = fold_command(out, Some(0))
        else {
            panic!("no tail");
        };
        for secret in [
            "wJalrXUtnFEMI",
            "letmein",
            "b3BlbnNzaC1rZXkt",
            "T000",
            "XXXX",
        ] {
            assert!(!tail.contains(secret), "{secret} survived: {tail}");
        }
        assert!(tail.contains("AWS_SECRET_ACCESS_KEY=[redacted]"), "{tail}");
        assert!(tail.contains("[private key redacted]"), "{tail}");
        assert!(
            tail.contains("https://hooks.slack.com/[redacted]"),
            "{tail}"
        );
        assert!(
            tail.ends_with("test result: ok. 5 passed; 0 failed"),
            "{tail}"
        );
    }

    #[test]
    fn a_non_command_keeps_no_output_or_exit_code() {
        let mut parts = Vec::new();
        for event in [
            AgentEvent::ToolCall {
                id: "r".into(),
                call: ToolCall::ReadFile {
                    path: "/w/.env".into(),
                },
            },
            AgentEvent::ToolResult {
                image_payloads: Vec::new(),
                preview_paths: Vec::new(),
                id: "r".into(),
                is_error: false,
                output: Some("API_KEY=hunter2".into()),
                diff: None,
                exit_code: Some(0),
            },
        ] {
            fold_event_into_parts(&mut parts, &event);
        }
        assert!(matches!(
            &parts[0],
            MessagePart::Tool {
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
    fn fold_strips_output_to_summary_and_diff_to_stats() {
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "t".into(),
                call: ToolCall::ReadFile {
                    path: "/w/test.log".into(),
                },
            },
        );
        let full = "running 42 tests\n".repeat(300);
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "t".into(),
                is_error: false,
                output: Some(full.clone()),
                diff: Some(ToolDiff {
                    path: "/w/a.rs".into(),
                    old_text: Some("a\n".into()),
                    new_text: "b\n".into(),
                    start_line: None,
                    truncated: false,
                    total_additions: None,
                    total_deletions: None,
                }),
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            },
        );
        match &parts[0] {
            MessagePart::Tool {
                output,
                output_bytes,
                diff,
                diff_stats,
                ..
            } => {
                assert_eq!(output.as_deref(), None);
                assert_eq!(*output_bytes, None);
                assert!(diff.is_none(), "inline diff text must not enter the doc");
                let stats = diff_stats.as_ref().unwrap();
                assert_eq!(stats.len(), 1);
                assert_eq!((stats[0].additions, stats[0].deletions), (1, 1));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn sidecar_refs_stamp_once_and_only_where_content_exists() {
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "t1".into(),
                call: ToolCall::WriteFile {
                    path: "/w/a".into(),
                    content: None,
                },
            },
        );
        apply_sidecar_refs("chat-9", &mut parts);
        assert!(matches!(
            &parts[0],
            MessagePart::Tool {
                output_ref: None,
                diff_ref: None,
                ..
            }
        ));
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "t1".into(),
                is_error: false,
                output: Some("hello".into()),
                diff: Some(ToolDiff {
                    path: "/w/a".into(),
                    old_text: None,
                    new_text: "x\n".into(),
                    start_line: None,
                    truncated: false,
                    total_additions: None,
                    total_deletions: None,
                }),
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            },
        );
        apply_sidecar_refs("chat-9", &mut parts);
        apply_sidecar_refs("chat-9", &mut parts);
        match &parts[0] {
            MessagePart::Tool {
                output_ref,
                diff_ref,
                ..
            } => {
                assert_eq!(output_ref.as_deref(), None);
                assert_eq!(diff_ref.as_deref(), Some("chat-9/t1.diff"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn subagent_events_refresh_the_spawn_chip_in_place() {
        use zeron_proto::DoneStatus;
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "toolu_sub".into(),
                call: ToolCall::Unknown {
                    name: "Agent".into(),
                    input: None,
                },
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Subagent {
                parent_tool_use_id: "toolu_sub".into(),
                event: Box::new(AgentEvent::TextDelta {
                    text: "scanning\nfound 3 issues".into(),
                }),
            },
        );
        match &parts[0] {
            MessagePart::Tool {
                subagent_status,
                subagent_tail,
                ..
            } => {
                assert_eq!(*subagent_status, Some(SubagentStatus::Running));
                assert_eq!(*subagent_tail, None);
            }
            other => panic!("{other:?}"),
        }
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Subagent {
                parent_tool_use_id: "toolu_sub".into(),
                event: Box::new(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: None,
                }),
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Subagent {
                parent_tool_use_id: "toolu_sub".into(),
                event: Box::new(AgentEvent::TextDelta {
                    text: "late flush".into(),
                }),
            },
        );
        match &parts[0] {
            MessagePart::Tool {
                subagent_status, ..
            } => assert_eq!(*subagent_status, Some(SubagentStatus::Done)),
            other => panic!("{other:?}"),
        }
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Subagent {
                parent_tool_use_id: "toolu_sub".into(),
                event: Box::new(AgentEvent::Steered {
                    assistant_message_id: None,
                    next_assistant_message_id: None,
                }),
            },
        );
        assert!(matches!(
            &parts[0],
            MessagePart::Tool {
                subagent_status: Some(SubagentStatus::Running),
                ..
            }
        ));
        assert_eq!(parts.len(), 1);
    }

    #[test]
    fn subagent_events_never_decorate_a_non_spawn_chip() {
        use zeron_proto::DoneStatus;
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "toolu_bash".into(),
                call: ToolCall::Exec {
                    command: "git clone …".into(),
                },
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Subagent {
                parent_tool_use_id: "toolu_bash".into(),
                event: Box::new(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: None,
                }),
            },
        );
        match &parts[0] {
            MessagePart::Tool {
                subagent_status, ..
            } => assert_eq!(*subagent_status, None),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn sidecar_payload_carries_full_texts() {
        assert_eq!(
            sidecar_payload(&AgentEvent::TextDelta { text: "x".into() }),
            None
        );
        assert_eq!(
            sidecar_payload(&AgentEvent::ToolResult {
                id: "t".into(),
                is_error: false,
                output: Some("   \n".into()),
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            }),
            None,
            "blank output uploads nothing"
        );
        let payload = sidecar_payload(&AgentEvent::ToolResult {
            id: "t".into(),
            is_error: true,
            output: Some("full output".into()),
            diff: None,
            preview_paths: Vec::new(),
            image_payloads: Vec::new(),
            exit_code: None,
        })
        .unwrap();
        assert_eq!(payload.part_id, "t");
        assert_eq!(payload.output.as_deref(), Some("full output"));
    }

    #[test]
    fn a_delegating_call_keeps_who_and_never_what() {
        let call = ToolCall::Mcp {
            server: "zeron".into(),
            tool: "create_chats".into(),
            input: Some(serde_json::json!({ "requests": [
                { "title": "Audit", "harness": "codex", "prompt": "the secret plan", "cwd": "/home/me" },
                { "prompt": "only words" },
            ] })),
        };
        let kept = sanitize_tool_call(&call);
        assert_eq!(sanitize_tool_call(&kept), kept, "idempotent");
        let json = serde_json::to_string(&kept).unwrap();
        assert!(json.contains("Audit") && json.contains("codex"), "{json}");
        assert!(!json.contains("secret") && !json.contains("only words") && !json.contains("/home/me"), "{json}");
        let sent = sanitize_tool_call(&ToolCall::Mcp {
            server: "zeron".into(),
            tool: "send_message".into(),
            input: Some(serde_json::json!({ "chat": "Audit", "text": "the secret plan" })),
        });
        let json = serde_json::to_string(&sent).unwrap();
        assert!(json.contains("Audit") && !json.contains("secret"), "{json}");

        let mut parts = Vec::new();
        fold_event_into_parts(&mut parts, &AgentEvent::ToolCall { id: "t".into(), call });
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "t".into(),
                is_error: false,
                output: Some(
                    serde_json::json!({ "results": [
                        { "index": 0, "isError": false, "result": { "chatId": "c1", "taskId": "x" } },
                        { "index": 1, "isError": true, "error": "no" },
                    ] })
                    .to_string(),
                ),
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            },
        );
        let MessagePart::Tool { chats, output, .. } = &parts[0] else { panic!("{parts:?}") };
        assert_eq!(chats, &["c1", ""]);
        assert!(output.is_none());
    }

    #[test]
    fn handed_chats_land_on_their_requests() {
        let call = |tool: &str, input| ToolCall::Mcp {
            server: "zeron".into(),
            tool: tool.into(),
            input: Some(input),
        };
        let mut parts = Vec::new();
        for (id, call) in [
            ("one", call("create_chat", serde_json::json!({ "title": "Lone", "prompt": "p" }))),
            ("two", call("create_chats", serde_json::json!({ "requests": [{ "title": "A" }, { "title": "B" }] }))),
            ("say", call("send_message", serde_json::json!({ "chat": "A", "text": "t" }))),
        ] {
            fold_event_into_parts(&mut parts, &AgentEvent::ToolCall { id: id.into(), call });
        }
        for (index, chat, title) in [(1, "cb", "B"), (0, "ca", "A"), (0, "cl", "Lone")] {
            fold_event_into_parts(
                &mut parts,
                &AgentEvent::Handed { index, chat_id: chat.into(), title: Some(title.into()), message: false },
            );
        }
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Handed { index: 0, chat_id: "ca".into(), title: None, message: true },
        );
        let chats: Vec<_> = parts
            .iter()
            .map(|p| match p {
                MessagePart::Tool { chats, .. } => chats.clone(),
                _ => panic!("{p:?}"),
            })
            .collect();
        assert_eq!(chats, [vec!["cl".to_owned()], vec!["ca".to_owned(), "cb".to_owned()], vec!["ca".to_owned()]]);
    }

    #[test]
    fn cli_calls_preserve_commands_and_outputs_while_normalizing_delegation_and_display_tools() {
        let cli_create = ToolCall::Exec {
            command: r#"zeron tool call create_chat '{"title":"Audit","harness":"codex","prompt":"confidential roadmap details"}'"#.into(),
        };
        let clean_cli = sanitize_tool_call(&cli_create);
        assert_eq!(sanitize_tool_call(&clean_cli), clean_cli, "idempotent");
        let serialized = serde_json::to_string(&clean_cli).unwrap();
        assert!(serialized.contains("Audit") && serialized.contains("codex"), "{serialized}");
        assert!(!serialized.contains("confidential"), "{serialized}");
        assert!(zeron_proto::delegation::delegating(&clean_cli).is_some());

        let cli_show = ToolCall::Exec {
            command: r#"zeron tool call show_visual '{"title":"Chart","script":"return ui.text{\"hi\"}"}'"#.into(),
        };
        assert_eq!(
            sanitize_tool_call(&cli_show),
            ToolCall::Mcp {
                server: "zeron".into(),
                tool: "show_visual".into(),
                input: None,
            }
        );

        let cli_mcp = ToolCall::Exec {
            command: r#"zeron mcp call linear list_issues '{"team":"ENG"}'"#.into(),
        };
        let clean_mcp = sanitize_tool_call(&cli_mcp);
        assert_eq!(clean_mcp, cli_mcp);
        assert!(!serde_json::to_string(&clean_mcp).unwrap().contains("[redacted]"));

        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "cli1".into(),
                call: cli_create,
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "cli1".into(),
                is_error: false,
                output: Some(r#"{"chatId":"child-99","secretBody":"private data"}"#.into()),
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: Some(0),
            },
        );
        let MessagePart::Tool {
            output,
            exit_code,
            chats,
            ..
        } = &parts[0]
        else {
            panic!("expected tool part");
        };
        assert!(output.is_none(), "delegation tool output tail stays suppressed");
        assert!(exit_code.is_none(), "delegation tool exit code stays suppressed");
        assert_eq!(chats, &["child-99"]);

        let bridge = ToolCall::Mcp {
            server: "zeron".into(),
            tool: "zeron_call".into(),
            input: Some(serde_json::json!({
                "kind": "zeron",
                "tool": "create_chat",
                "arguments": {
                    "title": "Fix PR",
                    "harness": "codex",
                    "prompt": "super secret private instructions"
                }
            })),
        };
        let first = sanitize_tool_call(&bridge);
        let second = sanitize_tool_call(&first);
        assert_eq!(first, second, "compact bridge sanitization must be idempotent");
        let json = serde_json::to_string(&first).unwrap();
        assert!(json.contains("create_chat") && json.contains("Fix PR"), "{json}");
        assert!(!json.contains("super secret"), "{json}");
        let mut bridge_parts = Vec::new();
        fold_event_into_parts(
            &mut bridge_parts,
            &AgentEvent::ToolCall {
                id: "b1".into(),
                call: first,
            },
        );
        fold_event_into_parts(
            &mut bridge_parts,
            &AgentEvent::Handed {
                index: 0,
                chat_id: "c-handed".into(),
                title: Some("Fix PR".into()),
                message: false,
            },
        );
        let MessagePart::Tool { chats, .. } = &bridge_parts[0] else {
            panic!("expected tool part");
        };
        assert_eq!(chats, &["c-handed"]);

        let compound = ToolCall::Exec {
            command: r#"echo hi && zeron mcp call linear list_issues '{"team":"ENG"}'"#.into(),
        };
        let clean_compound = sanitize_tool_call(&compound);
        assert_eq!(clean_compound, compound);

        // Wrapped delegation commands normalize to a delegation MCP call without leaking
        // the child prompt/message body or showing "[redacted]".
        let wrapped_delegate = ToolCall::Exec {
            command: r#"bash -c 'zeron tool call send_message "{\"chat\":\"c1\",\"message\":\"TOP_SECRET_BODY\"}"'"#
                .into(),
        };
        let clean_wrapped = sanitize_tool_call(&wrapped_delegate);
        let wrapped_json = serde_json::to_string(&clean_wrapped).unwrap();
        assert!(!wrapped_json.contains("TOP_SECRET_BODY"), "{wrapped_json}");
        assert!(!wrapped_json.contains("[redacted]"), "{wrapped_json}");
        assert!(wrapped_json.contains("send_message"), "{wrapped_json}");

        let mut live = Vec::new();
        fold_event_into_parts(
            &mut live,
            &AgentEvent::ToolCall {
                id: "cli2".into(),
                call: cli_mcp,
            },
        );
        fold_event_into_parts(
            &mut live,
            &AgentEvent::ToolResult {
                id: "cli2".into(),
                is_error: false,
                output: Some("ENG-101 Fix tool output\nAuthorization: Bearer sk-secret-123456\n".into()),
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: Some(0),
            },
        );
        let MessagePart::Tool {
            output,
            output_bytes,
            exit_code,
            ..
        } = &live[0]
        else {
            panic!("expected tool part");
        };
        let text = output.as_deref().expect("CLI tool keeps output tail");
        assert!(text.contains("ENG-101 Fix tool output"), "{text}");
        assert!(!text.contains("sk-secret-123456"), "real secrets in CLI output stay redacted: {text}");
        assert!(output_bytes.is_some());
        assert_eq!(*exit_code, Some(0));
    }
}
