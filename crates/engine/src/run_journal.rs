//! Per-session on-disk event journal (port of zeron's `run-journal.ts`, JSONL-shaped).
//!
//! One append-only JSONL file per chat under `{data_dir}/journals/{chat_id}.jsonl`; each
//! line is `{"seq": n, "event": AgentEvent}` with a monotonically increasing `seq`. The
//! journal is the durable replay source for live streams (`Subscribe` = replay then tail
//! the broadcast hub) and the crash-recovery gauge: a journal whose LAST event is not
//! `Done` belongs to a run that died mid-stream — boot recovery stamps its doc entry
//! `aborted` and closes the journal with a synthetic `Done`. A turn the engine's own
//! shutdown cut off closes normally, so a `{chat_id}.shutdown` marker beside the
//! journal flags it for the same pick-up on the next boot.
//!
//! Bounded-window compaction is deferred (whole file kept for now, per M2 scope); a torn
//! trailing line from a crash mid-write is tolerated everywhere.
//!
//! Lines are written in batches: a streaming agent sends tens of events a second, and
//! a `write` each (under the one lock every chat's appends share) was a large part of
//! a streaming engine's work. An event waits in memory for [`FLUSH_AFTER`] while
//! appends keep coming (or until [`RunJournal::flush`], which a run calls with each doc
//! commit), a turn's `Done` is written at once, and every read writes what's waiting
//! first. What the last appends left waiting (a turn's usage after its `Done`) a
//! flusher thread writes [`IDLE_FLUSH`] later: it sleeps while nothing waits.
//!
//! A write that fails keeps what didn't reach the file to retry with the next write,
//! so a passing failure leaves no gap; only past [`MAX_PENDING`] is it dropped, and
//! that is logged as an error.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use zeron_proto::{AgentEvent, ToolCall};

#[derive(Debug, thiserror::Error)]
pub enum JournalError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid journal chat id: {0:?}")]
    InvalidChatId(String),
}

/// A chat its usage limit stopped, as kept beside its journal
/// (`{chat_id}.limited`, JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitMark {
    pub chat_id: String,
    pub limit: zeron_proto::usage_limit::SessionLimit,
    /// When its resume was sent for this limit (once per reset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JournalLine {
    seq: u64,
    event: AgentEvent,
    /// Host-minted unique execution key binding a tool's `ToolCall` and
    /// `ToolResult` journal records to its exact document part and persisted
    /// output-release decision (prevents cross-subagent / cross-run ID reuse).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    execution_key: Option<String>,
}

/// A [`JournalLine`] to write, borrowing its event.
#[derive(Serialize)]
struct JournalLineRef<'a> {
    seq: u64,
    event: &'a AgentEvent,
    #[serde(skip_serializing_if = "Option::is_none")]
    execution_key: Option<&'a str>,
}

/// The longest an appended line waits in memory before it's written.
const FLUSH_AFTER: std::time::Duration = std::time::Duration::from_millis(100);
/// Lines waiting past this many bytes are written at once.
const FLUSH_BYTES: usize = 64 * 1024;
/// The longest a line waits when no append follows it (the flusher thread).
const IDLE_FLUSH: std::time::Duration = std::time::Duration::from_secs(1);
/// What a chat's journal keeps to retry while its writes fail; past it, what waits is
/// dropped (a gap in the journal, logged as an error).
const MAX_PENDING: usize = 8 * 1024 * 1024;

struct ChatJournal {
    file: File,
    next_seq: u64,
    /// True when the file ends without a newline (torn write) — the next append
    /// starts with one so the torn line stays isolated.
    needs_newline: bool,
    /// Lines appended and not yet written, and since when (or since the last failed
    /// write of them, which the flusher retries from).
    pending: Vec<u8>,
    pending_since: Option<std::time::Instant>,
    /// The last write failed (logged once until one succeeds).
    failing: bool,
}

