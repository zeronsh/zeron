//! Persistent SQLite FTS5 index for searching chat message contents.
//!
//! Stored in `{store_root}/chat-search.sqlite3` beside `docs.sqlite3` so heavy
//! backfills and queries never contend with CRDT snapshot writes, and a schema
//! bump or damaged file can be rebuilt cleanly without touching user data.
//!
//! - Reads use a dedicated read-only WAL connection so interactive searches do
//!   not block behind background indexing.
//! - A single background worker thread sleeps on a `Condvar` (zero idle wakeups)
//!   and coalesces live updates per chat as `ChatPersistence` flushes them.
//! - Backfill compares `(saved_at, max_delta_ordinal)` against `docs.sqlite3`
//!   and decodes at most one Loro snapshot at a time, leaving `DocHost`'s LRU
//!   untouched.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags, params};
use zeron_doc::{MessagePart, MessageRole, SessionDoc, SessionMessageEntry};
use zeron_proto::{ChatMessageSearchMatch, ChatMessageSearchResult, SearchChatMessagesRequest};
use zeron_sync::DocsStore;

const INDEX_FILE: &str = "chat-search.sqlite3";
const SCHEMA_VERSION: i32 = 1;
const SQLITE_CACHE_KIB: i64 = -4096; // 4 MiB cache cap
const MAX_QUERY_CHARS: usize = 256;
const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;
const DEFAULT_PER_CHAT: usize = 1;
const MAX_PER_CHAT: usize = 10;
const MAX_MESSAGE_BYTES: usize = 64 * 1024;
const SNIPPET_CHARS: usize = 120;
const SNIPPET_LEAD_CHARS: usize = 34;
const FALLBACK_SCAN_LIMIT: usize = 3000;
const FALLBACK_TIME_BUDGET: Duration = Duration::from_millis(120);
const INITIAL_SEARCH_WAIT: Duration = Duration::from_millis(120);
const RECONCILE_INTERVAL: Duration = Duration::from_secs(30);
pub const CHAT_SEARCH_RPC_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Clone)]
struct IndexedMessage {
    message_id: String,
    role: &'static str,
    created_at: i64,
    body: String,
    tokens: String,
}

struct WorkerState {
    shutdown: bool,
    backfill_requested: bool,
    backfill_completed_once: bool,
    last_reconcile: Option<Instant>,
    live_updates: HashMap<String, Vec<IndexedMessage>>,
    deletes: HashSet<String>,
}

struct Inner {
    path: PathBuf,
    store: Arc<DocsStore>,
    read_conn: Mutex<Option<Connection>>,
    indexing: AtomicBool,
    worker_started: OnceLock<()>,
    state: Mutex<WorkerState>,
    wake: Condvar,
    /// Signaled once the initial backfill settles so a first search can return
    /// complete results immediately for small workspaces.
    progress: Condvar,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// Profile-scoped chat message search service.
#[derive(Clone)]
pub struct ChatSearch {
    inner: Arc<Inner>,
}

impl ChatSearch {
    pub fn new(store_root: impl AsRef<Path>, store: Arc<DocsStore>) -> Self {
        Self {
            inner: Arc::new(Inner {
                path: store_root.as_ref().join(INDEX_FILE),
                store,
                read_conn: Mutex::new(None),
                indexing: AtomicBool::new(false),
                worker_started: OnceLock::new(),
                state: Mutex::new(WorkerState {
                    shutdown: false,
                    backfill_requested: false,
                    backfill_completed_once: false,
                    last_reconcile: None,
                    live_updates: HashMap::new(),
                    deletes: HashSet::new(),
                }),
                wake: Condvar::new(),
                progress: Condvar::new(),
                worker: Mutex::new(None),
            }),
        }
    }

    /// Trigger a background backfill/reconcile so the next search finds the
    /// index warm. Cheap and idempotent; does nothing if recently reconciled.
    pub fn warm(&self) {
        self.request_backfill(false);
    }

    /// Enqueue a live update from an already-open `SessionDoc` (called after
    /// `ChatPersistence` flushes). Does not decode Loro from disk and never
    /// blocks the persister on SQLite writes.
    pub fn index_live_doc(&self, chat_id: &str, doc: &SessionDoc) {
        if !is_chat_doc_id(chat_id) {
            return;
        }
        let Ok(entries) = doc.read_entries_shared() else {
            return;
        };
        let messages = extract_entries(&entries);
        self.ensure_worker();
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.shutdown {
            return;
        }
        state.deletes.remove(chat_id);
        state.live_updates.insert(chat_id.to_owned(), messages);
        self.inner.wake.notify_one();
    }

