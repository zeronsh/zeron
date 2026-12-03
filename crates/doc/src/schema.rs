//! Session doc schema over `loro` — Rust port of `packages/session-doc/src/schema.ts`.
//!
//! Container layout (MUST stay shape-compatible with the TS edge/tail materializer):
//! - `meta`:     LoroMap  { chatId: string, schemaVersion: number }         (host-only writer)
//! - `messages`: LoroList of LoroMap {
//!   id, role, parts: LoroList<part map>, createdAt, deviceId, status?,
//!   continuationOf?, durationMs? }
//! - `commands`: LoroList of LoroMap {
//!   id, kind, payload(json), issuedBy, issuedAt, basedOn?, expiresAt?, status, resolution? }
//! - `queue`:    LoroMovableList of LoroMap {
//!   id, text, attachments?, issuedBy, issuedAt, editedAt? }        (any device writes)
//!
//! Part maps: { id, kind: "text"|"reasoning"|"tool"|"input"|"error"|"image", text?: LoroText,
//! reasoning?: LoroText, call?: json, isError?, questions?: json, resolved?, message? }.
//! Text bodies are **LoroText** so streaming appends RLE-merge (1.03x oplog overhead vs
//! 125x for whole-value rewrites).

use loro::{ExportMode, LoroDoc, LoroError, LoroList, LoroMap, LoroText, LoroValue, ToJson};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::commands::{SessionCommandEntry, SessionCommandStatus};
use crate::constants::{SESSION_SCHEMA_VERSION, TAIL_MESSAGE_COUNT};
use crate::parts::{MessagePart, MessageStatus, SubagentStatus};

/// The plugins' sends a chat keeps a record of (`SessionDoc::sent_by`).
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

/// One entry in the doc's `messages` list (`SessionMessageEntry` in TS).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMessageEntry {
    pub id: String,
    pub role: MessageRole,
    pub parts: Vec<MessagePart>,
    /// Epoch millis.
    pub created_at: i64,
    pub device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<MessageStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_of: Option<String>,
    /// Wall-clock length of this assistant turn, stamped when the segment
    /// finishes. Absent on user rows, live streams, and docs written before
    /// the field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
}

/// The doc-resident flat part map (`DocMessagePart` in TS). Distinct from the app-layer
/// [`MessagePart`]: input parts key on their request id, error parts store `message`.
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
    /// Thinking body for `kind: "reasoning"` (additive). Deliberately NOT the
    /// `text` field: old readers' unknown-kind fallback renders `text` as
    /// prose, so reasoning riding `text` would leak raw thinking into old
    /// transcripts; on this field they degrade to an invisible empty part.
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
    /// What an input part's questions were answered (additive): presence is
    /// the record — `[]` when they closed unanswered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answers: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    /// Fork seam (`kind: "fork"`, additive): the chat the history above was
    /// copied from, and its title at the time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_title: Option<String>,
    /// Provider switch seam (`kind: "switch"`, additive): display names of
    /// the provider before and after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to_provider: Option<String>,
    /// Harness slugs of the same two providers, for their logos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from_harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to_harness: Option<String>,
    /// Crew reports (`kind: "crewReports"`, additive): the reports as JSON.
    /// Read leniently, one report at a time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reports: Option<serde_json::Value>,
    /// An engine message's kind and ids (`kind: "injected"`, additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    injected: Option<serde_json::Value>,
    /// Tool output summary (additive — absent on old rows and old writers;
    /// pre-strip writers stored up to 4KB of capped output here).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output: Option<String>,
    /// Capped inline tool diff (additive; pre-strip writers only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diff: Option<serde_json::Value>,
    /// Sidecar key of the full output (additive, docs/chat2-sync.md A1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_ref: Option<String>,
    /// Full-output byte length (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_bytes: Option<u64>,
    /// Sidecar key of the full diff JSON (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diff_ref: Option<String>,
    /// Per-file diff stats (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diff_stats: Option<serde_json::Value>,
    /// Subagent doc/blob ref carried by a spawn chip (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subagent_ref: Option<String>,
    /// Subagent lifecycle ("running"/"done"/"failed", additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subagent_status: Option<String>,
    /// One-line live tail of the subagent's output (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subagent_tail: Option<String>,
    /// Uploads copies of images embedded in a tool result (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview_paths: Option<Vec<String>>,
    /// A command's exit status (additive; command tools only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    /// `output` is the END of a longer command output (additive; written
    /// only when true): the UI says earlier output was trimmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_truncated: Option<bool>,
    /// Lines in the whole command output (additive; only with
    /// `outputTruncated`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_lines: Option<u64>,
    /// The agent's own reviewer's verdict on the call (additive; Auto).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    review: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chats: Option<Vec<String>>,
    /// True when authenticated CLI privacy suppression applies to this tool
    /// part (additive; older readers ignore it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    privacy_suppressed: Option<bool>,
    /// Host-minted unique execution key binding this tool part to its exact
    /// journal exchange and output-release policy record (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    execution_key: Option<String>,
}