impl ChatJournal {
    /// Write what's waiting. A failure keeps the unwritten rest to retry (it
    /// continues the line it stopped in, so nothing is torn or written twice) and
    /// is `Ok`; `Err` only when lines were dropped, past [`MAX_PENDING`].
    fn write_pending(&mut self, chat: &str) -> Result<(), JournalError> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut written = 0;
        let result = loop {
            match self.file.write(&self.pending[written..]) {
                Ok(0) => break Err(std::io::Error::from(std::io::ErrorKind::WriteZero)),
                Ok(n) => {
                    written += n;
                    if written == self.pending.len() {
                        break Ok(());
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                Err(err) => break Err(err),
            }
        };
        self.pending.drain(..written);
        let Err(err) = result else {
            self.pending_since = None;
            if std::mem::take(&mut self.failing) {
                tracing::info!(chat = %chat, "journal writes recovered");
            }
            return Ok(());
        };
        if self.pending.len() <= MAX_PENDING {
            if !std::mem::replace(&mut self.failing, true) {
                tracing::warn!(chat = %chat, error = %err, waiting = self.pending.len(), "journal write failed; retrying");
            }
            // Retried by the next append, or the flusher a while from now.
            self.pending_since = Some(std::time::Instant::now());
            return Ok(());
        }
        let lost = self.pending.iter().filter(|b| **b == b'\n').count();
        self.pending.clear();
        self.pending_since = None;
        // What reached the file may end mid-line: the next append starts with a
        // newline, so that torn line stays isolated.
        self.needs_newline = true;
        tracing::error!(chat = %chat, error = %err, lost, "journal write failed; events dropped");
        Err(err.into())
    }
}

/// Append-only JSONL journal store, one file per chat.
pub struct RunJournal {
    dir: PathBuf,
    shared: Arc<Shared>,
    flusher: Option<std::thread::JoinHandle<()>>,
    tool_output_policy_lock: Mutex<()>,
}

/// Persisted output-release decision for one tool execution in a chat's run
/// journal. `ReadToolOutput` fails closed (`NotAvailable`) until an affirmative
/// `Allowed` decision is recorded, and `Suppressed` dominates permanently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutputDecision {
    Allowed,
    Suppressed,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolOutputDecisionLine {
    execution_key: String,
    decision: ToolOutputDecision,
}

/// What the journal shares with its flusher thread.
struct Shared {
    open_files: Mutex<HashMap<String, ChatJournal>>,
    /// Lines started waiting, or the journal closed.
    wake: Condvar,
    closed: std::sync::atomic::AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, ChatJournal>> {
        self.open_files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The flusher: writes what has waited [`IDLE_FLUSH`] with no append to take it
    /// along; asleep while nothing waits.
    fn flush_idle(&self) {
        use std::sync::atomic::Ordering;
        let mut files = self.lock();
        while !self.closed.load(Ordering::SeqCst) {
            let now = std::time::Instant::now();
            let mut next: Option<std::time::Instant> = None;
            for (chat, journal) in files.iter_mut() {
                let Some(since) = journal.pending_since else {
                    continue;
                };
                if since + IDLE_FLUSH <= now {
                    // (A drop is logged where it happens.)
                    let _ = journal.write_pending(chat);
                }
                if let Some(since) = journal.pending_since {
                    let due = since + IDLE_FLUSH;
                    next = Some(next.map_or(due, |next| next.min(due)));
                }
            }
            files = match next {
                Some(due) => {
                    self.wake
                        .wait_timeout(files, due.saturating_duration_since(now))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                None => self
                    .wake
                    .wait(files)
                    .unwrap_or_else(PoisonError::into_inner),
            };
        }
    }
}

impl Drop for RunJournal {
    fn drop(&mut self) {
        self.shared
            .closed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        {
            // (Under the lock: the flusher is waiting, or sees `closed` first.)
            let _files = self.lock();
            self.shared.wake.notify_all();
        }
        if let Some(flusher) = self.flusher.take() {
            let _ = flusher.join();
        }
        self.flush_all();
    }
}

impl RunJournal {
    pub fn open(dir: impl AsRef<Path>) -> Result<Self, JournalError> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir)?;
        let shared = Arc::new(Shared {
            open_files: Mutex::new(HashMap::new()),
            wake: Condvar::new(),
            closed: std::sync::atomic::AtomicBool::new(false),
        });
        let flusher = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("journal-flush".into())
                .spawn(move || shared.flush_idle())?
        };
        Ok(Self {
            dir,
            shared,
            flusher: Some(flusher),
            tool_output_policy_lock: Mutex::new(()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, ChatJournal>> {
        self.shared.lock()
    }

    fn path_for(&self, chat_id: &str) -> Result<PathBuf, JournalError> {
        validated_journal_path(&self.dir, chat_id, "jsonl")
    }

    fn attempts_path(&self, chat_id: &str) -> Result<PathBuf, JournalError> {
        validated_journal_path(&self.dir, chat_id, "resume")
    }

    fn shutdown_path(&self, chat_id: &str) -> Result<PathBuf, JournalError> {
        validated_journal_path(&self.dir, chat_id, "shutdown")
    }

    fn subagents_path(&self, chat_id: &str) -> Result<PathBuf, JournalError> {
        validated_journal_path(&self.dir, chat_id, "subagents")
    }

    fn wait_path(&self, chat_id: &str) -> Result<PathBuf, JournalError> {
        validated_journal_path(&self.dir, chat_id, "waiting")
    }

    fn stop_path(&self, chat_id: &str) -> Result<PathBuf, JournalError> {
        validated_journal_path(&self.dir, chat_id, "stopped")
    }

    fn limited_path(&self, chat_id: &str) -> Result<PathBuf, JournalError> {
        validated_journal_path(&self.dir, chat_id, "limited")
    }

    /// Mark a chat its usage limit stopped (`mark`: the limit and whether
    /// its resume was sent), kept until [`Self::clear_limited`]: what the
    /// next boot re-arms the chat's wait from.
    pub fn note_limited(&self, chat_id: &str, mark: &LimitMark) {
        let Ok(path) = self.limited_path(chat_id) else {
            tracing::warn!(chat = %chat_id, "refusing usage limit marker write for invalid chat id");
            return;
        };
        let body = serde_json::to_vec(mark).unwrap_or_default();
        if let Err(err) = std::fs::write(path, body) {
            tracing::warn!(chat = %chat_id, error = %err, "usage limit marker write failed");
        }
    }

    pub fn clear_limited(&self, chat_id: &str) {
        if let Ok(path) = self.limited_path(chat_id) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Every chat [`Self::note_limited`] marked, by chat id (kept: each mark
    /// stays until its chat is resumed). A mark that won't read is dropped.
    pub fn limited_marks(&self) -> Result<Vec<LimitMark>, JournalError> {
        let mut marked = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("limited") {
                continue;
            }
            match std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<LimitMark>(&b).ok()) {
                Some(mark) => marked.push(mark),
                None => {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        marked.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
        Ok(marked)
    }

    /// Auto-resume revival budget (zeron `resumeAttempt`/`MAX_AUTO_RESUME`):
    /// persisted beside the journal so a run that CRASHES THE ENGINE cannot
    /// revive itself in an infinite boot loop. Stored as `{count} {last_ms}`;
    /// a ledger whose last revival is older than `since_ms` has expired (a
    /// chain from days ago must not refuse today's crash). A bare count (the
    /// older format) never expires.
    pub fn resume_attempts(&self, chat_id: &str, since_ms: i64) -> u32 {
        let Ok(path) = self.attempts_path(chat_id) else {
            return 0;
        };
        let Ok(raw) = std::fs::read_to_string(path) else {
            return 0;
        };
        let mut fields = raw.split_whitespace();
        let count = fields.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        match fields.next().and_then(|s| s.parse::<i64>().ok()) {
            Some(last) if last < since_ms => 0,
            _ => count,
        }
    }

    /// Record one revival at `at_ms`, counting on from the unexpired ledger
    /// (`since_ms` as in [`Self::resume_attempts`]); returns the new count.
    pub fn note_resume_attempt(&self, chat_id: &str, at_ms: i64, since_ms: i64) -> u32 {
        let Ok(path) = self.attempts_path(chat_id) else {
            tracing::warn!(chat = %chat_id, "refusing resume-attempt write for invalid chat id");
            return 0;
        };
        let next = self.resume_attempts(chat_id, since_ms) + 1;
        if let Err(err) = std::fs::write(path, format!("{next} {at_ms}")) {
            tracing::warn!(chat = %chat_id, error = %err, "resume-attempt ledger write failed");
        }
        next
    }

    /// Mark a chat whose turn the engine's own shutdown cut off (at `at_ms`):
    /// its journal closes with an ordinary `Done{interrupted}`, so this marker
    /// is what tells the next boot the turn was not the user's to end.
    pub fn note_shutdown_interrupt(&self, chat_id: &str, at_ms: i64) {
        let Ok(path) = self.shutdown_path(chat_id) else {
            tracing::warn!(chat = %chat_id, "refusing shutdown marker write for invalid chat id");
            return;
        };
        if let Err(err) = std::fs::write(path, at_ms.to_string()) {
            tracing::warn!(chat = %chat_id, error = %err, "shutdown marker write failed");
        }
    }

    /// Chats marked by [`Self::note_shutdown_interrupt`], with when.
    pub fn shutdown_interrupts(&self) -> Result<Vec<(String, i64)>, JournalError> {
        let mut marked = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("shutdown") {
                continue;
            }
            let Some(chat_id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let at = std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
            marked.push((chat_id.to_string(), at));
        }
        marked.sort();
        Ok(marked)
    }

    pub fn clear_shutdown_interrupt(&self, chat_id: &str) {
        if let Ok(path) = self.shutdown_path(chat_id) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Mark a chat whose turn had ended into a wait on its own background
    /// work (`labels`: what it waited on) when the engine's shutdown began:
    /// the shutdown ends that work and the wait with it, so this marker is
    /// what tells the next boot the chat still had work in hand.
    pub fn note_shutdown_wait(&self, chat_id: &str, labels: &[String]) {
        let Ok(path) = self.wait_path(chat_id) else {
            tracing::warn!(chat = %chat_id, "refusing shutdown wait marker write for invalid chat id");
            return;
        };
        let body = serde_json::to_vec(labels).unwrap_or_default();
        if let Err(err) = std::fs::write(path, body) {
            tracing::warn!(chat = %chat_id, error = %err, "shutdown wait marker write failed");
        }
    }

    /// Mark a chat whose subagents (`docs`: their sub-chats) were still at
    /// work when the engine's shutdown began: it stops them, so this marker
    /// is what tells the next boot the chat still had work in hand.
    pub fn note_shutdown_subagents(&self, chat_id: &str, docs: &[String]) {
        let Ok(path) = self.subagents_path(chat_id) else {
            tracing::warn!(chat = %chat_id, "refusing shutdown subagent marker write for invalid chat id");
            return;
        };
        let body = serde_json::to_vec(docs).unwrap_or_default();
        if let Err(err) = std::fs::write(path, body) {
            tracing::warn!(chat = %chat_id, error = %err, "shutdown subagent marker write failed");
        }
    }

    /// Chats marked by [`Self::note_shutdown_subagents`], with their
    /// sub-chats, taken (each marker removed as it is read).
    pub fn take_shutdown_subagents(&self) -> Result<Vec<(String, Vec<String>)>, JournalError> {
        self.take_marks("subagents")
    }

    /// Every `<chat>.<ext>` marker holding a JSON list of strings, taken.
    fn take_marks(&self, ext: &str) -> Result<Vec<(String, Vec<String>)>, JournalError> {
        let mut marked = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some(ext) {
                continue;
            }
            let Some(chat_id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else {
                continue;
            };
            let list: Vec<String> =
                std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            let _ = std::fs::remove_file(&path);
            marked.push((chat_id, list));
        }
        marked.sort();
        Ok(marked)
    }

    /// Chats marked by [`Self::note_shutdown_wait`], with what each waited
    /// on, taken (each marker removed as it is read).
    pub fn take_shutdown_waits(&self) -> Result<Vec<(String, Vec<String>)>, JournalError> {
        let mut marked = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("waiting") {
                continue;
            }
            let Some(chat_id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else {
                continue;
            };
            let labels: Vec<String> =
                std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            let _ = std::fs::remove_file(&path);
            marked.push((chat_id, labels));
        }
        marked.sort();
        Ok(marked)
    }

    /// Mark a chat whose turn the user stopped. Its journal closes only once
    /// the stopped run settles (seconds later, for a harness slow to let
    /// go): an engine that dies in between leaves a journal that reads as a
    /// crash, and this marker keeps the next boot from reviving the turn.
    pub fn note_user_stop(&self, chat_id: &str) {
        let Ok(path) = self.stop_path(chat_id) else {
            tracing::warn!(chat = %chat_id, "refusing stop marker write for invalid chat id");
            return;
        };
        if let Err(err) = std::fs::write(path, b"") {
            tracing::warn!(chat = %chat_id, error = %err, "stop marker write failed");
        }
    }

    /// Whether [`Self::note_user_stop`] marked the chat's last turn.
    pub fn user_stopped(&self, chat_id: &str) -> bool {
        self.stop_path(chat_id).is_ok_and(|path| path.exists())
    }

    pub fn clear_user_stop(&self, chat_id: &str) {
        if let Ok(path) = self.stop_path(chat_id) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// A cleanly completed turn resets the budget — only consecutive
    /// crash-revive-crash cycles exhaust it.
    pub fn clear_resume_attempts(&self, chat_id: &str) {
        if let Ok(path) = self.attempts_path(chat_id) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Append one event; returns its journal seq.
    pub fn append(&self, chat_id: &str, event: &AgentEvent) -> Result<u64, JournalError> {
        self.append_with_execution_key(chat_id, event, None)
    }

    /// Append one event, optionally tagging it with a host-minted unique
    /// `execution_key` that binds tool calls/results to their document part and
    /// output-release decision.
    pub fn append_with_execution_key(
        &self,
        chat_id: &str,
        event: &AgentEvent,
        execution_key: Option<&str>,
    ) -> Result<u64, JournalError> {
        let path = self.path_for(chat_id)?;
        let mut files = self.lock();
        if !files.contains_key(chat_id) {
            // Bound the open-fd set: entries were never removed, so every chat
            // ever run held a descriptor for the process lifetime. Dropping is
            // safe — the next append reopens and rescans the tail. The cap
            // comfortably exceeds concurrent runs, so eviction stays rare.
            const OPEN_FILE_CAP: usize = 16;
            if files.len() >= OPEN_FILE_CAP {
                for (chat, journal) in files.iter_mut() {
                    // (A failure is logged by the write; what still waits is lost
                    // with the entry, as an error.)
                    let _ = journal.write_pending(chat);
                    if !journal.pending.is_empty() {
                        tracing::error!(chat = %chat, bytes = journal.pending.len(), "journal closed with unwritten events");
                    }
                }
                files.clear();
            }
            let (next_seq, needs_newline) = scan_tail(&path)?;
            let file = OpenOptions::new().create(true).append(true).open(&path)?;
            files.insert(
                chat_id.to_string(),
                ChatJournal {
                    file,
                    next_seq,
                    needs_newline,
                    pending: Vec::new(),
                    pending_since: None,
                    failing: false,
                },
            );
        }
        // Entry guaranteed present; avoid unwrap in a library path regardless.
        let Some(journal) = files.get_mut(chat_id) else {
            return Err(JournalError::Io(std::io::Error::other(
                "journal entry vanished under lock",
            )));
        };
        let seq = journal.next_seq;
        let line = serde_json::to_vec(&JournalLineRef {
            seq,
            event,
            execution_key,
        })?;
        if journal.pending.is_empty() {
            if std::mem::take(&mut journal.needs_newline) {
                journal.pending.push(b'\n');
            }
            journal.pending_since = Some(std::time::Instant::now());
            // The flusher writes it if no append comes to.
            self.shared.wake.notify_one();
        }
        journal.pending.extend_from_slice(&line);
        journal.pending.push(b'\n');
        journal.next_seq = seq + 1;
        let due = matches!(event, AgentEvent::Done { .. })
            || journal.pending.len() >= FLUSH_BYTES
            || journal
                .pending_since
                .is_some_and(|since| since.elapsed() >= FLUSH_AFTER);
        if due {
            journal.write_pending(chat_id)?;
        }
        Ok(seq)
    }

    /// Write what's waiting of a chat's journal (a run calls this with each
    /// doc commit, so the journal is never behind its transcript).
    pub fn flush(&self, chat_id: &str) {
        if let Some(journal) = self.lock().get_mut(chat_id) {
            // (A failure is logged by the write.)
            let _ = journal.write_pending(chat_id);
        }
    }

    /// Write what's waiting of every chat's journal.
    pub fn flush_all(&self) {
        for (chat, journal) in self.lock().iter_mut() {
            let _ = journal.write_pending(chat);
        }
    }

    /// Events with `seq > after_seq`, in order. A cursor ahead of the last issued seq is
    /// from a previous era (file replaced) — falls back to a full replay, mirroring zeron.
    pub fn replay(
        &self,
        chat_id: &str,
        after_seq: u64,
    ) -> Result<Vec<(u64, AgentEvent)>, JournalError> {
        let path = self.path_for(chat_id)?;
        self.flush(chat_id);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let all = read_lines(&path)?;
        let last_seq = all.last().map(|(seq, _)| *seq).unwrap_or(0);
        let from = if after_seq > last_seq { 0 } else { after_seq };
        Ok(all.into_iter().filter(|(seq, _)| *seq > from).collect())
    }

    /// The last event in a chat's journal, if any (ignores a torn tail line).
    pub fn last_event(&self, chat_id: &str) -> Result<Option<(u64, AgentEvent)>, JournalError> {
        let path = self.path_for(chat_id)?;
        self.flush(chat_id);
        last_valid_line(&path)
    }

    /// Valid events newest-first, read backwards from the end of the file — for
    /// callers that want the most recent match and can stop early instead of
    /// materialising the whole journal like `replay` does.
    pub fn events_rev(
        &self,
        chat_id: &str,
    ) -> Result<impl Iterator<Item = Result<(u64, AgentEvent), JournalError>>, JournalError> {
        let path = self.path_for(chat_id)?;
        self.flush(chat_id);
        RevEvents::open(&path)
    }

    /// One tool's call and (once it settled) its result, as the chat's
    /// journal last recorded them — what `ReadToolOutput` serves the whole
    /// output from. A subagent's tools are journaled under the chat that
    /// started it, wrapped in [`AgentEvent::Subagent`]; they are found the
    /// same way. Read newest-first, and only lines naming `tool_id` are
    /// parsed, so a long journal costs a byte scan, not a parse.
    /// `None` when the journal has no such call (an old chat whose journal
    /// is gone, or a chat this device never ran).
    pub fn tool_exchange(
        &self,
        chat_id: &str,
        tool_id: &str,
    ) -> Result<Option<ToolExchange>, JournalError> {
        self.tool_exchange_impl(chat_id, tool_id, None)
    }

    /// Like [`Self::tool_exchange`], but requires BOTH the `ToolCall` and
    /// `ToolResult` journal records to carry the exact host-minted
    /// `execution_key`. Prevents provider-local `tool_id` reuse across
    /// subagents or runs from mismatching a document part or release decision.
    pub fn tool_exchange_for_key(
        &self,
        chat_id: &str,
        tool_id: &str,
        execution_key: &str,
    ) -> Result<Option<ToolExchange>, JournalError> {
        if execution_key.is_empty() {
            return Ok(None);
        }
        self.tool_exchange_impl(chat_id, tool_id, Some(execution_key))
    }

    fn tool_exchange_impl(
        &self,
        chat_id: &str,
        tool_id: &str,
        required_execution_key: Option<&str>,
    ) -> Result<Option<ToolExchange>, JournalError> {
        let path = self.path_for(chat_id)?;
        self.flush(chat_id);
        let Some(mut lines) = RevLines::open(&path)? else {
            return Ok(None);
        };
        // Fast byte prefilter: require the tool id (and execution key when
        // pinned) to appear in the JSON line before deserializing.
        let tool_needle = serde_json::to_string(tool_id)?;
        let key_needle = required_execution_key
            .map(serde_json::to_string)
            .transpose()?;
        let mut result: Option<ToolResultRecord> = None;
        while let Some(raw) = lines.next_line()? {
            if !contains(&raw, tool_needle.as_bytes()) {
                continue;
            }
            if let Some(ref kn) = key_needle
                && !contains(&raw, kn.as_bytes())
            {
                continue;
            }
            let Ok(line) = std::str::from_utf8(&raw) else {
                continue;
            };
            let Some(parsed) = parse_journal_line(&path, line) else {
                continue;
            };
            if let Some(expected_key) = required_execution_key
                && parsed.execution_key.as_deref() != Some(expected_key)
            {
                continue;
            }
            let mut event = parsed.event;
            while let AgentEvent::Subagent { event: inner, .. } = event {
                event = *inner;
            }
            match event {
                AgentEvent::ToolResult {
                    id,
                    output,
                    exit_code,
                    is_error,
                    ..
                } if id == tool_id && result.is_none() => {
                    result = Some(ToolResultRecord {
                        output,
                        exit_code,
                        is_error,
                    });
                }
                AgentEvent::ToolCall { id, call } if id == tool_id => {
                    return Ok(Some(ToolExchange { call, result }));
                }
                _ => {}
            }
        }
        Ok(None)
    }

    /// Crash-recovery scan: chat ids whose journal's last event is NOT a `Done` — their
    /// runs died mid-stream and need recovery (stamp `aborted`, close the journal).
    pub fn stale_sessions(&self) -> Result<Vec<String>, JournalError> {
        self.flush_all();
        let mut stale = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(chat_id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            // Tail read only: journals reach tens of MB and boot scans every one.
            match last_valid_line(&path)? {
                Some((_, AgentEvent::Done { .. })) | None => {}
                Some(_) => stale.push(chat_id.to_string()),
            }
        }
        stale.sort();
        Ok(stale)
    }

    /// Policy sidecar path (`{stem}.tool-policy`, distinct extension from `.jsonl`
    /// so `stale_sessions` never enumerates policy files as event journals).
    fn tool_output_policy_path(&self, chat_id: &str) -> Result<PathBuf, JournalError> {
        validated_journal_path(&self.dir, chat_id, "tool-policy")
    }

    /// Persist a single finalized output-release decision (`Allowed` or
    /// `Suppressed`) for `execution_key` alongside the chat's run journal.
    pub fn record_tool_output_decision(
        &self,
        chat_id: &str,
        execution_key: &str,
        decision: ToolOutputDecision,
    ) -> Result<(), JournalError> {
        self.record_tool_output_decisions(chat_id, &[(execution_key, decision)])
    }

    /// Persist a batch of finalized output-release decisions in one atomic
    /// open/write/flush under the policy lock. Empty batches perform zero I/O.
    pub fn record_tool_output_decisions(
        &self,
        chat_id: &str,
        decisions: &[(&str, ToolOutputDecision)],
    ) -> Result<(), JournalError> {
        let path = self.tool_output_policy_path(chat_id)?;
        if decisions.is_empty() {
            return Ok(());
        }
        let mut buf = Vec::with_capacity(decisions.len() * 64);
        for &(execution_key, decision) in decisions {
            serde_json::to_writer(
                &mut buf,
                &ToolOutputDecisionLine {
                    execution_key: execution_key.to_owned(),
                    decision,
                },
            )?;
            buf.push(b'\n');
        }
        let _guard = self
            .tool_output_policy_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
        file.write_all(&buf)?;
        file.flush()?;
        Ok(())
    }

    /// Read the finalized output-release decision for `(chat_id, execution_key)`.
    ///
    /// - Returns `Ok(None)` while pending / absent (caller fails closed as unavailable).
    /// - Returns `Ok(Some(ToolOutputDecision::Suppressed))` if ANY record for
    ///   `execution_key` suppressed it (monotone: suppression permanently dominates).
    /// - Returns `Err` if `chat_id` is invalid or the policy file is unreadable
    ///   or corrupt (fail closed).
    pub fn tool_output_decision(
        &self,
        chat_id: &str,
        execution_key: &str,
    ) -> Result<Option<ToolOutputDecision>, JournalError> {
        let path = self.tool_output_policy_path(chat_id)?;
        if execution_key.is_empty() {
            return Ok(None);
        }
        let _guard = self
            .tool_output_policy_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let file = match File::open(&path) {
            Ok(f) => f,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let mut decision: Option<ToolOutputDecision> = None;
        for line in BufReader::new(file).lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let parsed: ToolOutputDecisionLine = serde_json::from_str(&line).map_err(|err| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("corrupt tool output decision record: {err}"),
                )
            })?;
            if parsed.execution_key == execution_key {
                if parsed.decision == ToolOutputDecision::Suppressed {
                    return Ok(Some(ToolOutputDecision::Suppressed));
                }
                decision = Some(ToolOutputDecision::Allowed);
            }
        }
        Ok(decision)
    }

    /// Remove a chat's journal and policy sidecar files entirely (tests / future compaction).
    pub fn discard(&self, chat_id: &str) -> Result<(), JournalError> {
        let path = self.path_for(chat_id)?;
        let policy = self.tool_output_policy_path(chat_id)?;
        self.lock().remove(chat_id);
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        if policy.exists() {
            std::fs::remove_file(policy)?;
        }
        Ok(())
    }
}

/// A tool's call and its result, from the journal ([`RunJournal::tool_exchange`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolExchange {
    /// The call as last recorded (a harness may refine it in place).
    pub call: ToolCall,
    /// `None` while the tool is still running.
    pub result: Option<ToolResultRecord>,
}

/// What a tool's [`AgentEvent::ToolResult`] carried.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolResultRecord {
    pub output: Option<String>,
    pub exit_code: Option<i32>,
    pub is_error: bool,
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// Parse every valid line; malformed lines (torn tail writes) are skipped.
fn read_lines(path: &Path) -> Result<Vec<(u64, AgentEvent)>, JournalError> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for line in BufReader::new(file).lines() {
        if let Some(parsed) = parse_line(path, &line?) {
            out.push(parsed);
        }
    }
    Ok(out)
}

/// One journal line → full [`JournalLine`]; blank lines are skipped silently,
/// malformed ones (torn tail writes) with a warning.
fn parse_journal_line(path: &Path, line: &str) -> Option<JournalLine> {
    if line.trim().is_empty() {
        return None;
    }
    match serde_json::from_str::<JournalLine>(line) {
        Ok(parsed) => Some(parsed),
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "journal: skipping malformed line");
            None
        }
    }
}

/// One journal line → `(seq, event)`; blank lines are skipped silently, malformed
/// ones (torn tail writes) with a warning.
fn parse_line(path: &Path, line: &str) -> Option<(u64, AgentEvent)> {
    parse_journal_line(path, line).map(|parsed| (parsed.seq, parsed.event))
}

/// The last valid event in the file — what `read_lines(path).last()` returns, without
/// reading more than the tail.
fn last_valid_line(path: &Path) -> Result<Option<(u64, AgentEvent)>, JournalError> {
    RevEvents::open(path)?.next().transpose()
}

/// Next seq (last valid seq + 1, starting at 1) and whether the file ends mid-line.
fn scan_tail(path: &Path) -> Result<(u64, bool), JournalError> {
    let Some(mut lines) = RevLines::open(path)? else {
        return Ok((1, false));
    };
    let needs_newline = lines.ends_mid_line()?;
    let next_seq = RevEvents::from_lines(path, Some(lines))
        .next()
        .transpose()?
        .map(|(seq, _)| seq + 1)
        .unwrap_or(1);
    Ok((next_seq, needs_newline))
}

/// First tail-read size. Journal lines are usually far shorter; a longer line grows the
/// read geometrically, so a multi-MB line costs O(len) rather than O(len²).
const TAIL_CHUNK: usize = 64 * 1024;

/// Raw lines of a file, last to first, read backwards in chunks — memory is bounded by
/// the longest line rather than the file. `\n` separators are stripped (a preceding `\r`
/// is left in place; JSON parsing treats it as whitespace), so a file ending in `\n`
/// yields an empty line first, which callers skip like any blank line.
struct RevLines {
    file: File,
    /// File offset of `buf[0]`; bytes before it have not been read yet.
    pos: u64,
    /// Read but not yet yielded: the file's bytes `[pos, pos + buf.len())`.
    buf: Vec<u8>,
    finished: bool,
}

impl RevLines {
    /// `None` when the file does not exist (an empty journal, as `read_lines` treats it).
    fn open(path: &Path) -> std::io::Result<Option<Self>> {
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let pos = file.metadata()?.len();
        Ok(Some(Self {
            file,
            pos,
            buf: Vec::new(),
            finished: false,
        }))
    }

    /// Prepend the previous chunk of the file to `buf` (at least as large as `buf`).
    fn fill(&mut self) -> std::io::Result<()> {
        let want = TAIL_CHUNK.max(self.buf.len()) as u64;
        let n = want.min(self.pos);
        self.pos -= n;
        let mut chunk = vec![0u8; n as usize];
        self.file.seek(SeekFrom::Start(self.pos))?;
        self.file.read_exact(&mut chunk)?;
        chunk.extend_from_slice(&self.buf);
        self.buf = chunk;
        Ok(())
    }

    /// True when the file is non-empty and its last byte is not `\n` (a torn write).
    /// Call before the first `next_line`.
    fn ends_mid_line(&mut self) -> std::io::Result<bool> {
        if self.buf.is_empty() && self.pos > 0 {
            self.fill()?;
        }
        Ok(self.buf.last().is_some_and(|b| *b != b'\n'))
    }

    fn next_line(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        loop {
            if self.finished {
                return Ok(None);
            }
            if let Some(i) = self.buf.iter().rposition(|b| *b == b'\n') {
                let line = self.buf.split_off(i + 1);
                self.buf.truncate(i);
                return Ok(Some(line));
            }
            if self.pos == 0 {
                self.finished = true;
                return Ok(Some(std::mem::take(&mut self.buf)));
            }
            self.fill()?;
        }
    }
}

/// Valid journal events newest-first: `read_lines` in reverse, with the same
/// blank/malformed-line skipping, reading only as far back as the caller iterates.
struct RevEvents {
    path: PathBuf,
    /// `None` once exhausted, after an I/O error, or when the file does not exist.
    lines: Option<RevLines>,
}

impl RevEvents {
    fn open(path: &Path) -> Result<Self, JournalError> {
        Ok(Self::from_lines(path, RevLines::open(path)?))
    }

    fn from_lines(path: &Path, lines: Option<RevLines>) -> Self {
        Self {
            path: path.to_path_buf(),
            lines,
        }
    }
}

impl Iterator for RevEvents {
    type Item = Result<(u64, AgentEvent), JournalError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let raw = match self.lines.as_mut()?.next_line() {
                Ok(Some(raw)) => raw,
                Ok(None) => {
                    self.lines = None;
                    return None;
                }
                Err(err) => {
                    self.lines = None;
                    return Some(Err(err.into()));
                }
            };
            // A torn write can split a multi-byte char: treat it as malformed too.
            let Ok(line) = std::str::from_utf8(&raw) else {
                tracing::warn!(path = %self.path.display(), "journal: skipping non-UTF-8 line");
                continue;
            };
            if let Some(parsed) = parse_line(&self.path, line) {
                return Some(Ok(parsed));
            }
        }
    }
}

/// All per-chat files stored under `{data_dir}/journals/` for one chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalFilePaths {
    pub events: PathBuf,
    pub resume: PathBuf,
    pub tool_policy: PathBuf,
}

/// Longest filesystem component byte limit across supported hosts (POSIX /
/// APFS / ext4 `NAME_MAX = 255`).
const MAX_JOURNAL_FILENAME_BYTES: usize = 255;

/// Longest sidecar extension appended after `{chat_id}.`.
const LONGEST_JOURNAL_EXT: &str = "tool-policy";

/// Maximum admitted `chat_id` byte length so EVERY per-chat file (`.jsonl`,
/// `.resume`, `.shutdown`, `.stopped`, `.tool-policy`) fits within 255 bytes.
const MAX_JOURNAL_CHAT_ID_BYTES: usize = MAX_JOURNAL_FILENAME_BYTES - 1 - LONGEST_JOURNAL_EXT.len();

/// Validate `chat_id` as a single strictly confined filename stem (non-empty
/// ASCII `[A-Za-z0-9_-]`, complete filename `<= 255` bytes across all journal
/// and policy suffixes, no path separators or `.`/`..` segments) and construct
/// `{dir}/{chat_id}.{ext}`. Rejects invalid or overlong IDs at admission so
/// neither event journals nor policy sidecars can escape `dir`, alias, or
/// succeed for `.jsonl` while failing `ENAMETOOLONG` on `.tool-policy`.
fn validated_journal_path(dir: &Path, chat_id: &str, ext: &str) -> Result<PathBuf, JournalError> {
    if chat_id.is_empty()
        || chat_id.len() > MAX_JOURNAL_CHAT_ID_BYTES
        || chat_id.len().saturating_add(1).saturating_add(ext.len()) > MAX_JOURNAL_FILENAME_BYTES
        || !chat_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(JournalError::InvalidChatId(chat_id.to_owned()));
    }
    Ok(dir.join(format!("{chat_id}.{ext}")))
}

