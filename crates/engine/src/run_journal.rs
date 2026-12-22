use std::collections::{HashMap, HashSet};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    execution_key: Option<String>,
}

#[derive(Serialize)]
struct JournalLineRef<'a> {
    seq: u64,
    event: &'a AgentEvent,
    #[serde(skip_serializing_if = "Option::is_none")]
    execution_key: Option<&'a str>,
}

const FLUSH_AFTER: std::time::Duration = std::time::Duration::from_millis(100);
const FLUSH_BYTES: usize = 64 * 1024;
const IDLE_FLUSH: std::time::Duration = std::time::Duration::from_secs(1);
const MAX_PENDING: usize = 8 * 1024 * 1024;

struct ChatJournal {
    file: File,
    next_seq: u64,
    needs_newline: bool,
    pending: Vec<u8>,
    pending_since: Option<std::time::Instant>,
    failing: bool,
}

impl ChatJournal {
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
            self.pending_since = Some(std::time::Instant::now());
            return Ok(());
        }
        let lost = self.pending.iter().filter(|b| **b == b'\n').count();
        self.pending.clear();
        self.pending_since = None;
        self.needs_newline = true;
        tracing::error!(chat = %chat, error = %err, lost, "journal write failed; events dropped");
        Err(err.into())
    }
}

pub struct RunJournal {
    dir: PathBuf,
    shared: Arc<Shared>,
    flusher: Option<std::thread::JoinHandle<()>>,
    tool_output_policy_lock: Mutex<()>,
}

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