/// App parts → doc part json (mirror of `toDocParts`).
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
        // The script path and title ride `path` and `name`.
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
            // TS shape parity: `isError` is written only once the tool result arrived;
            // its presence IS the resolution marker.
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

/// Doc part json → app part (mirror of `fromDocParts`; malformed degrades to empty text).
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

/// One provider's own session in a chat that changed provider (see
/// [`SessionDoc::provider_sessions`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSessionMark {
    pub session_id: String,
    /// Where the provider created the session; resume is cwd-gated.
    #[serde(default)]
    pub cwd: String,
    /// The last transcript entry this session has seen. Everything after it
    /// ran elsewhere and is owed to the session when the chat comes back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
}

/// A list's items as last read, by their containers
/// ([`SessionDoc::read_entries_cached`]): `None` for one that didn't parse.
pub struct ListCache<T> {
    /// Each item, and roughly what it holds in bytes.
    items: std::collections::HashMap<loro::ContainerID, (Option<T>, usize)>,
    /// All items' bytes, roughly (the engine's memory budget counts them).
    bytes: usize,
    /// The doc's version (state frontiers) the items were read at.
    read_at: Option<loro::Frontiers>,
    /// Items read from the doc (not the cache), all told.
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

/// Roughly what a value holds once parsed, in bytes.
fn json_bytes(value: &serde_json::Value) -> usize {
    use serde_json::Value;
    match value {
        Value::String(s) => 24 + s.len(),
        Value::Array(items) => 24 + items.iter().map(json_bytes).sum::<usize>(),
        Value::Object(fields) => 48 + fields.iter().map(|(k, v)| 24 + k.len() + json_bytes(v)).sum::<usize>(),
        _ => 16,
    }
}

/// Transcript entries as last read ([`SessionDoc::read_entries_cached`]).
pub type EntryCache = ListCache<std::sync::Arc<SessionMessageEntry>>;

/// The items of a root list (`messages`, `commands`) changed since a cache
/// was filled, from the doc's change events.
#[derive(Default, Debug)]
pub struct EntryChanges {
    pub ids: std::collections::HashSet<loro::ContainerID>,
    /// Anything may have changed: read every entry again.
    pub all: bool,
    /// The doc's version the latest observed change brought it to: every
    /// change up to it is in `ids`. Exact for changes made through
    /// [`SessionDoc::commit`] and its imports, which hold the doc's change
    /// lock until their events are delivered, so no other change is in
    /// flight when the callback reads the version. (Loro itself delivers a
    /// local commit's events after releasing its own lock.)
    pub at: Option<loro::Frontiers>,
}

impl EntryChanges {
    pub fn all() -> Self {
        Self { ids: Default::default(), all: true, at: None }
    }

    /// Note the entries `event` touched. A change inside an entry has the
    /// entry's map second on its path; one to the list itself (an entry
    /// added, moved or removed) needs nothing: the list is walked on read,
    /// and an entry the cache hasn't seen is read then.
    pub fn observe(&mut self, event: &loro::event::DiffEvent<'_>) {
        self.observe_list(event, "messages");
    }