    /// Remove a deleted chat's messages from the index.
    pub fn remove_chat(&self, chat_id: &str) {
        if !is_chat_doc_id(chat_id) {
            return;
        }
        // If no index file exists yet and the worker hasn't started, there is
        // nothing to delete.
        if self.inner.worker_started.get().is_none() && !self.inner.path.exists() {
            return;
        }
        self.ensure_worker();
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.shutdown {
            return;
        }
        state.live_updates.remove(chat_id);
        state.deletes.insert(chat_id.to_owned());
        self.inner.wake.notify_one();
    }

    /// Search locally stored chat messages matching `request.query`.
    pub async fn search(
        &self,
        request: SearchChatMessagesRequest,
    ) -> Result<ChatMessageSearchResult, String> {
        let query = request.query.trim().to_owned();
        if query.is_empty() {
            return Ok(ChatMessageSearchResult {
                matches: Vec::new(),
                truncated: false,
                indexing: self.inner.indexing.load(Ordering::Acquire),
            });
        }
        if query.chars().count() > MAX_QUERY_CHARS {
            return Err("search query is too long".into());
        }
        let limit = request
            .limit
            .map(usize::from)
            .unwrap_or(DEFAULT_LIMIT)
            .clamp(1, MAX_LIMIT);
        let per_chat = request
            .per_chat
            .map(usize::from)
            .unwrap_or(DEFAULT_PER_CHAT)
            .clamp(1, MAX_PER_CHAT);

        self.request_backfill(false);

        let inner = self.inner.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let guard = CancelOnDrop(cancelled.clone());
        let result = tokio::task::spawn_blocking(move || {
            search_blocking(&inner, &query, limit, per_chat, &cancelled)
        })
        .await
        .map_err(|e| format!("chat search task failed: {e}"))?;
        drop(guard);
        result
    }

    /// Stop the background worker cleanly on engine shutdown.
    pub async fn shutdown(&self) {
        {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.shutdown = true;
            self.inner.wake.notify_all();
            self.inner.progress.notify_all();
        }
        let handle = self
            .inner
            .worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = handle {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = handle.join();
            })
            .await;
        }
        *self.inner.read_conn.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn request_backfill(&self, force: bool) {
        self.ensure_worker();
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.shutdown {
            return;
        }
        let due = force
            || !state.backfill_completed_once
            || state
                .last_reconcile
                .is_none_or(|t| t.elapsed() >= RECONCILE_INTERVAL);
        if due && !state.backfill_requested {
            state.backfill_requested = true;
            self.inner.indexing.store(true, Ordering::Release);
            self.inner.wake.notify_one();
        }
    }

    fn ensure_worker(&self) {
        self.inner.worker_started.get_or_init(|| {
            let inner = self.inner.clone();
            if let Ok(handle) = std::thread::Builder::new()
                .name("zeron-chat-search".into())
                .spawn(move || worker_loop(&inner))
            {
                *self.inner.worker.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
            }
        });
    }
}

struct CancelOnDrop(Arc<AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn is_chat_doc_id(doc_id: &str) -> bool {
    !doc_id.is_empty()
        && !matches!(doc_id, "registry1" | "workspace" | "workspace2")
        && !doc_id.contains("--sub--")
        && !doc_id.ends_with(".pre-chat2")
}

fn open_write_conn(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match init_db(path) {
        Ok(conn) => Ok(conn),
        Err(err) => {
            tracing::warn!(%err, path = %path.display(), "chat search: rebuilding damaged index");
            remove_db_files(path);
            init_db(path)
        }
    }
}

fn remove_db_files(path: &Path) {
    let _ = std::fs::remove_file(path);
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    let _ = std::fs::remove_file(&wal);
    let mut shm = path.as_os_str().to_os_string();
    shm.push("-shm");
    let _ = std::fs::remove_file(&shm);
}

fn init_db(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "cache_size", SQLITE_CACHE_KIB)?;
    conn.busy_timeout(Duration::from_secs(2))?;
    let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version != SCHEMA_VERSION {
        drop(conn);
        remove_db_files(path);
        let fresh = Connection::open(path)?;
        fresh.pragma_update(None, "journal_mode", "WAL")?;
        fresh.pragma_update(None, "synchronous", "NORMAL")?;
        fresh.pragma_update(None, "temp_store", "MEMORY")?;
        fresh.pragma_update(None, "cache_size", SQLITE_CACHE_KIB)?;
        fresh.busy_timeout(Duration::from_secs(2))?;
        create_schema(&fresh)?;
        return Ok(fresh);
    }
    create_schema(&conn)?;
    Ok(conn)
}