/// Validated journal (`.jsonl`), resume-budget (`.resume`), and tool-output
/// policy (`.tool-policy`) paths for `chat_id` under an arbitrary journals
/// directory — profile import copies these files consistently between profiles
/// without opening a `RunJournal`.
pub fn journal_paths(dir: &Path, chat_id: &str) -> Result<JournalFilePaths, JournalError> {
    Ok(JournalFilePaths {
        events: validated_journal_path(dir, chat_id, "jsonl")?,
        resume: validated_journal_path(dir, chat_id, "resume")?,
        tool_policy: validated_journal_path(dir, chat_id, "tool-policy")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeron_proto::DoneStatus;

    fn text(s: &str) -> AgentEvent {
        AgentEvent::TextDelta { text: s.into() }
    }

    fn done() -> AgentEvent {
        AgentEvent::Done {
            status: DoneStatus::Completed,
            result: None,
            error: None,
            session_id: None,
        }
    }

    #[test]
    fn appends_are_monotonic_and_replayable() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        assert_eq!(journal.append("chat-1", &text("a")).unwrap(), 1);
        assert_eq!(journal.append("chat-1", &text("b")).unwrap(), 2);
        assert_eq!(journal.append("chat-1", &done()).unwrap(), 3);

        let all = journal.replay("chat-1", 0).unwrap();
        assert_eq!(all.len(), 3);
        let after = journal.replay("chat-1", 2).unwrap();
        assert_eq!(after.len(), 1);
        assert!(matches!(after[0].1, AgentEvent::Done { .. }));
        // Era fallback: cursor ahead of last seq replays everything.
        assert_eq!(journal.replay("chat-1", 99).unwrap().len(), 3);
    }

    /// The lines on disk, read without the journal (whose reads write what
    /// waits first).
    fn on_disk(dir: &Path, chat: &str) -> Vec<u64> {
        read_lines(&dir.join(format!("{chat}.jsonl")))
            .unwrap()
            .into_iter()
            .map(|(seq, _)| seq)
            .collect()
    }

    /// A turn's usage comes after its `Done`, and then nothing: it reaches
    /// the file within a second or so, with no append or read to take it.
    #[test]
    fn an_event_left_waiting_is_written_without_another_append() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        journal.append("chat-1", &text("a")).unwrap();
        journal.append("chat-1", &done()).unwrap();
        journal.append("chat-1", &text("usage")).unwrap();
        assert_eq!(on_disk(dir.path(), "chat-1"), vec![1, 2], "batched still");
        let deadline = std::time::Instant::now() + IDLE_FLUSH * 5;
        while on_disk(dir.path(), "chat-1") != vec![1, 2, 3] {
            assert!(
                std::time::Instant::now() < deadline,
                "the waiting event was never written"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// Writes that fail keep what waits and retry it: once the file takes
    /// writes again, every event is there, in order, with no gap.
    #[cfg(unix)]
    #[test]
    fn a_failed_write_is_retried_not_left_as_a_gap() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        journal.append("chat-1", &text("a")).unwrap();
        journal.flush("chat-1");
        let path = dir.path().join("chat-1.jsonl");
        // A handle that can't write: every write fails (EBADF).
        let writable = {
            let mut files = journal.lock();
            let entry = files.get_mut("chat-1").unwrap();
            std::mem::replace(&mut entry.file, File::open(&path).unwrap())
        };
        assert_eq!(journal.append("chat-1", &text("b")).unwrap(), 2);
        assert_eq!(
            journal.append("chat-1", &done()).unwrap(),
            3,
            "kept to retry"
        );
        journal.flush("chat-1");
        assert_eq!(on_disk(dir.path(), "chat-1"), vec![1]);
        journal.lock().get_mut("chat-1").unwrap().file = writable;
        assert_eq!(journal.append("chat-1", &text("c")).unwrap(), 4);
        journal.flush("chat-1");
        assert_eq!(on_disk(dir.path(), "chat-1"), vec![1, 2, 3, 4]);
    }

    /// Past [`MAX_PENDING`] what waits is dropped: reported as an error, and
    /// the journal goes on from a fresh line.
    #[cfg(unix)]
    #[test]
    fn a_write_failing_past_the_cap_reports_the_drop() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        journal.append("chat-1", &text("a")).unwrap();
        journal.flush("chat-1");
        let path = dir.path().join("chat-1.jsonl");
        let writable = {
            let mut files = journal.lock();
            let entry = files.get_mut("chat-1").unwrap();
            std::mem::replace(&mut entry.file, File::open(&path).unwrap())
        };
        let big = "x".repeat(1024 * 1024);
        let mut failed = false;
        for _ in 0..(MAX_PENDING / big.len() + 2) {
            failed |= journal.append("chat-1", &text(&big)).is_err();
        }
        assert!(failed, "the drop was not reported");
        journal.lock().get_mut("chat-1").unwrap().file = writable;
        let next = journal.append("chat-1", &done()).unwrap();
        journal.flush("chat-1");
        assert_eq!(on_disk(dir.path(), "chat-1").last(), Some(&next));
    }

    #[test]
    fn seq_continues_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        {
            let journal = RunJournal::open(dir.path()).unwrap();
            journal.append("chat-1", &text("a")).unwrap();
        }
        let journal = RunJournal::open(dir.path()).unwrap();
        assert_eq!(journal.append("chat-1", &text("b")).unwrap(), 2);
    }

    #[test]
    fn stale_scan_flags_journals_without_terminal_done() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        journal.append("dead", &text("partial")).unwrap();
        journal.append("clean", &text("full")).unwrap();
        journal.append("clean", &done()).unwrap();
        assert_eq!(journal.stale_sessions().unwrap(), vec!["dead".to_string()]);
        // Closing the stale journal with a Done clears the flag.
        journal.append("dead", &done()).unwrap();
        assert!(journal.stale_sessions().unwrap().is_empty());
    }

    #[test]
    fn resume_ledger_counts_on_and_expires() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        assert_eq!(journal.resume_attempts("chat-1", 0), 0);
        assert_eq!(journal.note_resume_attempt("chat-1", 1_000, 0), 1);
        assert_eq!(journal.note_resume_attempt("chat-1", 2_000, 0), 2);
        assert_eq!(journal.resume_attempts("chat-1", 2_000), 2);
        // The last revival is older than the window: the chain has expired.
        assert_eq!(journal.resume_attempts("chat-1", 2_001), 0);
        assert_eq!(journal.note_resume_attempt("chat-1", 9_000, 5_000), 1);
        journal.clear_resume_attempts("chat-1");
        assert_eq!(journal.resume_attempts("chat-1", 0), 0);
        // The older bare-count format still counts, and never expires.
        std::fs::write(dir.path().join("chat-2.resume"), "3").unwrap();
        assert_eq!(journal.resume_attempts("chat-2", i64::MAX), 3);
    }

    #[test]
    fn shutdown_markers_list_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        journal.append("chat-b", &done()).unwrap();
        journal.note_shutdown_interrupt("chat-b", 42);
        journal.note_shutdown_interrupt("chat-a", 7);
        assert_eq!(
            journal.shutdown_interrupts().unwrap(),
            vec![("chat-a".to_string(), 7), ("chat-b".to_string(), 42)]
        );
        // A marker never makes a closed journal stale.
        assert!(journal.stale_sessions().unwrap().is_empty());
        journal.clear_shutdown_interrupt("chat-a");
        assert_eq!(
            journal.shutdown_interrupts().unwrap(),
            vec![("chat-b".to_string(), 42)]
        );
    }

    #[test]
    fn torn_tail_line_is_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        {
            let journal = RunJournal::open(dir.path()).unwrap();
            journal.append("chat-1", &text("a")).unwrap();
        }
        // Simulate a crash mid-write: garbage with no trailing newline.
        let path = dir.path().join("chat-1.jsonl");
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"{\"seq\":2,\"event\":{\"type\":\"textD")
            .unwrap();
        drop(f);

        let journal = RunJournal::open(dir.path()).unwrap();
        assert_eq!(journal.replay("chat-1", 0).unwrap().len(), 1);
        assert_eq!(journal.append("chat-1", &text("b")).unwrap(), 2);
        let all = journal.replay("chat-1", 0).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].0, 2);
    }

    fn line(seq: u64, event: AgentEvent) -> String {
        serde_json::to_string(&JournalLine {
            seq,
            event,
            execution_key: None,
        })
        .unwrap()
    }

    fn rev_lines(path: &Path) -> Vec<Vec<u8>> {
        let Some(mut lines) = RevLines::open(path).unwrap() else {
            return Vec::new();
        };
        std::iter::from_fn(|| lines.next_line().unwrap()).collect()
    }

    /// Journal contents covering the tail reader's edge cases; each must read the same
    /// backwards as the full forward parse did.
    fn tail_cases() -> Vec<(&'static str, Vec<u8>)> {
        let huge = "x".repeat(5 * TAIL_CHUNK + 123);
        let a = line(1, text("a"));
        let b = line(2, text("b"));
        let big = line(3, text(&huge));
        let fin = line(4, done());
        vec![
            ("empty", Vec::new()),
            ("only-newlines", b"\n\n\r\n  \n".to_vec()),
            ("trailing-newline", format!("{a}\n{b}\n").into_bytes()),
            ("no-trailing-newline", format!("{a}\n{b}").into_bytes()),
            ("crlf", format!("{a}\r\n{b}\r\n").into_bytes()),
            (
                "blank-lines-at-end",
                format!("{a}\n{b}\n\n  \n").into_bytes(),
            ),
            (
                "garbage-last-line",
                format!("{a}\n{b}\n{{\"seq\":3,\"event\":{{\"type\":\"textD").into_bytes(),
            ),
            (
                "garbage-then-newline",
                format!("{a}\n{b}\nnot json\n\n").into_bytes(),
            ),
            ("all-garbage", b"nope\n{\"seq\":\nstill nope".to_vec()),
            (
                "multi-chunk-last-line",
                format!("{a}\n{big}\n").into_bytes(),
            ),
            (
                "multi-chunk-last-line-unterminated",
                format!("{a}\n{big}").into_bytes(),
            ),
            (
                "multi-chunk-middle-line",
                format!("{a}\n{big}\n{fin}\n").into_bytes(),
            ),
            (
                "multi-chunk-garbage-tail",
                format!("{a}\n{b}\n{}", &big[..big.len() - 7]).into_bytes(),
            ),
            ("multi-chunk-only-line", big.clone().into_bytes()),
        ]
    }

    #[test]
    fn rev_lines_are_forward_lines_reversed() {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in tail_cases() {
            let path = dir.path().join(format!("{name}.jsonl"));
            std::fs::write(&path, &bytes).unwrap();
            let mut expected: Vec<Vec<u8>> =
                bytes.split(|b| *b == b'\n').map(<[u8]>::to_vec).collect();
            expected.reverse();
            assert_eq!(rev_lines(&path), expected, "{name}");
        }
        assert!(rev_lines(&dir.path().join("missing.jsonl")).is_empty());
    }

    #[test]
    fn tail_reads_match_a_full_forward_parse() {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in tail_cases() {
            let path = dir.path().join(format!("{name}.jsonl"));
            std::fs::write(&path, &bytes).unwrap();
            let all = read_lines(&path).unwrap();

            // Every valid event, newest-first.
            let mut expected = all.clone();
            expected.reverse();
            let rev: Vec<_> = RevEvents::open(&path)
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(rev, expected, "{name}");

            assert_eq!(
                last_valid_line(&path).unwrap(),
                all.last().cloned(),
                "{name}"
            );
            let old_scan_tail = (
                all.last().map(|(seq, _)| seq + 1).unwrap_or(1),
                bytes.last().is_some_and(|b| *b != b'\n'),
            );
            assert_eq!(scan_tail(&path).unwrap(), old_scan_tail, "{name}");
        }
        let missing = dir.path().join("missing.jsonl");
        assert_eq!(last_valid_line(&missing).unwrap(), None);
        assert_eq!(scan_tail(&missing).unwrap(), (1, false));
    }

    #[test]
    fn stale_sessions_unchanged_by_tail_reads() {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in tail_cases() {
            std::fs::write(dir.path().join(format!("{name}.jsonl")), bytes).unwrap();
        }
        std::fs::write(dir.path().join("ignored.resume"), "2").unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();

        // The pre-tail-read implementation: full parse, inspect the last event.
        let mut expected = Vec::new();
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let last = read_lines(&path).unwrap().into_iter().next_back();
            if matches!(last, Some((_, ref event)) if !matches!(event, AgentEvent::Done { .. })) {
                expected.push(path.file_stem().unwrap().to_str().unwrap().to_string());
            }
        }
        expected.sort();
        assert_eq!(journal.stale_sessions().unwrap(), expected);
        assert!(expected.contains(&"multi-chunk-garbage-tail".to_string()));
        assert!(!expected.contains(&"multi-chunk-middle-line".to_string()));
    }

    #[test]
    fn append_after_multi_chunk_torn_tail_isolates_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chat-1.jsonl");
        let big = line(7, text(&"y".repeat(3 * TAIL_CHUNK)));
        std::fs::write(
            &path,
            format!("{}\n{}", line(6, text("a")), &big[..big.len() / 2]),
        )
        .unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        assert_eq!(journal.append("chat-1", &text("b")).unwrap(), 7);
        assert!(matches!(
            journal.last_event("chat-1").unwrap(),
            Some((7, AgentEvent::TextDelta { .. }))
        ));
        assert_eq!(journal.replay("chat-1", 0).unwrap().len(), 2);
    }

    #[test]
    fn non_utf8_tail_line_is_skipped_as_malformed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chat-1.jsonl");
        let mut bytes = format!("{}\n", line(1, done())).into_bytes();
        // A torn write that split a multi-byte char.
        bytes
            .extend_from_slice(b"{\"seq\":2,\"event\":{\"type\":\"textDelta\",\"text\":\"\xE2\x82");
        std::fs::write(&path, bytes).unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        assert!(matches!(
            journal.last_event("chat-1").unwrap(),
            Some((1, AgentEvent::Done { .. }))
        ));
        assert!(journal.stale_sessions().unwrap().is_empty());
    }

    /// Findings #3 & #6 (Round 5):
    /// - Invalid / path-traversal chat IDs are rejected at admission on ALL
    ///   journal and policy paths (no file created outside `dir`).
    /// - Policy sidecars use `.tool-policy` (not `.jsonl`) so `stale_sessions()`
    ///   never enumerates them as event journals.
    /// - Batched decision writes persist multiple keys in one file write and
    ///   empty batches perform zero I/O.
    #[test]
    fn policy_path_confinement_batched_writes_and_stale_scan_isolation() {
        let outer = tempfile::tempdir().unwrap();
        let dir = outer.path().join("journals");
        let journal = RunJournal::open(&dir).unwrap();

        for bad in ["", ".", "..", "../escape", "a/b", r"a\b", "chat.jsonl", "c\0d"] {
            assert!(
                matches!(
                    journal.record_tool_output_decision(bad, "ek-1", ToolOutputDecision::Allowed),
                    Err(JournalError::InvalidChatId(_))
                ),
                "policy write must reject invalid id: {bad:?}"
            );
            assert!(
                matches!(
                    journal.tool_output_decision(bad, "ek-1"),
                    Err(JournalError::InvalidChatId(_))
                ),
                "policy read must reject invalid id: {bad:?}"
            );
            assert!(
                matches!(
                    journal.append(bad, &text("x")),
                    Err(JournalError::InvalidChatId(_))
                ),
                "append must reject invalid id: {bad:?}"
            );
            assert!(
                matches!(journal_paths(&dir, bad), Err(JournalError::InvalidChatId(_))),
                "journal_paths must reject invalid id: {bad:?}"
            );
        }
        // Finding #9 (Round 6): 243-byte chat IDs fit all suffixes (`<= 255`
        // bytes including `.tool-policy`), while 244/245-byte IDs are rejected
        // uniformly at admission so `.jsonl` can never succeed where `.tool-policy`
        // would exceed NAME_MAX (255 bytes).
        let max_valid_id = "a".repeat(MAX_JOURNAL_CHAT_ID_BYTES);
        let max_files = journal_paths(&dir, &max_valid_id).unwrap();
        assert_eq!(
            max_files.tool_policy.file_name().unwrap().len(),
            MAX_JOURNAL_FILENAME_BYTES
        );
        for overlong in [
            "a".repeat(MAX_JOURNAL_CHAT_ID_BYTES + 1),
            "a".repeat(245),
        ] {
            assert!(matches!(
                journal.append(&overlong, &text("x")),
                Err(JournalError::InvalidChatId(_))
            ));
            assert!(matches!(
                journal.record_tool_output_decision(&overlong, "ek-1", ToolOutputDecision::Allowed),
                Err(JournalError::InvalidChatId(_))
            ));
            assert!(matches!(
                journal_paths(&dir, &overlong),
                Err(JournalError::InvalidChatId(_))
            ));
        }
        assert!(
            !outer.path().join("escape.tool-policy").exists(),
            "no file may be created outside the journals directory"
        );

        // Empty batch performs zero I/O (does not even create the policy file).
        journal.record_tool_output_decisions("chat-ok", &[]).unwrap();
        let files = journal_paths(&dir, "chat-ok").unwrap();
        assert!(!files.tool_policy.exists());

        // Batched write persists multiple decisions into `{chat}.tool-policy`,
        // and `stale_sessions()` ignores `.tool-policy` completely.
        journal
            .record_tool_output_decisions(
                "chat-ok",
                &[
                    ("ek-1", ToolOutputDecision::Allowed),
                    ("ek-2", ToolOutputDecision::Suppressed),
                ],
            )
            .unwrap();
        assert!(files.tool_policy.is_file());
        assert_eq!(
            files.tool_policy.extension().and_then(|e| e.to_str()),
            Some("tool-policy")
        );
        assert_eq!(
            journal.tool_output_decision("chat-ok", "ek-1").unwrap(),
            Some(ToolOutputDecision::Allowed)
        );
        assert_eq!(
            journal.tool_output_decision("chat-ok", "ek-2").unwrap(),
            Some(ToolOutputDecision::Suppressed)
        );
        assert!(
            journal.stale_sessions().unwrap().is_empty(),
            "stale_sessions must never treat .tool-policy as an event journal"
        );
    }
}