    /// [`Self::observe`] for the root list `root`.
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

/// One change at a time, through to its events: held by every
/// [`SessionDoc`] commit and import while Loro applies the change and
/// delivers its events (a local commit delivers them after releasing Loro's
/// own lock, so Loro alone doesn't keep two changes apart). Reentrant: a
/// subscriber may write.
#[derive(Default)]
struct ChangeLock {
    owner: std::sync::Mutex<(Option<std::thread::ThreadId>, usize)>,
    free: std::sync::Condvar,
}

struct ChangeGuard<'a>(&'a ChangeLock);

thread_local! {
    /// The docs this thread is importing into (by address): Loro holds a
    /// doc's transaction lock until its import's events are delivered, so a
    /// read of THAT doc from one of them mustn't ask Loro for its pending
    /// transaction (it would wait on that lock, held by this very thread).
    /// None can be pending then: Loro stops the transaction for the import.
    /// Any other doc is asked as ever.
    static IMPORTING: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Marks this thread as importing into a doc while it lives.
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

/// A session doc handle: typed access over a LoroDoc with the schema above.
pub struct SessionDoc {
    doc: LoroDoc,
    /// See `queue_row_guard` (queue.rs).
    pub(crate) queue_rows: std::sync::Mutex<()>,
    /// [`Self::read_entries`]' entries as last read, and the ones the doc's
    /// change events say changed since: a read costs what changed, not a
    /// long chat's every entry.
    entry_cache: std::sync::Mutex<EntryCache>,
    entry_changes: std::sync::Arc<std::sync::Mutex<EntryChanges>>,
    /// The same for [`Self::read_commands`] (the drain reads it every pass).
    command_cache: std::sync::Mutex<ListCache<SessionCommandEntry>>,
    command_changes: std::sync::Arc<std::sync::Mutex<EntryChanges>>,
    /// Whether read entries are kept (`set_keep_read_cache`): off, every
    /// read reads them all and keeps nothing.
    keep_entries: std::sync::atomic::AtomicBool,
    /// The kept entries' and commands' bytes, roughly: read without the
    /// caches' locks (the engine's eviction weighs every open chat).
    entry_bytes: std::sync::atomic::AtomicUsize,
    command_bytes: std::sync::atomic::AtomicUsize,
    change: ChangeLock,
    _entry_events: loro::Subscription,
}

impl SessionDoc {
    /// Wrap an existing doc (e.g. imported from a snapshot).
    pub fn from_doc(doc: LoroDoc) -> Self {
        let entry_changes = std::sync::Arc::new(std::sync::Mutex::new(EntryChanges::all()));
        let command_changes = std::sync::Arc::new(std::sync::Mutex::new(EntryChanges::all()));
        let (entries, commands) = (entry_changes.clone(), command_changes.clone());
        // (A clone of the doc in its own subscriber: the subscription is
        // dropped with this `SessionDoc`, and the clone with it.)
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

    /// Create + initialize a fresh doc for `chat_id` (host-only).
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

    /// Commit, holding the change lock until the commit's events are
    /// delivered (see [`ChangeLock`]). Every write to the doc commits so.
    pub fn commit(&self) {
        let _change = self.change.lock();
        LoroDoc::commit(&self.doc);
    }

    /// [`LoroDoc::import`], under the change lock.
    pub fn import(&self, bytes: &[u8]) -> Result<loro::ImportStatus, LoroError> {
        let _change = self.change.lock();
        let _importing = Importing::start(self);
        self.doc.import(bytes)
    }

    /// [`LoroDoc::import_with`], under the change lock.
    pub fn import_with(&self, bytes: &[u8], origin: &str) -> Result<loro::ImportStatus, LoroError> {
        let _change = self.change.lock();
        let _importing = Importing::start(self);
        self.doc.import_with(bytes, origin)
    }

    /// Changes made but not yet committed (none while this thread imports,
    /// where asking would wait on a lock this thread holds).
    fn pending_changes(&self) -> usize {
        if Importing::here(self) { 0 } else { self.doc.get_pending_txn_len() }
    }

    /// A single atomic value prevents tokens and capacity from tearing on sync.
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

    /// The provider session that received a fork's copied history — a side
    /// chat's bootstrap is owed to any other session it continues in.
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

    /// Whether this chat has ever changed provider. Its transcript then holds
    /// turns the current provider session never saw, so a fresh session is
    /// owed the history. A cheap meta read: the warm-send path checks it on
    /// every message, and must not decode the transcript to do so.
    pub fn provider_switched(&self) -> bool {
        matches!(
            self.doc.get_map("meta").get("providerSwitched"),
            Some(loro::ValueOrContainer::Value(LoroValue::Bool(true)))
        )
    }

    /// Who sent each message a plugin sent, by the message's (or queued
    /// row's) id: `{ plugin, name, kind, at }`. Kept beside the transcript,
    /// never in it (nothing shows it), the newest [`SENT_BY_KEPT`]. One
    /// atomic value so a synced reader never sees half a record.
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
            // The oldest (by its `at`) goes first.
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

    pub fn mark_provider_switched(&self) -> Result<(), DocError> {
        if !self.provider_switched() {
            self.doc.get_map("meta").insert("providerSwitched", true)?;
            self.commit();
        }
        Ok(())
    }

    /// Each provider's own session in a chat that changed provider, keyed by
    /// harness slug. Switching back resumes that session and hands it only
    /// the turns after its `seen` entry, so its native history (and the
    /// provider's prompt cache over it) stays intact. One atomic value so a
    /// synced reader never sees half a record.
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

    /// Insert a complete message entry (user/system messages, command-side inserts).
    /// Streaming assistant entries go through [`SegmentWriter`].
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

    /// [`push_message`](Self::push_message), but inserted before the last
    /// `from_end` entries of the messages list (clamped to its start).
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

    /// Read all entries (continuations NOT joined — see `join_continuation_entries`).
    ///
    /// Malformed entries are SKIPPED, not fatal: a torn intermediate state
    /// (an entry map imported before the update that fills its fields) or a
    /// peer on a newer schema must degrade to a missing row, never blank the
    /// whole transcript — one bad entry took down every publish for the chat
    /// (2026-07-31, "missing field `id`" during a multi-update import).
    ///
    /// Only the entries changed since the last read are read from the doc
    /// ([`Self::read_entries_cached`]); [`Self::read_entries_whole`] reads
    /// them all.
    pub fn read_entries(&self) -> Result<Vec<SessionMessageEntry>, DocError> {
        Ok(self.read_entries_shared()?.iter().map(|e| (**e).clone()).collect())
    }

    /// [`Self::read_entries`], each entry shared with the cache rather than
    /// copied: what a long chat's every commit reads.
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

    /// Whether read entries are kept between reads. The engine keeps them
    /// for a chat someone is showing (its every commit reads them), and not
    /// for one nobody is, so its transcript isn't held for nothing.
    pub fn set_keep_read_cache(&self, keep: bool) {
        self.keep_entries.store(keep, std::sync::atomic::Ordering::Release);
        if !keep {
            self.forget_cached_entries();
        }
    }

    /// Lets go of the kept entries: the next read reads them all.
    pub fn forget_cached_entries(&self) {
        let mut cache = self.entry_cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.clear();
        self.entry_bytes.store(0, std::sync::atomic::Ordering::Relaxed);
        self.entry_changes.lock().unwrap_or_else(|e| e.into_inner()).all = true;
    }

    /// What the kept entries and commands hold, roughly, in bytes.
    pub fn cached_bytes(&self) -> usize {
        self.entry_bytes.load(std::sync::atomic::Ordering::Relaxed)
            + self.command_bytes.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Entries this doc's [`Self::read_entries`] has read from the doc (not
    /// its cache), all told.
    pub fn entries_read(&self) -> usize {
        self.entry_cache.lock().unwrap_or_else(|e| e.into_inner()).reads
    }

    /// Lets go of the entries [`Self::read_entries`] keeps: the next read
    /// reads them all again. For a chat nobody is showing, whose reads are
    /// rare, so its transcript isn't held twice for nothing.
    pub fn drop_read_cache(&self) {
        self.forget_cached_entries();
    }

    /// Entries [`Self::read_entries`] keeps now.
    pub fn entries_cached(&self) -> usize {
        self.entry_cache.lock().unwrap_or_else(|e| e.into_inner()).items.len()
    }

    /// Every entry, read from the doc whole (no cache).
    pub fn read_entries_whole(&self) -> Result<Vec<SessionMessageEntry>, DocError> {
        // Materialize only the messages container — a whole-doc deep value
        // here also serialized the commands ledger on every 120ms commit tick.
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

    /// [`Self::read_entries`], paying only for the entries `changed` names
    /// (and any `cache` hasn't seen): the rest come from `cache`, which this
    /// leaves holding every entry read. A commit in a long chat then costs
    /// the entries it touched, not the transcript.
    ///
    /// `changed` must name every entry changed since `cache` was filled (see
    /// [`EntryChanges::observe`]); `changed.all` refills it whole.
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

    /// Root list `root`'s items, each parsed by `parse` from its deep value:
    /// those `changes` names, and those `cache` hasn't seen, read from the
    /// doc; the rest from `cache`, which is left holding them all (`keep`).
    ///
    /// The cache is trusted only for a doc whose every change up to now has
    /// been observed: no transaction pending, and either nothing changed
    /// since the cache was read or the latest observed change reached the
    /// doc's present version. A change landing during the read reads again;
    /// one that keeps landing gets a whole read (Loro's, in one go).
    fn read_list_cached<T: Clone>(
        &self,
        root: &str,
        cache: &mut ListCache<T>,
        changes: &std::sync::Mutex<EntryChanges>,
        keep: bool,
        parse: impl Fn(serde_json::Value) -> Option<T>,
    ) -> Vec<T> {
        for _ in 0..3 {
            // (Under the change lock: no change is between applying and
            // delivering its events, so `changes` holds every change up to
            // `now`.)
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
            // (It changed while being read: again, all of it.)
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
                // (A plain value, not a container: never written so; read
                // as the whole read does.)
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

    /// Read a bounded suffix directly from the containers, without expanding
    /// the full messages tree. For first paint only: the full watch must follow.
    /// Limits count parts rather than joined messages (one turn can have tens
    /// of thousands of parts). Never truncate a part's text or persisted data.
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
        // Preserve the joined id even when the first included segment's root
        // is outside the window, so its text rows survive the full reset.
        if let Some(first) = entries.first_mut()
            && let Some(root) = first.continuation_of.take()
        {
            first.id = root;
        }
        Ok(join_continuation_entries(entries))
    }

    /// The transcript's newest entries, each WHOLE and as [`Self::read_entries`]
    /// then [`join_continuation_entries`] give it, read from their containers
    /// without reading the rest of the list: up to `max_entries`, and only
    /// while the parts read stay within `max_parts` (one turn can have tens of
    /// thousands; none is read in part). A continuation comes only with its
    /// root (read on past `max_entries` to find it, a little way); one whose
    /// root lies further back is left out, as is an entry that can't be read.
    ///
    /// Unlike [`Self::read_opening_tail`], nothing here is cut short: a reader
    /// may take these entries for the transcript's own. What's left out comes
    /// with the whole read that must follow.
    pub fn read_newest_entries(
        &self,
        max_entries: usize,
        max_parts: usize,
    ) -> Result<Vec<SessionMessageEntry>, DocError> {
        use loro::{Container, ValueOrContainer};
        let messages = self.doc.get_list("messages");
        // How far back a continuation's root is looked for.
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
        // (A continuation without its root here would show as an entry of
        // its own; the whole read joins it into its root.)
        entries.retain(|e| e.continuation_of.as_ref().is_none_or(|root| roots.contains(root)));
        Ok(join_continuation_entries(entries))
    }

    /// Read the commands ledger.
    ///
    /// Same skip-not-fail policy as `read_entries`: any device can append
    /// here, and one malformed entry must not wedge command draining for the
    /// chat forever (an unparseable command can't be executed anyway).
    pub fn read_commands(&self) -> Result<Vec<SessionCommandEntry>, DocError> {
        // Each command read from the doc once, then again only when it
        // changes (`read_entries`' cache, for the ledger).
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

    /// Every command, read from the doc whole (no cache).
    pub fn read_commands_whole(&self) -> Result<Vec<SessionCommandEntry>, DocError> {
        // Container-scoped for the same reason as `read_entries`: the drain
        // loop runs this per tick and must not pay for the transcript.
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

    /// Append a command entry (rule 1: own entries only, append-only).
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

    /// Rule 2: host (or the issuing composer, for `cancelled`) writes an outcome.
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

    /// Stamp a terminal status on an existing message entry by id (recovery:
    /// abandoned `streaming` entries from a dead run are stamped `aborted`).
    /// Returns `false` when no entry with that id exists.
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

    /// Rewrite an existing entry's parts in place (an orchestrator's open
    /// "Crew updates" message gaining a report). Returns `false` when no
    /// entry has that id.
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

    /// Append an error part to an existing entry (crash recovery: the aborted
    /// entry must SAY why it ended — "Run interrupted by engine restart…" —
    /// not just truncate silently). Returns `false` when no entry matches.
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
            // Idempotent per part id (recovery may re-run on a crash loop).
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
                    message: message.to_string(),
                },
            )?;
            self.commit();
            return Ok(true);
        }
        Ok(false)
    }

    /// Mark the input part carrying `request_id` resolved with `answers`,
    /// wherever it lives (input parts store the request id as their part
    /// id). The live-run path resolves through the entry fold; this direct
    /// write is for answers to a question whose run already died — no fold
    /// owns the entry anymore. Empty `answers` record the questions closed
    /// unanswered. Returns `false` when no such part exists.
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

    /// Update a subagent SPAWN CHIP (a tool part) in place, wherever it
    /// lives: `resolved`-style stamping for the eager-done world, where the
    /// chip's entry is usually already finished by the time the background
    /// subagent produces its lifecycle. Searched from the NEWEST entry back
    /// (the chip belongs to a recent turn). `None` fields are left as-is.
    pub fn update_subagent_chip(
        &self,
        part_id: &str,
        subagent_ref: Option<&str>,
        status: Option<&str>,
        tail: Option<&str>,
    ) -> Result<bool, DocError> {
        // Genus gate: subagent lifecycle only ever lands on a SPAWN call.
        // Mis-keyed tagged traffic (a driver bug — claude's background shells
        // settled through the subagent subtype, 2026-08-20) must not decorate
        // an ordinary chip with a ref to a doc it never had.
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

    /// Whether `part_id` is one of this doc's subagent SPAWN chips, the only
    /// part a subagent doc may hang off (same lookup and gate as
    /// [`Self::update_subagent_chip`]).
    pub fn has_subagent_spawn(&self, part_id: &str) -> bool {
        self.newest_tool_part(part_id)
            .is_some_and(|part| is_spawn_part(&part))
    }

    /// The tool part with this id, searched from the NEWEST entry back.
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

    /// Redact previously committed `Tool` parts matching any host
    /// `execution_key` in `execution_keys` in place (replacing raw command
    /// arguments with `"zeron [redacted]"`, marking `privacySuppressed = true`,
    /// and stripping output/exit/diff fields). Commits once if any part changed.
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

    /// Export a snapshot (persistence) — `ExportMode::Snapshot`.
    pub fn export_snapshot(&self) -> Result<Vec<u8>, DocError> {
        self.export(ExportMode::Snapshot)
            .map_err(|e| DocError::Schema(e.to_string()))
    }

    /// [`LoroDoc::export`], under the change lock: an export commits what's
    /// pending first, and that commit's events are delivered under it too.
    pub fn export(&self, mode: ExportMode<'_>) -> Result<Vec<u8>, loro::LoroEncodeError> {
        let _change = self.change.lock();
        self.doc.export(mode)
    }
}

/// A tool part whose call is a subagent spawn ([`zeron_proto::ToolCall::is_subagent_spawn`]).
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

/// Append one part map to a parts list; text bodies become LoroText containers.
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
        // LoroText like `text`: reasoning streams token by token, and
        // whole-value rewrites cost ~125x the oplog of a text append.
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

/// Decode ONE `messages` entry map's deep JSON value (same strict-then-salvage
/// policy as [`SessionDoc::read_entries`]). The per-entry seam for viewers
/// that keep an incremental transcript mirror: they re-decode only the entry
/// maps a commit touched instead of materializing the whole list.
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
        // 2026-08-10 incident rule: a missing field must cost AT MOST what
        // the field carried — never the entry, never the transcript. Rooms
        // merge writes from every device and app version; one bad writer
        // (or one mangled export) blanking whole sessions for every reader
        // is exactly what tonight looked like.
        Err(strict_err) => salvage_entry(v, strict_err),
    }
}

/// Field-level salvage for entries the strict shape rejects. Missing
/// identity/attribution fields get deterministic stand-ins (content-hashed
/// id, so repeated reads and continuation joins stay stable); parts are
/// salvaged individually — a part missing `kind` is inferred from its
/// content shape, and only truly contentless parts are dropped.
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

/// Salvage one part whose strict `DocPartJson` parse failed: infer the kind
/// from the content shape (`text` → text part, parseable `call` → tool
/// part). `None` only when nothing renderable survives.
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

/// [`join_continuation_entries`] over shared entries: an entry without
/// continuations stays the same shared entry (nothing copied); a root that
/// has some is joined into a new one.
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
                    // Orphan continuation — surface as its own entry rather than dropping.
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

/// Render-time continuation join at the entry level (`joinContinuations` in TS):
/// concatenate continuation entries' parts onto their root, in list order.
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
                    // Orphan continuation — surface as its own entry rather than dropping.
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

/// Incremental streaming writer for one assistant entry.
///
/// Port of zeron's `DocSegmentWriter` diff discipline: called with the *folded* parts of the
/// live segment (from `fold_event_into_parts`) at each commit tick, it diffs against what's in
/// the doc and writes only the delta:
/// - trailing text growth → `LoroText` append (RLE-merged),
/// - new parts → pushed,
/// - tool call refresh / resolution / input resolution → in-place map updates.
///
/// Invariant relied upon: the fold only ever APPENDS parts or grows the trailing text; earlier
/// text never mutates. Tool/input parts may update fields in place.
pub struct SegmentWriter<'a> {
    doc: &'a SessionDoc,
    /// Index of this entry in the `messages` list.
    entry_index: usize,
    /// Mirror of what we've written so far (part id → app part).
    written: Vec<MessagePart>,
    created_at: i64,
    /// What `durationMs` counts from: `created_at`, or an earlier moment the
    /// turn really began ([`Self::count_duration_from`]).
    duration_from: i64,
}

impl<'a> SegmentWriter<'a> {
    /// Begin a streaming assistant entry: pushes the entry with `status: streaming`, no parts.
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

    /// Count this entry's `durationMs` from `started_at` (ms) rather than its
    /// `createdAt` — never from a later moment. A Cloud machine's setup entry
    /// opens the turn of the message that brought the machine up, and that
    /// turn began at the send: starting the machine is part of the work.
    pub fn count_duration_from(&mut self, started_at: i64) {
        if started_at > 0 && started_at < self.duration_from {
            self.duration_from = started_at;
        }
    }

    /// Reattach to a streaming entry a prior [`Self::begin`] pushed on the
    /// same doc, with the caller-held mirror of what was already written —
    /// the seam that lets a sink hold `(entry_index, written)` between
    /// coalesced flushes instead of a doc-borrowing writer.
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

    /// The state a later [`Self::resume`] needs.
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

    /// Diff `folded` (the full folded segment so far) into the doc.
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
                    // Trailing growth of a text-bodied part appends into its
                    // LoroText container instead of rewriting the map value.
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
                            // Field-level update (tool refresh/resolve, input resolve, or a
                            // non-append text rewrite, which the fold shouldn't produce —
                            // rewrite the part map fields defensively).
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

    /// Finish the stream: sync final parts, stamp a terminal status, and
    /// record how long the turn ran (`now - createdAt`).
    pub fn finish(self, folded: &[MessagePart], status: MessageStatus) -> Result<(), DocError> {
        self.finish_returning_state(folded, status).map(|_| ())
    }

    /// Like [`Self::finish`], returning `(entry_index, written)` so the caller
    /// can re-attach with [`Self::resume`] to reveal withheld parts once
    /// run-level privacy provenance settles.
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

/// In-place field refresh for tool/input parts (and defensive text rewrite).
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
        // Defensive path only — the fold never rewrites earlier text.
        if let Some(loro::ValueOrContainer::Container(loro::Container::Text(t))) = map.get("text") {
            t.update(text, Default::default())
                .map_err(|e| DocError::Schema(e.to_string()))?;
        }
    }
    if let Some(reasoning) = &doc_part.reasoning {
        // Same defensive rewrite for the reasoning body.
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

/// Tail sidecar shape (`SessionTail` in TS).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTail {
    pub chat_id: String,
    pub schema_version: u32,
    pub messages: Vec<SessionMessageEntry>,
    pub total_messages: usize,
    pub updated_at: i64,
}

/// Materialize the last-N joined messages (`materializeTail` in TS).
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

    /// A read on one thread while another commits never mixes the new list
    /// with old cached contents: whenever the doc stood still around a
    /// cached read and a whole read, they're the same.
    ///
    /// The writer works in rounds and waits for the reader between them, so
    /// every round gives the reader a still moment to compare (no clock
    /// decides how many), while its reads during the next round's commits
    /// still land in the window the slow subscriber opens.
    #[test]
    fn cached_reads_stay_whole_while_another_thread_commits() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::{Arc, Barrier};
        const ROUNDS: u64 = 300;
        // A slow subscriber ahead of the doc's own: each change's events
        // reach the cache's observer only after the change already shows,
        // the window a reader on another thread can fall into.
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
        // The last round the writer finished; it then waits at `next`.
        let finished = Arc::new(AtomicU64::new(0));
        let next = Arc::new(Barrier::new(2));
        let writer = {
            let (doc, finished, next) = (doc.clone(), finished.clone(), next.clone());
            std::thread::spawn(move || {
                for n in 1..=ROUNDS {
                    // Earlier rows changed in place, and rows added.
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
        // Comparisons while the writer was still committing: the ones in
        // the race (the rest check the doc at rest).
        let mut mid_round = 0;
        for n in 1..=ROUNDS {
            loop {
                // (Seen before the reads: the writer is waiting all through them.)
                let paused = finished.load(Ordering::Acquire) == n;
                // A writer that failed never finishes the round: its error,
                // not a reader spinning forever.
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

    /// While importing into one doc, a read of ANOTHER doc still sees its
    /// uncommitted changes (only the importing doc's pending check is
    /// skipped; this thread doesn't hold the other's lock).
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
        // B changed, not yet committed: shows in a whole read.
        let row = b.doc().get_list("messages").get(2).unwrap().into_container().unwrap().into_map().unwrap();
        row.insert("status", "aborted").unwrap();
        assert!(b.doc().get_pending_txn_len() > 0);
        // A read of B from inside an import's events into A.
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

    /// A local commit on one thread overlapping an import on another (the
    /// harness writing while the room delivers). Loro delivers a local
    /// commit's events after releasing its own lock, so an import can land
    /// while they're on their way: its rows already show, its events come
    /// later. A read in that gap must not trust the cache. Made to happen:
    /// a subscriber ahead of the cache's own starts the import while the
    /// commit's events are delivered, and reads when the import's events
    /// start (before the cache has heard of it).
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
                            // (Time for the import to land, if it can.)
                            std::thread::sleep(std::time::Duration::from_millis(20));
                        }
                    }
                    loro::EventTriggerKind::Import => {
                        // A reader on another thread, in the gap: the
                        // import shows, its events aren't through yet.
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
        // Another device's edit to an earlier row, as the room brings it.
        let remote = SessionDoc::from_doc(LoroDoc::new());
        remote.doc().set_peer_id(7).unwrap();
        remote.import(&doc.export_snapshot().unwrap()).unwrap();
        let before = remote.doc().oplog_vv();
        remote.append_error_part("row-3", "row-3-remote", "from afar").unwrap();
        *update.lock().unwrap() = Some(remote.doc().export(ExportMode::updates(&before)).unwrap());
        assert_eq!(doc.read_entries().unwrap().len(), 20);
        let _ = shared.set(doc.clone());
        // The local commit, during whose events the import comes.
        doc.set_message_status("row-11", MessageStatus::Aborted).unwrap();
        importer.lock().unwrap().take().unwrap().join().unwrap();
        reader.lock().unwrap().take().unwrap().join().unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![true], "the read in the gap was whole");
        assert_eq!(doc.read_entries().unwrap(), doc.read_entries_whole().unwrap());
    }

    /// The doc's own cached reads never go stale, however the doc moves:
    /// undo, revert, checkout and back, a fork, queue changes, and two
    /// devices editing the same earlier entry at once, each importing the
    /// other's. Checked against a whole read after every step.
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

        // Queue rows come and go; the transcript stays as it was.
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

        // Undo: an earlier entry's change, then a new entry, undone.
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

        // Revert to an earlier version, as a new change.
        let before = a.doc().state_frontiers();
        a.set_message_status("row-2", MessageStatus::Aborted).unwrap();
        a.push_message(&entry("reverted", "soon gone")).unwrap();
        same(&a, "before revert");
        a.doc().revert_to(&before).unwrap();
        same(&a, "revert");

        // Checkout to the past and back.
        let now = a.doc().state_frontiers();
        a.doc().checkout(&before).unwrap();
        same(&a, "checkout");
        a.doc().checkout_to_latest();
        assert_eq!(a.doc().state_frontiers(), now);
        same(&a, "back to latest");

        // A fork reads as its source.
        let fork = SessionDoc::from_doc(a.doc().fork());
        assert_eq!(fork.read_entries().unwrap(), a.read_entries().unwrap());
        same(&fork, "fork");

        // Two devices edit the same earlier entry at once, each importing
        // the other's; both read as whole, and the same.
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

    /// Every kind of transcript change, local or imported, reads the same
    /// through the entry cache as whole, and re-reads only what it touched.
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

        // A reply streaming: text growing, a tool call, then finished.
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

        // A continuation, a row put before the last, and an old row changed.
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

        // Another device's edits, imported: one old row, one new.
        let other = SessionDoc::from_doc(LoroDoc::new());
        other.doc().import(&doc.export_snapshot().unwrap()).unwrap();
        let version = doc.doc().oplog_vv();
        other.append_error_part("row-10", "row-10-note", "elsewhere").unwrap();
        other.push_message(&entry("remote", None)).unwrap();
        doc.doc()
            .import(&other.doc().export(ExportMode::updates(&version)).unwrap())
            .unwrap();
        assert_eq!(check(&doc, "import"), 2);

        // Commands queued and settled: the ledger's cache follows them.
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

        // A row removed.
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
        // Kept to the newest SENT_BY_KEPT.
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

    /// The newest entries, whole and joined as the whole read joins them:
    /// a continuation with its root, or not at all; never an entry in part.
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
        // A turn in three segments, a prompt between its second and third.
        push("turn", 3, None);
        push("turn-1", 3, Some("turn"));
        push("prompt", 1, None);
        push("turn-2", 3, Some("turn"));
        let whole = join_continuation_entries(doc.read_entries().unwrap());
        let newest = |entries, parts| doc.read_newest_entries(entries, parts).unwrap();
        // Everything: the whole read's entries.
        assert_eq!(newest(100, 1_000), whole);
        // Two entries asked for: read on back to the turn's root, so it
        // comes joined (the whole read's turn, then the prompt).
        assert_eq!(newest(2, 1_000), whole[whole.len() - 2..]);
        // Too few parts to reach its root: the segments are left out.
        assert_eq!(newest(2, 7).iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["prompt"]);
        // The newest alone more than the parts allowed: nothing.
        assert!(newest(1, 2).is_empty());
        // A segment whose root is gone shows as the whole read shows it.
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
        // The entry opens 5s ago; its turn began a minute ago (the send that
        // had to wait for a Cloud machine). A later moment never shortens it.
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
            // The ACP/Codex plan reuses one id for every update.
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
        // The next plan update rewrites the same part, in-progress moved on.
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
        // Written by a build that only knew `done`.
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
        // The eager-done world's OTHER path: the chip mutates while its
        // segment still streams (codex fan-outs) — update_part_fields must
        // carry the chip fields or SegmentWriter::sync drops them silently.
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
        // The genus gate at the doc boundary: whatever id a driver keys its
        // tagged traffic to, subagent lifecycle only ever lands on a SPAWN
        // call (claude's background shells settled through the subagent
        // subtype and turned Run chips into dead spawn links, 2026-08-20).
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
        // The engine asks the same question before it opens a subagent doc.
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
            // The orphan case: the run died and recovery stamped the entry.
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
        // Closed without an answer records an empty list, not nothing.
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
        // A part map written before answers were recorded has no `answers`
        // key at all.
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

        // Cross-import updates.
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
        assert_eq!(ea.len(), 2); // one insert from each peer, converged in the same order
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

    /// Reasoning streams like text: LoroText appends into the `reasoning`
    /// field (not `text` — old readers' unknown-kind fallback renders `text`
    /// as prose), interleaving with text/tool parts, and round-trips through
    /// the doc read path.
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

        // Old-reader degradation contract: the raw doc part carries NO
        // `text` field, so a pre-reasoning client's fallback renders an
        // empty (invisible) text part, never the thinking body.
        let value = doc.doc.get_deep_value().to_json_value();
        let part = &value["messages"][0]["parts"][0];
        assert_eq!(part["kind"], "reasoning");
        assert_eq!(part["reasoning"], "let me think");
        assert!(part.get("text").is_none(), "{part:?}");
    }

    /// The ToolResult resolution path goes through `update_part_fields` —
    /// the stripped output summary, sidecar refs, and diff stats must survive
    /// the doc round trip (regression: output/diff were silently dropped
    /// there while `to_doc_part` carried them).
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
                // One-liner chips: the fold drops outputs entirely (journal
                // only), so even a direct apply_sidecar_refs call has no
                // output to key — diff stats still get their ref (this test
                // calls apply_sidecar_refs directly; the live fold no longer
                // does).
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

    /// A command's tail, exit code and trimmed flag land in the doc on its
    /// result (an in-place update of the part pushed with its call) and read
    /// back as written.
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
        // And from a fresh replica of the doc's bytes (what a client reads).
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

    /// A reviewer's verdict lands after its call was written: the call's
    /// entry takes it in place, and a later verdict replaces the first.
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

    /// Old pre-strip docs carry inline `output`/`diff` — they must still read
    /// back (schema changes are serde-additive ONLY; old readers, old docs).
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

    /// 2026-08-10 incident: entries/parts missing strict fields must salvage
    /// field-by-field — a fresh reader importing a room's merged doc must
    /// never render a BLANK transcript because some writer (old app version,
    /// other-platform client, mangled export) omitted metadata.
    #[test]
    fn malformed_entries_salvage_instead_of_vanishing() {
        // Entry missing `id` + `deviceId`; one part missing `kind` but
        // carrying text; one part contentless (dropped).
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

        // Tool part missing `kind` but with a parseable call salvages as Tool.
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

        // Only non-objects are truly unsalvageable.
        assert!(entry_from_json(serde_json::json!("garbage")).is_err());
        assert!(entry_from_json(serde_json::json!(42)).is_err());

        // Well-formed entries take the strict path unchanged.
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
        // Compaction is a replacement, not an accumulating counter. Zero capacity is invalid.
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