fn create_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS indexed_chats (
             chat_id TEXT PRIMARY KEY,
             saved_at INTEGER NOT NULL,
             delta_ord INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS chat_messages (
             id INTEGER PRIMARY KEY,
             chat_id TEXT NOT NULL,
             message_id TEXT NOT NULL,
             role TEXT NOT NULL,
             created_at INTEGER NOT NULL,
             body TEXT NOT NULL,
             tokens TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_chat_messages_chat ON chat_messages(chat_id);
         CREATE INDEX IF NOT EXISTS idx_chat_messages_created ON chat_messages(created_at DESC);
         CREATE VIRTUAL TABLE IF NOT EXISTS chat_messages_fts USING fts5(
             body,
             tokens,
             content='chat_messages',
             content_rowid='id',
             tokenize='unicode61'
         );
         CREATE TRIGGER IF NOT EXISTS chat_messages_ai AFTER INSERT ON chat_messages BEGIN
             INSERT INTO chat_messages_fts(rowid, body, tokens) VALUES (new.id, new.body, new.tokens);
         END;
         CREATE TRIGGER IF NOT EXISTS chat_messages_ad AFTER DELETE ON chat_messages BEGIN
             INSERT INTO chat_messages_fts(chat_messages_fts, rowid, body, tokens) VALUES ('delete', old.id, old.body, old.tokens);
         END;
         CREATE TRIGGER IF NOT EXISTS chat_messages_au AFTER UPDATE ON chat_messages BEGIN
             INSERT INTO chat_messages_fts(chat_messages_fts, rowid, body, tokens) VALUES ('delete', old.id, old.body, old.tokens);
             INSERT INTO chat_messages_fts(rowid, body, tokens) VALUES (new.id, new.body, new.tokens);
         END;",
    )?;
    conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

fn open_read_conn(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "cache_size", SQLITE_CACHE_KIB)?;
    conn.busy_timeout(Duration::from_millis(500))?;
    Ok(conn)
}

fn worker_loop(inner: &Inner) {
    let mut conn = match open_write_conn(&inner.path) {
        Ok(conn) => conn,
        Err(err) => {
            tracing::warn!(%err, path = %inner.path.display(), "chat search: failed to open index");
            inner.indexing.store(false, Ordering::Release);
            inner.progress.notify_all();
            return;
        }
    };
    // Notify any reader waiting for the database file to appear.
    inner.progress.notify_all();

    loop {
        let (do_backfill, updates, deletes) = {
            let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if state.shutdown {
                    return;
                }
                if state.backfill_requested
                    || !state.live_updates.is_empty()
                    || !state.deletes.is_empty()
                {
                    let do_backfill = state.backfill_requested;
                    state.backfill_requested = false;
                    let updates = std::mem::take(&mut state.live_updates);
                    let deletes = std::mem::take(&mut state.deletes);
                    break (do_backfill, updates, deletes);
                }
                state = inner.wake.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };

        if !deletes.is_empty() {
            if let Err(err) = apply_deletes(&mut conn, &deletes) {
                tracing::debug!(%err, "chat search: delete failed");
            }
        }

        if !updates.is_empty() {
            let rev_map: HashMap<String, (i64, i64)> = inner
                .store
                .list_snapshot_revisions()
                .unwrap_or_default()
                .into_iter()
                .map(|(id, saved, ord)| (id, (saved, ord)))
                .collect();
            for (chat_id, messages) in updates {
                let (saved_at, delta_ord) = rev_map.get(&chat_id).copied().unwrap_or((0, 0));
                if let Err(err) = replace_chat_messages(&mut conn, &chat_id, saved_at, delta_ord, &messages) {
                    tracing::debug!(chat = %chat_id, %err, "chat search: live index failed");
                }
            }
        }

        if do_backfill {
            inner.indexing.store(true, Ordering::Release);
            backfill(&mut conn, inner);
            let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.backfill_completed_once = true;
            state.last_reconcile = Some(Instant::now());
            inner.indexing.store(false, Ordering::Release);
            inner.progress.notify_all();
        }
    }
}