struct Shared {
    open_files: Mutex<HashMap<String, ChatJournal>>,
    wake: Condvar,
    closed: std::sync::atomic::AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, ChatJournal>> {
        self.open_files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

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

    fn halted_path(&self, chat_id: &str) -> Result<PathBuf, JournalError> {
        validated_journal_path(&self.dir, chat_id, "halted")
    }

    fn limited_path(&self, chat_id: &str) -> Result<PathBuf, JournalError> {
        validated_journal_path(&self.dir, chat_id, "limited")
    }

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

    pub fn note_shutdown_interrupt(&self, chat_id: &str, at_ms: i64) {
        let Ok(path) = self.shutdown_path(chat_id) else {
            tracing::warn!(chat = %chat_id, "refusing shutdown marker write for invalid chat id");
            return;
        };
        if let Err(err) = std::fs::write(path, at_ms.to_string()) {
            tracing::warn!(chat = %chat_id, error = %err, "shutdown marker write failed");
        }
    }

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

    pub fn take_shutdown_subagents(&self) -> Result<Vec<(String, Vec<String>)>, JournalError> {
        self.take_marks("subagents")
    }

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

    pub fn note_user_stop(&self, chat_id: &str) {
        let Ok(path) = self.stop_path(chat_id) else {
            tracing::warn!(chat = %chat_id, "refusing stop marker write for invalid chat id");
            return;
        };
        if let Err(err) = std::fs::write(path, b"") {
            tracing::warn!(chat = %chat_id, error = %err, "stop marker write failed");
        }
    }

    pub fn user_stopped(&self, chat_id: &str) -> bool {
        self.stop_path(chat_id).is_ok_and(|path| path.exists())
    }

    pub fn clear_user_stop(&self, chat_id: &str) {
        if let Ok(path) = self.stop_path(chat_id) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// `chat_id` was stopped on purpose (the stop button, `interrupt_chat`,
    /// an orchestrator's interrupt) at `at_ms`: kept beside its journal
    /// (`{chat_id}.halted`) until its next turn starts, so the stop outlives
    /// a restart that loses its session row. Never written for a turn the
    /// engine's own shutdown cut (that turn is resumed instead).
    pub fn note_halted(&self, chat_id: &str, at_ms: i64) {
        let Ok(path) = self.halted_path(chat_id) else {
            tracing::warn!(chat = %chat_id, "refusing stop mark write for invalid chat id");
            return;
        };
        if let Err(err) = std::fs::write(path, at_ms.to_string()) {
            tracing::warn!(chat = %chat_id, error = %err, "stop mark write failed");
        }
    }

    /// When `chat_id` was stopped on purpose, if it was and no turn started
    /// since ([`Self::note_halted`]).
    pub fn halted_at(&self, chat_id: &str) -> Option<i64> {
        let path = self.halted_path(chat_id).ok()?;
        std::fs::read_to_string(path).ok()?.trim().parse().ok()
    }

    /// Its next turn started: no longer stopped.
    pub fn clear_halted(&self, chat_id: &str) {
        if let Ok(path) = self.halted_path(chat_id) {
            let _ = std::fs::remove_file(path);
        }
    }

    pub fn clear_resume_attempts(&self, chat_id: &str) {
        if let Ok(path) = self.attempts_path(chat_id) {
            let _ = std::fs::remove_file(path);
        }
    }

    pub fn append(&self, chat_id: &str, event: &AgentEvent) -> Result<u64, JournalError> {
        self.append_with_execution_key(chat_id, event, None)
    }

    pub fn append_with_execution_key(
        &self,
        chat_id: &str,
        event: &AgentEvent,
        execution_key: Option<&str>,
    ) -> Result<u64, JournalError> {
        let path = self.path_for(chat_id)?;
        let mut files = self.lock();
        if !files.contains_key(chat_id) {
            const OPEN_FILE_CAP: usize = 16;
            if files.len() >= OPEN_FILE_CAP {
                for (chat, journal) in files.iter_mut() {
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

    pub fn flush(&self, chat_id: &str) {
        if let Some(journal) = self.lock().get_mut(chat_id) {
            let _ = journal.write_pending(chat_id);
        }
    }

    pub fn flush_all(&self) {
        for (chat, journal) in self.lock().iter_mut() {
            let _ = journal.write_pending(chat);
        }
    }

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

    pub fn last_event(&self, chat_id: &str) -> Result<Option<(u64, AgentEvent)>, JournalError> {
        let path = self.path_for(chat_id)?;
        self.flush(chat_id);
        last_valid_line(&path)
    }

    pub fn events_rev(
        &self,
        chat_id: &str,
    ) -> Result<impl Iterator<Item = Result<(u64, AgentEvent), JournalError>>, JournalError> {
        let path = self.path_for(chat_id)?;
        self.flush(chat_id);
        RevEvents::open(&path)
    }

    pub fn tool_exchange(
        &self,
        chat_id: &str,
        tool_id: &str,
    ) -> Result<Option<ToolExchange>, JournalError> {
        self.tool_exchange_impl(chat_id, tool_id, None)
    }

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

    /// The newest call of each `(tool id, execution key)` in `wanted`, found in one pass over
    /// the chat's journal: a chat can hold thousands of calls in a journal of 100 MB.
    pub fn tool_calls_for_keys(
        &self,
        chat_id: &str,
        wanted: &HashSet<(&str, &str)>,
    ) -> Result<HashMap<(String, String), ToolCall>, JournalError> {
        let mut found = HashMap::new();
        if wanted.is_empty() {
            return Ok(found);
        }
        let path = self.path_for(chat_id)?;
        self.flush(chat_id);
        let Some(mut lines) = RevLines::open(&path)? else {
            return Ok(found);
        };
        while found.len() < wanted.len()
            && let Some(raw) = lines.next_line()?
        {
            if !contains(&raw, b"\"toolCall\"") {
                continue;
            }
            let Ok(line) = std::str::from_utf8(&raw) else {
                continue;
            };
            let Some(parsed) = parse_journal_line(&path, line) else {
                continue;
            };
            let Some(key) = parsed.execution_key else {
                continue;
            };
            let mut event = parsed.event;
            while let AgentEvent::Subagent { event: inner, .. } = event {
                event = *inner;
            }
            if let AgentEvent::ToolCall { id, call } = event
                && wanted.contains(&(id.as_str(), key.as_str()))
            {
                found.entry((id, key)).or_insert(call);
            }
        }
        Ok(found)
    }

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
            match last_valid_line(&path)? {
                Some((_, AgentEvent::Done { .. })) | None => {}
                Some(_) => stale.push(chat_id.to_string()),
            }
        }
        stale.sort();
        Ok(stale)
    }

    fn tool_output_policy_path(&self, chat_id: &str) -> Result<PathBuf, JournalError> {
        validated_journal_path(&self.dir, chat_id, "tool-policy")
    }

    pub fn record_tool_output_decision(
        &self,
        chat_id: &str,
        execution_key: &str,
        decision: ToolOutputDecision,
    ) -> Result<(), JournalError> {
        self.record_tool_output_decisions(chat_id, &[(execution_key, decision)])
    }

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

#[derive(Debug, Clone, PartialEq)]
pub struct ToolExchange {
    pub call: ToolCall,
    pub result: Option<ToolResultRecord>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResultRecord {
    pub output: Option<String>,
    pub exit_code: Option<i32>,
    pub is_error: bool,
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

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

fn parse_line(path: &Path, line: &str) -> Option<(u64, AgentEvent)> {
    parse_journal_line(path, line).map(|parsed| (parsed.seq, parsed.event))
}

fn last_valid_line(path: &Path) -> Result<Option<(u64, AgentEvent)>, JournalError> {
    RevEvents::open(path)?.next().transpose()
}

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

const TAIL_CHUNK: usize = 64 * 1024;

struct RevLines {
    file: File,
    pos: u64,
    buf: Vec<u8>,
    finished: bool,
}

impl RevLines {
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

struct RevEvents {
    path: PathBuf,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalFilePaths {
    pub events: PathBuf,
    pub resume: PathBuf,
    pub tool_policy: PathBuf,
}

const MAX_JOURNAL_FILENAME_BYTES: usize = 255;

const LONGEST_JOURNAL_EXT: &str = "tool-policy";

const MAX_JOURNAL_CHAT_ID_BYTES: usize = MAX_JOURNAL_FILENAME_BYTES - 1 - LONGEST_JOURNAL_EXT.len();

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
        assert_eq!(journal.replay("chat-1", 99).unwrap().len(), 3);
    }

    fn on_disk(dir: &Path, chat: &str) -> Vec<u64> {
        read_lines(&dir.join(format!("{chat}.jsonl")))
            .unwrap()
            .into_iter()
            .map(|(seq, _)| seq)
            .collect()
    }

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

    #[cfg(unix)]
    #[test]
    fn a_failed_write_is_retried_not_left_as_a_gap() {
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
        assert_eq!(journal.resume_attempts("chat-1", 2_001), 0);
        assert_eq!(journal.note_resume_attempt("chat-1", 9_000, 5_000), 1);
        journal.clear_resume_attempts("chat-1");
        assert_eq!(journal.resume_attempts("chat-1", 0), 0);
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

        journal.record_tool_output_decisions("chat-ok", &[]).unwrap();
        let files = journal_paths(&dir, "chat-ok").unwrap();
        assert!(!files.tool_policy.exists());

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

    #[test]
    fn calls_looked_up_together_match_the_ones_looked_up_alone() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        let call = |id: &str, command: &str| AgentEvent::ToolCall {
            id: id.into(),
            call: ToolCall::Exec {
                command: command.into(),
            },
        };
        let mut add = |event: AgentEvent, key: Option<&str>| {
            journal.append_with_execution_key("c", &event, key).unwrap();
        };
        add(call("a", "first"), Some("k1"));
        add(call("a", "reused, other run"), Some("k2"));
        add(call("a", "reused, same run"), Some("k1"));
        add(call("b", "no key"), None);
        add(
            AgentEvent::Subagent {
                parent_tool_use_id: "a".into(),
                event: Box::new(call("nested", "in a subagent")),
            },
            Some("k1"),
        );
        add(call("unwanted", "\"toolCall\" a k1"), Some("k1"));

        let wanted = HashSet::from([
            ("a", "k1"),
            ("a", "k2"),
            ("b", "k1"),
            ("nested", "k1"),
            ("missing", "k1"),
        ]);
        let found = journal.tool_calls_for_keys("c", &wanted).unwrap();
        for (id, key) in &wanted {
            assert_eq!(
                found.get(&(id.to_string(), key.to_string())).cloned(),
                journal
                    .tool_exchange_for_key("c", id, key)
                    .unwrap()
                    .map(|exchange| exchange.call),
                "{id} {key}"
            );
        }
        assert_eq!(found.len(), 3);
        assert!(journal.tool_calls_for_keys("none", &wanted).unwrap().is_empty());
        assert!(journal.tool_calls_for_keys("c", &HashSet::new()).unwrap().is_empty());
    }
}
