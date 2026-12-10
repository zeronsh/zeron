use loro::{ExportMode, LoroDoc, LoroError, LoroList, LoroMap, LoroText, LoroValue, ToJson};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::commands::{SessionCommandEntry, SessionCommandStatus};
use crate::constants::{SESSION_SCHEMA_VERSION, TAIL_MESSAGE_COUNT};
use crate::parts::{MessagePart, MessageStatus, SubagentStatus};

/// The ended held actions a chat always keeps, however old.
pub const HELD_KEPT: usize = 50;
/// The most outside event ids a bot's chat keeps per trigger.
pub const SEEN_EVENTS_KEPT: usize = 1000;
/// The most message ids a bot's chat keeps of what its triggers recorded.
pub const TRIGGERED_KEPT: usize = 500;

pub const SENT_BY_KEPT: usize = 200;

#[derive(Debug, thiserror::Error)]
pub enum DocError {
    #[error("loro: {0}")]
    Loro(#[from] LoroError),
    #[error("schema: {0}")]
    Schema(String),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    User,
    Assistant,
    System,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMessageEntry {
    pub id: String,
    pub role: MessageRole,
    pub parts: Vec<MessagePart>,
    pub created_at: i64,
    pub device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<MessageStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DocPartJson {
    id: String,
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    call: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    questions: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resolved: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answers: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from_harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to_harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reports: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    injected: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diff: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diff_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diff_stats: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subagent_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subagent_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subagent_tail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview_paths: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_lines: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    review: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chats: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    privacy_suppressed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    execution_key: Option<String>,
}

fn to_doc_part(part: &MessagePart) -> Result<DocPartJson, DocError> {
    Ok(match part {
        MessagePart::Image {
            id,
            path,
            name,
            mime_type,
        } => DocPartJson {
            id: id.clone(),
            kind: "image".into(),
            path: Some(path.clone()),
            name: Some(name.clone()),
            mime_type: Some(mime_type.clone()),
            ..Default::default()
        },
        MessagePart::Visual { id, path, title } => DocPartJson {
            id: id.clone(),
            kind: "visual".into(),
            path: Some(path.clone()),
            name: Some(title.clone()),
            ..Default::default()
        },
        MessagePart::Text { id, text } => DocPartJson {
            id: id.clone(),
            kind: "text".into(),
            text: Some(text.clone()),
            ..Default::default()
        },
        MessagePart::Reasoning { id, text } => DocPartJson {
            id: id.clone(),
            kind: "reasoning".into(),
            reasoning: Some(text.clone()),
            ..Default::default()
        },
        MessagePart::Tool {
            id,
            call,
            is_error,
            resolved,
            output,
            diff,
            output_ref,
            output_bytes,
            diff_ref,
            diff_stats,
            subagent_ref,
            subagent_status,
            subagent_tail,
            preview_paths,
            exit_code,
            output_truncated,
            output_lines,
            review,
            chats,
            privacy_suppressed,
            execution_key,
        } => DocPartJson {
            id: id.clone(),
            kind: "tool".into(),
            call: Some(serde_json::to_value(call)?),
            is_error: if *resolved { Some(*is_error) } else { None },
            output: output.clone(),
            diff: diff.as_ref().map(serde_json::to_value).transpose()?,
            output_ref: output_ref.clone(),
            output_bytes: *output_bytes,
            diff_ref: diff_ref.clone(),
            diff_stats: diff_stats.as_ref().map(serde_json::to_value).transpose()?,
            subagent_ref: subagent_ref.clone(),
            subagent_status: subagent_status.map(|s| {
                match s {
                    SubagentStatus::Running => "running",
                    SubagentStatus::Done => "done",
                    SubagentStatus::Failed => "failed",
                }
                .to_owned()
            }),
            subagent_tail: subagent_tail.clone(),
            preview_paths: (!preview_paths.is_empty()).then(|| preview_paths.clone()),
            exit_code: *exit_code,
            output_truncated: output_truncated.then_some(true),
            output_lines: *output_lines,
            review: review.as_ref().map(serde_json::to_value).transpose()?,
            chats: (!chats.is_empty()).then(|| chats.clone()),
            privacy_suppressed: privacy_suppressed.then_some(true),
            execution_key: execution_key.clone(),
            ..Default::default()
        },
        MessagePart::Input {
            id: _,
            request_id,
            questions,
            resolved,
            answers,
        } => DocPartJson {
            id: request_id.clone(),
            kind: "input".into(),
            questions: Some(serde_json::to_value(questions)?),
            resolved: Some(*resolved),
            answers: answers.as_ref().map(serde_json::to_value).transpose()?,
            ..Default::default()
        },
        MessagePart::Error { id, message } => DocPartJson {
            id: id.clone(),
            kind: "error".into(),
            message: Some(message.clone()),
            ..Default::default()
        },
        MessagePart::Fork {
            id,
            source_chat_id,
            source_title,
        } => DocPartJson {
            id: id.clone(),
            kind: "fork".into(),
            source_chat_id: Some(source_chat_id.clone()),
            source_title: Some(source_title.clone()),
            ..Default::default()
        },
        MessagePart::Switch {
            id,
            from,
            to,
            from_harness,
            to_harness,
        } => DocPartJson {
            id: id.clone(),
            kind: "switch".into(),
            from_provider: Some(from.clone()),
            to_provider: Some(to.clone()),
            from_harness: from_harness.clone(),
            to_harness: to_harness.clone(),
            ..Default::default()
        },
        MessagePart::CrewReports { id, reports } => DocPartJson {
            id: id.clone(),
            kind: "crewReports".into(),
            reports: Some(serde_json::to_value(reports)?),
            ..Default::default()
        },
        MessagePart::Injected { id, injected } => DocPartJson {
            id: id.clone(),
            kind: "injected".into(),
            injected: Some(serde_json::to_value(injected)?),
            ..Default::default()
        },
    })
}

fn from_doc_part(p: DocPartJson) -> MessagePart {
    match p.kind.as_str() {
        "image" => image_part(p.id, p.path, p.name, p.mime_type),
        "visual" => match p.path.filter(|path| !path.is_empty()) {
            Some(path) => MessagePart::Visual {
                id: p.id,
                path,
                title: p.name.unwrap_or_default(),
            },
            None => MessagePart::Error {
                id: p.id,
                message: "Visual unavailable".into(),
            },
        },
        "tool" => match p.call.and_then(|c| serde_json::from_value(c).ok()) {
            Some(call) => MessagePart::Tool {
                id: p.id,
                call,
                is_error: p.is_error.unwrap_or(false),
                resolved: p.is_error.is_some(),
                output: p.output,
                diff: p.diff.and_then(|d| serde_json::from_value(d).ok()),
                output_ref: p.output_ref,
                output_bytes: p.output_bytes,
                diff_ref: p.diff_ref,
                diff_stats: p.diff_stats.and_then(|s| serde_json::from_value(s).ok()),
                subagent_ref: p.subagent_ref,
                subagent_status: p.subagent_status.as_deref().and_then(|s| match s {
                    "running" => Some(SubagentStatus::Running),
                    "done" => Some(SubagentStatus::Done),
                    "failed" => Some(SubagentStatus::Failed),
                    _ => None,
                }),
                subagent_tail: p.subagent_tail,
                preview_paths: p.preview_paths.unwrap_or_default(),
                exit_code: p.exit_code,
                output_truncated: p.output_truncated.unwrap_or(false),
                output_lines: p.output_lines,
                review: p
                    .review
                    .and_then(|value| serde_json::from_value(value).ok()),
                chats: p.chats.unwrap_or_default(),
                privacy_suppressed: p.privacy_suppressed.unwrap_or(false),
                execution_key: p.execution_key,
            },
            None => MessagePart::Text {
                id: p.id,
                text: String::new(),
            },
        },
        "input" => MessagePart::Input {
            id: p.id.clone(),
            request_id: p.id,
            questions: p
                .questions
                .and_then(|q| serde_json::from_value(q).ok())
                .unwrap_or_default(),
            resolved: p.resolved.unwrap_or(false),
            answers: p.answers.and_then(|a| serde_json::from_value(a).ok()),
        },
        "error" => MessagePart::Error {
            id: p.id,
            message: p.message.unwrap_or_default(),
        },
        "reasoning" => MessagePart::Reasoning {
            id: p.id,
            text: p.reasoning.unwrap_or_default(),
        },
        "fork" => MessagePart::Fork {
            id: p.id,
            source_chat_id: p.source_chat_id.unwrap_or_default(),
            source_title: p.source_title.unwrap_or_default(),
        },
        "switch" => MessagePart::Switch {
            id: p.id,
            from: p.from_provider.unwrap_or_default(),
            to: p.to_provider.unwrap_or_default(),
            from_harness: p.from_harness,
            to_harness: p.to_harness,
        },
        // A report a newer peer wrote that this build can't read costs that
        // report, not the card.
        "crewReports" => MessagePart::CrewReports {
            id: p.id,
            reports: match p.reports {
                Some(serde_json::Value::Array(items)) => items
                    .into_iter()
                    .filter_map(|r| serde_json::from_value(r).ok())
                    .collect(),
                _ => Vec::new(),
            },
        },
        // (One a newer peer wrote that this build can't read: its kind
        // unknown, the entry shows its text.)
        "injected" => match p.injected.and_then(|v| serde_json::from_value(v).ok()) {
            Some(injected) => MessagePart::Injected { id: p.id, injected },
            None => MessagePart::Text {
                id: p.id,
                text: String::new(),
            },
        },
        _ => MessagePart::Text {
            id: p.id,
            text: p.text.unwrap_or_default(),
        },
    }
}

fn image_part(
    id: String,
    path: Option<String>,
    name: Option<String>,
    mime_type: Option<String>,
) -> MessagePart {
    match (path, name, mime_type) {
        (Some(path), Some(name), Some(mime_type))
            if !path.is_empty()
                && !name.is_empty()
                && matches!(
                    mime_type.as_str(),
                    "image/png" | "image/jpeg" | "image/webp" | "image/gif"
                ) =>
        {
            MessagePart::Image {
                id,
                path,
                name,
                mime_type,
            }
        }
        _ => MessagePart::Error {
            id,
            message: "Generated image unavailable".into(),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSessionMark {
    pub session_id: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
}

pub struct ListCache<T> {
    items: std::collections::HashMap<loro::ContainerID, (Option<T>, usize)>,
    bytes: usize,
    read_at: Option<loro::Frontiers>,
    pub reads: usize,
}

impl<T> Default for ListCache<T> {
    fn default() -> Self {
        Self { items: Default::default(), bytes: 0, read_at: None, reads: 0 }
    }
}

impl<T> ListCache<T> {
    fn clear(&mut self) {
        self.items.clear();
        self.bytes = 0;
        self.read_at = None;
    }
}

fn json_bytes(value: &serde_json::Value) -> usize {
    use serde_json::Value;
    match value {
        Value::String(s) => 24 + s.len(),
        Value::Array(items) => 24 + items.iter().map(json_bytes).sum::<usize>(),
        Value::Object(fields) => 48 + fields.iter().map(|(k, v)| 24 + k.len() + json_bytes(v)).sum::<usize>(),
        _ => 16,
    }
}

pub type EntryCache = ListCache<std::sync::Arc<SessionMessageEntry>>;

#[derive(Default, Debug)]
pub struct EntryChanges {
    pub ids: std::collections::HashSet<loro::ContainerID>,
    pub all: bool,
    pub at: Option<loro::Frontiers>,
}

impl EntryChanges {
    pub fn all() -> Self {
        Self { ids: Default::default(), all: true, at: None }
    }

    pub fn observe(&mut self, event: &loro::event::DiffEvent<'_>) {
        self.observe_list(event, "messages");
    }

    pub fn observe_list(&mut self, event: &loro::event::DiffEvent<'_>, root: &str) {
        if self.all {
            return;
        }
        for change in &event.events {
            let path = change.path;
            if !matches!(path.first(), Some((_, loro::Index::Key(key))) if key.as_str() == root)
            {
                continue;
            }
            if let Some((entry, _)) = path.get(1) {
                self.ids.insert(entry.clone());
            }
        }
    }
}

#[derive(Default)]
struct ChangeLock {
    owner: std::sync::Mutex<(Option<std::thread::ThreadId>, usize)>,
    free: std::sync::Condvar,
}

struct ChangeGuard<'a>(&'a ChangeLock);

thread_local! {
    static IMPORTING: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

struct Importing(usize);

impl Importing {
    fn start(doc: &SessionDoc) -> Self {
        let at = doc as *const SessionDoc as usize;
        IMPORTING.with_borrow_mut(|docs| docs.push(at));
        Importing(at)
    }

    fn here(doc: &SessionDoc) -> bool {
        let at = doc as *const SessionDoc as usize;
        IMPORTING.with_borrow(|docs| docs.contains(&at))
    }
}

impl Drop for Importing {
    fn drop(&mut self) {
        IMPORTING.with_borrow_mut(|docs| {
            if let Some(i) = docs.iter().rposition(|at| *at == self.0) {
                docs.remove(i);
            }
        });
    }
}

impl ChangeLock {
    fn lock(&self) -> ChangeGuard<'_> {
        let me = std::thread::current().id();
        let mut owner = self.owner.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match owner.0 {
                Some(holder) if holder == me => break,
                None => {
                    owner.0 = Some(me);
                    break;
                }
                Some(_) => owner = self.free.wait(owner).unwrap_or_else(|e| e.into_inner()),
            }
        }
        owner.1 += 1;
        ChangeGuard(self)
    }
}

impl Drop for ChangeGuard<'_> {
    fn drop(&mut self) {
        let mut owner = self.0.owner.lock().unwrap_or_else(|e| e.into_inner());
        owner.1 -= 1;
        if owner.1 == 0 {
            owner.0 = None;
            self.0.free.notify_one();
        }
    }
}

pub struct SessionDoc {
    doc: LoroDoc,
    pub(crate) queue_rows: std::sync::Mutex<()>,
    entry_cache: std::sync::Mutex<EntryCache>,
    entry_changes: std::sync::Arc<std::sync::Mutex<EntryChanges>>,
    command_cache: std::sync::Mutex<ListCache<SessionCommandEntry>>,
    command_changes: std::sync::Arc<std::sync::Mutex<EntryChanges>>,
    keep_entries: std::sync::atomic::AtomicBool,
    entry_bytes: std::sync::atomic::AtomicUsize,
    command_bytes: std::sync::atomic::AtomicUsize,
    change: ChangeLock,
    _entry_events: loro::Subscription,
}

impl SessionDoc {
    pub fn from_doc(doc: LoroDoc) -> Self {
        let entry_changes = std::sync::Arc::new(std::sync::Mutex::new(EntryChanges::all()));
        let command_changes = std::sync::Arc::new(std::sync::Mutex::new(EntryChanges::all()));
        let (entries, commands) = (entry_changes.clone(), command_changes.clone());
        let events_doc = doc.clone();
        let _entry_events = doc.subscribe_root(std::sync::Arc::new(move |event| {
            let at = events_doc.state_frontiers();
            let mut seen = entries.lock().unwrap_or_else(|e| e.into_inner());
            seen.observe_list(&event, "messages");
            seen.at = Some(at.clone());
            drop(seen);
            let mut seen = commands.lock().unwrap_or_else(|e| e.into_inner());
            seen.observe_list(&event, "commands");
            seen.at = Some(at);
        }));
        Self {
            doc,
            queue_rows: std::sync::Mutex::new(()),
            entry_cache: Default::default(),
            entry_changes,
            command_cache: Default::default(),
            command_changes,
            keep_entries: std::sync::atomic::AtomicBool::new(true),
            entry_bytes: Default::default(),
            command_bytes: Default::default(),
            change: ChangeLock::default(),
            _entry_events,
        }
    }

    pub fn init(chat_id: &str) -> Result<Self, DocError> {
        let doc = LoroDoc::new();
        let meta = doc.get_map("meta");
        meta.insert("chatId", chat_id)?;
        meta.insert("schemaVersion", SESSION_SCHEMA_VERSION as i64)?;
        doc.commit();
        Ok(Self::from_doc(doc))
    }

    pub fn doc(&self) -> &LoroDoc {
        &self.doc
    }

    pub fn commit(&self) {
        let _change = self.change.lock();
        LoroDoc::commit(&self.doc);
    }

    pub fn import(&self, bytes: &[u8]) -> Result<loro::ImportStatus, LoroError> {
        let _change = self.change.lock();
        let _importing = Importing::start(self);
        self.doc.import(bytes)
    }

    pub fn import_with(&self, bytes: &[u8], origin: &str) -> Result<loro::ImportStatus, LoroError> {
        let _change = self.change.lock();
        let _importing = Importing::start(self);
        self.doc.import_with(bytes, origin)
    }

    fn pending_changes(&self) -> usize {
        if Importing::here(self) { 0 } else { self.doc.get_pending_txn_len() }
    }

    pub fn context_usage(&self) -> Option<zeron_proto::ContextUsage> {
        let loro::ValueOrContainer::Value(LoroValue::String(value)) =
            self.doc.get_map("meta").get("contextUsage")?
        else {
            return None;
        };
        serde_json::from_str(&value).ok()
    }

    pub fn update_context_usage(
        &self,
        tokens: Option<u64>,
        window: Option<u64>,
    ) -> Result<(), DocError> {
        let previous = self.context_usage().unwrap_or_default();
        let next = zeron_proto::ContextUsage {
            tokens: tokens.or(previous.tokens),
            window: window.filter(|n| *n > 0).or(previous.window),
        };
        if next != previous {
            self.doc
                .get_map("meta")
                .insert("contextUsage", serde_json::to_string(&next)?)?;
            self.commit();
        }
        Ok(())
    }

    pub fn clear_context_usage(&self) -> Result<(), DocError> {
        self.doc.get_map("meta").delete("contextUsage")?;
        self.commit();
        Ok(())
    }

    pub fn fork_history_session(&self) -> Option<String> {
        match self.doc.get_map("meta").get("forkHistorySession") {
            Some(loro::ValueOrContainer::Value(LoroValue::String(s))) => Some(s.to_string()),
            _ => None,
        }
    }

    pub fn set_fork_history_session(&self, session_id: &str) -> Result<(), DocError> {
        if self.fork_history_session().as_deref() != Some(session_id) {
            self.doc
                .get_map("meta")
                .insert("forkHistorySession", session_id)?;
            self.commit();
        }
        Ok(())
    }

    pub fn provider_switched(&self) -> bool {
        matches!(
            self.doc.get_map("meta").get("providerSwitched"),
            Some(loro::ValueOrContainer::Value(LoroValue::Bool(true)))
        )
    }

    pub fn sent_by(&self) -> BTreeMap<String, serde_json::Value> {
        let Some(loro::ValueOrContainer::Value(LoroValue::String(value))) = self.doc.get_map("meta").get("sentBy")
        else {
            return BTreeMap::new();
        };
        serde_json::from_str(&value).unwrap_or_default()
    }

    pub fn mark_sent_by(&self, id: &str, by: serde_json::Value) -> Result<(), DocError> {
        let mut all = self.sent_by();
        all.insert(id.to_owned(), by);
        while all.len() > SENT_BY_KEPT {
            let oldest = all
                .iter()
                .min_by_key(|(_, v)| v.get("at").and_then(serde_json::Value::as_i64).unwrap_or(0))
                .map(|(k, _)| k.clone());
            match oldest {
                Some(k) => all.remove(&k),
                None => break,
            };
        }
        self.doc
            .get_map("meta")
            .insert("sentBy", serde_json::to_string(&all)?.as_str())?;
        self.commit();
        Ok(())
    }

    /// The messages (by id) a trigger of this bot's chat was recorded for
    /// (`triggered`, the latest [`TRIGGERED_KEPT`]): each is recorded once.
    pub fn triggered(&self) -> std::collections::BTreeSet<String> {
        match self.doc.get_map("meta").get("triggered") {
            Some(loro::ValueOrContainer::Value(LoroValue::String(s))) => {
                serde_json::from_str::<Vec<String>>(&s).unwrap_or_default().into_iter().collect()
            }
            _ => Default::default(),
        }
    }

    pub fn note_triggered(&self, ids: &[String]) -> Result<(), DocError> {
        let mut kept: Vec<String> = match self.doc.get_map("meta").get("triggered") {
            Some(loro::ValueOrContainer::Value(LoroValue::String(s))) => serde_json::from_str(&s).unwrap_or_default(),
            _ => Vec::new(),
        };
        kept.extend(ids.iter().cloned());
        let drop = kept.len().saturating_sub(TRIGGERED_KEPT);
        kept.drain(..drop);
        self.doc.get_map("meta").insert("triggered", serde_json::to_string(&kept)?.as_str())?;
        self.commit();
        Ok(())
    }

    /// The outside events (by their own ids) trigger `trigger` of this bot's
    /// chat has seen (`seenEvents`, the latest [`SEEN_EVENTS_KEPT`]).
    pub fn seen_events(&self, trigger: &str) -> Vec<String> {
        match self.doc.get_map("seenEvents").get(trigger) {
            Some(loro::ValueOrContainer::Value(LoroValue::String(s))) => serde_json::from_str(&s).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    pub fn note_seen_events(&self, trigger: &str, ids: &[String]) -> Result<(), DocError> {
        let mut kept = self.seen_events(trigger);
        kept.extend(ids.iter().cloned());
        let drop = kept.len().saturating_sub(SEEN_EVENTS_KEPT);
        kept.drain(..drop);
        self.doc.get_map("seenEvents").insert(trigger, serde_json::to_string(&kept)?.as_str())?;
        self.commit();
        Ok(())
    }

    /// The dedupe keys trigger `trigger`'s rule let through in this bot's
    /// chat (`seenKeys`, the latest [`SEEN_EVENTS_KEPT`]): an event whose
    /// key is among them doesn't fire it again, whichever poll sees it.
    pub fn seen_keys(&self, trigger: &str) -> Vec<String> {
        match self.doc.get_map("seenKeys").get(trigger) {
            Some(loro::ValueOrContainer::Value(LoroValue::String(s))) => {
                serde_json::from_str(&s).unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    pub fn note_seen_keys(&self, trigger: &str, keys: &[String]) -> Result<(), DocError> {
        let mut kept = self.seen_keys(trigger);
        kept.retain(|k| !keys.contains(k));
        kept.extend(keys.iter().cloned());
        let drop = kept.len().saturating_sub(SEEN_EVENTS_KEPT);
        kept.drain(..drop);
        self.doc
            .get_map("seenKeys")
            .insert(trigger, serde_json::to_string(&kept)?.as_str())?;
        self.commit();
        Ok(())
    }

    /// When this bot's chat last sent bot `to` a message (`pairSent`, ms):
    /// the hour's count between the two, kept across restarts.
    pub fn pair_sends(&self, to: &str) -> Vec<i64> {
        match self.doc.get_map("pairSent").get(to) {
            Some(loro::ValueOrContainer::Value(LoroValue::String(s))) => {
                serde_json::from_str(&s).unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    pub fn set_pair_sends(&self, to: &str, at: &[i64]) -> Result<(), DocError> {
        self.doc
            .get_map("pairSent")
            .insert(to, serde_json::to_string(at)?.as_str())?;
        self.commit();
        Ok(())
    }

    /// The held actions of this chat's runs (`held`, by id): calls kept for
    /// the person's approval.
    pub fn held_actions(&self) -> Vec<zeron_proto::orchestration::HeldAction> {
        let map = self.doc.get_map("held");
        map.keys()
            .filter_map(|id| match map.get(&id) {
                Some(loro::ValueOrContainer::Value(LoroValue::String(s))) => serde_json::from_str(&s).ok(),
                _ => None,
            })
            .collect()
    }

    pub fn held_action(&self, id: &str) -> Option<zeron_proto::orchestration::HeldAction> {
        match self.doc.get_map("held").get(id) {
            Some(loro::ValueOrContainer::Value(LoroValue::String(s))) => serde_json::from_str(&s).ok(),
            _ => None,
        }
    }

    /// Forget the held actions that ended (done, failed, expired, refused)
    /// more than `days` before `now`, past the newest [`HELD_KEPT`] ended.
    pub fn prune_held(&self, now: chrono::DateTime<chrono::Utc>, days: i64) -> Result<(), DocError> {
        use zeron_proto::orchestration::ActionState;
        let mut ended: Vec<_> = self
            .held_actions()
            .into_iter()
            .filter(|a| !matches!(a.state, ActionState::Held | ActionState::Running))
            .collect();
        ended.sort_by(|a, b| b.held_at.cmp(&a.held_at));
        let before = now - chrono::Duration::days(days);
        let gone: Vec<String> = ended.into_iter().skip(HELD_KEPT).filter(|a| a.held_at < before).map(|a| a.id).collect();
        if gone.is_empty() {
            return Ok(());
        }
        let map = self.doc.get_map("held");
        for id in gone {
            map.delete(&id)?;
        }
        self.commit();
        Ok(())
    }

    pub fn put_held_action(&self, action: &zeron_proto::orchestration::HeldAction) -> Result<(), DocError> {
        self.doc.get_map("held").insert(&action.id, serde_json::to_string(action)?.as_str())?;
        self.commit();
        Ok(())
    }

    pub fn mark_provider_switched(&self) -> Result<(), DocError> {
        if !self.provider_switched() {
            self.doc.get_map("meta").insert("providerSwitched", true)?;
            self.commit();
        }
        Ok(())
    }

    pub fn provider_sessions(&self) -> BTreeMap<String, ProviderSessionMark> {
        let Some(loro::ValueOrContainer::Value(LoroValue::String(value))) =
            self.doc.get_map("meta").get("providerSessions")
        else {
            return BTreeMap::new();
        };
        serde_json::from_str(&value).unwrap_or_default()
    }

    pub fn provider_session(&self, harness: &str) -> Option<ProviderSessionMark> {
        self.provider_sessions().remove(harness)
    }

    pub fn set_provider_session(
        &self,
        harness: &str,
        mark: &ProviderSessionMark,
    ) -> Result<(), DocError> {
        let mut marks = self.provider_sessions();
        if marks.get(harness) == Some(mark) {
            return Ok(());
        }
        marks.insert(harness.to_owned(), mark.clone());
        self.doc
            .get_map("meta")
            .insert("providerSessions", serde_json::to_string(&marks)?)?;
        self.commit();
        Ok(())
    }

    pub fn chat_id(&self) -> Option<String> {
        match self.doc.get_map("meta").get("chatId") {
            Some(loro::ValueOrContainer::Value(LoroValue::String(s))) => Some(s.to_string()),
            _ => None,
        }
    }

    pub fn push_message(&self, entry: &SessionMessageEntry) -> Result<(), DocError> {
        let messages = self.doc.get_list("messages");
        let map = messages.push_container(LoroMap::new())?;
        write_entry_scalar_fields(&map, entry)?;
        let parts = map.insert_container("parts", LoroList::new())?;
        for part in &entry.parts {
            push_part(&parts, part)?;
        }
        self.commit();
        Ok(())
    }

    pub fn insert_message_before_last(&self, from_end: usize, entry: &SessionMessageEntry) -> Result<(), DocError> {
        let messages = self.doc.get_list("messages");
        let at = messages.len().saturating_sub(from_end);
        let map = messages.insert_container(at, LoroMap::new())?;
        write_entry_scalar_fields(&map, entry)?;
        let parts = map.insert_container("parts", LoroList::new())?;
        for part in &entry.parts {
            push_part(&parts, part)?;
        }
        self.commit();
        Ok(())
    }

    pub fn read_entries(&self) -> Result<Vec<SessionMessageEntry>, DocError> {
        Ok(self.read_entries_shared()?.iter().map(|e| (**e).clone()).collect())
    }

    pub fn read_entries_shared(
        &self,
    ) -> Result<Vec<std::sync::Arc<SessionMessageEntry>>, DocError> {
        let mut cache = self.entry_cache.lock().unwrap_or_else(|e| e.into_inner());
        let keep = self.keep_entries.load(std::sync::atomic::Ordering::Acquire);
        let read = self.read_list_cached("messages", &mut cache, &self.entry_changes, keep, |value| {
            self.parse_entry(value).map(std::sync::Arc::new)
        });
        self.entry_bytes.store(cache.bytes, std::sync::atomic::Ordering::Relaxed);
        Ok(read)
    }

    pub fn set_keep_read_cache(&self, keep: bool) {
        self.keep_entries.store(keep, std::sync::atomic::Ordering::Release);
        if !keep {
            self.forget_cached_entries();
        }
    }

    pub fn forget_cached_entries(&self) {
        let mut cache = self.entry_cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.clear();
        self.entry_bytes.store(0, std::sync::atomic::Ordering::Relaxed);
        self.entry_changes.lock().unwrap_or_else(|e| e.into_inner()).all = true;
    }

    pub fn cached_bytes(&self) -> usize {
        self.entry_bytes.load(std::sync::atomic::Ordering::Relaxed)
            + self.command_bytes.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn entries_read(&self) -> usize {
        self.entry_cache.lock().unwrap_or_else(|e| e.into_inner()).reads
    }

    pub fn drop_read_cache(&self) {
        self.forget_cached_entries();
    }

    pub fn entries_cached(&self) -> usize {
        self.entry_cache.lock().unwrap_or_else(|e| e.into_inner()).items.len()
    }

    pub fn read_entries_whole(&self) -> Result<Vec<SessionMessageEntry>, DocError> {
        let messages = self
            .doc
            .get_list("messages")
            .get_deep_value()
            .to_json_value();
        let raw: Vec<serde_json::Value> = serde_json::from_value(messages)?;
        Ok(raw
            .into_iter()
            .filter_map(|v| match entry_from_json(v) {
                Ok(entry) => Some(entry),
                Err(err) => {
                    tracing::warn!(
                        chat = %self.chat_id().unwrap_or_default(),
                        error = %err,
                        "skipping unsalvageable transcript entry"
                    );
                    None
                }
            })
            .collect())
    }

    pub fn read_entries_cached(
        &self,
        cache: &mut EntryCache,
        changed: EntryChanges,
    ) -> Vec<std::sync::Arc<SessionMessageEntry>> {
        let changed = std::sync::Mutex::new(changed);
        self.read_list_cached("messages", cache, &changed, true, |value| {
            self.parse_entry(value).map(std::sync::Arc::new)
        })
    }

    fn read_list_cached<T: Clone>(
        &self,
        root: &str,
        cache: &mut ListCache<T>,
        changes: &std::sync::Mutex<EntryChanges>,
        keep: bool,
        parse: impl Fn(serde_json::Value) -> Option<T>,
    ) -> Vec<T> {
        for _ in 0..3 {
            let (now, changed) = {
                let _change = self.change.lock();
                (
                    self.doc.state_frontiers(),
                    std::mem::take(&mut *changes.lock().unwrap_or_else(|e| e.into_inner())),
                )
            };
            let trusted = keep
                && !changed.all
                && self.pending_changes() == 0
                && (cache.read_at.as_ref() == Some(&now) || changed.at.as_ref() == Some(&now));
            if trusted {
                for id in &changed.ids {
                    if let Some((_, bytes)) = cache.items.remove(id) {
                        cache.bytes -= bytes;
                    }
                }
            } else {
                cache.clear();
            }
            let out = self.read_items(root, cache, &parse, keep);
            if self.pending_changes() == 0 && self.doc.state_frontiers() == now {
                cache.read_at = keep.then_some(now);
                return out;
            }
            cache.clear();
            changes.lock().unwrap_or_else(|e| e.into_inner()).all = true;
        }
        cache.clear();
        changes.lock().unwrap_or_else(|e| e.into_inner()).all = true;
        let LoroValue::List(items) = self.doc.get_list(root).get_deep_value() else {
            return Vec::new();
        };
        items.iter().filter_map(|item| parse(item.to_json_value())).collect()
    }

    fn read_items<T: Clone>(
        &self,
        root: &str,
        cache: &mut ListCache<T>,
        parse: &impl Fn(serde_json::Value) -> Option<T>,
        keep: bool,
    ) -> Vec<T> {
        let LoroValue::List(items) = self.doc.get_list(root).get_value() else {
            return Vec::new();
        };
        let mut kept = std::collections::HashMap::with_capacity(if keep { items.len() } else { 0 });
        let mut bytes = 0;
        let mut out = Vec::with_capacity(items.len());
        for item in items.iter() {
            let parsed = match item {
                LoroValue::Container(id) => {
                    let (parsed, size) = match cache.items.remove(id) {
                        Some(held) => held,
                        None => {
                            cache.reads += 1;
                            match self.doc.get_container(id.clone()) {
                                Some(loro::Container::Map(map)) => {
                                    let value = map.get_deep_value().to_json_value();
                                    let size = json_bytes(&value);
                                    (parse(value), size)
                                }
                                _ => (None, 0),
                            }
                        }
                    };
                    let copy = parsed.clone();
                    if keep {
                        bytes += size;
                        kept.insert(id.clone(), (parsed, size));
                    }
                    copy
                }
                other => parse(other.to_json_value()),
            };
            out.extend(parsed);
        }
        cache.items = kept;
        cache.bytes = bytes;
        out
    }

    fn parse_entry(&self, value: serde_json::Value) -> Option<SessionMessageEntry> {
        match entry_from_json(value) {
            Ok(entry) => Some(entry),
            Err(err) => {
                tracing::warn!(
                    chat = %self.chat_id().unwrap_or_default(),
                    error = %err,
                    "skipping unsalvageable transcript entry"
                );
                None
            }
        }
    }

    pub fn read_opening_tail(
        &self,
        max_parts: usize,
    ) -> Result<Vec<SessionMessageEntry>, DocError> {
        use loro::{Container, ValueOrContainer};
        let messages = self.doc.get_list("messages");
        let mut remaining = max_parts;
        let mut entries = Vec::new();
        for index in (0..messages.len()).rev() {
            if remaining == 0 {
                break;
            }
            let Some(ValueOrContainer::Container(Container::Map(map))) = messages.get(index) else {
                continue;
            };
            let mut value = map.get_value().to_json_value();
            let mut tail = Vec::new();
            if let Some(ValueOrContainer::Container(Container::List(parts))) = map.get("parts") {
                let count = remaining.min(parts.len());
                for part_index in parts.len().saturating_sub(count)..parts.len() {
                    if let Some(part) = parts.get(part_index) {
                        tail.push(part.get_deep_value().to_json_value());
                    }
                }
                remaining -= count.max(1).min(remaining);
            } else {
                remaining -= 1;
            }
            value["parts"] = serde_json::Value::Array(tail);
            if let Ok(entry) = entry_from_json(value) {
                entries.push(entry);
            }
        }
        entries.reverse();
        if let Some(first) = entries.first_mut()
            && let Some(root) = first.continuation_of.take()
        {
            first.id = root;
        }
        Ok(join_continuation_entries(entries))
    }

    pub fn read_newest_entries(
        &self,
        max_entries: usize,
        max_parts: usize,
    ) -> Result<Vec<SessionMessageEntry>, DocError> {
        use loro::{Container, ValueOrContainer};
        let messages = self.doc.get_list("messages");
        let reach = max_entries.saturating_mul(4).max(max_entries + 16);
        let mut parts_read = 0usize;
        let mut entries = Vec::new();
        let mut roots = std::collections::HashSet::new();
        let mut missing = std::collections::HashSet::new();
        for (scanned, index) in (0..messages.len()).rev().enumerate() {
            if scanned >= reach || (entries.len() >= max_entries && missing.is_empty()) {
                break;
            }
            let value = match messages.get(index) {
                Some(ValueOrContainer::Container(Container::Map(map))) => {
                    let parts = match map.get("parts") {
                        Some(ValueOrContainer::Container(Container::List(parts))) => parts.len(),
                        _ => 0,
                    };
                    if parts_read + parts > max_parts {
                        break;
                    }
                    parts_read += parts;
                    map.get_deep_value().to_json_value()
                }
                Some(ValueOrContainer::Value(value)) => value.to_json_value(),
                _ => continue,
            };
            let Some(entry) = self.parse_entry(value) else { continue };
            match &entry.continuation_of {
                Some(root) if !roots.contains(root) => {
                    missing.insert(root.clone());
                }
                Some(_) => {}
                None => {
                    missing.remove(&entry.id);
                    roots.insert(entry.id.clone());
                }
            }
            entries.push(entry);
        }
        entries.reverse();
        entries.retain(|e| e.continuation_of.as_ref().is_none_or(|root| roots.contains(root)));
        Ok(join_continuation_entries(entries))
    }

    pub fn read_commands(&self) -> Result<Vec<SessionCommandEntry>, DocError> {
        let mut cache = self.command_cache.lock().unwrap_or_else(|e| e.into_inner());
        let read = self.read_list_cached("commands", &mut cache, &self.command_changes, true, |value| {
            match serde_json::from_value(value) {
                Ok(entry) => Some(entry),
                Err(err) => {
                    tracing::warn!(error = %err, "skipping malformed command entry");
                    None
                }
            }
        });
        self.command_bytes.store(cache.bytes, std::sync::atomic::Ordering::Relaxed);
        Ok(read)
    }

    pub fn read_commands_whole(&self) -> Result<Vec<SessionCommandEntry>, DocError> {
        let commands = self
            .doc
            .get_list("commands")
            .get_deep_value()
            .to_json_value();
        let raw: Vec<serde_json::Value> = serde_json::from_value(commands)?;
        Ok(raw
            .into_iter()
            .filter_map(|v| match serde_json::from_value(v) {
                Ok(entry) => Some(entry),
                Err(err) => {
                    tracing::warn!(error = %err, "skipping malformed command entry");
                    None
                }
            })
            .collect())
    }

    pub fn queue_command(&self, entry: &SessionCommandEntry) -> Result<(), DocError> {
        let commands = self.doc.get_list("commands");
        let map = commands.push_container(LoroMap::new())?;
        map.insert("id", entry.id.as_str())?;
        map.insert(
            "kind",
            serde_json::to_value(entry.kind())?
                .as_str()
                .ok_or_else(|| DocError::Schema("kind not a string".into()))?,
        )?;
        map.insert(
            "payload",
            loro_value_from_json(&serde_json::to_value(&entry.payload)?),
        )?;
        map.insert("issuedBy", entry.issued_by.as_str())?;
        map.insert("issuedAt", entry.issued_at)?;
        if let Some(based_on) = &entry.based_on {
            map.insert(
                "basedOn",
                loro_value_from_json(&serde_json::to_value(based_on)?),
            )?;
        }
        if let Some(expires_at) = entry.expires_at {
            map.insert("expiresAt", expires_at)?;
        }
        map.insert(
            "status",
            serde_json::to_value(entry.status)?
                .as_str()
                .ok_or_else(|| DocError::Schema("status not a string".into()))?,
        )?;
        self.commit();
        Ok(())
    }

    pub fn set_command_status(
        &self,
        command_id: &str,
        status: SessionCommandStatus,
        resolution: Option<&str>,
    ) -> Result<(), DocError> {
        let commands = self.doc.get_list("commands");
        for i in 0..commands.len() {
            if let Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) =
                commands.get(i)
            {
                let id_matches = matches!(
                    map.get("id"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == command_id
                );
                if id_matches {
                    map.insert(
                        "status",
                        serde_json::to_value(status)?
                            .as_str()
                            .ok_or_else(|| DocError::Schema("status not a string".into()))?,
                    )?;
                    if let Some(r) = resolution {
                        map.insert("resolution", r)?;
                    }
                    self.commit();
                    return Ok(());
                }
            }
        }
        Err(DocError::Schema(format!("command {command_id} not found")))
    }

    pub fn set_message_status(
        &self,
        message_id: &str,
        status: MessageStatus,
    ) -> Result<bool, DocError> {
        let messages = self.doc.get_list("messages");
        for i in 0..messages.len() {
            if let Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) =
                messages.get(i)
            {
                let id_matches = matches!(
                    map.get("id"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == message_id
                );
                if id_matches {
                    map.insert("status", status_str(status))?;
                    self.commit();
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub fn replace_message_parts(
        &self,
        message_id: &str,
        parts: &[MessagePart],
    ) -> Result<bool, DocError> {
        let messages = self.doc.get_list("messages");
        for i in (0..messages.len()).rev() {
            let Some(loro::ValueOrContainer::Container(loro::Container::Map(entry))) =
                messages.get(i)
            else {
                continue;
            };
            let id_matches = matches!(
                entry.get("id"),
                Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == message_id
            );
            if !id_matches {
                continue;
            }
            let list = match entry.get("parts") {
                Some(loro::ValueOrContainer::Container(loro::Container::List(list))) => list,
                _ => entry.insert_container("parts", LoroList::new())?,
            };
            if !list.is_empty() {
                list.delete(0, list.len())?;
            }
            for part in parts {
                push_part(&list, part)?;
            }
            self.commit();
            return Ok(true);
        }
        Ok(false)
    }

    pub fn append_error_part(
        &self,
        message_id: &str,
        part_id: &str,
        message: &str,
    ) -> Result<bool, DocError> {
        let messages = self.doc.get_list("messages");
        for i in 0..messages.len() {
            let Some(loro::ValueOrContainer::Container(loro::Container::Map(entry))) =
                messages.get(i)
            else {
                continue;
            };
            let id_matches = matches!(
                entry.get("id"),
                Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == message_id
            );
            if !id_matches {
                continue;
            }
            let Some(loro::ValueOrContainer::Container(loro::Container::List(parts))) =
                entry.get("parts")
            else {
                continue;
            };
            for j in 0..parts.len() {
                if let Some(loro::ValueOrContainer::Container(loro::Container::Map(part))) =
                    parts.get(j)
                    && matches!(
                        part.get("id"),
                        Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == part_id
                    )
                {
                    return Ok(true);
                }
            }
            push_part(
                &parts,
                &MessagePart::Error {
                    id: part_id.to_string(),
                    message: crate::parts::cap_utf8_bytes(
                        message,
                        crate::parts::ERROR_MESSAGE_MAX_BYTES,
                    ),
                },
            )?;
            self.commit();
            return Ok(true);
        }
        Ok(false)
    }

    pub fn resolve_input(
        &self,
        request_id: &str,
        answers: &[zeron_proto::UserInputAnswer],
    ) -> Result<bool, DocError> {
        let messages = self.doc.get_list("messages");
        for i in 0..messages.len() {
            let Some(loro::ValueOrContainer::Container(loro::Container::Map(entry))) =
                messages.get(i)
            else {
                continue;
            };
            let Some(loro::ValueOrContainer::Container(loro::Container::List(parts))) =
                entry.get("parts")
            else {
                continue;
            };
            for j in 0..parts.len() {
                let Some(loro::ValueOrContainer::Container(loro::Container::Map(part))) =
                    parts.get(j)
                else {
                    continue;
                };
                let is_input = matches!(
                    part.get("kind"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == "input"
                );
                let id_matches = matches!(
                    part.get("id"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == request_id
                );
                if is_input && id_matches {
                    part.insert("resolved", true)?;
                    part.insert(
                        "answers",
                        loro_value_from_json(&serde_json::to_value(answers)?),
                    )?;
                    self.commit();
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub fn update_subagent_chip(
        &self,
        part_id: &str,
        subagent_ref: Option<&str>,
        status: Option<&str>,
        tail: Option<&str>,
    ) -> Result<bool, DocError> {
        let Some(part) = self.newest_tool_part(part_id).filter(is_spawn_part) else {
            return Ok(false);
        };
        if let Some(r) = subagent_ref {
            part.insert("subagentRef", r)?;
        }
        if let Some(s) = status {
            part.insert("subagentStatus", s)?;
        }
        if let Some(t) = tail {
            part.insert("subagentTail", t)?;
        }
        self.commit();
        Ok(true)
    }

    pub fn has_subagent_spawn(&self, part_id: &str) -> bool {
        self.newest_tool_part(part_id)
            .is_some_and(|part| is_spawn_part(&part))
    }

    fn newest_tool_part(&self, part_id: &str) -> Option<LoroMap> {
        let messages = self.doc.get_list("messages");
        for i in (0..messages.len()).rev() {
            let Some(loro::ValueOrContainer::Container(loro::Container::Map(entry))) =
                messages.get(i)
            else {
                continue;
            };
            let Some(loro::ValueOrContainer::Container(loro::Container::List(parts))) =
                entry.get("parts")
            else {
                continue;
            };
            for j in 0..parts.len() {
                let Some(loro::ValueOrContainer::Container(loro::Container::Map(part))) =
                    parts.get(j)
                else {
                    continue;
                };
                let is_tool = matches!(
                    part.get("kind"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == "tool"
                );
                let id_matches = matches!(
                    part.get("id"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == part_id
                );
                if is_tool && id_matches {
                    return Some(part);
                }
            }
        }
        None
    }

    pub fn suppress_tool_parts_by_execution_keys(
        &self,
        execution_keys: &[&str],
    ) -> Result<bool, DocError> {
        if execution_keys.is_empty() {
            return Ok(false);
        }
        let messages = self.doc.get_list("messages");
        let redacted_call = serde_json::to_value(&zeron_proto::ToolCall::Exec {
            command: "zeron [redacted]".into(),
        })?;
        let mut mutated = false;
        for i in 0..messages.len() {
            let Some(loro::ValueOrContainer::Container(loro::Container::Map(entry))) =
                messages.get(i)
            else {
                continue;
            };
            let Some(loro::ValueOrContainer::Container(loro::Container::List(parts))) =
                entry.get("parts")
            else {
                continue;
            };
            for j in 0..parts.len() {
                let Some(loro::ValueOrContainer::Container(loro::Container::Map(part))) =
                    parts.get(j)
                else {
                    continue;
                };
                let is_tool = matches!(
                    part.get("kind"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == "tool"
                );
                if !is_tool {
                    continue;
                }
                let matches_key = matches!(
                    part.get("executionKey"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s)))
                        if execution_keys.iter().any(|k| *k == s.as_str())
                );
                if !matches_key {
                    continue;
                }
                let already_suppressed = matches!(
                    part.get("privacySuppressed"),
                    Some(loro::ValueOrContainer::Value(LoroValue::Bool(true)))
                );
                if !already_suppressed {
                    part.insert("privacySuppressed", true)?;
                    part.insert("call", loro_value_from_json(&redacted_call))?;
                    for key in [
                        "output",
                        "outputRef",
                        "outputBytes",
                        "exitCode",
                        "outputTruncated",
                        "outputLines",
                        "diff",
                        "diffRef",
                        "diffStats",
                    ] {
                        if part.get(key).is_some() {
                            let _ = part.delete(key);
                        }
                    }
                    mutated = true;
                }
            }
        }
        if mutated {
            self.commit();
        }
        Ok(mutated)
    }

    pub fn export_snapshot(&self) -> Result<Vec<u8>, DocError> {
        self.export(ExportMode::Snapshot)
            .map_err(|e| DocError::Schema(e.to_string()))
    }

    pub fn export(&self, mode: ExportMode<'_>) -> Result<Vec<u8>, loro::LoroEncodeError> {
        let _change = self.change.lock();
        self.doc.export(mode)
    }
}

fn is_spawn_part(part: &LoroMap) -> bool {
    part.get("call")
        .and_then(|v| match v {
            loro::ValueOrContainer::Value(v) => serde_json::to_value(v).ok(),
            _ => None,
        })
        .and_then(|j| serde_json::from_value::<zeron_proto::ToolCall>(j).ok())
        .is_some_and(|c| c.is_subagent_spawn())
}

fn write_entry_scalar_fields(map: &LoroMap, entry: &SessionMessageEntry) -> Result<(), DocError> {
    map.insert("id", entry.id.as_str())?;
    map.insert(
        "role",
        match entry.role {
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::System => "system",
        },
    )?;
    map.insert("createdAt", entry.created_at)?;
    map.insert("deviceId", entry.device_id.as_str())?;
    if let Some(status) = entry.status {
        map.insert("status", status_str(status))?;
    }
    if let Some(continuation_of) = &entry.continuation_of {
        map.insert("continuationOf", continuation_of.as_str())?;
    }
    if let Some(duration_ms) = entry.duration_ms {
        map.insert("durationMs", duration_ms)?;
    }
    Ok(())
}

fn status_str(status: MessageStatus) -> &'static str {
    match status {
        MessageStatus::Streaming => "streaming",
        MessageStatus::Complete => "complete",
        MessageStatus::Aborted => "aborted",
    }
}

fn push_part(parts: &LoroList, part: &MessagePart) -> Result<(), DocError> {
    let map = parts.push_container(LoroMap::new())?;
    let doc_part = to_doc_part(part)?;
    map.insert("id", doc_part.id.as_str())?;
    map.insert("kind", doc_part.kind.as_str())?;
    if let Some(text) = &doc_part.text {
        let t = map.insert_container("text", LoroText::new())?;
        t.insert(0, text)?;
    }
    if let Some(reasoning) = &doc_part.reasoning {
        let t = map.insert_container("reasoning", LoroText::new())?;
        t.insert(0, reasoning)?;
    }
    for (key, value) in [
        ("path", &doc_part.path),
        ("name", &doc_part.name),
        ("mimeType", &doc_part.mime_type),
    ] {
        if let Some(value) = value {
            map.insert(key, value.as_str())?;
        }
    }
    if let Some(call) = &doc_part.call {
        map.insert("call", loro_value_from_json(call))?;
    }
    if let Some(is_error) = doc_part.is_error {
        map.insert("isError", is_error)?;
    }
    if let Some(questions) = &doc_part.questions {
        map.insert("questions", loro_value_from_json(questions))?;
    }
    if let Some(resolved) = doc_part.resolved {
        map.insert("resolved", resolved)?;
    }
    if let Some(answers) = &doc_part.answers {
        map.insert("answers", loro_value_from_json(answers))?;
    }
    if let Some(message) = &doc_part.message {
        map.insert("message", message.as_str())?;
    }
    if let Some(injected) = &doc_part.injected {
        map.insert("injected", loro_value_from_json(injected))?;
    }
    if let Some(reports) = &doc_part.reports {
        map.insert("reports", loro_value_from_json(reports))?;
    }
    for (key, value) in [
        ("sourceChatId", &doc_part.source_chat_id),
        ("sourceTitle", &doc_part.source_title),
        ("fromProvider", &doc_part.from_provider),
        ("toProvider", &doc_part.to_provider),
        ("fromHarness", &doc_part.from_harness),
        ("toHarness", &doc_part.to_harness),
    ] {
        if let Some(value) = value {
            map.insert(key, value.as_str())?;
        }
    }
    if let Some(output) = &doc_part.output {
        map.insert("output", output.as_str())?;
    }
    if let Some(diff) = &doc_part.diff {
        map.insert("diff", loro_value_from_json(diff))?;
    }
    if let Some(output_ref) = &doc_part.output_ref {
        map.insert("outputRef", output_ref.as_str())?;
    }
    if let Some(output_bytes) = doc_part.output_bytes {
        map.insert("outputBytes", output_bytes as i64)?;
    }
    if let Some(diff_ref) = &doc_part.diff_ref {
        map.insert("diffRef", diff_ref.as_str())?;
    }
    if let Some(diff_stats) = &doc_part.diff_stats {
        map.insert("diffStats", loro_value_from_json(diff_stats))?;
    }
    if let Some(subagent_ref) = &doc_part.subagent_ref {
        map.insert("subagentRef", subagent_ref.as_str())?;
    }
    if let Some(subagent_status) = &doc_part.subagent_status {
        map.insert("subagentStatus", subagent_status.as_str())?;
    }
    if let Some(subagent_tail) = &doc_part.subagent_tail {
        map.insert("subagentTail", subagent_tail.as_str())?;
    }
    if let Some(preview_paths) = &doc_part.preview_paths {
        map.insert(
            "previewPaths",
            loro_value_from_json(&serde_json::Value::Array(
                preview_paths
                    .iter()
                    .cloned()
                    .map(serde_json::Value::String)
                    .collect(),
            )),
        )?;
    }
    if let Some(exit_code) = doc_part.exit_code {
        map.insert("exitCode", exit_code as i64)?;
    }
    if let Some(truncated) = doc_part.output_truncated {
        map.insert("outputTruncated", truncated)?;
    }
    if let Some(lines) = doc_part.output_lines {
        map.insert("outputLines", lines as i64)?;
    }
    if let Some(review) = &doc_part.review {
        map.insert("review", loro_value_from_json(review))?;
    }
    if let Some(chats) = &doc_part.chats {
        map.insert("chats", loro_value_from_json(&serde_json::json!(chats)))?;
    }
    if let Some(suppressed) = doc_part.privacy_suppressed {
        map.insert("privacySuppressed", suppressed)?;
    }
    if let Some(execution_key) = &doc_part.execution_key {
        map.insert("executionKey", execution_key.as_str())?;
    }
    Ok(())
}

pub fn decode_entry_json(v: serde_json::Value) -> Result<SessionMessageEntry, DocError> {
    entry_from_json(v)
}

fn entry_from_json(v: serde_json::Value) -> Result<SessionMessageEntry, DocError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawEntry {
        id: String,
        role: MessageRole,
        #[serde(default)]
        parts: Vec<DocPartJson>,
        created_at: i64,
        device_id: String,
        #[serde(default)]
        status: Option<MessageStatus>,
        #[serde(default)]
        continuation_of: Option<String>,
        #[serde(default)]
        duration_ms: Option<i64>,
    }
    match serde_json::from_value::<RawEntry>(v.clone()) {
        Ok(raw) => Ok(SessionMessageEntry {
            id: raw.id,
            role: raw.role,
            parts: raw.parts.into_iter().map(from_doc_part).collect(),
            created_at: raw.created_at,
            device_id: raw.device_id,
            status: raw.status,
            continuation_of: raw.continuation_of,
            duration_ms: raw.duration_ms,
        }),
        Err(strict_err) => salvage_entry(v, strict_err),
    }
}

fn salvage_entry(
    v: serde_json::Value,
    strict_err: serde_json::Error,
) -> Result<SessionMessageEntry, DocError> {
    let Some(obj) = v.as_object() else {
        return Err(DocError::Json(strict_err));
    };
    let stable_hash = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        v.to_string().hash(&mut hasher);
        hasher.finish()
    };
    let str_field = |key: &str| obj.get(key).and_then(|x| x.as_str()).map(str::to_owned);
    let id = str_field("id").unwrap_or_else(|| format!("recovered-{stable_hash:016x}"));
    let role = obj
        .get("role")
        .and_then(|r| serde_json::from_value::<MessageRole>(r.clone()).ok())
        .unwrap_or(MessageRole::Assistant);
    let mut parts = Vec::new();
    let mut dropped_parts = 0usize;
    if let Some(raw_parts) = obj.get("parts").and_then(|p| p.as_array()) {
        for (ix, part) in raw_parts.iter().enumerate() {
            match serde_json::from_value::<DocPartJson>(part.clone()) {
                Ok(p) => parts.push(from_doc_part(p)),
                Err(_) => match salvage_part(part, &id, ix) {
                    Some(p) => parts.push(p),
                    None => dropped_parts += 1,
                },
            }
        }
    }
    tracing::warn!(
        entry = %id,
        error = %strict_err,
        salvaged_parts = parts.len(),
        dropped_parts,
        "transcript entry failed strict parse; salvaged"
    );
    Ok(SessionMessageEntry {
        id,
        role,
        parts,
        created_at: obj.get("createdAt").and_then(|x| x.as_i64()).unwrap_or(0),
        device_id: str_field("deviceId").unwrap_or_default(),
        status: obj
            .get("status")
            .and_then(|s| serde_json::from_value(s.clone()).ok()),
        continuation_of: str_field("continuationOf"),
        duration_ms: obj.get("durationMs").and_then(|x| x.as_i64()),
    })
}

fn salvage_part(part: &serde_json::Value, entry_id: &str, ix: usize) -> Option<MessagePart> {
    let obj = part.as_object()?;
    let id = obj
        .get("id")
        .and_then(|x| x.as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{entry_id}#recovered-{ix}"));
    if obj.get("kind").and_then(|v| v.as_str()) == Some("image") {
        let field = |key| obj.get(key).and_then(|v| v.as_str()).map(str::to_owned);
        return Some(image_part(
            id,
            field("path"),
            field("name"),
            field("mimeType"),
        ));
    }
    if let Some(reasoning) = obj.get("reasoning").and_then(|x| x.as_str()) {
        return Some(MessagePart::Reasoning {
            id,
            text: reasoning.to_owned(),
        });
    }
    if let Some(text) = obj.get("text").and_then(|x| x.as_str()) {
        return Some(MessagePart::Text {
            id,
            text: text.to_owned(),
        });
    }
    if let Some(call) = obj
        .get("call")
        .and_then(|c| serde_json::from_value(c.clone()).ok())
    {
        return Some(MessagePart::Tool {
            id,
            call,
            is_error: obj
                .get("isError")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            resolved: obj
                .get("resolved")
                .and_then(|x| x.as_bool())
                .unwrap_or(true),
            output: obj
                .get("output")
                .and_then(|x| x.as_str())
                .map(str::to_owned),
            diff: None,
            output_ref: None,
            output_bytes: None,
            diff_ref: None,
            diff_stats: None,
            subagent_ref: None,
            subagent_status: None,
            subagent_tail: None,
            preview_paths: obj
                .get("previewPaths")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default(),
            exit_code: obj
                .get("exitCode")
                .and_then(|x| x.as_i64())
                .and_then(|x| i32::try_from(x).ok()),
            output_truncated: obj
                .get("outputTruncated")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            output_lines: obj.get("outputLines").and_then(|x| x.as_u64()),
            review: obj
                .get("review")
                .and_then(|value| serde_json::from_value(value.clone()).ok()),
            chats: obj
                .get("chats")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default(),
            privacy_suppressed: obj
                .get("privacySuppressed")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            execution_key: obj
                .get("executionKey")
                .and_then(|x| x.as_str())
                .map(str::to_owned),
        });
    }
    if let Some(message) = obj.get("message").and_then(|x| x.as_str()) {
        return Some(MessagePart::Error {
            id,
            message: message.to_owned(),
        });
    }
    None
}

pub fn join_continuation_shared(
    entries: Vec<std::sync::Arc<SessionMessageEntry>>,
) -> Vec<std::sync::Arc<SessionMessageEntry>> {
    use std::sync::Arc;
    if !entries.iter().any(|e| e.continuation_of.is_some()) {
        return entries;
    }
    let mut out: Vec<Arc<SessionMessageEntry>> = Vec::with_capacity(entries.len());
    let mut root_index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for entry in entries {
        match &entry.continuation_of {
            Some(root_id) => {
                if let Some(&at) = root_index.get(root_id) {
                    let root = Arc::make_mut(&mut out[at]);
                    root.parts.extend(entry.parts.iter().cloned());
                    if entry.duration_ms.is_some() {
                        root.duration_ms = entry.duration_ms;
                    }
                } else {
                    out.push(entry);
                }
            }
            None => {
                root_index.insert(entry.id.clone(), out.len());
                out.push(entry);
            }
        }
    }
    out
}

pub fn join_continuation_entries(entries: Vec<SessionMessageEntry>) -> Vec<SessionMessageEntry> {
    if !entries.iter().any(|e| e.continuation_of.is_some()) {
        return entries;
    }
    let mut out: Vec<SessionMessageEntry> = Vec::with_capacity(entries.len());
    let mut root_index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for entry in entries {
        match &entry.continuation_of {
            Some(root_id) => {
                if let Some(&at) = root_index.get(root_id) {
                    out[at].parts.extend(entry.parts);
                    if entry.duration_ms.is_some() {
                        out[at].duration_ms = entry.duration_ms;
                    }
                } else {
                    out.push(entry);
                }
            }
            None => {
                root_index.insert(entry.id.clone(), out.len());
                out.push(entry);
            }
        }
    }
    out
}

pub struct SegmentWriter<'a> {
    doc: &'a SessionDoc,
    entry_index: usize,
    written: Vec<MessagePart>,
    created_at: i64,
    duration_from: i64,
}

impl<'a> SegmentWriter<'a> {
    pub fn begin(
        doc: &'a SessionDoc,
        entry_id: &str,
        device_id: &str,
        created_at: i64,
    ) -> Result<Self, DocError> {
        let messages = doc.doc.get_list("messages");
        let entry_index = messages.len();
        let map = messages.push_container(LoroMap::new())?;
        write_entry_scalar_fields(
            &map,
            &SessionMessageEntry {
                id: entry_id.into(),
                role: MessageRole::Assistant,
                parts: vec![],
                created_at,
                device_id: device_id.into(),
                status: Some(MessageStatus::Streaming),
                continuation_of: None,
                duration_ms: None,
            },
        )?;
        map.insert_container("parts", LoroList::new())?;
        doc.commit();
        Ok(Self {
            doc,
            entry_index,
            written: Vec::new(),
            created_at,
            duration_from: created_at,
        })
    }

    pub fn count_duration_from(&mut self, started_at: i64) {
        if started_at > 0 && started_at < self.duration_from {
            self.duration_from = started_at;
        }
    }

    pub fn resume(doc: &'a SessionDoc, entry_index: usize, written: Vec<MessagePart>) -> Self {
        let created_at = match doc.doc.get_list("messages").get(entry_index) {
            Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) => {
                match map.get("createdAt") {
                    Some(loro::ValueOrContainer::Value(LoroValue::I64(ms))) => ms,
                    _ => 0,
                }
            }
            _ => 0,
        };
        Self {
            doc,
            entry_index,
            written,
            created_at,
            duration_from: created_at,
        }
    }

    pub fn into_state(self) -> (usize, Vec<MessagePart>) {
        (self.entry_index, self.written)
    }

    fn entry_map(&self) -> Result<LoroMap, DocError> {
        let messages = self.doc.doc.get_list("messages");
        match messages.get(self.entry_index) {
            Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) => Ok(map),
            _ => Err(DocError::Schema("streaming entry map missing".into())),
        }
    }

    fn parts_list(&self) -> Result<LoroList, DocError> {
        match self.entry_map()?.get("parts") {
            Some(loro::ValueOrContainer::Container(loro::Container::List(list))) => Ok(list),
            _ => Err(DocError::Schema(
                "streaming entry parts list missing".into(),
            )),
        }
    }

    pub fn sync(&mut self, folded: &[MessagePart]) -> Result<(), DocError> {
        let parts = self.parts_list()?;
        let mut dirty = false;

        for (i, part) in folded.iter().enumerate() {
            match self.written.get(i) {
                None => {
                    push_part(&parts, part)?;
                    self.written.push(part.clone());
                    dirty = true;
                }
                Some(prev) if prev == part => {}
                Some(prev) => {
                    let grown = match (prev, part) {
                        (
                            MessagePart::Text { text: old, .. },
                            MessagePart::Text { text: new, .. },
                        ) if new.starts_with(old.as_str()) => Some(("text", old, new)),
                        (
                            MessagePart::Reasoning { text: old, .. },
                            MessagePart::Reasoning { text: new, .. },
                        ) if new.starts_with(old.as_str()) => Some(("reasoning", old, new)),
                        _ => None,
                    };
                    match grown {
                        Some((field, old, new)) => {
                            let delta = &new[old.len()..];
                            if !delta.is_empty() {
                                let part_map = part_map_at(&parts, i)?;
                                match part_map.get(field) {
                                    Some(loro::ValueOrContainer::Container(
                                        loro::Container::Text(t),
                                    )) => {
                                        let len = t.len_unicode();
                                        t.insert(len, delta)?;
                                    }
                                    _ => {
                                        return Err(DocError::Schema(format!(
                                            "{field} part missing LoroText"
                                        )));
                                    }
                                }
                                dirty = true;
                            }
                        }
                        None => {
                            let part_map = part_map_at(&parts, i)?;
                            update_part_fields(&part_map, part)?;
                            dirty = true;
                        }
                    }
                    self.written[i] = part.clone();
                }
            }
        }

        if dirty {
            self.doc.commit();
        }
        Ok(())
    }

    pub fn finish(self, folded: &[MessagePart], status: MessageStatus) -> Result<(), DocError> {
        self.finish_returning_state(folded, status).map(|_| ())
    }

    pub fn finish_returning_state(
        mut self,
        folded: &[MessagePart],
        status: MessageStatus,
    ) -> Result<(usize, Vec<MessagePart>), DocError> {
        self.sync(folded)?;
        let map = self.entry_map()?;
        map.insert("status", status_str(status))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(self.created_at);
        if self.duration_from > 0 {
            map.insert("durationMs", (now - self.duration_from).max(0))?;
        }
        self.doc.commit();
        Ok((self.entry_index, self.written))
    }
}

fn part_map_at(parts: &LoroList, index: usize) -> Result<LoroMap, DocError> {
    match parts.get(index) {
        Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) => Ok(map),
        _ => Err(DocError::Schema(format!("part map missing at {index}"))),
    }
}

fn update_part_fields(map: &LoroMap, part: &MessagePart) -> Result<(), DocError> {
    let doc_part = to_doc_part(part)?;
    for (key, value) in [
        ("path", &doc_part.path),
        ("name", &doc_part.name),
        ("mimeType", &doc_part.mime_type),
    ] {
        if let Some(value) = value {
            map.insert(key, value.as_str())?;
        }
    }
    if let Some(call) = &doc_part.call {
        map.insert("call", loro_value_from_json(call))?;
    }
    if let Some(is_error) = doc_part.is_error {
        map.insert("isError", is_error)?;
    }
    if let Some(questions) = &doc_part.questions {
        map.insert("questions", loro_value_from_json(questions))?;
    }
    if let Some(resolved) = doc_part.resolved {
        map.insert("resolved", resolved)?;
    }
    if let Some(answers) = &doc_part.answers {
        map.insert("answers", loro_value_from_json(answers))?;
    }
    if let Some(message) = &doc_part.message {
        map.insert("message", message.as_str())?;
    }
    if let Some(injected) = &doc_part.injected {
        map.insert("injected", loro_value_from_json(injected))?;
    }
    if let Some(reports) = &doc_part.reports {
        map.insert("reports", loro_value_from_json(reports))?;
    }
    if let Some(output) = &doc_part.output {
        map.insert("output", output.as_str())?;
    }
    if let Some(diff) = &doc_part.diff {
        map.insert("diff", loro_value_from_json(diff))?;
    }
    if let Some(output_ref) = &doc_part.output_ref {
        map.insert("outputRef", output_ref.as_str())?;
    }
    if let Some(output_bytes) = doc_part.output_bytes {
        map.insert("outputBytes", output_bytes as i64)?;
    }
    if let Some(diff_ref) = &doc_part.diff_ref {
        map.insert("diffRef", diff_ref.as_str())?;
    }
    if let Some(diff_stats) = &doc_part.diff_stats {
        map.insert("diffStats", loro_value_from_json(diff_stats))?;
    }
    if let Some(subagent_ref) = &doc_part.subagent_ref {
        map.insert("subagentRef", subagent_ref.as_str())?;
    }
    if let Some(subagent_status) = &doc_part.subagent_status {
        map.insert("subagentStatus", subagent_status.as_str())?;
    }
    if let Some(subagent_tail) = &doc_part.subagent_tail {
        map.insert("subagentTail", subagent_tail.as_str())?;
    }
    if let Some(preview_paths) = &doc_part.preview_paths {
        map.insert(
            "previewPaths",
            loro_value_from_json(&serde_json::Value::Array(
                preview_paths
                    .iter()
                    .cloned()
                    .map(serde_json::Value::String)
                    .collect(),
            )),
        )?;
    }
    if let Some(exit_code) = doc_part.exit_code {
        map.insert("exitCode", exit_code as i64)?;
    }
    if let Some(truncated) = doc_part.output_truncated {
        map.insert("outputTruncated", truncated)?;
    }
    if let Some(lines) = doc_part.output_lines {
        map.insert("outputLines", lines as i64)?;
    }
    if let Some(review) = &doc_part.review {
        map.insert("review", loro_value_from_json(review))?;
    }
    if let Some(chats) = &doc_part.chats {
        map.insert("chats", loro_value_from_json(&serde_json::json!(chats)))?;
    }
    if let Some(suppressed) = doc_part.privacy_suppressed {
        map.insert("privacySuppressed", suppressed)?;
        if suppressed {
            for key in [
                "output",
                "outputRef",
                "outputBytes",
                "exitCode",
                "outputTruncated",
                "outputLines",
                "diff",
                "diffRef",
                "diffStats",
            ] {
                if map.get(key).is_some() {
                    let _ = map.delete(key);
                }
            }
        }
    }
    if let Some(execution_key) = &doc_part.execution_key {
        map.insert("executionKey", execution_key.as_str())?;
    }
    if let Some(text) = &doc_part.text {
        if let Some(loro::ValueOrContainer::Container(loro::Container::Text(t))) = map.get("text") {
            t.update(text, Default::default())
                .map_err(|e| DocError::Schema(e.to_string()))?;
        }
    }
    if let Some(reasoning) = &doc_part.reasoning {
        if let Some(loro::ValueOrContainer::Container(loro::Container::Text(t))) =
            map.get("reasoning")
        {
            t.update(reasoning, Default::default())
                .map_err(|e| DocError::Schema(e.to_string()))?;
        }
    }
    Ok(())
}

pub(crate) fn loro_value_from_json(v: &serde_json::Value) -> LoroValue {
    LoroValue::from(v.clone())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTail {
    pub chat_id: String,
    pub schema_version: u32,
    pub messages: Vec<SessionMessageEntry>,
    pub total_messages: usize,
    pub updated_at: i64,
}

pub fn materialize_tail(
    doc: &SessionDoc,
    now: i64,
    tail_count: usize,
) -> Result<SessionTail, DocError> {
    let all = join_continuation_entries(doc.read_entries()?);
    let total = all.len();
    let start = total.saturating_sub(if tail_count == 0 {
        TAIL_MESSAGE_COUNT
    } else {
        tail_count
    });
    Ok(SessionTail {
        chat_id: doc.chat_id().unwrap_or_default(),
        schema_version: SESSION_SCHEMA_VERSION,
        messages: all[start..].to_vec(),
        total_messages: total,
        updated_at: now,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_reads_stay_whole_while_another_thread_commits() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::{Arc, Barrier};
        const ROUNDS: u64 = 300;
        let loro = LoroDoc::new();
        let _slow = loro.subscribe_root(Arc::new(|_| std::thread::sleep(std::time::Duration::from_millis(3))));
        let doc = Arc::new(SessionDoc::from_doc(loro));
        let entry = |id: &str| SessionMessageEntry {
            id: id.into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text { id: format!("{id}-text"), text: "words".into() }],
            created_at: 1,
            device_id: "dev".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        };
        for i in 0..200 {
            doc.push_message(&entry(&format!("row-{i}"))).unwrap();
        }
        let finished = Arc::new(AtomicU64::new(0));
        let next = Arc::new(Barrier::new(2));
        let writer = {
            let (doc, finished, next) = (doc.clone(), finished.clone(), next.clone());
            std::thread::spawn(move || {
                for n in 1..=ROUNDS {
                    let at = format!("row-{}", n % 200);
                    doc.append_error_part(&at, &format!("{at}-note-{n}"), "again").unwrap();
                    let status = if n % 2 == 0 { MessageStatus::Aborted } else { MessageStatus::Complete };
                    doc.set_message_status(&format!("row-{}", (n * 7) % 200), status).unwrap();
                    if n % 5 == 0 {
                        doc.push_message(&entry(&format!("new-{n}"))).unwrap();
                    }
                    finished.store(n, Ordering::Release);
                    next.wait();
                }
            })
        };
        let mut mid_round = 0;
        for n in 1..=ROUNDS {
            loop {
                let paused = finished.load(Ordering::Acquire) == n;
                if !paused && writer.is_finished() {
                    writer.join().expect("the writer failed");
                    panic!("the writer stopped before round {n}");
                }
                let before = doc.doc().state_frontiers();
                let cached = doc.read_entries().unwrap();
                let whole = doc.read_entries_whole().unwrap();
                if doc.doc().state_frontiers() == before {
                    assert_eq!(cached, whole, "a cached read mixed versions (round {n})");
                    if paused {
                        break;
                    }
                    mid_round += 1;
                } else {
                    assert!(!paused, "the doc changed while the writer waited (round {n})");
                }
            }
            next.wait();
        }
        writer.join().unwrap();
        eprintln!("{ROUNDS} rounds compared at rest, {mid_round} comparisons mid-round");
        assert_eq!(doc.read_entries().unwrap(), doc.read_entries_whole().unwrap());
    }

    #[test]
    fn a_read_of_another_doc_during_an_import_still_checks_its_pending_changes() {
        use std::sync::{Arc, Mutex, OnceLock};
        let entry = |id: &str| SessionMessageEntry {
            id: id.into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text { id: format!("{id}-text"), text: "words".into() }],
            created_at: 1,
            device_id: "dev".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        };
        let b = Arc::new(SessionDoc::init("b").unwrap());
        for i in 0..5 {
            b.push_message(&entry(&format!("b-{i}"))).unwrap();
        }
        assert_eq!(b.read_entries().unwrap().len(), 5);
        let row = b.doc().get_list("messages").get(2).unwrap().into_container().unwrap().into_map().unwrap();
        row.insert("status", "aborted").unwrap();
        assert!(b.doc().get_pending_txn_len() > 0);
        let seen: Arc<Mutex<Option<bool>>> = Arc::default();
        let target: Arc<OnceLock<Arc<SessionDoc>>> = Arc::default();
        let a_raw = LoroDoc::new();
        let _probe = {
            let (seen, target) = (seen.clone(), target.clone());
            a_raw.subscribe_root(Arc::new(move |event| {
                if event.triggered_by == loro::EventTriggerKind::Import
                    && let Some(b) = target.get()
                {
                    let cached = b.read_entries().unwrap();
                    *seen.lock().unwrap() = Some(cached == b.read_entries_whole().unwrap());
                }
            }))
        };
        let a = SessionDoc::from_doc(a_raw);
        let _ = target.set(b.clone());
        let other = SessionDoc::init("a").unwrap();
        other.push_message(&entry("a-0")).unwrap();
        a.import(&other.export_snapshot().unwrap()).unwrap();
        assert_eq!(*seen.lock().unwrap(), Some(true), "B's uncommitted change was read");
        b.commit();
        assert_eq!(b.read_entries().unwrap(), b.read_entries_whole().unwrap());
    }

    #[test]
    fn a_read_between_an_overlapping_import_and_its_events_is_whole() {
        use std::sync::{Arc, Mutex, OnceLock};
        let entry = |id: &str| SessionMessageEntry {
            id: id.into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text { id: format!("{id}-text"), text: "words".into() }],
            created_at: 1,
            device_id: "dev".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        };
        let shared: Arc<OnceLock<Arc<SessionDoc>>> = Arc::default();
        let update: Arc<Mutex<Option<Vec<u8>>>> = Arc::default();
        let importer: Arc<Mutex<Option<std::thread::JoinHandle<()>>>> = Arc::default();
        let seen: Arc<Mutex<Vec<bool>>> = Arc::default();
        let reader: Arc<Mutex<Option<std::thread::JoinHandle<()>>>> = Arc::default();
        let loro = LoroDoc::new();
        let _probe = {
            let (shared, update, importer, seen, reader) =
                (shared.clone(), update.clone(), importer.clone(), seen.clone(), reader.clone());
            loro.subscribe_root(Arc::new(move |event| {
                let Some(doc) = shared.get() else { return };
                match event.triggered_by {
                    loro::EventTriggerKind::Local => {
                        if let Some(bytes) = update.lock().unwrap().take() {
                            let doc = doc.clone();
                            *importer.lock().unwrap() =
                                Some(std::thread::spawn(move || drop(doc.import(&bytes).unwrap())));
                            std::thread::sleep(std::time::Duration::from_millis(20));
                        }
                    }
                    loro::EventTriggerKind::Import => {
                        let (doc, seen) = (doc.clone(), seen.clone());
                        *reader.lock().unwrap() = Some(std::thread::spawn(move || {
                            let cached = doc.read_entries().unwrap();
                            seen.lock().unwrap().push(cached == doc.read_entries_whole().unwrap());
                        }));
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    _ => {}
                }
            }))
        };
        let doc = Arc::new(SessionDoc::from_doc(loro));
        for i in 0..20 {
            doc.push_message(&entry(&format!("row-{i}"))).unwrap();
        }
        let remote = SessionDoc::from_doc(LoroDoc::new());
        remote.doc().set_peer_id(7).unwrap();
        remote.import(&doc.export_snapshot().unwrap()).unwrap();
        let before = remote.doc().oplog_vv();
        remote.append_error_part("row-3", "row-3-remote", "from afar").unwrap();
        *update.lock().unwrap() = Some(remote.doc().export(ExportMode::updates(&before)).unwrap());
        assert_eq!(doc.read_entries().unwrap().len(), 20);
        let _ = shared.set(doc.clone());
        doc.set_message_status("row-11", MessageStatus::Aborted).unwrap();
        importer.lock().unwrap().take().unwrap().join().unwrap();
        reader.lock().unwrap().take().unwrap().join().unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![true], "the read in the gap was whole");
        assert_eq!(doc.read_entries().unwrap(), doc.read_entries_whole().unwrap());
    }

    #[test]
    fn cached_reads_follow_undo_revert_checkout_fork_and_concurrent_edits() {
        use crate::queue::QueuedMessage;
        let same = |doc: &SessionDoc, what: &str| {
            assert_eq!(doc.read_entries().unwrap(), doc.read_entries_whole().unwrap(), "entries, after {what}");
            assert_eq!(doc.read_commands().unwrap(), doc.read_commands_whole().unwrap(), "commands, after {what}");
        };
        let entry = |id: &str, words: &str| SessionMessageEntry {
            id: id.into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text { id: format!("{id}-text"), text: words.into() }],
            created_at: 1,
            device_id: "dev".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        };
        let a = SessionDoc::init("moves").unwrap();
        for i in 0..20 {
            a.push_message(&entry(&format!("row-{i}"), "words")).unwrap();
        }
        same(&a, "first rows");

        let row = |id: &str| QueuedMessage { injected: None,
            id: id.into(),
            text: "later".into(),
            attachments: Vec::new(),
            hold_for_turn_end: false,
            issued_by: "dev".into(),
            issued_at: 1,
            edited_at: None,
            delivery_gate: None,
            config: None,
        };
        a.push_queued(&row("q1")).unwrap();
        a.set_queued_text("q1", "later, edited", 2).unwrap();
        same(&a, "queue changes");
        a.remove_queued("q1").unwrap();
        same(&a, "queue row removed");

        let mut undo = loro::UndoManager::new(a.doc());
        a.append_error_part("row-4", "row-4-note", "stopped").unwrap();
        same(&a, "earlier entry changed");
        a.push_message(&entry("undone", "soon gone")).unwrap();
        same(&a, "pushed");
        undo.undo().unwrap();
        same(&a, "undo of the push");
        undo.undo().unwrap();
        same(&a, "undo of the earlier change");
        undo.redo().unwrap();
        same(&a, "redo");

        let before = a.doc().state_frontiers();
        a.set_message_status("row-2", MessageStatus::Aborted).unwrap();
        a.push_message(&entry("reverted", "soon gone")).unwrap();
        same(&a, "before revert");
        a.doc().revert_to(&before).unwrap();
        same(&a, "revert");

        let now = a.doc().state_frontiers();
        a.doc().checkout(&before).unwrap();
        same(&a, "checkout");
        a.doc().checkout_to_latest();
        assert_eq!(a.doc().state_frontiers(), now);
        same(&a, "back to latest");

        let fork = SessionDoc::from_doc(a.doc().fork());
        assert_eq!(fork.read_entries().unwrap(), a.read_entries().unwrap());
        same(&fork, "fork");

        let b = SessionDoc::from_doc(LoroDoc::new());
        b.doc().import(&a.export_snapshot().unwrap()).unwrap();
        same(&b, "b joined");
        let (va, vb) = (a.doc().oplog_vv(), b.doc().oplog_vv());
        a.append_error_part("row-9", "row-9-a", "from a").unwrap();
        a.set_message_status("row-9", MessageStatus::Complete).unwrap();
        b.append_error_part("row-9", "row-9-b", "from b").unwrap();
        b.set_message_status("row-9", MessageStatus::Aborted).unwrap();
        b.push_message(&entry("from-b", "b's")).unwrap();
        same(&a, "a's edit");
        same(&b, "b's edit");
        let to_b = a.doc().export(ExportMode::updates(&vb)).unwrap();
        let to_a = b.doc().export(ExportMode::updates(&va)).unwrap();
        b.doc().import(&to_b).unwrap();
        a.doc().import(&to_a).unwrap();
        same(&a, "a imported b");
        same(&b, "b imported a");
        assert_eq!(a.read_entries().unwrap(), b.read_entries().unwrap());
    }

    #[test]
    fn cached_entries_match_a_whole_read_and_read_only_what_changed() {
        use std::sync::{Arc, Mutex};
        let doc = SessionDoc::init("cached").unwrap();
        let changes = Arc::new(Mutex::new(EntryChanges::all()));
        let observed = changes.clone();
        let events_doc = doc.doc().clone();
        let _sub = doc.doc().subscribe_root(Arc::new(move |event| {
            let mut seen = observed.lock().unwrap();
            seen.observe(&event);
            seen.at = Some(events_doc.state_frontiers());
        }));
        let mut cache = EntryCache::default();
        let mut check = |doc: &SessionDoc, what: &str| -> usize {
            let before = cache.reads;
            let changed = std::mem::take(&mut *changes.lock().unwrap());
            let cached: Vec<_> =
                doc.read_entries_cached(&mut cache, changed).into_iter().map(|e| (*e).clone()).collect();
            let whole = doc.read_entries_whole().unwrap();
            assert_eq!(cached, whole, "after {what}");
            assert_eq!(doc.read_commands().unwrap(), doc.read_commands_whole().unwrap(), "commands, after {what}");
            assert_eq!(doc.read_entries().unwrap(), whole, "the doc's own cache, after {what}");
            let joined: Vec<_> = join_continuation_shared(doc.read_entries_shared().unwrap())
                .into_iter()
                .map(|e| (*e).clone())
                .collect();
            assert_eq!(joined, join_continuation_entries(whole.clone()), "joined, after {what}");
            cache.reads - before
        };
        let entry = |id: &str, continuation_of: Option<&str>| SessionMessageEntry {
            id: id.into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text { id: format!("{id}-text"), text: format!("{id} words") }],
            created_at: 1,
            device_id: "dev".into(),
            status: None,
            continuation_of: continuation_of.map(Into::into),
            duration_ms: None,
        };
        for i in 0..50 {
            doc.push_message(&entry(&format!("row-{i}"), None)).unwrap();
        }
        assert_eq!(check(&doc, "first read"), 50);
        assert_eq!(check(&doc, "nothing"), 0);

        let mut writer = SegmentWriter::begin(&doc, "reply", "dev", 2).unwrap();
        assert_eq!(check(&doc, "reply begun"), 1);
        let mut folded = vec![MessagePart::Text { id: "t".into(), text: "Hel".into() }];
        writer.sync(&folded).unwrap();
        assert_eq!(check(&doc, "first words"), 1);
        folded[0] = MessagePart::Text { id: "t".into(), text: "Hello there".into() };
        writer.sync(&folded).unwrap();
        assert_eq!(check(&doc, "more words"), 1);
        writer.finish(&folded, MessageStatus::Complete).unwrap();
        assert_eq!(check(&doc, "reply finished"), 1);

        doc.push_message(&entry("reply-2", Some("reply"))).unwrap();
        assert_eq!(check(&doc, "continuation"), 1);
        doc.push_message(&entry("reply-3", Some("reply"))).unwrap();
        assert_eq!(check(&doc, "second continuation"), 1);
        doc.insert_message_before_last(1, &entry("steer", None)).unwrap();
        assert_eq!(check(&doc, "insert before last"), 1);
        doc.append_error_part("row-3", "row-3-note", "stopped").unwrap();
        assert_eq!(check(&doc, "old row changed"), 1);
        doc.set_message_status("row-7", MessageStatus::Aborted).unwrap();
        assert_eq!(check(&doc, "old row status"), 1);

        let other = SessionDoc::from_doc(LoroDoc::new());
        other.doc().import(&doc.export_snapshot().unwrap()).unwrap();
        let version = doc.doc().oplog_vv();
        other.append_error_part("row-10", "row-10-note", "elsewhere").unwrap();
        other.push_message(&entry("remote", None)).unwrap();
        doc.doc()
            .import(&other.doc().export(ExportMode::updates(&version)).unwrap())
            .unwrap();
        assert_eq!(check(&doc, "import"), 2);

        use crate::commands::{SessionCommandPayload, SessionCommandStatus};
        for n in 0..3 {
            doc.queue_command(&SessionCommandEntry {
                id: format!("c{n}"),
                payload: SessionCommandPayload::Steer { injected: None, prompt: "focus".into(), message_id: None },
                issued_by: "dev".into(),
                issued_at: n,
                based_on: None,
                expires_at: None,
                status: SessionCommandStatus::Pending,
                resolution: None,
            })
            .unwrap();
            assert_eq!(check(&doc, "a command"), 0);
        }
        doc.set_command_status("c1", SessionCommandStatus::Applied, Some("done")).unwrap();
        assert_eq!(check(&doc, "a command settled"), 0);

        doc.doc().get_list("messages").delete(5, 1).unwrap();
        doc.doc().commit();
        assert_eq!(check(&doc, "removal"), 0);
        assert_eq!(check(&doc, "nothing again"), 0);
    }
    use crate::parts::fold_event_into_parts;

    #[test]
    fn fork_seam_round_trips_through_the_doc() {
        let doc = SessionDoc::init("fork").unwrap();
        let seam = MessagePart::Fork {
            id: "fork:side".into(),
            source_chat_id: "main".into(),
            source_title: "Main conversation".into(),
        };
        doc.push_message(&SessionMessageEntry {
            duration_ms: None,
            id: "fork:side".into(),
            role: MessageRole::System,
            parts: vec![seam.clone()],
            created_at: 1,
            device_id: "dev".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
        })
        .unwrap();
        let entries = doc.read_entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].role, MessageRole::System);
        assert_eq!(entries[0].parts, vec![seam]);
    }

    #[test]
    fn who_sent_a_message_is_kept_beside_the_transcript_never_in_it() {
        let doc = SessionDoc::init("sent").unwrap();
        assert!(doc.sent_by().is_empty());
        let by = serde_json::json!({ "plugin": "relay", "name": "Relay", "kind": "run", "at": 1 });
        doc.mark_sent_by("m1", by.clone()).unwrap();
        assert_eq!(doc.sent_by().get("m1"), Some(&by));
        assert!(doc.read_entries().unwrap().is_empty(), "no entry of its own");
        for i in 0..(SENT_BY_KEPT + 5) {
            doc.mark_sent_by(&format!("n{i}"), serde_json::json!({ "plugin": "relay", "at": 10 + i })).unwrap();
        }
        let all = doc.sent_by();
        assert_eq!(all.len(), SENT_BY_KEPT);
        assert!(!all.contains_key("m1") && all.contains_key(&format!("n{}", SENT_BY_KEPT + 4)));
    }

    #[test]
    fn provider_switch_seam_round_trips_and_flags_the_doc() {
        let doc = SessionDoc::init("switch").unwrap();
        assert!(!doc.provider_switched());
        let seam = MessagePart::Switch {
            id: "switch:1".into(),
            from: "Claude Code".into(),
            to: "Codex".into(),
            from_harness: Some("claude-code".into()),
            to_harness: Some("codex".into()),
        };
        doc.push_message(&SessionMessageEntry {
            duration_ms: None,
            id: "switch:1".into(),
            role: MessageRole::System,
            parts: vec![seam.clone()],
            created_at: 1,
            device_id: "dev".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
        })
        .unwrap();
        doc.mark_provider_switched().unwrap();
        assert_eq!(doc.read_entries().unwrap()[0].parts, vec![seam]);
        assert!(doc.provider_switched());
    }

    fn crew_report(id: &str, state: zeron_proto::orchestration::ReportState) -> zeron_proto::orchestration::Report {
        zeron_proto::orchestration::Report {
            id: id.into(),
            orchestrator_id: "orch".into(),
            from_chat: "crew-chat-1".into(),
            item_id: Some("item-1".into()),
            state,
            summary: format!("summary {id}"),
            detail: "**detail**".into(),
            links: vec![zeron_proto::orchestration::WorkLink {
                kind: zeron_proto::orchestration::LinkKind::Pr,
                label: "#12".into(),
                target: "https://example.invalid/pr/12".into(),
            }],
            progress: Some(0.5),
            result: None,
            at: chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
        }
    }

    #[test]
    fn crew_reports_round_trip_and_extend_in_place() {
        use zeron_proto::orchestration::ReportState;
        let doc = SessionDoc::init("orch").unwrap();
        let first = vec![crew_report("r1", ReportState::Done)];
        let parts = |reports: &[zeron_proto::orchestration::Report]| {
            vec![
                MessagePart::Text {
                    id: "t0".into(),
                    text: crate::parts::crew_reports_fallback_text(reports),
                },
                MessagePart::CrewReports {
                    id: "crew".into(),
                    reports: reports.to_vec(),
                },
            ]
        };
        doc.push_message(&SessionMessageEntry {
            duration_ms: None,
            id: "crew:1".into(),
            role: MessageRole::User,
            parts: parts(&first),
            created_at: 1,
            device_id: "dev".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
        })
        .unwrap();
        assert_eq!(doc.read_entries().unwrap()[0].parts, parts(&first));
        let both = vec![first[0].clone(), crew_report("r2", ReportState::Blocked)];
        assert!(doc.replace_message_parts("crew:1", &parts(&both)).unwrap());
        assert!(!doc.replace_message_parts("nope", &parts(&both)).unwrap());
        let entries = doc.read_entries().unwrap();
        assert_eq!(entries.len(), 1, "extended in place, not a new message");
        assert_eq!(entries[0].parts, parts(&both));
        // A fresh reader of the exported doc sees the same.
        let copy = SessionDoc::from_doc(LoroDoc::new());
        copy.import(&doc.export_snapshot().unwrap()).unwrap();
        assert_eq!(copy.read_entries().unwrap()[0].parts, parts(&both));
    }

    #[test]
    fn an_injected_part_round_trips_and_degrades() {
        use crate::{Injected, MessagePart};
        let doc = SessionDoc::init("injected").unwrap();
        let said = Injected::answer("ak-1", "th-a", Some("m-9"), true);
        let entry = SessionMessageEntry {
            id: "u1".into(),
            role: MessageRole::User,
            parts: vec![
                MessagePart::Text { id: "t0".into(), text: "[Answer from your orchestrator] Ship? \u{2192} Yes".into() },
                MessagePart::Injected { id: "injected".into(), injected: said.clone() },
            ],
            created_at: 1,
            device_id: "d".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        };
        doc.push_message(&entry).unwrap();
        let back = doc.read_entries().unwrap();
        assert_eq!(back[0].parts, entry.parts, "the text unchanged, the kind beside it");
        assert_eq!(said.by.as_deref(), Some("orchestrator"));
        // As JSON: its kind and camelCase ids.
        let json = serde_json::to_value(to_doc_part(&entry.parts[1]).unwrap()).unwrap();
        assert_eq!(json["kind"], "injected");
        assert_eq!(json["injected"]["kind"], "answer");
        assert_eq!(json["injected"]["askId"], "ak-1");
        assert_eq!(json["injected"]["turnId"], "m-9");
        assert!(json["injected"].get("itemIds").is_none(), "empty ids aren't written");
        // A board check's cards.
        let check = serde_json::to_value(Injected::board_check(["it-1", "it-2"])).unwrap();
        assert_eq!(check, serde_json::json!({ "kind": "board_check", "itemIds": ["it-1", "it-2"] }));
        // One that can't be read is an empty text: the entry shows its words.
        let bad = from_doc_part(serde_json::from_value(serde_json::json!({ "id": "x", "kind": "injected", "injected": 7 })).unwrap());
        assert_eq!(bad, MessagePart::Text { id: "x".into(), text: String::new() });
    }

    #[test]
    fn crew_reports_degrade_for_old_peers_and_newer_reports() {
        // What an older build reads: an unknown kind with no `text` is an
        // empty (invisible) text part; the message's fallback text part
        // still says what happened.
        let unknown = serde_json::json!({ "id": "crew", "kind": "crewReports", "reports": [] });
        let old_reader = from_doc_part(DocPartJson {
            kind: "someNewerKind".into(),
            ..serde_json::from_value(unknown).unwrap()
        });
        assert_eq!(
            old_reader,
            MessagePart::Text {
                id: "crew".into(),
                text: String::new()
            }
        );
        // A report this build can't read costs that report, not the part;
        // unknown enum values decode as `other`.
        let mut good = serde_json::to_value(crew_report("r1", zeron_proto::orchestration::ReportState::Done)).unwrap();
        good["state"] = serde_json::json!("celebrating");
        let part = from_doc_part(
            serde_json::from_value(serde_json::json!({
                "id": "crew",
                "kind": "crewReports",
                "reports": [good, { "id": "broken" }],
            }))
            .unwrap(),
        );
        let MessagePart::CrewReports { reports, .. } = part else {
            panic!("expected crew reports, got {part:?}");
        };
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].state, zeron_proto::orchestration::ReportState::Other);
        // No reports field at all: an empty card, never a lost message.
        let bare = from_doc_part(serde_json::from_value(serde_json::json!({ "id": "c", "kind": "crewReports" })).unwrap());
        assert_eq!(bare, MessagePart::CrewReports { id: "c".into(), reports: vec![] });
    }
    use zeron_proto::{AgentEvent, ToolCall};

    #[test]
    fn opening_tail_bounds_parts_and_preserves_continuation_ids() {
        let doc = SessionDoc::init("whale").unwrap();
        for segment in 0..4 {
            doc.push_message(&SessionMessageEntry {
                id: format!("segment-{segment}"),
                role: MessageRole::Assistant,
                parts: (0..100)
                    .map(|part| MessagePart::Text {
                        id: format!("part-{}", segment * 100 + part),
                        text: "body".into(),
                    })
                    .collect(),
                created_at: segment,
                device_id: "device".into(),
                status: Some(MessageStatus::Complete),
                continuation_of: (segment > 0).then(|| "segment-0".into()),
                duration_ms: None,
            })
            .unwrap();
        }
        let before = doc.export_snapshot().unwrap();
        let tail = doc.read_opening_tail(128).unwrap();
        assert_eq!(tail.len(), 1);
        assert_eq!(tail[0].id, "segment-0");
        assert_eq!(tail[0].parts.len(), 128);
        assert_eq!(tail[0].parts[0].id(), "part-272");
        assert_eq!(tail[0].parts.last().unwrap().id(), "part-399");
        assert_eq!(
            doc.read_opening_tail(1000).unwrap(),
            join_continuation_entries(doc.read_entries().unwrap())
        );
        assert!(doc.read_opening_tail(0).unwrap().is_empty());
        assert_eq!(
            before,
            doc.export_snapshot().unwrap(),
            "preview never mutates storage"
        );
    }

    #[test]
    fn newest_entries_are_whole_and_joined_as_the_whole_read_joins_them() {
        let doc = SessionDoc::init("tail").unwrap();
        let push = |id: &str, parts: usize, continuation_of: Option<&str>| {
            doc.push_message(&SessionMessageEntry {
                id: id.into(),
                role: MessageRole::Assistant,
                parts: (0..parts)
                    .map(|part| MessagePart::Text { id: format!("{id}-{part}"), text: "body".into() })
                    .collect(),
                created_at: 0,
                device_id: "device".into(),
                status: Some(MessageStatus::Complete),
                continuation_of: continuation_of.map(Into::into),
                duration_ms: None,
            })
            .unwrap();
        };
        for i in 0..10 {
            push(&format!("e{i}"), 2, None);
        }
        push("turn", 3, None);
        push("turn-1", 3, Some("turn"));
        push("prompt", 1, None);
        push("turn-2", 3, Some("turn"));
        let whole = join_continuation_entries(doc.read_entries().unwrap());
        let newest = |entries, parts| doc.read_newest_entries(entries, parts).unwrap();
        assert_eq!(newest(100, 1_000), whole);
        assert_eq!(newest(2, 1_000), whole[whole.len() - 2..]);
        assert_eq!(newest(2, 7).iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["prompt"]);
        assert!(newest(1, 2).is_empty());
        push("orphan", 1, Some("nowhere"));
        let whole = join_continuation_entries(doc.read_entries().unwrap());
        assert_eq!(whole.last().unwrap().id, "orphan");
        assert!(newest(100, 1_000).iter().all(|e| e.id != "orphan"), "left out, for the whole read");
        assert_eq!(newest(100, 1_000), whole[..whole.len() - 1]);
    }

    #[test]
    fn generated_image_persists_updates_and_salvages() {
        let doc = SessionDoc::init("images").unwrap();
        let mut writer = SegmentWriter::begin(&doc, "a", "owner", 1).unwrap();
        let mut parts = vec![];
        let event = AgentEvent::GeneratedImage {
            id: "i:image".into(),
            path: "/uploads/a.png".into(),
            name: "generated.png".into(),
            mime_type: "image/png".into(),
        };
        fold_event_into_parts(&mut parts, &event);
        writer.sync(&parts).unwrap();
        if let MessagePart::Image { path, .. } = &mut parts[0] {
            *path = "/uploads/b.png".into();
        }
        writer.sync(&parts).unwrap();
        assert_eq!(doc.read_entries().unwrap()[0].parts, parts);
        let imported = LoroDoc::new();
        imported.import(&doc.export_snapshot().unwrap()).unwrap();
        let loaded = SessionDoc::from_doc(imported);
        assert_eq!(loaded.read_entries().unwrap()[0].parts, parts);
        let valid = serde_json::json!({"kind":"image", "id":"i", "path":"/uploads/i.png", "name":"i.png", "mimeType":"image/png", "isError":42});
        assert!(matches!(
            salvage_part(&valid, "a", 0),
            Some(MessagePart::Image { .. })
        ));
        for bad in [
            serde_json::json!({"kind":"image", "id":"i"}),
            serde_json::json!({"kind":"image", "id":"i", "path":"/x", "name":"x", "mimeType":"image/svg+xml"}),
        ] {
            assert!(matches!(
                from_doc_part(serde_json::from_value(bad.clone()).unwrap()),
                MessagePart::Error { .. }
            ));
            assert!(matches!(
                salvage_part(&bad, "a", 0),
                Some(MessagePart::Error { .. })
            ));
        }
    }

    #[test]
    fn visual_round_trips_and_degrades_without_a_path() {
        let doc = SessionDoc::init("visuals").unwrap();
        let mut writer = SegmentWriter::begin(&doc, "a", "owner", 1).unwrap();
        let mut parts = vec![];
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Visual {
                id: "v:1".into(),
                path: "/uploads/v-1-visual.luau".into(),
                title: "Latency by region".into(),
            },
        );
        writer.sync(&parts).unwrap();
        let imported = LoroDoc::new();
        imported.import(&doc.export_snapshot().unwrap()).unwrap();
        let loaded = SessionDoc::from_doc(imported);
        assert_eq!(loaded.read_entries().unwrap()[0].parts, parts);
        assert!(matches!(
            from_doc_part(
                serde_json::from_value(serde_json::json!({"kind":"visual", "id":"v", "name":"t"}))
                    .unwrap()
            ),
            MessagePart::Error { .. }
        ));
        assert!(matches!(
            from_doc_part(
                serde_json::from_value(serde_json::json!({"kind":"visual", "id":"v", "path":"/p"}))
                    .unwrap()
            ),
            MessagePart::Visual { .. }
        ));
    }

    fn user_entry(id: &str, text: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text {
                id: "t0".into(),
                text: text.into(),
            }],
            created_at: 1,
            device_id: "dev-a".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        }
    }

    #[test]
    fn round_trips_message_entries() {
        let doc = SessionDoc::init("chat-1").unwrap();
        doc.push_message(&user_entry("m1", "hello")).unwrap();
        let entries = doc.read_entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "m1");
        assert_eq!(
            entries[0].parts,
            vec![MessagePart::Text {
                id: "t0".into(),
                text: "hello".into()
            }]
        );
        assert_eq!(doc.chat_id().as_deref(), Some("chat-1"));
    }

    #[test]
    fn a_turn_counts_its_duration_from_when_it_really_began() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let doc = SessionDoc::init("c1").unwrap();
        let mut w = SegmentWriter::begin(&doc, "e1", "dev", now - 5_000).unwrap();
        w.count_duration_from(now - 60_000);
        w.count_duration_from(now - 1_000);
        w.finish(&[], MessageStatus::Complete).unwrap();
        let entry = &doc.read_entries().unwrap()[0];
        assert_eq!(entry.created_at, now - 5_000, "the entry's own time is kept");
        let duration = entry.duration_ms.unwrap();
        assert!((60_000..65_000).contains(&duration), "{duration}");
    }

    #[test]
    fn todo_status_survives_the_doc_and_refreshes_in_place() {
        use zeron_proto::{TodoItem, TodoStatus};
        let todo = |items: Vec<TodoItem>| MessagePart::Tool {
            id: zeron_proto::LIVE_PLAN_TOOL_ID.into(),
            call: ToolCall::Todo { items },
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
        };
        let doc = SessionDoc::init("c1").unwrap();
        let mut w = SegmentWriter::begin(&doc, "e1", "dev", 1).unwrap();
        let first = todo(vec![
            TodoItem::new("read", TodoStatus::InProgress),
            TodoItem::new("fix", TodoStatus::Pending),
        ]);
        w.sync(std::slice::from_ref(&first)).unwrap();
        assert_eq!(doc.read_entries().unwrap()[0].parts, vec![first]);
        let second = todo(vec![
            TodoItem::new("read", TodoStatus::Completed),
            TodoItem::new("fix", TodoStatus::InProgress),
        ]);
        w.sync(std::slice::from_ref(&second)).unwrap();
        let entries = doc.read_entries().unwrap();
        assert_eq!(entries[0].parts, vec![second]);
    }

    #[test]
    fn legacy_todo_part_without_status_still_reads() {
        let part: DocPartJson = serde_json::from_value(serde_json::json!({
            "id": "t", "kind": "tool", "isError": false,
            "call": { "kind": "todo", "items": [
                { "text": "a", "done": true }, { "text": "b", "done": false }
            ]}
        }))
        .unwrap();
        let MessagePart::Tool {
            call: ToolCall::Todo { items },
            ..
        } = from_doc_part(part)
        else {
            panic!("a legacy todo part must still decode");
        };
        assert_eq!(items[0].status(), zeron_proto::TodoStatus::Completed);
        assert_eq!(items[1].status(), zeron_proto::TodoStatus::Pending);
    }

    #[test]
    fn segment_sync_persists_subagent_chip_fields_on_live_parts() {
        let doc = SessionDoc::init("c1").unwrap();
        let mut w = SegmentWriter::begin(&doc, "e1", "dev", 1).unwrap();
        let mut part = MessagePart::Tool {
            id: "call_alpha".into(),
            call: zeron_proto::ToolCall::Unknown {
                name: "Agent: alpha".into(),
                input: None,
            },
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
        };
        w.sync(std::slice::from_ref(&part)).unwrap();
        if let MessagePart::Tool {
            subagent_ref,
            subagent_status,
            subagent_tail,
            ..
        } = &mut part
        {
            *subagent_ref = Some("c1--sub--call_alpha".into());
            *subagent_status = Some(SubagentStatus::Running);
            *subagent_tail = Some("scanning".into());
        }
        w.sync(std::slice::from_ref(&part)).unwrap();
        let entries = doc.read_entries().unwrap();
        match &entries[0].parts[0] {
            MessagePart::Tool {
                subagent_ref,
                subagent_status,
                subagent_tail,
                ..
            } => {
                assert_eq!(subagent_ref.as_deref(), Some("c1--sub--call_alpha"));
                assert_eq!(subagent_status, &Some(SubagentStatus::Running));
                assert_eq!(subagent_tail.as_deref(), Some("scanning"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn update_subagent_chip_refuses_non_spawn_parts() {
        let doc = SessionDoc::init("c1").unwrap();
        let mut w = SegmentWriter::begin(&doc, "e1", "dev", 1).unwrap();
        let tool = |id: &str, call: zeron_proto::ToolCall| MessagePart::Tool {
            id: id.into(),
            call,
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
        };
        let parts = vec![
            tool(
                "toolu_bash",
                zeron_proto::ToolCall::Exec {
                    command: "git clone …".into(),
                },
            ),
            tool(
                "toolu_spawn",
                zeron_proto::ToolCall::Unknown {
                    name: "Agent: scan".into(),
                    input: None,
                },
            ),
        ];
        w.sync(&parts).unwrap();
        assert!(doc.has_subagent_spawn("toolu_spawn"));
        assert!(!doc.has_subagent_spawn("toolu_bash"));
        assert!(!doc.has_subagent_spawn("toolu_elsewhere"));
        assert!(
            doc.update_subagent_chip(
                "toolu_spawn",
                Some("c1--sub--toolu_spawn"),
                Some("running"),
                None
            )
            .unwrap()
        );
        assert!(
            !doc.update_subagent_chip(
                "toolu_bash",
                Some("c1--sub--toolu_bash"),
                Some("done"),
                None
            )
            .unwrap()
        );
        let entries = doc.read_entries().unwrap();
        match &entries[0].parts[0] {
            MessagePart::Tool {
                subagent_ref,
                subagent_status,
                ..
            } => {
                assert!(subagent_ref.is_none());
                assert!(subagent_status.is_none());
            }
            other => panic!("{other:?}"),
        }
        match &entries[0].parts[1] {
            MessagePart::Tool { subagent_ref, .. } => {
                assert_eq!(subagent_ref.as_deref(), Some("c1--sub--toolu_spawn"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn resolve_input_stamps_the_part_in_place() {
        let input = |id: &str| MessagePart::Input {
            id: id.into(),
            request_id: id.into(),
            questions: vec![],
            resolved: false,
            answers: None,
        };
        let doc = SessionDoc::init("chat-1").unwrap();
        doc.push_message(&SessionMessageEntry {
            id: "m1".into(),
            role: MessageRole::Assistant,
            parts: vec![input("r1"), input("r2")],
            created_at: 1,
            device_id: "dev-a".into(),
            status: Some(MessageStatus::Aborted),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
        let picked = vec![zeron_proto::UserInputAnswer {
            question_id: "q".into(),
            labels: vec!["B".into()],
        }];
        assert!(!doc.resolve_input("nope", &picked).unwrap());
        assert!(doc.resolve_input("r1", &picked).unwrap());
        assert!(doc.resolve_input("r2", &[]).unwrap());
        let entries = doc.read_entries().unwrap();
        assert!(matches!(
            &entries[0].parts[0],
            MessagePart::Input { resolved: true, answers: Some(a), .. } if *a == picked
        ));
        assert!(matches!(
            &entries[0].parts[1],
            MessagePart::Input { resolved: true, answers: Some(a), .. } if a.is_empty()
        ));
    }

    #[test]
    fn input_answers_round_trip_and_old_parts_read_as_unrecorded() {
        let answered = MessagePart::Input {
            id: "r1".into(),
            request_id: "r1".into(),
            questions: vec![],
            resolved: true,
            answers: Some(vec![zeron_proto::UserInputAnswer {
                question_id: "q".into(),
                labels: vec!["Deep dive".into()],
            }]),
        };
        let doc = SessionDoc::init("chat-1").unwrap();
        doc.push_message(&SessionMessageEntry {
            id: "m1".into(),
            role: MessageRole::Assistant,
            parts: vec![answered.clone()],
            created_at: 1,
            device_id: "dev-a".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
        assert_eq!(doc.read_entries().unwrap()[0].parts[0], answered);
        let legacy = from_doc_part(DocPartJson {
            id: "r0".into(),
            kind: "input".into(),
            questions: Some(serde_json::json!([])),
            resolved: Some(true),
            ..Default::default()
        });
        assert!(matches!(legacy, MessagePart::Input { answers: None, .. }));
    }

    #[test]
    fn snapshot_round_trips_between_docs() {
        let doc = SessionDoc::init("chat-1").unwrap();
        doc.push_message(&user_entry("m1", "hello")).unwrap();
        let bytes = doc.export_snapshot().unwrap();

        let other = LoroDoc::new();
        other.import(&bytes).unwrap();
        let restored = SessionDoc::from_doc(other);
        assert_eq!(
            restored.read_entries().unwrap(),
            doc.read_entries().unwrap()
        );
    }

    #[test]
    fn two_peers_converge_on_concurrent_inserts() {
        let a = SessionDoc::init("chat-1").unwrap();
        let b = SessionDoc::from_doc({
            let d = LoroDoc::new();
            d.import(&a.export_snapshot().unwrap()).unwrap();
            d
        });
        a.push_message(&user_entry("m-a", "from a")).unwrap();
        b.push_message(&user_entry("m-b", "from b")).unwrap();

        let a_update = a
            .doc()
            .export(ExportMode::updates(&b.doc().oplog_vv()))
            .unwrap();
        let b_update = b
            .doc()
            .export(ExportMode::updates(&a.doc().oplog_vv()))
            .unwrap();
        b.doc().import(&a_update).unwrap();
        a.doc().import(&b_update).unwrap();

        let ea = a.read_entries().unwrap();
        let eb = b.read_entries().unwrap();
        assert_eq!(ea, eb);
        assert_eq!(ea.len(), 2);
    }

    #[test]
    fn tool_preview_paths_round_trip_through_the_doc() {
        let doc = SessionDoc::init("previews").unwrap();
        let mut writer = SegmentWriter::begin(&doc, "a1", "dev", 1).unwrap();
        let mut folded = Vec::new();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolCall {
                id: "t".into(),
                call: ToolCall::ReadFile {
                    path: "/tmp/shots/1.png".into(),
                },
            },
        );
        writer.sync(&folded).unwrap();
        fold_event_into_parts(
            &mut folded,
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
        writer.finish(&folded, MessageStatus::Complete).unwrap();
        let entries = doc.read_entries().unwrap();
        match &entries[0].parts[0] {
            MessagePart::Tool { preview_paths, .. } => {
                assert_eq!(preview_paths, &vec!["/uploads/abc-image.png".to_string()]);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn segment_writer_streams_text_incrementally() {
        let doc = SessionDoc::init("chat-1").unwrap();
        let mut writer = SegmentWriter::begin(&doc, "a1", "dev-a", 5).unwrap();

        let mut folded = Vec::new();
        fold_event_into_parts(&mut folded, &AgentEvent::TextDelta { text: "Hel".into() });
        writer.sync(&folded).unwrap();
        fold_event_into_parts(&mut folded, &AgentEvent::TextDelta { text: "lo".into() });
        writer.sync(&folded).unwrap();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolCall {
                id: "tool-1".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
            },
        );
        writer.sync(&folded).unwrap();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolResult {
                id: "tool-1".into(),
                is_error: false,
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            },
        );
        writer.sync(&folded).unwrap();
        writer.finish(&folded, MessageStatus::Complete).unwrap();

        let entries = doc.read_entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, Some(MessageStatus::Complete));
        assert!(
            entries[0].duration_ms.is_some(),
            "finish stamps how long the turn ran"
        );
        assert_eq!(entries[0].parts.len(), 2);
        match &entries[0].parts[0] {
            MessagePart::Text { text, .. } => assert_eq!(text, "Hello"),
            other => panic!("unexpected {other:?}"),
        }
        match &entries[0].parts[1] {
            MessagePart::Tool {
                resolved, is_error, ..
            } => {
                assert!(*resolved);
                assert!(!*is_error);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn segment_writer_streams_reasoning_incrementally() {
        let doc = SessionDoc::init("chat-r").unwrap();
        let mut writer = SegmentWriter::begin(&doc, "a1", "dev-a", 5).unwrap();

        let mut folded = Vec::new();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ReasoningDelta {
                text: "let me ".into(),
            },
        );
        writer.sync(&folded).unwrap();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ReasoningDelta {
                text: "think".into(),
            },
        );
        writer.sync(&folded).unwrap();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::TextDelta {
                text: "Done".into(),
            },
        );
        writer.sync(&folded).unwrap();
        writer.finish(&folded, MessageStatus::Complete).unwrap();

        let entries = doc.read_entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].parts.len(), 2);
        match &entries[0].parts[0] {
            MessagePart::Reasoning { id, text } => {
                assert_eq!(id, "r0");
                assert_eq!(text, "let me think");
            }
            other => panic!("unexpected {other:?}"),
        }
        match &entries[0].parts[1] {
            MessagePart::Text { text, .. } => assert_eq!(text, "Done"),
            other => panic!("unexpected {other:?}"),
        }

        let value = doc.doc.get_deep_value().to_json_value();
        let part = &value["messages"][0]["parts"][0];
        assert_eq!(part["kind"], "reasoning");
        assert_eq!(part["reasoning"], "let me think");
        assert!(part.get("text").is_none(), "{part:?}");
    }

    #[test]
    fn segment_writer_round_trips_stripped_tool_fields() {
        let doc = SessionDoc::init("chat-2").unwrap();
        let mut writer = SegmentWriter::begin(&doc, "a1", "dev-a", 5).unwrap();

        let mut folded = Vec::new();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolCall {
                id: "t1".into(),
                call: ToolCall::EditFile {
                    path: "/w/a.rs".into(),
                    old_string: None,
                    new_string: None,
                },
            },
        );
        writer.sync(&folded).unwrap();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolResult {
                id: "t1".into(),
                is_error: false,
                output: Some("total 0\nmore lines".into()),
                diff: Some(zeron_proto::ToolDiff {
                    path: "/w/a.rs".into(),
                    old_text: Some("old\n".into()),
                    new_text: "new\n".into(),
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
        crate::parts::apply_sidecar_refs("chat-2", &mut folded);
        writer.sync(&folded).unwrap();
        writer.finish(&folded, MessageStatus::Complete).unwrap();

        let entries = doc.read_entries().unwrap();
        match &entries[0].parts[0] {
            MessagePart::Tool {
                output,
                output_ref,
                output_bytes,
                diff,
                diff_ref,
                diff_stats,
                ..
            } => {
                assert_eq!(output.as_deref(), None);
                assert_eq!(output_ref.as_deref(), None);
                assert_eq!(*output_bytes, None);
                assert!(diff.is_none(), "no inline diff text in the doc");
                assert_eq!(diff_ref.as_deref(), Some("chat-2/t1.diff"));
                let stats = diff_stats.as_ref().expect("stats survive");
                assert_eq!(stats[0].path, "/w/a.rs");
                assert_eq!((stats[0].additions, stats[0].deletions), (1, 1));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_command_tail_round_trips_through_the_doc() {
        let doc = SessionDoc::init("chat-4").unwrap();
        let mut writer = SegmentWriter::begin(&doc, "a1", "dev-a", 5).unwrap();
        let mut folded = Vec::new();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolCall {
                id: "c1".into(),
                call: ToolCall::Exec {
                    command: "cargo test".into(),
                },
            },
        );
        writer.sync(&folded).unwrap();
        let full: String = (1..=80).map(|i| format!("line {i}\n")).collect();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolResult {
                image_payloads: Vec::new(),
                preview_paths: Vec::new(),
                id: "c1".into(),
                is_error: true,
                output: Some(full.clone()),
                diff: None,
                exit_code: Some(101),
            },
        );
        writer.sync(&folded).unwrap();
        writer.finish(&folded, MessageStatus::Complete).unwrap();
        let entries = doc.read_entries().unwrap();
        match &entries[0].parts[0] {
            MessagePart::Tool {
                output: Some(tail),
                output_bytes,
                exit_code,
                output_truncated,
                output_lines,
                is_error,
                ..
            } => {
                assert!(*is_error);
                assert_eq!(*exit_code, Some(101));
                assert!(*output_truncated);
                assert_eq!(*output_bytes, Some(full.len() as u64));
                assert_eq!(tail.lines().count(), crate::parts::COMMAND_TAIL_MAX_LINES);
                assert_eq!(*output_lines, Some(80));
                assert!(tail.ends_with("line 80"));
            }
            other => panic!("unexpected {other:?}"),
        }
        let snapshot = doc.export_snapshot().unwrap();
        let replica = loro::LoroDoc::new();
        replica.import(&snapshot).unwrap();
        let entries = SessionDoc::from_doc(replica).read_entries().unwrap();
        assert!(matches!(
            &entries[0].parts[0],
            MessagePart::Tool {
                exit_code: Some(101),
                output_truncated: true,
                output_lines: Some(80),
                ..
            }
        ));
    }

    #[test]
    fn a_review_round_trips_through_the_doc() {
        use zeron_proto::{ToolReview, ToolReviewStatus};
        let doc = SessionDoc::init("chat-5").unwrap();
        let mut writer = SegmentWriter::begin(&doc, "a1", "dev-a", 5).unwrap();
        let mut folded = Vec::new();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolCall {
                id: "c1".into(),
                call: ToolCall::Exec {
                    command: "rm -rf ~/x".into(),
                },
            },
        );
        writer.sync(&folded).unwrap();
        for status in [ToolReviewStatus::Reviewing, ToolReviewStatus::Denied] {
            fold_event_into_parts(
                &mut folded,
                &AgentEvent::ToolReviewed {
                    id: "c1".into(),
                    review: ToolReview {
                        status,
                        risk: Some("high".into()),
                        reason: Some("outside the workspace".into()),
                    },
                },
            );
            writer.sync(&folded).unwrap();
        }
        writer.finish(&folded, MessageStatus::Complete).unwrap();
        let snapshot = doc.export_snapshot().unwrap();
        let replica = loro::LoroDoc::new();
        replica.import(&snapshot).unwrap();
        for entries in [
            doc.read_entries().unwrap(),
            SessionDoc::from_doc(replica).read_entries().unwrap(),
        ] {
            match &entries[0].parts[0] {
                MessagePart::Tool {
                    review: Some(review),
                    ..
                } => {
                    assert_eq!(review.status, ToolReviewStatus::Denied);
                    assert_eq!(review.risk.as_deref(), Some("high"));
                    assert_eq!(review.reason.as_deref(), Some("outside the workspace"));
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn pre_strip_doc_parts_still_round_trip() {
        let doc = SessionDoc::init("chat-3").unwrap();
        doc.push_message(&SessionMessageEntry {
            id: "m1".into(),
            role: MessageRole::Assistant,
            parts: vec![MessagePart::Tool {
                id: "t1".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
                is_error: false,
                resolved: true,
                output: Some("full inline output\nline 2".into()),
                diff: Some(zeron_proto::ToolDiff {
                    path: "/w/a.rs".into(),
                    old_text: Some("old".into()),
                    new_text: "new".into(),
                    start_line: None,
                    truncated: false,
                    total_additions: None,
                    total_deletions: None,
                }),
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
            }],
            created_at: 1,
            device_id: "dev-a".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
        let entries = doc.read_entries().unwrap();
        match &entries[0].parts[0] {
            MessagePart::Tool { output, diff, .. } => {
                assert_eq!(output.as_deref(), Some("full inline output\nline 2"));
                assert_eq!(diff.as_ref().unwrap().new_text, "new");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn set_message_status_stamps_existing_entry() {
        let doc = SessionDoc::init("chat-1").unwrap();
        let mut entry = user_entry("m1", "hello");
        entry.role = MessageRole::Assistant;
        entry.status = Some(MessageStatus::Streaming);
        doc.push_message(&entry).unwrap();

        assert!(
            doc.set_message_status("m1", MessageStatus::Aborted)
                .unwrap()
        );
        assert!(
            !doc.set_message_status("nope", MessageStatus::Aborted)
                .unwrap()
        );
        let entries = doc.read_entries().unwrap();
        assert_eq!(entries[0].status, Some(MessageStatus::Aborted));
    }

    #[test]
    fn command_queue_and_outcome_round_trip() {
        use crate::commands::{SessionCommandPayload, SessionCommandStatus};
        let doc = SessionDoc::init("chat-1").unwrap();
        let entry = SessionCommandEntry {
            id: "c1".into(),
            payload: SessionCommandPayload::Steer { injected: None,
                prompt: "focus".into(),
                message_id: None,
            },
            issued_by: "dev-b".into(),
            issued_at: 10,
            based_on: None,
            expires_at: None,
            status: SessionCommandStatus::Pending,
            resolution: None,
        };
        doc.queue_command(&entry).unwrap();
        doc.set_command_status("c1", SessionCommandStatus::Applied, None)
            .unwrap();
        let commands = doc.read_commands().unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].status, SessionCommandStatus::Applied);
        assert_eq!(commands[0].payload, entry.payload);
    }

    #[test]
    fn tail_materializes_last_n_joined() {
        let doc = SessionDoc::init("chat-1").unwrap();
        for i in 0..5 {
            doc.push_message(&user_entry(&format!("m{i}"), &format!("msg {i}")))
                .unwrap();
        }
        let tail = materialize_tail(&doc, 99, 2).unwrap();
        assert_eq!(tail.total_messages, 5);
        assert_eq!(tail.messages.len(), 2);
        assert_eq!(tail.messages[1].id, "m4");
        assert_eq!(tail.chat_id, "chat-1");
    }

    #[test]
    fn malformed_entries_salvage_instead_of_vanishing() {
        let v = serde_json::json!({
            "role": "assistant",
            "createdAt": 123,
            "parts": [
                { "id": "p1", "text": "still readable" },
                { "opaque": true },
                { "id": "p3", "kind": "text", "text": "well-formed" }
            ]
        });
        let entry = entry_from_json(v.clone()).expect("salvaged");
        assert!(
            entry.id.starts_with("recovered-"),
            "deterministic stand-in id"
        );
        let again = entry_from_json(v).expect("salvaged again");
        assert_eq!(entry.id, again.id, "recovered id is stable across reads");
        assert_eq!(entry.role, MessageRole::Assistant);
        assert_eq!(entry.created_at, 123);
        assert_eq!(
            entry.parts.len(),
            2,
            "text parts survive, contentless part dropped"
        );
        match &entry.parts[0] {
            MessagePart::Text { text, .. } => assert_eq!(text, "still readable"),
            other => panic!("unexpected {other:?}"),
        }

        let v = serde_json::json!({
            "role": "assistant",
            "createdAt": 1,
            "parts": [ { "id": "t1", "call": { "kind": "exec", "command": "ls" }, "output": "x" } ]
        });
        let entry = entry_from_json(v).expect("salvaged");
        assert!(matches!(
            &entry.parts[0],
            MessagePart::Tool { resolved: true, .. }
        ));

        assert!(entry_from_json(serde_json::json!("garbage")).is_err());
        assert!(entry_from_json(serde_json::json!(42)).is_err());

        let v = serde_json::json!({
            "id": "m1", "role": "user", "createdAt": 5, "deviceId": "d",
            "parts": [ { "id": "p", "kind": "text", "text": "hi" } ]
        });
        let entry = entry_from_json(v).expect("strict");
        assert_eq!(entry.id, "m1");
    }
}

#[cfg(test)]
mod context_usage_tests {
    use super::*;
    #[test]
    fn context_snapshot_survives_remote_import_restart_and_rebuild() {
        let host = SessionDoc::init("context-chat").unwrap();
        assert_eq!(host.context_usage(), None);
        host.update_context_usage(Some(150_000), Some(200_000))
            .unwrap();
        let replica = SessionDoc::from_doc(LoroDoc::new());
        replica
            .doc()
            .import(&host.export_snapshot().unwrap())
            .unwrap();
        assert_eq!(replica.context_usage(), host.context_usage());
        let version = host.doc().oplog_vv();
        host.update_context_usage(Some(0), Some(0)).unwrap();
        replica
            .doc()
            .import(&host.doc().export(ExportMode::updates(&version)).unwrap())
            .unwrap();
        assert_eq!(
            replica.context_usage(),
            Some(zeron_proto::ContextUsage {
                tokens: Some(0),
                window: Some(200_000)
            })
        );
        host.update_context_usage(None, Some(1_000_000)).unwrap();
        assert_eq!(host.context_usage().unwrap().tokens, Some(0));
        let rebuilt = crate::rebuild_thin_doc(&host).unwrap().doc;
        assert_eq!(rebuilt.context_usage(), host.context_usage());
        rebuilt.clear_context_usage().unwrap();
        assert_eq!(rebuilt.context_usage(), None);
    }
}