fn backfill(conn: &mut Connection, inner: &Inner) {
    let revisions = match inner.store.list_snapshot_revisions() {
        Ok(rows) => rows,
        Err(err) => {
            tracing::debug!(%err, "chat search: failed to list snapshot revisions");
            return;
        }
    };

    let mut existing: HashMap<String, (i64, i64)> = HashMap::new();
    if let Ok(mut stmt) = conn.prepare("SELECT chat_id, saved_at, delta_ord FROM indexed_chats") {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (row.get::<_, i64>(1)?, row.get::<_, i64>(2)?),
            ))
        }) {
            for row in rows.flatten() {
                existing.insert(row.0, row.1);
            }
        }
    }

    let mut live_ids = HashSet::with_capacity(revisions.len());
    let mut stale: Vec<(String, i64, i64)> = Vec::new();
    for (doc_id, saved_at, delta_ord) in revisions {
        if !is_chat_doc_id(&doc_id) {
            continue;
        }
        live_ids.insert(doc_id.clone());
        if existing.get(&doc_id) != Some(&(saved_at, delta_ord)) {
            stale.push((doc_id, saved_at, delta_ord));
        }
    }

    // Prune chats whose snapshots were deleted while the engine was offline.
    let gone: HashSet<String> = existing
        .keys()
        .filter(|id| !live_ids.contains(*id))
        .cloned()
        .collect();
    if !gone.is_empty() {
        let _ = apply_deletes(conn, &gone);
    }

    // Reindex newest chats first so early partial searches already surface
    // recent conversations.
    for (chat_id, saved_at, delta_ord) in stale {
        if inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .shutdown
        {
            return;
        }
        let Ok(Some(bytes)) = inner.store.load_snapshot(&chat_id) else {
            continue;
        };
        let raw = loro::LoroDoc::new();
        if raw.import(&bytes).is_err() {
            continue;
        }
        let doc = SessionDoc::from_doc(raw);
        let Ok(entries) = doc.read_entries_shared() else {
            continue;
        };
        let messages = extract_entries(&entries);
        // Drop LoroDoc before touching SQLite so peak RAM stays bounded to one chat.
        drop(entries);
        drop(doc);
        drop(bytes);

        if let Err(err) = replace_chat_messages(conn, &chat_id, saved_at, delta_ord, &messages) {
            tracing::debug!(chat = %chat_id, %err, "chat search: backfill write failed");
        }
    }
}

fn apply_deletes(conn: &mut Connection, chat_ids: &HashSet<String>) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    {
        let mut del_msgs = tx.prepare_cached("DELETE FROM chat_messages WHERE chat_id = ?1")?;
        let mut del_chat = tx.prepare_cached("DELETE FROM indexed_chats WHERE chat_id = ?1")?;
        for chat_id in chat_ids {
            del_msgs.execute(params![chat_id])?;
            del_chat.execute(params![chat_id])?;
        }
    }
    tx.commit()
}

fn replace_chat_messages(
    conn: &mut Connection,
    chat_id: &str,
    saved_at: i64,
    delta_ord: i64,
    messages: &[IndexedMessage],
) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    {
        let mut del = tx.prepare_cached("DELETE FROM chat_messages WHERE chat_id = ?1")?;
        del.execute(params![chat_id])?;
        let mut ins = tx.prepare_cached(
            "INSERT INTO chat_messages (chat_id, message_id, role, created_at, body, tokens)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for msg in messages {
            ins.execute(params![
                chat_id,
                msg.message_id,
                msg.role,
                msg.created_at,
                msg.body,
                msg.tokens,
            ])?;
        }
        let mut upsert = tx.prepare_cached(
            "INSERT INTO indexed_chats (chat_id, saved_at, delta_ord) VALUES (?1, ?2, ?3)
             ON CONFLICT(chat_id) DO UPDATE SET saved_at = excluded.saved_at, delta_ord = excluded.delta_ord",
        )?;
        upsert.execute(params![chat_id, saved_at, delta_ord])?;
    }
    tx.commit()
}

fn extract_entries(entries: &[Arc<SessionMessageEntry>]) -> Vec<IndexedMessage> {
    let mut out = Vec::new();
    for entry in entries {
        let mut body = String::new();
        for part in &entry.parts {
            match part {
                MessagePart::Text { text, .. } => push_piece(&mut body, text),
                MessagePart::Error { message, .. } => push_piece(&mut body, message),
                MessagePart::Visual { title, .. } => push_piece(&mut body, title),
                MessagePart::Input {
                    questions, answers, ..
                } => {
                    for q in questions {
                        if !q.header.trim().is_empty() {
                            push_piece(&mut body, &q.header);
                        }
                        if !q.question.trim().is_empty() {
                            push_piece(&mut body, &q.question);
                        }
                    }
                    if let Some(answers) = answers {
                        for a in answers {
                            for label in &a.labels {
                                push_piece(&mut body, label);
                            }
                        }
                    }
                }
                _ => {}
            }
            if body.len() >= MAX_MESSAGE_BYTES {
                break;
            }
        }
        if body.trim().is_empty() {
            continue;
        }
        if body.len() > MAX_MESSAGE_BYTES {
            let mut end = MAX_MESSAGE_BYTES;
            while end > 0 && !body.is_char_boundary(end) {
                end -= 1;
            }
            body.truncate(end);
        }
        let tokens = extract_camel_tokens(&body);
        let role = match entry.role {
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::System => "system",
        };
        out.push(IndexedMessage {
            message_id: entry.id.clone(),
            role,
            created_at: entry.created_at,
            body,
            tokens,
        });
    }
    out
}

fn push_piece(buf: &mut String, piece: &str) {
    let trimmed = piece.trim();
    if trimmed.is_empty() {
        return;
    }
    if !buf.is_empty() {
        buf.push('\n');
    }
    buf.push_str(trimmed);
}

/// Split camelCase / PascalCase identifiers (e.g. `CuaDriver` -> `Cua Driver`,
/// `HTTPServer` -> `HTTP Server`) into extra searchable FTS tokens. Returns an
/// empty string when no split-worthy identifiers exist so storage cost is zero.
fn extract_camel_tokens(text: &str) -> String {
    let mut out = String::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        if word.len() < 4 || !seen.insert(word) {
            continue;
        }
        let mut parts: Vec<&str> = Vec::new();
        let mut start = 0usize;
        let chars: Vec<(usize, char)> = word.char_indices().collect();
        for i in 1..chars.len() {
            let prev = chars[i - 1].1;
            let curr = chars[i].1;
            let next_lower = chars.get(i + 1).is_some_and(|(_, c)| c.is_lowercase());
            let boundary = (prev.is_lowercase() && curr.is_uppercase())
                || (prev.is_uppercase() && curr.is_uppercase() && next_lower)
                || (prev.is_alphabetic() != curr.is_alphabetic());
            if boundary {
                let idx = chars[i].0;
                if idx > start {
                    parts.push(&word[start..idx]);
                }
                start = idx;
            }
        }
        if start > 0 && parts.len() >= 1 {
            parts.push(&word[start..]);
            for part in parts {
                if part.chars().count() >= 2 {
                    if !out.is_empty() {
                        out.push(' ');
                    }
                    out.push_str(part);
                }
            }
        }
    }
    out
}

fn search_blocking(
    inner: &Inner,
    query: &str,
    limit: usize,
    per_chat: usize,
    cancelled: &AtomicBool,
) -> Result<ChatMessageSearchResult, String> {
    // On first search, wait briefly so small workspaces return complete results
    // on the very first call without needing a retry.
    {
        let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let deadline = Instant::now() + INITIAL_SEARCH_WAIT;
        while !state.shutdown && !state.backfill_completed_once {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (next, _) = inner
                .progress
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            state = next;
        }
    }

    if cancelled.load(Ordering::Acquire) {
        return Ok(ChatMessageSearchResult {
            matches: Vec::new(),
            truncated: false,
            indexing: inner.indexing.load(Ordering::Acquire),
        });
    }

    let mut conn_slot = inner.read_conn.lock().unwrap_or_else(|e| e.into_inner());
    if conn_slot.is_none() {
        if !inner.path.exists() {
            return Ok(ChatMessageSearchResult {
                matches: Vec::new(),
                truncated: false,
                indexing: inner.indexing.load(Ordering::Acquire),
            });
        }
        match open_read_conn(&inner.path) {
            Ok(conn) => *conn_slot = Some(conn),
            Err(err) => {
                tracing::debug!(%err, "chat search: read open failed");
                return Ok(ChatMessageSearchResult {
                    matches: Vec::new(),
                    truncated: false,
                    indexing: inner.indexing.load(Ordering::Acquire),
                });
            }
        }
    }
    let Some(conn) = conn_slot.as_ref() else {
        return Ok(ChatMessageSearchResult {
            matches: Vec::new(),
            truncated: false,
            indexing: inner.indexing.load(Ordering::Acquire),
        });
    };

    let fts_terms = tokenize_query(query);
    let display_needles = split_needles(query);
    let mut matches: Vec<ChatMessageSearchMatch> = Vec::new();
    let mut per_chat_counts: HashMap<String, usize> = HashMap::new();
    let mut seen_messages: HashSet<(String, String)> = HashSet::new();
    let mut truncated = false;

    if !fts_terms.is_empty() {
        let fts_expr = build_fts_query(&fts_terms);
        let fetch_limit = (limit.saturating_mul(per_chat).saturating_mul(4)).clamp(64, 500) as i64;
        if let Ok(mut stmt) = conn.prepare_cached(
            "SELECT m.chat_id, m.message_id, m.role, m.created_at, m.body
             FROM chat_messages_fts f
             JOIN chat_messages m ON m.id = f.rowid
             WHERE chat_messages_fts MATCH ?1
             ORDER BY bm25(chat_messages_fts) ASC, m.created_at DESC
             LIMIT ?2",
        ) {
            if let Ok(rows) = stmt.query_map(params![fts_expr, fetch_limit], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                ))
            }) {
                for row in rows.flatten() {
                    if cancelled.load(Ordering::Acquire) {
                        break;
                    }
                    let (chat_id, message_id, role, created_at, body) = row;
                    let count = per_chat_counts.entry(chat_id.clone()).or_insert(0);
                    if *count >= per_chat {
                        continue;
                    }
                    if matches.len() >= limit {
                        truncated = true;
                        break;
                    }
                    *count += 1;
                    seen_messages.insert((chat_id.clone(), message_id.clone()));
                    let (snippet, ranges) = build_snippet(&body, &display_needles);
                    matches.push(ChatMessageSearchMatch {
                        chat_id,
                        message_id,
                        role,
                        created_at,
                        snippet,
                        ranges,
                    });
                }
            }
        }
    }

    // Bounded substring fallback for mid-word or symbol queries (e.g. "загруз"
    // inside "перезагрузить" or punctuation queries) when FTS5 didn't fill the
    // requested limit.
    if matches.len() < limit && !display_needles.is_empty() && query.chars().count() >= 2 {
        let started = Instant::now();
        let folded_needles: Vec<Vec<char>> = display_needles
            .iter()
            .map(|n| n.chars().flat_map(char::to_lowercase).collect())
            .collect();
        if let Ok(mut stmt) = conn.prepare_cached(
            "SELECT chat_id, message_id, role, created_at, body
             FROM chat_messages
             ORDER BY created_at DESC
             LIMIT ?1",
        ) {
            if let Ok(rows) = stmt.query_map(params![FALLBACK_SCAN_LIMIT as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                ))
            }) {
                for (idx, row) in rows.flatten().enumerate() {
                    if idx % 32 == 0
                        && (cancelled.load(Ordering::Acquire)
                            || started.elapsed() >= FALLBACK_TIME_BUDGET)
                    {
                        truncated = true;
                        break;
                    }
                    let (chat_id, message_id, role, created_at, body) = row;
                    if seen_messages.contains(&(chat_id.clone(), message_id.clone())) {
                        continue;
                    }
                    let count = per_chat_counts.get(&chat_id).copied().unwrap_or(0);
                    if count >= per_chat {
                        continue;
                    }
                    if !contains_all_folded(&body, &folded_needles) {
                        continue;
                    }
                    if matches.len() >= limit {
                        truncated = true;
                        break;
                    }
                    *per_chat_counts.entry(chat_id.clone()).or_insert(0) += 1;
                    seen_messages.insert((chat_id.clone(), message_id.clone()));
                    let (snippet, ranges) = build_snippet(&body, &display_needles);
                    matches.push(ChatMessageSearchMatch {
                        chat_id,
                        message_id,
                        role,
                        created_at,
                        snippet,
                        ranges,
                    });
                }
            }
        }
    }

    Ok(ChatMessageSearchResult {
        matches,
        truncated,
        indexing: inner.indexing.load(Ordering::Acquire),
    })
}

fn tokenize_query(query: &str) -> Vec<String> {
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|term| !term.is_empty())
        .map(str::to_owned)
        .collect()
}

fn split_needles(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .filter(|term| !term.is_empty())
        .map(str::to_owned)
        .collect()
}

fn build_fts_query(terms: &[String]) -> String {
    let mut out = String::new();
    for term in terms {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push('"');
        for ch in term.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
        out.push_str("\"*");
    }
    out
}

fn contains_all_folded(haystack: &str, needles: &[Vec<char>]) -> bool {
    if haystack.is_ascii()
        && needles
            .iter()
            .all(|n| n.iter().all(|c| c.is_ascii()))
    {
        let hay = haystack.as_bytes();
        return needles.iter().all(|needle| {
            let nbytes: Vec<u8> = needle.iter().map(|&c| c as u8).collect();
            !nbytes.is_empty()
                && hay
                    .windows(nbytes.len())
                    .any(|w| w.iter().zip(&nbytes).all(|(a, b)| a.to_ascii_lowercase() == *b))
        });
    }
    let hay: Vec<char> = haystack.chars().flat_map(char::to_lowercase).collect();
    needles.iter().all(|needle| {
        !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle.as_slice())
    })
}

/// Build a single-line excerpt centered around the first matched term, with
/// exact UTF-8 byte ranges `[start, end)` for all term matches in the excerpt.
fn build_snippet(body: &str, needles: &[String]) -> (String, Vec<(u32, u32)>) {
    // Normalize whitespace to single spaces while building a compact line.
    let collapsed = collapse_whitespace(body);
    let ranges_full = find_case_insensitive_ranges(&collapsed, needles);
    let first_byte = ranges_full.first().map(|&(s, _)| s as usize).unwrap_or(0);

    let chars: Vec<(usize, char)> = collapsed.char_indices().collect();
    if chars.len() <= SNIPPET_CHARS {
        return (collapsed, ranges_full);
    }

    let first_char_idx = chars
        .binary_search_by_key(&first_byte, |&(b, _)| b)
        .unwrap_or_else(|i| i.saturating_sub(1));
    let mut start_char = first_char_idx.saturating_sub(SNIPPET_LEAD_CHARS);
    let mut end_char = (start_char + SNIPPET_CHARS).min(chars.len());
    if end_char - start_char < SNIPPET_CHARS {
        start_char = end_char.saturating_sub(SNIPPET_CHARS);
    }

    // Snap window edges to word boundaries when nearby so words aren't chopped.
    if start_char > 0 {
        let limit = (start_char + 12).min(first_char_idx);
        if let Some(pos) = (start_char..limit).find(|&i| chars[i].1 == ' ') {
            if pos + 1 < end_char {
                start_char = pos + 1;
            }
        }
    }
    if end_char < chars.len() {
        let floor = end_char.saturating_sub(12).max(first_char_idx + 1);
        if let Some(pos) = (floor..end_char).rev().find(|&i| chars[i].1 == ' ') {
            end_char = pos;
        }
    }

    let start_byte = chars[start_char].0;
    let end_byte = if end_char < chars.len() {
        chars[end_char].0
    } else {
        collapsed.len()
    };

    let mut snippet = String::with_capacity(end_byte - start_byte + 8);
    if start_char > 0 {
        snippet.push('…');
    }
    snippet.push_str(&collapsed[start_byte..end_byte]);
    if end_char < chars.len() {
        snippet.push('…');
    }
    let ranges = find_case_insensitive_ranges(&snippet, needles);
    (snippet, ranges)
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(4096));
    let mut prev_space = true;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Find non-overlapping sorted `[start, end)` UTF-8 byte ranges in `text`
/// matching any needle case-insensitively (Unicode safe, never splits chars).
fn find_case_insensitive_ranges(text: &str, needles: &[String]) -> Vec<(u32, u32)> {
    if text.is_empty() || needles.is_empty() {
        return Vec::new();
    }
    // Map every lowercased char back to its source byte span `(byte_start, byte_end)`.
    let mut folded: Vec<char> = Vec::with_capacity(text.len());
    let mut spans: Vec<(usize, usize)> = Vec::with_capacity(text.len());
    for (byte_start, ch) in text.char_indices() {
        let byte_end = byte_start + ch.len_utf8();
        for lc in ch.to_lowercase() {
            folded.push(lc);
            spans.push((byte_start, byte_end));
        }
    }

    let mut raw: Vec<(u32, u32)> = Vec::new();
    for needle in needles {
        let nchars: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
        if nchars.is_empty() || nchars.len() > folded.len() {
            continue;
        }
        let mut i = 0;
        while i + nchars.len() <= folded.len() {
            if folded[i..i + nchars.len()] == nchars[..] {
                let start = spans[i].0 as u32;
                let end = spans[i + nchars.len() - 1].1 as u32;
                raw.push((start, end));
                i += nchars.len();
            } else {
                i += 1;
            }
        }
    }
    if raw.is_empty() {
        return raw;
    }
    raw.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(raw.len());
    for (s, e) in raw {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save_chat(store: &DocsStore, chat_id: &str, messages: &[(&str, MessageRole, i64, &str)]) {
        let doc = SessionDoc::init(chat_id).unwrap();
        for (id, role, ts, text) in messages {
            doc.push_message(&SessionMessageEntry {
                id: (*id).into(),
                role: *role,
                parts: vec![MessagePart::Text {
                    id: format!("p-{id}"),
                    text: (*text).into(),
                }],
                created_at: *ts,
                device_id: "dev-1".into(),
                status: None,
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
        }
        let bytes = doc.export_snapshot().unwrap();
        store.save_snapshot(chat_id, &bytes).unwrap();
    }

    #[tokio::test]
    async fn backfills_searches_unicode_camelcase_midword_and_updates_live() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        save_chat(
            &store,
            "chat-ru",
            &[
                ("m1", MessageRole::User, 1_000, "Привет, нужно перезагрузить сервер"),
                ("m2", MessageRole::Assistant, 2_000, "Готово, CuaDriver и keep_awake работают"),
            ],
        );
        save_chat(
            &store,
            "chat-en",
            &[(
                "m3",
                MessageRole::Assistant,
                3_000,
                "Check docs.sqlite3 for Loro snapshots and FTS5 indexing",
            )],
        );
        // Non-chat docs must never appear in chat search.
        save_chat(
            &store,
            "chat-ru--sub--tool1",
            &[("s1", MessageRole::Assistant, 4_000, "secret subagent token xyzzy")],
        );

        let search = ChatSearch::new(dir.path(), store.clone());

        // Cyrillic case-insensitive prefix search via FTS5.
        let res = search
            .search(SearchChatMessagesRequest {
                query: "прив".into(),
                limit: None,
                per_chat: None,
            })
            .await
            .unwrap();
        assert_eq!(res.matches.len(), 1);
        assert_eq!(res.matches[0].chat_id, "chat-ru");
        assert_eq!(res.matches[0].message_id, "m1");
        let (s, e) = res.matches[0].ranges[0];
        assert_eq!(&res.matches[0].snippet[s as usize..e as usize], "Прив");

        // CamelCase part search ("driver" inside "CuaDriver").
        let res = search
            .search(SearchChatMessagesRequest {
                query: "driver".into(),
                limit: None,
                per_chat: None,
            })
            .await
            .unwrap();
        assert_eq!(res.matches.len(), 1);
        assert_eq!(res.matches[0].chat_id, "chat-ru");
        assert_eq!(res.matches[0].message_id, "m2");

        // Mid-word substring fallback ("загруз" inside "перезагрузить").
        let res = search
            .search(SearchChatMessagesRequest {
                query: "загруз".into(),
                limit: None,
                per_chat: None,
            })
            .await
            .unwrap();
        assert_eq!(res.matches.len(), 1);
        assert_eq!(res.matches[0].message_id, "m1");
        let (s, e) = res.matches[0].ranges[0];
        assert_eq!(&res.matches[0].snippet[s as usize..e as usize], "загруз");

        // Multi-word AND + punctuation safety.
        let res = search
            .search(SearchChatMessagesRequest {
                query: "sqlite3 \"Loro\"".into(),
                limit: None,
                per_chat: None,
            })
            .await
            .unwrap();
        assert_eq!(res.matches.len(), 1);
        assert_eq!(res.matches[0].chat_id, "chat-en");

        // Subagent docs excluded.
        let res = search
            .search(SearchChatMessagesRequest {
                query: "xyzzy".into(),
                limit: None,
                per_chat: None,
            })
            .await
            .unwrap();
        assert!(res.matches.is_empty());

        // Live update + removal.
        let live_doc = SessionDoc::init("chat-live").unwrap();
        live_doc
            .push_message(&SessionMessageEntry {
                id: "m-live".into(),
                role: MessageRole::User,
                parts: vec![MessagePart::Text {
                    id: "p-live".into(),
                    text: "uniquephrase42 arrives live".into(),
                }],
                created_at: 5_000,
                device_id: "dev-1".into(),
                status: None,
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
        search.index_live_doc("chat-live", &live_doc);
        // Wait briefly for the background worker to flush the live update.
        let mut found_live = false;
        for _ in 0..50 {
            let res = search
                .search(SearchChatMessagesRequest {
                    query: "uniquephrase42".into(),
                    limit: None,
                    per_chat: None,
                })
                .await
                .unwrap();
            if res.matches.len() == 1 && res.matches[0].chat_id == "chat-live" {
                found_live = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(found_live, "live doc update must become searchable");

        search.remove_chat("chat-live");
        let mut removed = false;
        for _ in 0..50 {
            let res = search
                .search(SearchChatMessagesRequest {
                    query: "uniquephrase42".into(),
                    limit: None,
                    per_chat: None,
                })
                .await
                .unwrap();
            if res.matches.is_empty() {
                removed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(removed, "deleted chat must be removed from search index");

        search.shutdown().await;
    }

    #[test]
    fn camel_tokens_splits_identifiers_without_bloating_plain_prose() {
        assert_eq!(extract_camel_tokens("hello world plain text"), "");
        assert_eq!(
            extract_camel_tokens("CuaDriver HTTPServer keepAwake"),
            "Cua Driver HTTP Server keep Awake"
        );
    }

    #[test]
    fn snippet_centers_on_match_and_keeps_valid_utf8_ranges() {
        let long = format!("{} целевое слово {}", "текст ".repeat(40), "хвост ".repeat(40));
        let (snippet, ranges) = build_snippet(&long, &["целевое".into()]);
        assert!(snippet.starts_with('…'));
        assert!(snippet.ends_with('…'));
        assert_eq!(ranges.len(), 1);
        let (s, e) = ranges[0];
        assert_eq!(&snippet[s as usize..e as usize], "целевое");
    }
}
