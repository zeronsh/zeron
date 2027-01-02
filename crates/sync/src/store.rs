use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

#[derive(Debug, Clone)]
pub struct LoadedBase {
    pub token: u64,
    pub epoch: u32,
    pub version: loro::VersionVector,
    pub delta_rows: usize,
    pub delta_bytes: usize,
    pub base_bytes: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

impl From<rusqlite::Error> for StoreError {
    fn from(err: rusqlite::Error) -> Self {
        crate::store_recovery::note_error(&err);
        Self::Sqlite(err)
    }
}

pub(crate) fn store_blocking<T>(f: impl FnOnce() -> T) -> T {
    if tokio::runtime::Handle::try_current()
        .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
    {
        tokio::task::block_in_place(f)
    } else {
        f()
    }
}

const MIGRATIONS: &[&str] = &[
    "CREATE TABLE snapshots (
        doc_id   TEXT PRIMARY KEY,
        bytes    BLOB NOT NULL,
        saved_at INTEGER NOT NULL
     ) STRICT;
     CREATE TABLE processed_commands (
        command_id   TEXT PRIMARY KEY,
        processed_at INTEGER NOT NULL
     ) STRICT;",
    "ALTER TABLE snapshots ADD COLUMN cursor INTEGER;
     ALTER TABLE snapshots ADD COLUMN epoch INTEGER;",
    "CREATE TABLE chat_outbox (
        ordinal INTEGER PRIMARY KEY AUTOINCREMENT,
        doc_id TEXT NOT NULL,
        batch_id TEXT NOT NULL UNIQUE,
        bytes BLOB NOT NULL,
        needs_checkpoint INTEGER NOT NULL DEFAULT 0
     ) STRICT;
     CREATE INDEX chat_outbox_doc ON chat_outbox(doc_id,ordinal);
     CREATE TABLE chat_outbox_initialized (doc_id TEXT PRIMARY KEY) STRICT;",
    "ALTER TABLE snapshots ADD COLUMN cursor_verified INTEGER NOT NULL DEFAULT 0;",
    "CREATE TABLE chat_sync_jobs (
        doc_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        version INTEGER NOT NULL DEFAULT 1,
        PRIMARY KEY(doc_id, kind)
    ) STRICT;
    CREATE TABLE sync_job_clock (id INTEGER PRIMARY KEY CHECK(id=1), value INTEGER NOT NULL) STRICT;
    INSERT INTO sync_job_clock VALUES (1,0);",
    "ALTER TABLE chat_sync_jobs ADD COLUMN cursor TEXT NOT NULL DEFAULT '';",
    "CREATE TABLE IF NOT EXISTS chat_inbox (
        ordinal INTEGER PRIMARY KEY AUTOINCREMENT,
        doc_id TEXT NOT NULL,
        bytes BLOB NOT NULL
     ) STRICT;
     CREATE INDEX IF NOT EXISTS chat_inbox_doc ON chat_inbox(doc_id,ordinal);",
    "CREATE TABLE IF NOT EXISTS held_sends (
        ordinal INTEGER PRIMARY KEY AUTOINCREMENT,
        id TEXT NOT NULL UNIQUE,
        chat_id TEXT NOT NULL,
        payload TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        failure TEXT
    ) STRICT;
    CREATE INDEX IF NOT EXISTS held_sends_chat ON held_sends(chat_id,ordinal);
    CREATE TABLE IF NOT EXISTS chat_inbox (
        ordinal INTEGER PRIMARY KEY AUTOINCREMENT,
        doc_id TEXT NOT NULL,
        bytes BLOB NOT NULL
     ) STRICT;
     CREATE INDEX IF NOT EXISTS chat_inbox_doc ON chat_inbox(doc_id,ordinal);",
    "CREATE TABLE IF NOT EXISTS snapshot_deltas (
        ordinal INTEGER PRIMARY KEY AUTOINCREMENT,
        doc_id TEXT NOT NULL,
        bytes BLOB NOT NULL,
        cursor INTEGER NOT NULL
     ) STRICT;
     CREATE INDEX IF NOT EXISTS snapshot_deltas_doc ON snapshot_deltas(doc_id,ordinal);",
    "ADD COLUMN IF MISSING snapshot_deltas base_saved_at INTEGER NOT NULL DEFAULT 0",
    "ADD COLUMN IF MISSING snapshot_deltas seq INTEGER NOT NULL DEFAULT 0",
    "CREATE TABLE IF NOT EXISTS row_deltas (
        ordinal INTEGER PRIMARY KEY AUTOINCREMENT,
        doc_id TEXT NOT NULL,
        bytes BLOB NOT NULL,
        base_saved_at INTEGER NOT NULL,
        seq INTEGER NOT NULL
     ) STRICT;
     CREATE INDEX IF NOT EXISTS row_deltas_doc ON row_deltas(doc_id,ordinal);",
    "CREATE TABLE IF NOT EXISTS sidecar_blobs (
        blob_key     TEXT PRIMARY KEY,
        chat_id      TEXT NOT NULL,
        part_id      TEXT NOT NULL,
        content_type TEXT NOT NULL,
        rev          INTEGER NOT NULL,
        pending_body BLOB
     ) STRICT;",
    "ADD COLUMN IF MISSING sidecar_blobs pending_rev INTEGER",
    "UPDATE sidecar_blobs
     SET rev = rev + 1, pending_rev = rev + 1
     WHERE pending_body IS NOT NULL AND pending_rev IS NULL;",
];

const STORE_BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const BUSY_RETRY_DEADLINE: Duration = Duration::from_secs(20);
const BUSY_RETRY_INITIAL_BACKOFF: Duration = Duration::from_millis(25);
const BUSY_RETRY_MAX_BACKOFF: Duration = Duration::from_millis(200);
const OUTBOX_YIELD_MAX_WAIT: Duration = Duration::from_millis(500);

const JOURNAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;

const VACUUM_MIN_FREE_BYTES: i64 = 32 * 1024 * 1024;
const VACUUM_MIN_FREE_DENOMINATOR: i64 = 4;

const MAINTENANCE_BUSY_TIMEOUT: Duration = Duration::from_millis(250);
const MAINTENANCE_YIELD_BUSY_TIMEOUT: Duration = Duration::from_millis(50);
const SLEEP_FLUSH_MAINTENANCE_WAIT: Duration = Duration::from_secs(5);
const INCREMENTAL_VACUUM_PAGES: i64 = 256;

fn is_sqlite_busy(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(inner, _)
            if matches!(
                inner.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

pub(crate) struct TimedMutex<T> {
    state: Mutex<Option<T>>,
    released: Condvar,
}

pub(crate) struct TimedMutexGuard<'a, T> {
    lock: &'a TimedMutex<T>,
    value: Option<T>,
}

impl<T> std::ops::Deref for TimedMutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        self.value.as_ref().expect("timed mutex held")
    }
}

impl<T> std::ops::DerefMut for TimedMutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.value.as_mut().expect("timed mutex held")
    }
}

impl<T> Drop for TimedMutexGuard<'_, T> {
    fn drop(&mut self) {
        let mut slot = self
            .lock
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *slot = self.value.take();
        self.lock.released.notify_one();
    }
}

impl<T> TimedMutex<T> {
    fn new(value: T) -> Self {
        Self {
            state: Mutex::new(Some(value)),
            released: Condvar::new(),
        }
    }

    fn lock(&self) -> TimedMutexGuard<'_, T> {
        let mut slot = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(value) = slot.take() {
                return TimedMutexGuard {
                    lock: self,
                    value: Some(value),
                };
            }
            slot = self
                .released
                .wait(slot)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn try_lock_until(&self, deadline_at: Instant) -> Option<TimedMutexGuard<'_, T>> {
        let mut slot = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(value) = slot.take() {
                return Some(TimedMutexGuard {
                    lock: self,
                    value: Some(value),
                });
            }
            let remaining = deadline_at.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let (guard, _) = self
                .released
                .wait_timeout(slot, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            slot = guard;
        }
    }
}

fn sqlite_busy_err() -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
        None,
    )
}

fn retry_locked_conn<T>(
    mutex: &TimedMutex<Connection>,
    deadline: Duration,
    before_lock: impl Fn(),
    after_lock_yield: impl Fn() -> bool,
    busy_cap: impl Fn() -> Option<Duration>,
    on_busy: impl Fn(),
    op: &mut impl FnMut(&mut Connection) -> rusqlite::Result<T>,
) -> Result<T, StoreError> {
    let deadline_at = Instant::now() + deadline;
    let mut backoff = BUSY_RETRY_INITIAL_BACKOFF;
    let mut last_busy: Option<rusqlite::Error> = None;
    let mut yielded = false;
    loop {
        before_lock();
        let Some(mut conn) = mutex.try_lock_until(deadline_at) else {
            return Err(last_busy.unwrap_or_else(sqlite_busy_err).into());
        };
        if !yielded && after_lock_yield() {
            yielded = true;
            drop(conn);
            continue;
        }
        let remaining = deadline_at.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(last_busy.unwrap_or_else(sqlite_busy_err).into());
        }
        let attempt_cap = busy_cap().map_or(remaining, |cap| remaining.min(cap));
        let guard = BusyTimeoutRestore::bounded(&mut conn, attempt_cap);
        match op(guard.conn) {
            Ok(value) => return Ok(value),
            Err(err) if is_sqlite_busy(&err) => {
                drop(guard);
                drop(conn);
                on_busy();
                let left = deadline_at.saturating_duration_since(Instant::now());
                if left <= backoff {
                    return Err(err.into());
                }
                std::thread::sleep(backoff);
                if Instant::now() >= deadline_at {
                    return Err(err.into());
                }
                backoff = (backoff * 2).min(BUSY_RETRY_MAX_BACKOFF);
                last_busy = Some(err);
            }
            Err(err) => return Err(err.into()),
        }
    }
}

struct BusyTimeoutRestore<'a> {
    conn: &'a mut Connection,
    restore_to: Option<Duration>,
}

impl<'a> BusyTimeoutRestore<'a> {
    fn bounded(conn: &'a mut Connection, remaining: Duration) -> Self {
        if remaining >= STORE_BUSY_TIMEOUT {
            return Self {
                conn,
                restore_to: None,
            };
        }
        let current_ms = conn
            .pragma_query_value(None, "busy_timeout", |r| r.get::<_, i64>(0))
            .unwrap_or(STORE_BUSY_TIMEOUT.as_millis() as i64)
            .max(0) as u64;
        let current = Duration::from_millis(current_ms);
        if remaining < current && conn.busy_timeout(remaining).is_ok() {
            Self {
                conn,
                restore_to: Some(current),
            }
        } else {
            Self {
                conn,
                restore_to: None,
            }
        }
    }
}

impl Drop for BusyTimeoutRestore<'_> {
    fn drop(&mut self) {
        if let Some(timeout) = self.restore_to
            && let Err(err) = self.conn.busy_timeout(timeout)
        {
            tracing::warn!(%err, "docs store: busy timeout not restored");
        }
    }
}

struct OutboxGate {
    waiters: usize,
    sleep_flushes: usize,
    maintenance: Option<rusqlite::InterruptHandle>,
}

struct OutboxWaiterGuard<'a>(&'a (Mutex<OutboxGate>, Condvar));

impl<'a> OutboxWaiterGuard<'a> {
    fn enter(gate: &'a (Mutex<OutboxGate>, Condvar)) -> Self {
        let mut state = gate.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.waiters += 1;
        if let Some(handle) = &state.maintenance {
            handle.interrupt();
        }
        Self(gate)
    }
}

impl Drop for OutboxWaiterGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.waiters = state.waiters.saturating_sub(1);
        if state.waiters == 0 {
            self.0.1.notify_all();
        }
    }
}

struct MaintenanceGuard<'a>(&'a (Mutex<OutboxGate>, Condvar));

impl<'a> MaintenanceGuard<'a> {
    fn try_enter(gate: &'a (Mutex<OutboxGate>, Condvar), conn: &Connection) -> Option<Self> {
        let mut state = gate.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.waiters > 0 || state.sleep_flushes > 0 || state.maintenance.is_some() {
            return None;
        }
        state.maintenance = Some(conn.get_interrupt_handle());
        Some(Self(gate))
    }
}

impl Drop for MaintenanceGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.maintenance = None;
        self.0.1.notify_all();
    }
}

struct SleepFlushGuard<'a>(&'a (Mutex<OutboxGate>, Condvar));

impl<'a> SleepFlushGuard<'a> {
    fn enter(gate: &'a (Mutex<OutboxGate>, Condvar)) -> Self {
        let mut state = gate.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.sleep_flushes += 1;
        let deadline = Instant::now() + SLEEP_FLUSH_MAINTENANCE_WAIT;
        while let Some(handle) = &state.maintenance {
            handle.interrupt();
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let slice = remaining.min(MAINTENANCE_YIELD_BUSY_TIMEOUT);
            let (next_state, _) = gate
                .1
                .wait_timeout_while(state, slice, |s| s.maintenance.is_some())
                .unwrap_or_else(PoisonError::into_inner);
            state = next_state;
        }
        drop(state);
        Self(gate)
    }
}

impl Drop for SleepFlushGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.sleep_flushes = state.sleep_flushes.saturating_sub(1);
        if state.sleep_flushes == 0 {
            self.0.1.notify_all();
        }
    }
}

pub struct DocsStore {
    conn: TimedMutex<Connection>,
    snap_conn: TimedMutex<Connection>,
    outbox_gate: (Mutex<OutboxGate>, Condvar),
    failed_publications: Mutex<HashSet<String>>,
    pub snapshot_writer: std::sync::Arc<tokio::sync::Mutex<()>>,
    bases: Mutex<std::collections::HashMap<String, (u64, i64)>>,
    next_base: std::sync::atomic::AtomicU64,
    deltas_stopped: std::sync::atomic::AtomicBool,
    loaded: Mutex<std::collections::HashMap<String, LoadedBase>>,
    delta_merges: std::sync::atomic::AtomicU64,
    path: PathBuf,
    recovery: Option<crate::store_recovery::Recovery>,
    sync_jobs_changed: tokio::sync::watch::Sender<u64>,
    outbox_changed: tokio::sync::watch::Sender<u64>,
    outbox_changed_docs: Mutex<HashSet<String>>,
}

impl DocsStore {
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self, StoreError> {
        let data_dir = data_dir.as_ref();
        std::fs::create_dir_all(data_dir)?;
        let path = data_dir.join("docs.sqlite3");
        let damaged = path
            .exists()
            .then(|| crate::store_recovery::damage(&path))
            .flatten()
            .map(|reason| -> Result<_, StoreError> {
                tracing::error!(%reason, path = %path.display(), "docs store: damaged; rebuilding it");
                Ok((reason, crate::store_recovery::quarantine(&path)?))
            })
            .transpose()?;
        let mut conn = Connection::open(&path)?;
        conn.busy_timeout(STORE_BUSY_TIMEOUT)?;
        let page_count: i64 = conn.pragma_query_value(None, "page_count", |row| row.get(0))?;
        if page_count == 0 {
            conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "journal_size_limit", JOURNAL_SIZE_LIMIT_BYTES)?;
        migrate(&mut conn)?;
        conn.busy_timeout(MAINTENANCE_BUSY_TIMEOUT)?;
        checkpoint_truncate(&conn, &path, "open");
        conn.busy_timeout(STORE_BUSY_TIMEOUT)?;
        let recovery = damaged.map(|(reason, kept_at)| {
            let (salvaged_rows, damaged_tables) = crate::store_recovery::salvage(&kept_at, &conn);
            tracing::warn!(
                salvaged_rows,
                ?damaged_tables,
                kept_at = %kept_at.display(),
                "docs store: rebuilt; what wasn't readable comes back from the rooms"
            );
            crate::store_recovery::Recovery { reason, kept_at, salvaged_rows, damaged_tables }
        });
        let snap_conn = Connection::open(&path)?;
        snap_conn.busy_timeout(STORE_BUSY_TIMEOUT)?;
        snap_conn.pragma_update(None, "synchronous", "NORMAL")?;
        snap_conn.pragma_update(None, "journal_size_limit", JOURNAL_SIZE_LIMIT_BYTES)?;
        Ok(Self::with_connections(path, conn, snap_conn, recovery))
    }

    /// Read the existing cache for a device-local copy. Never migrate, repair
    /// or checkpoint the account's sync store as a side effect of that copy.
    pub fn open_read_only(data_dir: &Path) -> Result<Self, StoreError> {
        let path = data_dir.join("docs.sqlite3");
        let open =
            || Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY);
        let (conn, snap_conn) = (open()?, open()?);
        Ok(Self::with_connections(path, conn, snap_conn, None))
    }

    fn with_connections(
        path: PathBuf,
        conn: Connection,
        snap_conn: Connection,
        recovery: Option<crate::store_recovery::Recovery>,
    ) -> Self {
        Self {
            conn: TimedMutex::new(conn),
            snap_conn: TimedMutex::new(snap_conn),
            outbox_gate: (
                Mutex::new(OutboxGate {
                    waiters: 0,
                    sleep_flushes: 0,
                    maintenance: None,
                }),
                Condvar::new(),
            ),
            failed_publications: Mutex::new(HashSet::new()),
            snapshot_writer: std::sync::Arc::new(tokio::sync::Mutex::new(())),
            bases: Mutex::new(std::collections::HashMap::new()),
            next_base: std::sync::atomic::AtomicU64::new(1),
            deltas_stopped: std::sync::atomic::AtomicBool::new(false),
            loaded: Mutex::new(std::collections::HashMap::new()),
            delta_merges: std::sync::atomic::AtomicU64::new(0),
            path,
            recovery,
            sync_jobs_changed: tokio::sync::watch::Sender::new(0),
            outbox_changed: tokio::sync::watch::Sender::new(0),
            outbox_changed_docs: Mutex::new(HashSet::new()),
        }
    }

    /// Indexed range on the primary key. Both bounds are ASCII and the final
    /// hyphen in "--sub--" immediately precedes a period in binary collation.
    pub fn subagent_snapshot_ids(&self, chat_id: &str) -> Result<Vec<String>, StoreError> {
        store_blocking(|| {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT doc_id FROM snapshots WHERE doc_id >= ?1 AND doc_id < ?2 ORDER BY doc_id",
            )?;
            let ids = stmt
                .query_map(
                    params![format!("{chat_id}--sub--"), format!("{chat_id}--sub-.")],
                    |r| r.get(0),
                )?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(ids)
        })
    }

    fn has_outbox_waiters(&self) -> bool {
        self.outbox_gate
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .waiters
            > 0
    }

    fn maintenance_should_yield(&self) -> bool {
        let state = self
            .outbox_gate
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.waiters > 0 || state.sleep_flushes > 0
    }

    fn interrupt_maintenance(&self) -> bool {
        let state = self
            .outbox_gate
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(handle) = &state.maintenance {
            handle.interrupt();
            true
        } else {
            false
        }
    }

    fn wait_for_outbox(&self) {
        let state = self
            .outbox_gate
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.waiters == 0 {
            return;
        }
        let _ = self
            .outbox_gate
            .1
            .wait_timeout_while(state, OUTBOX_YIELD_MAX_WAIT, |s| s.waiters > 0)
            .unwrap_or_else(PoisonError::into_inner);
    }

    pub fn watch_sync_jobs(&self) -> tokio::sync::watch::Receiver<u64> {
        self.sync_jobs_changed.subscribe()
    }

    pub fn watch_outbox(&self) -> tokio::sync::watch::Receiver<u64> {
        self.outbox_changed.subscribe()
    }

    pub(crate) fn note_sync_jobs_changed(&self) {
        self.sync_jobs_changed.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn note_outbox_changed(&self, doc_id: &str) {
        {
            let mut docs = self
                .outbox_changed_docs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !docs.contains(doc_id) {
                docs.insert(doc_id.to_string());
            }
        }
        self.outbox_changed.send_modify(|v| *v = v.wrapping_add(1));
    }

    pub fn take_outbox_changes(&self) -> HashSet<String> {
        std::mem::take(
            &mut *self
                .outbox_changed_docs
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    pub fn recovery(&self) -> Option<&crate::store_recovery::Recovery> {
        self.recovery.as_ref()
    }

    pub fn flush_for_sleep(&self) -> bool {
        self.flush_for_sleep_inner(|| {})
    }

    fn flush_for_sleep_inner(&self, on_ready: impl FnOnce()) -> bool {
        store_blocking(|| {
            let _sleep = SleepFlushGuard::enter(&self.outbox_gate);
            on_ready();
            let _snapshots = self.snap_conn();
            let conn = self.conn();
            checkpoint_truncate(&conn, &self.path, "sleep")
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn enqueue_chat_update(
        &self,
        doc_id: &str,
        batch_id: &str,
        bytes: &[u8],
    ) -> Result<(), StoreError> {
        store_blocking(|| self.enqueue_chat_update_blocking(doc_id, batch_id, bytes))
    }

    pub fn enqueue_chat_updates(
        &self,
        doc_id: &str,
        updates: &[(String, Vec<u8>)],
    ) -> Result<(), StoreError> {
        store_blocking(|| {
            let entries: Vec<(&str, &[u8], bool)> = updates
                .iter()
                .map(|(batch_id, bytes)| (batch_id.as_str(), bytes.as_slice(), false))
                .collect();
            self.enqueue_chat_outbox_entries_blocking(doc_id, &entries)
        })
    }

    pub fn enqueue_chat_outbox_entries(
        &self,
        doc_id: &str,
        entries: &[(&str, &[u8], bool)],
    ) -> Result<(), StoreError> {
        store_blocking(|| self.enqueue_chat_outbox_entries_blocking(doc_id, entries))
    }

    #[cfg(feature = "mock-server")]
    pub fn exec_sql_for_test(&self, sql: &str) -> Result<(), StoreError> {
        store_blocking(|| {
            self.conn().execute_batch(sql)?;
            Ok(())
        })
    }

    pub(crate) fn retry_conn<T>(
        &self,
        mut op: impl FnMut(&mut Connection) -> rusqlite::Result<T>,
    ) -> Result<T, StoreError> {
        self.retry_conn_for(BUSY_RETRY_DEADLINE, &mut op)
    }

    fn retry_conn_for<T>(
        &self,
        deadline: Duration,
        op: &mut impl FnMut(&mut Connection) -> rusqlite::Result<T>,
    ) -> Result<T, StoreError> {
        retry_locked_conn(
            &self.conn,
            deadline,
            || {},
            || false,
            || {
                self.interrupt_maintenance()
                    .then_some(MAINTENANCE_YIELD_BUSY_TIMEOUT)
            },
            || {
                let _ = self.interrupt_maintenance();
            },
            op,
        )
    }

    fn retry_snap_conn<T>(
        &self,
        mut op: impl FnMut(&mut Connection) -> rusqlite::Result<T>,
    ) -> Result<T, StoreError> {
        retry_locked_conn(
            &self.snap_conn,
            BUSY_RETRY_DEADLINE,
            || self.wait_for_outbox(),
            || self.has_outbox_waiters(),
            || {
                self.interrupt_maintenance()
                    .then_some(MAINTENANCE_YIELD_BUSY_TIMEOUT)
            },
            || {
                let _ = self.interrupt_maintenance();
            },
            &mut op,
        )
    }

    fn enqueue_chat_update_blocking(
        &self,
        doc_id: &str,
        batch_id: &str,
        bytes: &[u8],
    ) -> Result<(), StoreError> {
        let _waiter = OutboxWaiterGuard::enter(&self.outbox_gate);
        let result = self.retry_conn(|conn| {
            conn.execute(
                "INSERT OR IGNORE INTO chat_outbox(doc_id,batch_id,bytes) VALUES (?1,?2,?3)",
                params![doc_id, batch_id, bytes],
            )
        });
        if matches!(result, Ok(n) if n > 0) {
            self.note_outbox_changed(doc_id);
        }
        if result.is_err() {
            self.failed_publications
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(doc_id.to_string());
        }
        result?;
        Ok(())
    }

    pub fn pending_chat_updates(&self, doc_id: &str) -> Result<Vec<(String, Vec<u8>)>, StoreError> {
        store_blocking(|| self.pending_chat_updates_blocking(doc_id))
    }

    pub fn pending_non_rejected_chat_updates(
        &self,
        doc_id: &str,
    ) -> Result<Vec<(String, Vec<u8>)>, StoreError> {
        store_blocking(|| {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT batch_id,bytes FROM chat_outbox WHERE doc_id=?1 AND needs_checkpoint=0 ORDER BY ordinal",
            )?;
            Ok(stmt
                .query_map(params![doc_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?)
        })
    }

    pub fn pending_uploadable_chat_updates(
        &self,
        doc_id: &str,
    ) -> Result<Vec<(String, Vec<u8>)>, StoreError> {
        store_blocking(|| {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT batch_id,bytes FROM chat_outbox \
                 WHERE doc_id=?1 AND needs_checkpoint=0 \
                 AND ordinal < COALESCE(\
                     (SELECT MIN(ordinal) FROM chat_outbox WHERE doc_id=?1 AND needs_checkpoint=1),\
                     9223372036854775807\
                 ) \
                 ORDER BY ordinal",
            )?;
            Ok(stmt
                .query_map(params![doc_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?)
        })
    }

    pub fn has_rejected_chat_updates(&self, doc_id: &str) -> Result<bool, StoreError> {
        store_blocking(|| {
            Ok(self.conn().query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_outbox WHERE doc_id=?1 AND needs_checkpoint=1)",
                params![doc_id],
                |row| row.get(0),
            )?)
        })
    }

    pub fn has_pending_chat_updates(&self, doc_id: &str) -> Result<bool, StoreError> {
        store_blocking(|| {
            Ok(self.conn().query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_outbox WHERE doc_id=?1)",
                params![doc_id],
                |row| row.get(0),
            )?)
        })
    }

    fn pending_chat_updates_blocking(
        &self,
        doc_id: &str,
    ) -> Result<Vec<(String, Vec<u8>)>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare("SELECT batch_id,bytes FROM chat_outbox WHERE doc_id=?1 ORDER BY ordinal")?;
        Ok(stmt
            .query_map(params![doc_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    fn enqueue_chat_outbox_entries_blocking(
        &self,
        doc_id: &str,
        entries: &[(&str, &[u8], bool)],
    ) -> Result<(), StoreError> {
        if entries.is_empty() {
            return Ok(());
        }
        if let [(batch_id, bytes, needs_checkpoint)] = entries {
            return if *needs_checkpoint {
                self.enqueue_rejected_chat_update_blocking(doc_id, batch_id, bytes)
            } else {
                self.enqueue_chat_update_blocking(doc_id, batch_id, bytes)
            };
        }
        let _waiter = OutboxWaiterGuard::enter(&self.outbox_gate);
        let result = self.retry_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut inserted = 0usize;
            for &(batch_id, bytes, needs_checkpoint) in entries {
                inserted += tx.execute(
                    "INSERT OR IGNORE INTO chat_outbox(doc_id,batch_id,bytes,needs_checkpoint) VALUES (?1,?2,?3,?4)",
                    params![doc_id, batch_id, bytes, i64::from(needs_checkpoint)],
                )?;
            }
            tx.commit()?;
            Ok(inserted)
        });
        if matches!(result, Ok(n) if n > 0) {
            self.note_outbox_changed(doc_id);
        }
        if result.is_err() {
            self.failed_publications
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(doc_id.to_string());
        }
        result?;
        Ok(())
    }

    pub fn enqueue_rejected_chat_update(
        &self,
        doc_id: &str,
        batch_id: &str,
        bytes: &[u8],
    ) -> Result<(), StoreError> {
        store_blocking(|| self.enqueue_rejected_chat_update_blocking(doc_id, batch_id, bytes))
    }

    fn enqueue_rejected_chat_update_blocking(
        &self,
        doc_id: &str,
        batch_id: &str,
        bytes: &[u8],
    ) -> Result<(), StoreError> {
        let _waiter = OutboxWaiterGuard::enter(&self.outbox_gate);
        let result = self.retry_conn(|conn| {
            conn.execute(
                "INSERT OR IGNORE INTO chat_outbox(doc_id,batch_id,bytes,needs_checkpoint) VALUES (?1,?2,?3,1)",
                params![doc_id, batch_id, bytes],
            )
        });
        if matches!(result, Ok(n) if n > 0) {
            self.note_outbox_changed(doc_id);
        }
        if result.is_err() {
            self.failed_publications
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(doc_id.to_string());
        }
        result?;
        Ok(())
    }

    pub fn initialize_chat_outbox_rejected(
        &self,
        doc_id: &str,
        bytes: &[u8],
    ) -> Result<(), StoreError> {
        store_blocking(|| {
            let _waiter = OutboxWaiterGuard::enter(&self.outbox_gate);
            let inserted = self.retry_conn(|conn| {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let changed = tx.execute(
                    "INSERT OR IGNORE INTO chat_outbox_initialized(doc_id) VALUES (?1)",
                    params![doc_id],
                )?;
                if changed != 0 {
                    tx.execute(
                        "INSERT INTO chat_outbox(doc_id,batch_id,bytes,needs_checkpoint) VALUES (?1,?2,?3,1)",
                        params![doc_id, uuid::Uuid::new_v4().to_string(), bytes],
                    )?;
                }
                tx.commit()?;
                Ok(changed != 0)
            })?;
            if inserted {
                self.note_outbox_changed(doc_id);
            }
            Ok(())
        })
    }

    pub fn reject_chat_update(&self, doc_id: &str, batch_id: &str) -> Result<(), StoreError> {
        store_blocking(|| self.reject_chat_update_blocking(doc_id, batch_id))
    }

    fn reject_chat_update_blocking(&self, doc_id: &str, batch_id: &str) -> Result<(), StoreError> {
        let _waiter = OutboxWaiterGuard::enter(&self.outbox_gate);
        self.retry_conn(|conn| {
            conn.execute(
                "UPDATE chat_outbox SET needs_checkpoint=1 WHERE doc_id=?1 AND batch_id=?2",
                params![doc_id, batch_id],
            )
        })?;
        Ok(())
    }

    pub fn rejected_chat_updates(
        &self,
        doc_id: &str,
    ) -> Result<Vec<(String, Vec<u8>)>, StoreError> {
        store_blocking(|| self.rejected_chat_updates_blocking(doc_id))
    }

    fn rejected_chat_updates_blocking(
        &self,
        doc_id: &str,
    ) -> Result<Vec<(String, Vec<u8>)>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT batch_id,bytes FROM chat_outbox WHERE doc_id=?1 AND needs_checkpoint=1 ORDER BY ordinal")?;
        Ok(stmt
            .query_map(params![doc_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    pub fn journal_chat_inbox(&self, doc_id: &str, bytes: &[u8]) -> Result<i64, StoreError> {
        store_blocking(|| {
            let _waiter = OutboxWaiterGuard::enter(&self.outbox_gate);
            self.retry_conn(|conn| {
                conn.execute(
                    "INSERT INTO chat_inbox(doc_id,bytes) VALUES (?1,?2)",
                    params![doc_id, bytes],
                )?;
                Ok(conn.last_insert_rowid())
            })
        })
    }

    pub fn pending_chat_inbox(&self, doc_id: &str) -> Result<(Vec<Vec<u8>>, i64), StoreError> {
        store_blocking(|| {
            let conn = self.conn();
            let mut stmt =
                conn.prepare("SELECT ordinal,bytes FROM chat_inbox WHERE doc_id=?1 ORDER BY ordinal")?;
            let rows = stmt.query_map(params![doc_id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
            })?;
            let mut updates = Vec::new();
            let mut newest = 0;
            for row in rows {
                let (ordinal, bytes) = row?;
                newest = ordinal;
                updates.push(bytes);
            }
            Ok((updates, newest))
        })
    }

    pub fn retire_chat_inbox(&self, doc_id: &str, through: i64) -> Result<(), StoreError> {
        store_blocking(|| {
            let _waiter = OutboxWaiterGuard::enter(&self.outbox_gate);
            self.retry_conn(|conn| {
                conn.execute(
                    "DELETE FROM chat_inbox WHERE doc_id=?1 AND ordinal<=?2",
                    params![doc_id, through],
                )
            })?;
            Ok(())
        })
    }

    pub fn acknowledge_chat_update(&self, doc_id: &str, batch_id: &str) -> Result<(), StoreError> {
        store_blocking(|| self.acknowledge_chat_update_blocking(doc_id, batch_id))
    }

    pub fn retire_non_rejected_chat_updates(
        &self,
        doc_id: &str,
        batch_ids: &[String],
    ) -> Result<(), StoreError> {
        if batch_ids.is_empty() {
            return Ok(());
        }
        store_blocking(|| {
            let _waiter = OutboxWaiterGuard::enter(&self.outbox_gate);
            self.retry_conn(|conn| {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                {
                    let mut delete = tx.prepare_cached(
                        "DELETE FROM chat_outbox WHERE doc_id=?1 AND batch_id=?2 AND needs_checkpoint=0",
                    )?;
                    for batch_id in batch_ids {
                        delete.execute(params![doc_id, batch_id])?;
                    }
                }
                tx.commit()
            })?;
            Ok(())
        })
    }

    pub fn acknowledge_chat_updates(
        &self,
        doc_id: &str,
        batch_ids: &[String],
    ) -> Result<(), StoreError> {
        self.retire_non_rejected_chat_updates(doc_id, batch_ids)
    }

    fn acknowledge_chat_update_blocking(
        &self,
        doc_id: &str,
        batch_id: &str,
    ) -> Result<(), StoreError> {
        let _waiter = OutboxWaiterGuard::enter(&self.outbox_gate);
        self.retry_conn(|conn| {
            conn.execute(
                "DELETE FROM chat_outbox WHERE doc_id=?1 AND batch_id=?2",
                params![doc_id, batch_id],
            )
        })?;
        Ok(())
    }

    pub fn chat_outbox_initialized(&self, doc_id: &str) -> Result<bool, StoreError> {
        store_blocking(|| self.chat_outbox_initialized_blocking(doc_id))
    }

    fn chat_outbox_initialized_blocking(&self, doc_id: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT 1 FROM chat_outbox_initialized WHERE doc_id=?1",
                params![doc_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn initialize_chat_outbox(
        &self,
        doc_id: &str,
        updates: &[Vec<u8>],
    ) -> Result<(), StoreError> {
        store_blocking(|| self.initialize_chat_outbox_blocking(doc_id, updates))
    }

    fn initialize_chat_outbox_blocking(
        &self,
        doc_id: &str,
        updates: &[Vec<u8>],
    ) -> Result<(), StoreError> {
        let _waiter = OutboxWaiterGuard::enter(&self.outbox_gate);
        self.retry_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if tx.execute(
                "INSERT OR IGNORE INTO chat_outbox_initialized(doc_id) VALUES (?1)",
                params![doc_id],
            )? != 0
            {
                for bytes in updates {
                    tx.execute(
                        "INSERT INTO chat_outbox(doc_id,batch_id,bytes) VALUES (?1,?2,?3)",
                        params![doc_id, uuid::Uuid::new_v4().to_string(), bytes],
                    )?;
                }
            }
            tx.commit()
        })?;
        if !updates.is_empty() {
            self.note_outbox_changed(doc_id);
        }
        Ok(())
    }

    pub fn load_snapshot(&self, doc_id: &str) -> Result<Option<Vec<u8>>, StoreError> {
        store_blocking(|| self.load_snapshot_blocking(doc_id))
    }

    fn load_snapshot_blocking(&self, doc_id: &str) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.load_merged(doc_id)?.map(|(bytes, _, _)| bytes))
    }

    pub fn delta_merges(&self) -> u64 {
        self.delta_merges.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn stop_snapshot_deltas(&self) {
        self.deltas_stopped
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub fn snapshot_deltas_stopped(&self) -> bool {
        self.deltas_stopped.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn append_snapshot_delta(
        &self,
        doc_id: &str,
        base: u64,
        bytes: &[u8],
        cursor: u64,
    ) -> Result<bool, StoreError> {
        store_blocking(|| {
            if self.deltas_stopped.load(std::sync::atomic::Ordering::Acquire) {
                return Ok(false);
            }
            self.wait_for_outbox();
            self.retry_snap_conn(|conn| {
                if self.deltas_stopped.load(std::sync::atomic::Ordering::Acquire) {
                    return Ok(false);
                }
                let saved_at = match self
                    .bases
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(doc_id)
                {
                    Some(&(token, saved_at)) if token == base => saved_at,
                    _ => return Ok(false),
                };
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                if self.deltas_stopped.load(std::sync::atomic::Ordering::Acquire) {
                    return Ok(false);
                }
                let current: Option<i64> = tx
                    .query_row(
                        "SELECT saved_at FROM snapshots WHERE doc_id = ?1",
                        params![doc_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if current != Some(saved_at) {
                    return Ok(false);
                }
                tx.execute(
                    "INSERT INTO snapshot_deltas (doc_id, bytes, cursor, base_saved_at, seq)
                     VALUES (?1, ?2, ?3, ?4, (SELECT COALESCE(MAX(seq), 0) + 1 FROM snapshot_deltas
                                              WHERE doc_id = ?1 AND base_saved_at = ?4))",
                    params![doc_id, bytes, cursor as i64, saved_at],
                )?;
                self.invalidate_failed_publication(&tx, doc_id)?;
                tx.commit()?;
                Ok(true)
            })
        })
    }

    pub fn save_base_snapshot(
        &self,
        doc_id: &str,
        bytes: &[u8],
        cursor: u64,
        epoch: u32,
    ) -> Result<u64, StoreError> {
        store_blocking(|| {
            self.save_verified_snapshot_with_cursor_inner(doc_id, bytes, cursor, epoch)
        })
    }

    pub fn snapshot_delta_stats(&self, doc_id: &str) -> Result<(u64, u64), StoreError> {
        store_blocking(|| {
            Ok(self.snap_conn().query_row(
                "SELECT count(*), COALESCE(sum(length(bytes)), 0) FROM snapshot_deltas WHERE doc_id = ?1",
                params![doc_id],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
            )?)
        })
    }

    fn replace_base(&self, tx: &rusqlite::Transaction<'_>, doc_id: &str) -> rusqlite::Result<()> {
        tx.execute("DELETE FROM snapshot_deltas WHERE doc_id = ?1", params![doc_id])?;
        tx.execute("DELETE FROM row_deltas WHERE doc_id = ?1", params![doc_id])?;
        Ok(())
    }

    fn new_base(&self, doc_id: &str, saved_at: i64) -> u64 {
        self.loaded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(doc_id);
        let token = self
            .next_base
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.bases
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(doc_id.to_owned(), (token, saved_at));
        token
    }

    pub fn save_snapshot(&self, doc_id: &str, bytes: &[u8]) -> Result<(), StoreError> {
        store_blocking(|| self.save_snapshot_blocking(doc_id, bytes))
    }

    fn save_snapshot_blocking(&self, doc_id: &str, bytes: &[u8]) -> Result<(), StoreError> {
        self.save_snapshot_inner(doc_id, bytes).map(drop)
    }

    pub fn save_snapshot_base(&self, doc_id: &str, bytes: &[u8]) -> Result<u64, StoreError> {
        store_blocking(|| self.save_snapshot_inner(doc_id, bytes))
    }

    pub fn append_row_delta(&self, doc_id: &str, base: u64, bytes: &[u8]) -> Result<bool, StoreError> {
        store_blocking(|| {
            if self.deltas_stopped.load(std::sync::atomic::Ordering::Acquire) {
                return Ok(false);
            }
            self.wait_for_outbox();
            self.retry_snap_conn(|conn| {
                if self.deltas_stopped.load(std::sync::atomic::Ordering::Acquire) {
                    return Ok(false);
                }
                let saved_at = match self
                    .bases
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(doc_id)
                {
                    Some(&(token, saved_at)) if token == base => saved_at,
                    _ => return Ok(false),
                };
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                if self.deltas_stopped.load(std::sync::atomic::Ordering::Acquire) {
                    return Ok(false);
                }
                let current: Option<i64> = tx
                    .query_row(
                        "SELECT saved_at FROM snapshots WHERE doc_id = ?1",
                        params![doc_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if current != Some(saved_at) {
                    return Ok(false);
                }
                tx.execute(
                    "INSERT INTO row_deltas (doc_id, bytes, base_saved_at, seq)
                     VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(seq), 0) + 1 FROM row_deltas
                                          WHERE doc_id = ?1 AND base_saved_at = ?3))",
                    params![doc_id, bytes, saved_at],
                )?;
                tx.commit()?;
                Ok(true)
            })
        })
    }

    #[allow(clippy::type_complexity)]
    pub fn load_row_deltas(
        &self,
        doc_id: &str,
    ) -> Result<Option<(Vec<u8>, Vec<Vec<u8>>, Vec<Vec<u8>>)>, StoreError> {
        store_blocking(|| {
            let mut conn = self.snap_conn();
            let read = conn.transaction()?;
            let row: Option<(Vec<u8>, i64)> = read
                .query_row(
                    "SELECT bytes, saved_at FROM snapshots WHERE doc_id = ?1",
                    params![doc_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((base, saved_at)) = row else { return Ok(None) };
            let deltas: Vec<(i64, Vec<u8>)> = read
                .prepare(
                    "SELECT seq, bytes FROM row_deltas WHERE doc_id = ?1 AND base_saved_at = ?2 ORDER BY ordinal",
                )?
                .query_map(params![doc_id, saved_at], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?;
            read.commit()?;
            let mut chain = Vec::new();
            let mut tail = Vec::new();
            for (seq, bytes) in deltas {
                if tail.is_empty() && seq == chain.len() as i64 + 1 {
                    chain.push(bytes);
                } else {
                    tail.push(bytes);
                }
            }
            Ok(Some((base, chain, tail)))
        })
    }

    pub fn row_delta_stats(&self, doc_id: &str) -> Result<(u64, u64), StoreError> {
        store_blocking(|| {
            Ok(self.snap_conn().query_row(
                "SELECT count(*), COALESCE(sum(length(bytes)), 0) FROM row_deltas WHERE doc_id = ?1",
                params![doc_id],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
            )?)
        })
    }

    fn save_snapshot_inner(&self, doc_id: &str, bytes: &[u8]) -> Result<u64, StoreError> {
        self.wait_for_outbox();
        self.retry_snap_conn(|conn| {
            let saved_at = now_ms();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "INSERT INTO snapshots (doc_id, bytes, saved_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(doc_id) DO UPDATE SET bytes = excluded.bytes, saved_at = excluded.saved_at",
                params![doc_id, bytes, saved_at],
            )?;
            self.replace_base(&tx, doc_id)?;
            self.invalidate_failed_publication(&tx, doc_id)?;
            tx.commit()?;
            Ok(self.new_base(doc_id, saved_at))
        })
    }

    pub fn save_snapshot_with_cursor(
        &self,
        doc_id: &str,
        bytes: &[u8],
        cursor: u64,
        epoch: u32,
    ) -> Result<(), StoreError> {
        store_blocking(|| self.save_snapshot_with_cursor_blocking(doc_id, bytes, cursor, epoch))
    }

    fn save_snapshot_with_cursor_blocking(
        &self,
        doc_id: &str,
        bytes: &[u8],
        cursor: u64,
        epoch: u32,
    ) -> Result<(), StoreError> {
        self.wait_for_outbox();
        self.retry_snap_conn(|conn| {
            let saved_at = now_ms();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "INSERT INTO snapshots (doc_id, bytes, saved_at, cursor, epoch) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(doc_id) DO UPDATE SET bytes = excluded.bytes, saved_at = excluded.saved_at,
                     cursor = excluded.cursor, epoch = excluded.epoch, cursor_verified = 0",
                params![doc_id, bytes, saved_at, cursor as i64, epoch as i64],
            )?;
            self.replace_base(&tx, doc_id)?;
            self.invalidate_failed_publication(&tx, doc_id)?;
            tx.commit()?;
            self.new_base(doc_id, saved_at);
            Ok(())
        })
    }

    pub fn save_verified_snapshot_with_cursor(
        &self,
        doc_id: &str,
        bytes: &[u8],
        cursor: u64,
        epoch: u32,
    ) -> Result<(), StoreError> {
        store_blocking(|| {
            self.save_verified_snapshot_with_cursor_inner(doc_id, bytes, cursor, epoch)
                .map(drop)
        })
    }

    fn save_verified_snapshot_with_cursor_inner(
        &self,
        doc_id: &str,
        bytes: &[u8],
        cursor: u64,
        epoch: u32,
    ) -> Result<u64, StoreError> {
        self.wait_for_outbox();
        self.retry_snap_conn(|conn| {
            let saved_at = now_ms();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "INSERT INTO snapshots (doc_id, bytes, saved_at, cursor, epoch, cursor_verified) VALUES (?1, ?2, ?3, ?4, ?5, 1)
                 ON CONFLICT(doc_id) DO UPDATE SET bytes = excluded.bytes, saved_at = excluded.saved_at,
                     cursor = excluded.cursor, epoch = excluded.epoch, cursor_verified = 1",
                params![doc_id, bytes, saved_at, cursor as i64, epoch as i64],
            )?;
            self.replace_base(&tx, doc_id)?;
            self.invalidate_failed_publication(&tx, doc_id)?;
            tx.commit()?;
            Ok(self.new_base(doc_id, saved_at))
        })
    }

    pub fn snapshot_cursor(&self, doc_id: &str) -> Result<u64, StoreError> {
        store_blocking(|| {
            let has_deltas = self
                .conn()
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM snapshot_deltas WHERE doc_id = ?1)",
                    params![doc_id],
                    |row| row.get::<_, bool>(0),
                )?;
            if has_deltas {
                return Ok(self
                    .load_snapshot_with_cursor_blocking(doc_id)?
                    .map_or(0, |(_, cursor, _)| cursor));
            }
            Ok(self
                .conn()
                .query_row(
                    "SELECT COALESCE(cursor, 0) FROM snapshots WHERE doc_id = ?1",
                    params![doc_id],
                    |row| row.get::<_, i64>(0),
                )
                .optional()?
                .unwrap_or(0) as u64)
        })
    }

    pub fn snapshot_cursor_verified(&self, doc_id: &str) -> Result<bool, StoreError> {
        store_blocking(|| self.snapshot_cursor_verified_blocking(doc_id))
    }

    fn snapshot_cursor_verified_blocking(&self, doc_id: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT cursor_verified FROM snapshots WHERE doc_id = ?1",
                params![doc_id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub fn load_snapshot_with_cursor(
        &self,
        doc_id: &str,
    ) -> Result<Option<(Vec<u8>, u64, u32)>, StoreError> {
        store_blocking(|| self.load_snapshot_with_cursor_blocking(doc_id))
    }

    pub fn snapshot_epoch(&self, doc_id: &str) -> Result<u32, StoreError> {
        store_blocking(|| {
            Ok(self
                .conn()
                .query_row(
                    "SELECT COALESCE(epoch, 0) FROM snapshots WHERE doc_id = ?1",
                    params![doc_id],
                    |row| row.get::<_, u32>(0),
                )
                .optional()?
                .unwrap_or(0))
        })
    }

    fn load_snapshot_with_cursor_blocking(
        &self,
        doc_id: &str,
    ) -> Result<Option<(Vec<u8>, u64, u32)>, StoreError> {
        self.load_merged(doc_id)
    }

    fn load_merged(&self, doc_id: &str) -> Result<Option<(Vec<u8>, u64, u32)>, StoreError> {
        let mut conn = self.snap_conn();
        let read = conn.transaction()?;
        let row = read
            .query_row(
                "SELECT bytes, cursor, epoch, saved_at FROM snapshots WHERE doc_id = ?1",
                params![doc_id],
                |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, Option<i64>>(1)?.unwrap_or(0) as u64,
                        row.get::<_, Option<i64>>(2)?.unwrap_or(0) as u32,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((bytes, cursor, epoch, saved_at)) = row else { return Ok(None) };
        let deltas = load_deltas(&read, doc_id)?;
        read.commit()?;
        drop(conn);
        if deltas.is_empty() {
            if let Ok(meta) = loro::LoroDoc::decode_import_blob_meta(&bytes, false) {
                self.offer_base(doc_id, saved_at, epoch, meta.partial_end_vv, 0, 0, bytes.len());
            }
            return Ok(Some((bytes, cursor, epoch)));
        }
        self.delta_merges
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let merge = merge_deltas(doc_id, &bytes, &deltas);
        if let Some((at, kind)) = merge.stop {
            self.park_delta_tail(doc_id, &deltas[at..], kind)?;
        }
        if merge.stop.is_none()
            && let Some(version) = &merge.version
            && deltas.iter().all(|delta| delta.base_saved_at == saved_at)
        {
            let delta_bytes = deltas.iter().map(|delta| delta.bytes.len()).sum();
            self.offer_base(doc_id, saved_at, epoch, version.clone(), deltas.len(), delta_bytes, bytes.len());
        }
        Ok(Some(match merge.merged {
            Some(merged) => {
                let last = &deltas[merge.applied - 1];
                let cursor = if last.base_saved_at == saved_at { last.cursor } else { cursor };
                (merged, cursor, epoch)
            }
            None => (bytes, cursor, epoch),
        }))
    }

    fn offer_base(
        &self,
        doc_id: &str,
        saved_at: i64,
        epoch: u32,
        version: loro::VersionVector,
        delta_rows: usize,
        delta_bytes: usize,
        base_bytes: usize,
    ) {
        let mut bases = self.bases.lock().unwrap_or_else(PoisonError::into_inner);
        if bases.contains_key(doc_id) {
            return;
        }
        let token = self
            .next_base
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        bases.insert(doc_id.to_owned(), (token, saved_at));
        self.loaded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                doc_id.to_owned(),
                LoadedBase { token, epoch, version, delta_rows, delta_bytes, base_bytes },
            );
    }

    pub fn adopt_loaded_base(&self, doc_id: &str) -> Option<LoadedBase> {
        let loaded = self
            .loaded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(doc_id)?;
        let current = self
            .bases
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(doc_id)
            .map(|(token, _)| *token);
        (current == Some(loaded.token)).then_some(loaded)
    }

    fn park_delta_tail(&self, doc_id: &str, tail: &[Delta], kind: MergeStop) -> Result<(), StoreError> {
        self.wait_for_outbox();
        self.retry_snap_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let parked = format!("{doc_id}#parked");
            for (i, delta) in tail.iter().enumerate() {
                if !(i == 0 && kind == MergeStop::Undecodable) {
                    tx.execute(
                        "INSERT INTO chat_inbox (doc_id, bytes) VALUES (?1, ?2)",
                        params![parked, delta.bytes],
                    )?;
                }
                tx.execute(
                    "DELETE FROM snapshot_deltas WHERE ordinal = ?1",
                    params![delta.ordinal],
                )?;
            }
            tx.commit()
        })?;
        tracing::warn!(doc = doc_id, rows = tail.len(), ?kind, "snapshot deltas after a gap moved to the parked inbox");
        Ok(())
    }

    pub fn delete_snapshot(&self, doc_id: &str) -> Result<(), StoreError> {
        store_blocking(|| self.delete_snapshot_blocking(doc_id))
    }

    fn delete_snapshot_blocking(&self, doc_id: &str) -> Result<(), StoreError> {
        let _waiter = OutboxWaiterGuard::enter(&self.outbox_gate);
        self.retry_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute("DELETE FROM snapshots WHERE doc_id = ?1", params![doc_id])?;
            self.replace_base(&tx, doc_id)?;
            tx.execute("DELETE FROM chat_outbox WHERE doc_id = ?1", params![doc_id])?;
            tx.execute(
                "DELETE FROM chat_inbox WHERE doc_id = ?1 OR doc_id = ?1 || '#parked'",
                params![doc_id],
            )?;
            tx.execute(
                "DELETE FROM chat_sync_jobs WHERE doc_id = ?1",
                params![doc_id],
            )?;
            tx.execute(
                "DELETE FROM chat_outbox_initialized WHERE doc_id = ?1",
                params![doc_id],
            )?;
            tx.commit()
        })?;
        self.bases
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(doc_id);
        self.loaded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(doc_id);
        Ok(())
    }

    pub fn has_snapshot(&self, doc_id: &str) -> Result<bool, StoreError> {
        store_blocking(|| self.has_snapshot_blocking(doc_id))
    }

    fn has_snapshot_blocking(&self, doc_id: &str) -> Result<bool, StoreError> {
        let hit = self
            .conn()
            .query_row(
                "SELECT 1 FROM snapshots WHERE doc_id = ?1",
                params![doc_id],
                |_| Ok(()),
            )
            .optional()?;
        Ok(hit.is_some())
    }

    pub fn processed_commands(&self) -> Result<Vec<(String, i64)>, StoreError> {
        store_blocking(|| self.processed_commands_blocking())
    }

    fn processed_commands_blocking(&self) -> Result<Vec<(String, i64)>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT command_id, processed_at FROM processed_commands")?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn import_processed_commands(&self, rows: &[(String, i64)]) -> Result<usize, StoreError> {
        store_blocking(|| self.import_processed_commands_blocking(rows))
    }

    fn import_processed_commands_blocking(
        &self,
        rows: &[(String, i64)],
    ) -> Result<usize, StoreError> {
        if rows.is_empty() {
            return Ok(0);
        }
        self.retry_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut inserted = 0;
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT OR IGNORE INTO processed_commands (command_id, processed_at) VALUES (?1, ?2)",
                )?;
                for (command_id, processed_at) in rows {
                    inserted += stmt.execute(params![command_id, processed_at])?;
                }
            }
            tx.commit()?;
            Ok(inserted)
        })
    }

    pub fn is_processed(&self, command_id: &str) -> Result<bool, StoreError> {
        store_blocking(|| self.is_processed_blocking(command_id))
    }

    fn is_processed_blocking(&self, command_id: &str) -> Result<bool, StoreError> {
        let hit = self
            .conn()
            .query_row(
                "SELECT 1 FROM processed_commands WHERE command_id = ?1",
                params![command_id],
                |_| Ok(()),
            )
            .optional()?;
        Ok(hit.is_some())
    }

    pub fn mark_processed(&self, command_id: &str) -> Result<bool, StoreError> {
        store_blocking(|| self.mark_processed_blocking(command_id))
    }

    fn mark_processed_blocking(&self, command_id: &str) -> Result<bool, StoreError> {
        let changed = self.retry_conn(|conn| {
            conn.execute(
                "INSERT OR IGNORE INTO processed_commands (command_id, processed_at) VALUES (?1, ?2)",
                params![command_id, now_ms()],
            )
        })?;
        Ok(changed > 0)
    }

    fn invalidate_failed_publication(
        &self,
        tx: &rusqlite::Transaction<'_>,
        doc_id: &str,
    ) -> rusqlite::Result<()> {
        if self
            .failed_publications
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(doc_id)
        {
            tx.execute(
                "DELETE FROM chat_outbox_initialized WHERE doc_id=?1",
                params![doc_id],
            )?;
        }
        Ok(())
    }

    pub fn reclaim_free_space(&self) {
        self.reclaim_free_space_inner(|| {});
    }

    fn reclaim_free_space_inner(&self, on_enter: impl FnOnce()) {
        store_blocking(|| {
            if self.maintenance_should_yield() {
                return;
            }
            let conn = match Connection::open(&self.path) {
                Ok(conn) => conn,
                Err(err) => {
                    tracing::warn!(%err, "docs store: reclaim skipped");
                    return;
                }
            };
            if let Err(err) = conn.busy_timeout(MAINTENANCE_BUSY_TIMEOUT) {
                tracing::warn!(%err, "docs store: reclaim skipped");
                return;
            }
            let _ = conn.pragma_update(None, "synchronous", "NORMAL");
            let _ = conn.pragma_update(None, "journal_size_limit", JOURNAL_SIZE_LIMIT_BYTES);
            let Some(guard) = MaintenanceGuard::try_enter(&self.outbox_gate, &conn) else {
                return;
            };
            on_enter();
            maintain_with(&conn, &self.path, || self.maintenance_should_yield());
            drop(conn);
            drop(guard);
        });
    }

    pub fn next_sidecar_rev(
        &self,
        blob_key: &str,
        chat_id: &str,
        part_id: &str,
        content_type: &str,
        durable_body: Option<&[u8]>,
    ) -> Result<u64, StoreError> {
        store_blocking(|| {
            let rev: i64 = self.retry_conn(|conn| {
                conn.query_row(
                    "INSERT INTO sidecar_blobs (blob_key, chat_id, part_id, content_type, rev, pending_rev, pending_body)
                     VALUES (?1, ?2, ?3, ?4, 1, CASE WHEN ?5 IS NOT NULL THEN 1 ELSE NULL END, ?5)
                     ON CONFLICT(blob_key) DO UPDATE SET
                        chat_id = excluded.chat_id,
                        part_id = excluded.part_id,
                        content_type = CASE
                            WHEN excluded.pending_body IS NOT NULL THEN excluded.content_type
                            ELSE sidecar_blobs.content_type
                        END,
                        rev = sidecar_blobs.rev + 1,
                        pending_rev = CASE
                            WHEN excluded.pending_body IS NOT NULL THEN sidecar_blobs.rev + 1
                            ELSE sidecar_blobs.pending_rev
                        END,
                        pending_body = CASE
                            WHEN excluded.pending_body IS NOT NULL THEN excluded.pending_body
                            ELSE sidecar_blobs.pending_body
                        END
                     RETURNING rev",
                    params![blob_key, chat_id, part_id, content_type, durable_body],
                    |row| row.get(0),
                )
            })?;
            Ok(rev as u64)
        })
    }

    pub fn ack_sidecar_correction(
        &self,
        blob_key: &str,
        acked_rev: u64,
    ) -> Result<(), StoreError> {
        store_blocking(|| {
            self.retry_conn(|conn| {
                conn.execute(
                    "UPDATE sidecar_blobs
                     SET pending_rev = NULL, pending_body = NULL
                     WHERE blob_key = ?1 AND pending_rev IS NOT NULL AND pending_rev <= ?2",
                    params![blob_key, acked_rev as i64],
                )
            })?;
            Ok(())
        })
    }

    pub fn list_pending_sidecar_corrections(
        &self,
    ) -> Result<Vec<PendingSidecarCorrection>, StoreError> {
        store_blocking(|| {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT blob_key, chat_id, part_id, content_type, pending_rev, pending_body
                 FROM sidecar_blobs
                 WHERE pending_body IS NOT NULL AND pending_rev IS NOT NULL
                 ORDER BY pending_rev ASC",
            )?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(PendingSidecarCorrection {
                        blob_key: row.get(0)?,
                        chat_id: row.get(1)?,
                        part_id: row.get(2)?,
                        content_type: row.get(3)?,
                        rev: row.get::<_, i64>(4)? as u64,
                        body: row.get(5)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    fn snap_conn(&self) -> TimedMutexGuard<'_, Connection> {
        self.snap_conn.lock()
    }

    pub(crate) fn conn(&self) -> TimedMutexGuard<'_, Connection> {
        self.conn.lock()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSidecarCorrection {
    pub blob_key: String,
    pub chat_id: String,
    pub part_id: String,
    pub content_type: String,
    pub rev: u64,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone)]
struct Delta {
    ordinal: i64,
    bytes: Vec<u8>,
    cursor: u64,
    base_saved_at: i64,
    seq: i64,
}

fn load_deltas(conn: &Connection, doc_id: &str) -> Result<Vec<Delta>, StoreError> {
    let mut q = conn.prepare_cached(
        "SELECT ordinal, bytes, cursor, base_saved_at, seq FROM snapshot_deltas WHERE doc_id = ?1 ORDER BY ordinal",
    )?;
    let rows = q
        .query_map(params![doc_id], |r| {
            Ok(Delta {
                ordinal: r.get(0)?,
                bytes: r.get(1)?,
                cursor: r.get::<_, i64>(2)? as u64,
                base_saved_at: r.get(3)?,
                seq: r.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MergeStop {
    Gap,
    Pending,
    Undecodable,
}

struct Merge {
    merged: Option<Vec<u8>>,
    version: Option<loro::VersionVector>,
    applied: usize,
    stop: Option<(usize, MergeStop)>,
}

fn merge_deltas(doc_id: &str, base: &[u8], deltas: &[Delta]) -> Merge {
    let none = |stop| Merge { merged: None, version: None, applied: 0, stop };
    let doc = loro::LoroDoc::new();
    if let Err(error) = doc.import(base) {
        tracing::warn!(doc = doc_id, %error, "snapshot base did not decode for its deltas; loading it alone");
        return none(None);
    }
    let mut next_seq: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
    let mut applied = 0;
    let mut stop = None;
    for (i, delta) in deltas.iter().enumerate() {
        let expected = next_seq.entry(delta.base_saved_at).or_insert(1);
        if delta.seq != *expected {
            stop = Some((i, MergeStop::Gap));
            break;
        }
        match doc.import(&delta.bytes) {
            Ok(status) if status.pending.is_none() => {
                *expected += 1;
                applied += 1;
            }
            Ok(_) => {
                stop = Some((i, MergeStop::Pending));
                break;
            }
            Err(error) => {
                tracing::warn!(doc = doc_id, %error, "a snapshot delta did not decode");
                stop = Some((i, MergeStop::Undecodable));
                break;
            }
        }
    }
    if let Some((at, kind)) = stop {
        tracing::warn!(doc = doc_id, applied, at, ?kind, deltas = deltas.len(), "snapshot deltas stop early; loading the clean run");
    }
    if applied == 0 {
        return none(stop);
    }
    let doc = if stop.is_some() {
        let clean = loro::LoroDoc::new();
        if clean.import(base).is_err() {
            return none(stop);
        }
        for delta in &deltas[..applied] {
            if clean.import(&delta.bytes).is_err() {
                return none(stop);
            }
        }
        clean
    } else {
        doc
    };
    match doc.export(loro::ExportMode::Snapshot) {
        Ok(bytes) => Merge { merged: Some(bytes), version: Some(doc.oplog_vv()), applied, stop },
        Err(error) => {
            tracing::warn!(doc = doc_id, %error, "merged snapshot did not export; loading the base");
            none(stop)
        }
    }
}

fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version    INTEGER PRIMARY KEY,
            applied_at INTEGER NOT NULL
         ) STRICT",
    )?;
    let current: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;
    for (index, sql) in MIGRATIONS.iter().enumerate() {
        let version = index as i64 + 1;
        if version <= current {
            continue;
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(column) = sql.strip_prefix("ADD COLUMN IF MISSING ") {
            let mut parts = column.splitn(3, ' ');
            let (Some(table), Some(name), Some(declaration)) =
                (parts.next(), parts.next(), parts.next())
            else {
                unreachable!("malformed migration: {sql}");
            };
            let present = tx
                .prepare(&format!("PRAGMA table_info(\"{table}\")"))?
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<Result<Vec<_>, _>>()?
                .iter()
                .any(|column| column == name);
            if !present {
                tx.execute_batch(&format!("ALTER TABLE \"{table}\" ADD COLUMN {name} {declaration}"))?;
            }
        } else {
            tx.execute_batch(sql)?;
        }
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            params![version, now_ms()],
        )?;
        tx.commit()?;
    }
    Ok(())
}

fn maintain_with(conn: &Connection, path: &Path, should_yield: impl Fn() -> bool) {
    if should_yield() {
        return;
    }
    checkpoint_truncate(conn, path, "open");
    if should_yield() {
        return;
    }
    match reclaim_free_pages_with(conn, &should_yield) {
        Ok(true) => {
            if !should_yield() {
                checkpoint_truncate(conn, path, "vacuum");
            }
        }
        Ok(false) => {}
        Err(err) => tracing::warn!(%err, "docs store: VACUUM skipped"),
    }
}

fn checkpoint_truncate(conn: &Connection, path: &Path, reason: &str) -> bool {
    let wal_path = path.with_extension("sqlite3-wal");
    let wal_bytes = || std::fs::metadata(&wal_path).map_or(0, |m| m.len());
    let before = wal_bytes();
    let result = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
    });
    match result {
        Ok((0, frames)) => {
            if before > 0 {
                tracing::info!(
                    reason,
                    frames,
                    wal_bytes_before = before,
                    wal_bytes_after = wal_bytes(),
                    "docs store: WAL checkpointed and truncated"
                );
            }
            true
        }
        Ok((_, frames)) => {
            tracing::warn!(
                reason,
                frames,
                wal_bytes = before,
                "docs store: WAL checkpoint busy (another connection is active); left for later"
            );
            false
        }
        Err(err) => {
            tracing::warn!(reason, %err, "docs store: WAL checkpoint failed");
            false
        }
    }
}

#[cfg(test)]
fn reclaim_free_pages(conn: &Connection) -> rusqlite::Result<bool> {
    reclaim_free_pages_with(conn, || false)
}

fn reclaim_free_pages_with(
    conn: &Connection,
    should_yield: impl Fn() -> bool,
) -> rusqlite::Result<bool> {
    if should_yield() {
        return Ok(false);
    }
    let pragma = |name: &str| conn.pragma_query_value(None, name, |row| row.get::<_, i64>(0));
    let page_size = pragma("page_size")?;
    let page_count = pragma("page_count")?;
    let freelist = pragma("freelist_count")?;
    if !worth_vacuuming(page_size, page_count, freelist) {
        return Ok(false);
    }
    let started = Instant::now();
    let auto_vacuum = pragma("auto_vacuum")?;
    if auto_vacuum == 2 {
        let mut reclaimed_any = false;
        let mut remaining = freelist;
        while remaining > 0 {
            if should_yield() {
                tracing::info!(
                    remaining_free_bytes = remaining * page_size,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "docs store: incremental vacuum yielded to outbox write"
                );
                return Ok(reclaimed_any);
            }
            run_incremental_vacuum_chunk(conn, INCREMENTAL_VACUUM_PAGES)?;
            reclaimed_any = true;
            let next = pragma("freelist_count")?;
            if next >= remaining {
                break;
            }
            remaining = next;
        }
        let after = pragma("page_count")? * page_size;
        tracing::info!(
            bytes_before = page_count * page_size,
            bytes_after = after,
            free_bytes = (freelist - remaining) * page_size,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "docs store: reclaimed free pages with incremental_vacuum"
        );
        return Ok(reclaimed_any);
    }
    if should_yield() {
        return Ok(false);
    }
    conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    conn.execute_batch("VACUUM")?;
    let after = pragma("page_count")? * page_size;
    tracing::info!(
        bytes_before = page_count * page_size,
        bytes_after = after,
        free_bytes = freelist * page_size,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "docs store: reclaimed free pages with VACUUM and enabled incremental auto_vacuum"
    );
    Ok(true)
}

fn run_incremental_vacuum_chunk(conn: &Connection, pages: i64) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare(&format!("PRAGMA incremental_vacuum({pages})"))?;
    let mut rows = stmt.query([])?;
    while rows.next()?.is_some() {}
    Ok(())
}

fn worth_vacuuming(page_size: i64, page_count: i64, freelist: i64) -> bool {
    freelist * page_size >= VACUUM_MIN_FREE_BYTES
        && freelist * VACUUM_MIN_FREE_DENOMINATOR >= page_count
}

pub(crate) fn now_millis() -> i64 {
    now_ms()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deltas_leave_the_snapshot_row_an_honest_older_pair() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let doc = loro::LoroDoc::new();
        doc.get_text("t").insert(0, "base").unwrap();
        doc.commit();
        let base_vv = doc.oplog_vv();
        let base_bytes = doc.export(loro::ExportMode::Snapshot).unwrap();
        let base = store.save_base_snapshot("chat", &base_bytes, 10, 2).unwrap();
        doc.get_text("t").insert(4, " + delta").unwrap();
        doc.commit();
        let update = doc.export(loro::ExportMode::updates(&base_vv)).unwrap();
        assert!(store.append_snapshot_delta("chat", base, &update, 12).unwrap());

        let (old_bytes, old_cursor): (Vec<u8>, i64) = store
            .conn()
            .query_row("SELECT bytes, cursor FROM snapshots WHERE doc_id='chat'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((old_bytes, old_cursor), (base_bytes, 10));

        let (bytes, cursor, epoch) = store.load_snapshot_with_cursor("chat").unwrap().unwrap();
        assert_eq!((cursor, epoch), (12, 2));
        let loaded = loro::LoroDoc::new();
        loaded.import(&bytes).unwrap();
        assert_eq!(loaded.get_text("t").to_string(), "base + delta");
        let plain = loro::LoroDoc::new();
        plain.import(&store.load_snapshot("chat").unwrap().unwrap()).unwrap();
        assert_eq!(plain.get_text("t").to_string(), "base + delta");
        assert_eq!(store.snapshot_cursor("chat").unwrap(), 12);

        store.save_snapshot("chat", &bytes).unwrap();
        assert!(!store.append_snapshot_delta("chat", base, &update, 13).unwrap());
        assert_eq!(store.snapshot_delta_stats("chat").unwrap(), (0, 0));
        store.delete_snapshot("chat").unwrap();
        assert!(store.load_snapshot("chat").unwrap().is_none());
    }

    #[test]
    fn a_downgrade_rewrite_strips_stale_deltas_of_their_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let doc = loro::LoroDoc::new();
        doc.get_text("t").insert(0, "base").unwrap();
        doc.commit();
        let base_vv = doc.oplog_vv();
        let base = store
            .save_base_snapshot("chat", &doc.export(loro::ExportMode::Snapshot).unwrap(), 900, 2)
            .unwrap();
        doc.get_text("t").insert(4, " +delta").unwrap();
        doc.commit();
        let update = doc.export(loro::ExportMode::updates(&base_vv)).unwrap();
        assert!(store.append_snapshot_delta("chat", base, &update, 950).unwrap());

        std::thread::sleep(std::time::Duration::from_millis(2));
        let stable = loro::LoroDoc::new();
        stable.get_text("other").insert(0, "stable's own edit").unwrap();
        stable.commit();
        store
            .conn()
            .execute(
                "UPDATE snapshots SET bytes = ?1, cursor = 12, saved_at = ?2 WHERE doc_id = 'chat'",
                params![stable.export(loro::ExportMode::Snapshot).unwrap(), now_ms()],
            )
            .unwrap();

        let (bytes, cursor, _) = store.load_snapshot_with_cursor("chat").unwrap().unwrap();
        assert_eq!(cursor, 12, "a stale delta claimed a cursor from another base");
        assert_eq!(store.snapshot_cursor("chat").unwrap(), 12);
        let loaded = loro::LoroDoc::new();
        loaded.import(&bytes).unwrap();
        assert_eq!(loaded.get_text("other").to_string(), "stable's own edit");
    }

    fn chained_deltas(store: &DocsStore) -> (u64, Vec<Vec<u8>>) {
        let doc = loro::LoroDoc::new();
        let text = doc.get_text("t");
        text.insert(0, "base").unwrap();
        doc.commit();
        let base = store
            .save_base_snapshot("chat", &doc.export(loro::ExportMode::Snapshot).unwrap(), 10, 2)
            .unwrap();
        let mut deltas = Vec::new();
        for word in [" one", " two", " three"] {
            let vv = doc.oplog_vv();
            text.insert(text.len_unicode(), word).unwrap();
            doc.commit();
            deltas.push(doc.export(loro::ExportMode::updates(&vv)).unwrap());
        }
        (base, deltas)
    }

    fn loaded_text(store: &DocsStore) -> (String, u64) {
        let (bytes, cursor, _) = store.load_snapshot_with_cursor("chat").unwrap().unwrap();
        let doc = loro::LoroDoc::new();
        doc.import(&bytes).unwrap();
        (doc.get_text("t").to_string(), cursor)
    }

    #[test]
    fn a_lost_middle_delta_ends_the_load_at_the_last_whole_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let (base, deltas) = chained_deltas(&store);
        for (delta, cursor) in deltas.iter().zip([11, 12, 13]) {
            assert!(store.append_snapshot_delta("chat", base, delta, cursor).unwrap());
        }
        assert_eq!(loaded_text(&store), ("base one two three".into(), 13));
        store
            .conn()
            .execute("DELETE FROM snapshot_deltas WHERE cursor = 12", [])
            .unwrap();
        assert_eq!(loaded_text(&store), ("base one".into(), 11));
        assert_eq!(store.snapshot_cursor("chat").unwrap(), 11);
        assert_eq!(store.pending_chat_inbox("chat#parked").unwrap().0, vec![deltas[2].clone()]);
        assert_eq!(store.snapshot_delta_stats("chat").unwrap().0, 1);
        let plain = loro::LoroDoc::new();
        plain.import(&store.load_snapshot("chat").unwrap().unwrap()).unwrap();
        assert_eq!(plain.get_text("t").to_string(), "base one");
    }

    #[test]
    fn stores_from_earlier_delta_schemas_open_and_work() {
        let shapes = [
            "ordinal INTEGER PRIMARY KEY AUTOINCREMENT, doc_id TEXT NOT NULL, bytes BLOB NOT NULL, cursor INTEGER NOT NULL",
            "ordinal INTEGER PRIMARY KEY AUTOINCREMENT, doc_id TEXT NOT NULL, bytes BLOB NOT NULL, cursor INTEGER NOT NULL, base_saved_at INTEGER NOT NULL",
            "ordinal INTEGER PRIMARY KEY AUTOINCREMENT, doc_id TEXT NOT NULL, bytes BLOB NOT NULL, cursor INTEGER NOT NULL, base_saved_at INTEGER NOT NULL, seq INTEGER NOT NULL",
        ];
        for (shape, columns) in shapes.into_iter().enumerate() {
            let dir = tempfile::tempdir().unwrap();
            let (base_bytes, old_delta, new_delta) = {
                let doc = loro::LoroDoc::new();
                doc.get_text("t").insert(0, "base").unwrap();
                doc.commit();
                let base = doc.export(loro::ExportMode::Snapshot).unwrap();
                let vv = doc.oplog_vv();
                doc.get_text("t").insert(4, " old").unwrap();
                doc.commit();
                let old = doc.export(loro::ExportMode::updates(&vv)).unwrap();
                let vv = doc.oplog_vv();
                doc.get_text("t").insert(8, " new").unwrap();
                doc.commit();
                (base, old, doc.export(loro::ExportMode::updates(&vv)).unwrap())
            };
            {
                let store = DocsStore::open(dir.path()).unwrap();
                store.save_verified_snapshot_with_cursor("chat", &base_bytes, 10, 2).unwrap();
                let conn = store.conn();
                conn.execute_batch(&format!(
                    "DROP TABLE snapshot_deltas;
                     CREATE TABLE snapshot_deltas ({columns}) STRICT;
                     DELETE FROM schema_migrations WHERE version > 9;"
                ))
                .unwrap();
                let fields = match shape {
                    0 => "doc_id, bytes, cursor",
                    1 => "doc_id, bytes, cursor, base_saved_at",
                    _ => "doc_id, bytes, cursor, base_saved_at, seq",
                };
                let values = match shape {
                    0 => "'chat', ?1, 11",
                    1 => "'chat', ?1, 11, 0",
                    _ => "'chat', ?1, 11, 0, 1",
                };
                conn.execute(
                    &format!("INSERT INTO snapshot_deltas ({fields}) VALUES ({values})"),
                    params![old_delta],
                )
                .unwrap();
            }
            let store = DocsStore::open(dir.path()).unwrap();
            let (bytes, cursor, _) = store.load_snapshot_with_cursor("chat").unwrap().unwrap();
            assert_eq!(cursor, 10, "shape {shape}: an old row claimed a cursor");
            let loaded = loro::LoroDoc::new();
            loaded.import(&bytes).unwrap();
            let text = loaded.get_text("t").to_string();
            assert!(text == "base" || text == "base old", "shape {shape}: {text}");
            let reloaded = loro::LoroDoc::new();
            reloaded.import(&bytes).unwrap();
            for parked in store.pending_chat_inbox("chat#parked").unwrap().0 {
                reloaded.import(&parked).unwrap();
            }
            let vv = reloaded.oplog_vv();
            let base = store
                .save_base_snapshot("chat", &reloaded.export(loro::ExportMode::Snapshot).unwrap(), 11, 2)
                .unwrap();
            let doc = loro::LoroDoc::new();
            doc.import(&reloaded.export(loro::ExportMode::Snapshot).unwrap()).unwrap();
            doc.import(&new_delta).unwrap();
            let update = doc.export(loro::ExportMode::updates(&vv)).unwrap();
            assert!(store.append_snapshot_delta("chat", base, &update, 12).unwrap());
            let (bytes, cursor, _) = store.load_snapshot_with_cursor("chat").unwrap().unwrap();
            let loaded = loro::LoroDoc::new();
            loaded.import(&bytes).unwrap();
            assert_eq!((loaded.get_text("t").to_string(), cursor), ("base old new".into(), 12), "shape {shape}");
        }
    }

    #[test]
    fn a_lost_row_before_a_concurrent_row_keeps_the_cursor_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let doc = loro::LoroDoc::new();
        doc.set_peer_id(1).unwrap();
        doc.get_text("t").insert(0, "base").unwrap();
        doc.commit();
        let base = store
            .save_base_snapshot("chat", &doc.export(loro::ExportMode::Snapshot).unwrap(), 10, 2)
            .unwrap();
        let vv = doc.oplog_vv();
        doc.get_text("t").insert(4, " one").unwrap();
        doc.commit();
        let one = doc.export(loro::ExportMode::updates(&vv)).unwrap();
        let after_one = doc.oplog_vv();
        let concurrent = |peer: u64, key: &str| {
            let fork = loro::LoroDoc::new();
            fork.import(&doc.export(loro::ExportMode::Snapshot).unwrap()).unwrap();
            fork.set_peer_id(peer).unwrap();
            fork.get_map("peers").insert(key, "op").unwrap();
            fork.commit();
            fork.export(loro::ExportMode::updates(&after_one)).unwrap()
        };
        let p = concurrent(2, "p");
        let q = concurrent(3, "q");
        let check = loro::LoroDoc::new();
        check.import(&doc.export(loro::ExportMode::Snapshot).unwrap()).unwrap();
        assert!(check.import(&q).unwrap().pending.is_none());

        assert!(store.append_snapshot_delta("chat", base, &one, 11).unwrap());
        assert!(store.append_snapshot_delta("chat", base, &p, 12).unwrap());
        assert!(store.append_snapshot_delta("chat", base, &q, 13).unwrap());
        store.conn().execute("DELETE FROM snapshot_deltas WHERE cursor = 12", []).unwrap();

        let (bytes, cursor, _) = store.load_snapshot_with_cursor("chat").unwrap().unwrap();
        assert_eq!(cursor, 11, "the cursor passed a lost row");
        assert_eq!(store.snapshot_cursor("chat").unwrap(), 11);
        let loaded = loro::LoroDoc::new();
        loaded.import(&bytes).unwrap();
        assert_eq!(loaded.get_text("t").to_string(), "base one");
        assert_eq!(store.pending_chat_inbox("chat#parked").unwrap().0, vec![q]);
    }

    #[test]
    fn rows_after_a_pending_stop_survive_the_next_whole_save() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let (base, deltas) = chained_deltas(&store);
        assert!(store.append_snapshot_delta("chat", base, &deltas[0], 11).unwrap());
        assert!(store.append_snapshot_delta("chat", base, &deltas[2], 13).unwrap());
        assert_eq!(loaded_text(&store), ("base one".into(), 11));
        assert_eq!(store.pending_chat_inbox("chat#parked").unwrap().0, vec![deltas[2].clone()]);
        let (bytes, _, _) = store.load_snapshot_with_cursor("chat").unwrap().unwrap();
        store.save_base_snapshot("chat", &bytes, 11, 2).unwrap();
        assert_eq!(store.snapshot_delta_stats("chat").unwrap(), (0, 0));
        assert_eq!(
            store.pending_chat_inbox("chat#parked").unwrap().0,
            vec![deltas[2].clone()],
            "the whole save took the parked rows"
        );
    }

    #[test]
    fn good_then_garbage_then_good_stops_at_the_garbage() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let (base, deltas) = chained_deltas(&store);
        assert!(store.append_snapshot_delta("chat", base, &deltas[0], 11).unwrap());
        assert!(store.append_snapshot_delta("chat", base, b"not a loro blob", 12).unwrap());
        assert!(store.append_snapshot_delta("chat", base, &deltas[2], 13).unwrap());
        assert_eq!(loaded_text(&store), ("base one".into(), 11));
        assert_eq!(store.snapshot_cursor("chat").unwrap(), 11);
    }

    #[test]
    fn unappliable_deltas_fall_back_to_the_base_pair() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let doc = loro::LoroDoc::new();
        doc.get_text("t").insert(0, "base").unwrap();
        doc.commit();
        let base_bytes = doc.export(loro::ExportMode::Snapshot).unwrap();
        let base = store.save_base_snapshot("chat", &base_bytes, 10, 2).unwrap();
        assert!(store.append_snapshot_delta("chat", base, b"not a loro blob", 99).unwrap());
        let (bytes, cursor, _) = store.load_snapshot_with_cursor("chat").unwrap().unwrap();
        assert_eq!((bytes, cursor), (base_bytes, 10));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn contended_connection_does_not_starve_a_two_worker_runtime() {
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let holder = store.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let holding = std::thread::spawn(move || {
            let _connection = holder.conn();
            locked_tx.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(600));
        });
        locked_rx.recv().unwrap();
        let started = std::time::Instant::now();
        let write = store.clone();
        let a = tokio::spawn(async move {
            write.save_snapshot("whale", &[0; 1024]).unwrap();
        });
        let read = store.clone();
        let b = tokio::spawn(async move {
            read.load_snapshot("registry1").unwrap();
        });
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert!(
            started.elapsed() < std::time::Duration::from_millis(300),
            "SQLite contenders monopolized both runtime workers"
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socket = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let _accepted = listener.accept().await.unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_millis(300),
            "network progress waited for SQLite"
        );
        drop(socket);
        a.await.unwrap();
        b.await.unwrap();
        holding.join().unwrap();
    }

    #[test]
    fn verified_cursor_marker_tracks_atomic_snapshot_writes() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        store
            .save_snapshot_with_cursor("chat", b"old", 69000, 2)
            .unwrap();
        assert!(!store.snapshot_cursor_verified("chat").unwrap());
        store
            .save_verified_snapshot_with_cursor("chat", b"safe", 69001, 2)
            .unwrap();
        assert!(store.snapshot_cursor_verified("chat").unwrap());
        drop(store);
        let store = DocsStore::open(dir.path()).unwrap();
        assert!(store.snapshot_cursor_verified("chat").unwrap());
        assert_eq!(
            store.load_snapshot_with_cursor("chat").unwrap(),
            Some((b"safe".to_vec(), 69001, 2))
        );
        store
            .save_snapshot_with_cursor("chat", b"replacement", 0, 2)
            .unwrap();
        assert!(
            !store.snapshot_cursor_verified("chat").unwrap(),
            "unverified replacement invalidates trust"
        );
    }

    #[test]
    fn snapshot_roundtrip_and_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();

        assert_eq!(store.load_snapshot("chat-1").unwrap(), None);
        store.save_snapshot("chat-1", b"v1").unwrap();
        assert_eq!(
            store.load_snapshot("chat-1").unwrap().as_deref(),
            Some(&b"v1"[..])
        );
        store.save_snapshot("chat-1", b"v2-longer-bytes").unwrap();
        assert_eq!(
            store.load_snapshot("chat-1").unwrap().as_deref(),
            Some(&b"v2-longer-bytes"[..])
        );
        store.save_snapshot("chat-2", b"other").unwrap();
        assert_eq!(
            store.load_snapshot("chat-1").unwrap().as_deref(),
            Some(&b"v2-longer-bytes"[..])
        );
    }

    #[test]
    fn cursor_rides_the_snapshot_row() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();

        store.save_snapshot("chat-1", b"v1").unwrap();
        assert_eq!(
            store.load_snapshot_with_cursor("chat-1").unwrap(),
            Some((b"v1".to_vec(), 0, 0))
        );
        store
            .save_snapshot_with_cursor("chat-1", b"v2", 41, 2)
            .unwrap();
        assert_eq!(
            store.load_snapshot_with_cursor("chat-1").unwrap(),
            Some((b"v2".to_vec(), 41, 2))
        );
        assert_eq!(
            store.load_snapshot("chat-1").unwrap().as_deref(),
            Some(&b"v2"[..])
        );
        store.save_snapshot("chat-1", b"v3").unwrap();
        let (bytes, cursor, epoch) = store.load_snapshot_with_cursor("chat-1").unwrap().unwrap();
        assert_eq!((bytes.as_slice(), cursor, epoch), (&b"v3"[..], 41, 2));
    }

    #[test]
    fn processed_ledger_claims_exactly_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();

        assert!(!store.is_processed("cmd-1").unwrap());
        assert!(store.mark_processed("cmd-1").unwrap(), "first mark claims");
        assert!(store.is_processed("cmd-1").unwrap());
        assert!(
            !store.mark_processed("cmd-1").unwrap(),
            "second mark must not re-claim"
        );
    }

    #[test]
    fn reopen_preserves_data_and_migrations_are_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = DocsStore::open(dir.path()).unwrap();
            store.save_snapshot("chat-1", b"persisted").unwrap();
            store.mark_processed("cmd-1").unwrap();
        }
        let store = DocsStore::open(dir.path()).unwrap();
        assert_eq!(
            store.load_snapshot("chat-1").unwrap().as_deref(),
            Some(&b"persisted"[..])
        );
        assert!(store.is_processed("cmd-1").unwrap());
        assert!(!store.mark_processed("cmd-1").unwrap());
    }
}

#[cfg(test)]
mod publication_tests {
    use super::*;
    #[test]
    fn outbox_survives_restart_initializes_once_and_preserves_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let original;
        {
            let store = DocsStore::open(dir.path()).unwrap();
            store
                .save_snapshot_with_cursor("chat", b"snapshot", 40229, 2)
                .unwrap();
            store
                .initialize_chat_outbox("chat", &[b"legacy-tail".to_vec()])
                .unwrap();
            original = store.pending_chat_updates("chat").unwrap();
            store
                .enqueue_chat_update("chat", "stable-id", b"new-turn")
                .unwrap();
            store
                .enqueue_chat_update("chat", "stable-id", b"new-turn")
                .unwrap();
        }
        let store = DocsStore::open(dir.path()).unwrap();
        store
            .initialize_chat_outbox("chat", &[b"must-not-reseed".to_vec()])
            .unwrap();
        let pending = store.pending_chat_updates("chat").unwrap();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0], original[0]);
        assert_eq!(pending[1], ("stable-id".into(), b"new-turn".to_vec()));
        assert_eq!(
            store.load_snapshot_with_cursor("chat").unwrap().unwrap(),
            (b"snapshot".to_vec(), 40229, 2)
        );
        store
            .acknowledge_chat_update("other-chat", "stable-id")
            .unwrap();
        assert_eq!(store.pending_chat_updates("chat").unwrap().len(), 2);
        store.acknowledge_chat_update("chat", "stable-id").unwrap();
        assert_eq!(store.pending_chat_updates("chat").unwrap(), original);
        store.delete_snapshot("chat").unwrap();
        assert!(store.pending_chat_updates("chat").unwrap().is_empty());
        assert!(!store.chat_outbox_initialized("chat").unwrap());
    }
}

#[cfg(test)]
mod publication_failure_tests {
    use super::*;

    fn outbox_latency_during_a_whole_save(store: std::sync::Arc<DocsStore>) -> (f64, f64, f64) {
        outbox_latency_with_saver(store.clone(), store)
    }

    fn outbox_latency_with_saver(store: std::sync::Arc<DocsStore>, saver_store: std::sync::Arc<DocsStore>) -> (f64, f64, f64) {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let blob: Vec<u8> = (0..50 * 1024 * 1024 / 8)
            .flat_map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed.to_le_bytes()
            })
            .collect();
        store.save_snapshot_with_cursor("whale", &blob, 1, 2).unwrap();
        store.initialize_chat_outbox("busy", &[]).unwrap();
        let saving = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let saver = {
            let (store, saving) = (saver_store, saving.clone());
            std::thread::spawn(move || {
                let started = Instant::now();
                for cursor in 2..5 {
                    store.save_snapshot_with_cursor("whale", &blob, cursor, 2).unwrap();
                }
                saving.store(false, std::sync::atomic::Ordering::Release);
                started.elapsed().as_secs_f64() * 1000.0 / 3.0
            })
        };
        let mut latencies = Vec::new();
        let mut batch = 0;
        while saving.load(std::sync::atomic::Ordering::Acquire) {
            batch += 1;
            let started = Instant::now();
            store
                .enqueue_chat_update("busy", &format!("batch-{batch}"), b"a streamed token")
                .unwrap();
            latencies.push(started.elapsed().as_secs_f64() * 1000.0);
            std::thread::sleep(Duration::from_millis(5));
        }
        let save_ms = saver.join().unwrap();
        latencies.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let max = *latencies.last().unwrap();
        let p99 = latencies[(latencies.len() * 99 / 100).min(latencies.len() - 1)];
        (max, p99, save_ms)
    }

    #[test]
    fn outbox_writes_stay_fast_while_a_whole_snapshot_saves() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(DocsStore::open(dir.path()).unwrap());
        let (max, p99, save_ms) = outbox_latency_during_a_whole_save(store);
        eprintln!("outbox write during a 50 MB whole save: max {max:.1} ms, p99 {p99:.1} ms (save {save_ms:.0} ms)");
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(DocsStore::open(dir.path()).unwrap());
        let other = std::sync::Arc::new(DocsStore::open(dir.path()).unwrap());
        let (max, p99, save_ms) = outbox_latency_with_saver(store, other);
        eprintln!("same, saver on its own connection: max {max:.1} ms, p99 {p99:.1} ms (save {save_ms:.0} ms)");
    }

    #[test]
    fn a_delta_save_retires_a_failed_publication_only_when_it_commits() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let doc = loro::LoroDoc::new();
        doc.get_text("t").insert(0, "base").unwrap();
        doc.commit();
        let vv = doc.oplog_vv();
        let base = store
            .save_base_snapshot("chat", &doc.export(loro::ExportMode::Snapshot).unwrap(), 42, 2)
            .unwrap();
        store.initialize_chat_outbox("chat", &[]).unwrap();
        store.conn().execute_batch("CREATE TRIGGER fail_publication BEFORE INSERT ON chat_outbox BEGIN SELECT RAISE(FAIL, 'injected disk failure'); END;").unwrap();
        assert!(store.enqueue_chat_update("chat", "batch", b"op").is_err());
        doc.get_text("t").insert(4, " + op").unwrap();
        doc.commit();
        let update = doc.export(loro::ExportMode::updates(&vv)).unwrap();

        store.conn().execute_batch("CREATE TRIGGER fail_delta BEFORE INSERT ON snapshot_deltas BEGIN SELECT RAISE(FAIL, 'injected disk failure'); END;").unwrap();
        assert!(store.append_snapshot_delta("chat", base, &update, 43).is_err());
        assert!(store.chat_outbox_initialized("chat").unwrap());
        assert_eq!(store.snapshot_cursor("chat").unwrap(), 42);

        store.conn().execute_batch("DROP TRIGGER fail_delta;").unwrap();
        assert!(store.append_snapshot_delta("chat", base, &update, 43).unwrap());
        drop(store);
        let reopened = DocsStore::open(dir.path()).unwrap();
        assert!(!reopened.chat_outbox_initialized("chat").unwrap());
        let (bytes, cursor, _) = reopened.load_snapshot_with_cursor("chat").unwrap().unwrap();
        let loaded = loro::LoroDoc::new();
        loaded.import(&bytes).unwrap();
        assert_eq!((loaded.get_text("t").to_string(), cursor), ("base + op".into(), 43));
    }
    #[test]
    fn cursor_save_after_failed_outbox_write_keeps_a_durable_replay_obligation() {
        for cursor_save in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let store = DocsStore::open(dir.path()).unwrap();
            store
                .save_snapshot_with_cursor("chat", b"before", 42, 2)
                .unwrap();
            store.initialize_chat_outbox("chat", &[]).unwrap();
            store.conn().execute_batch("CREATE TRIGGER fail_publication BEFORE INSERT ON chat_outbox BEGIN SELECT RAISE(FAIL, 'injected disk failure'); END;").unwrap();
            assert!(
                store
                    .enqueue_chat_update("chat", "batch", b"cleanup")
                    .is_err()
            );
            if cursor_save {
                store
                    .save_snapshot_with_cursor("chat", b"after", 43, 2)
                    .unwrap();
            } else {
                store.save_snapshot("chat", b"after").unwrap();
            }
            drop(store);
            let reopened = DocsStore::open(dir.path()).unwrap();
            assert!(!reopened.chat_outbox_initialized("chat").unwrap());
            assert_eq!(
                reopened.load_snapshot_with_cursor("chat").unwrap().unwrap(),
                (b"after".to_vec(), if cursor_save { 43 } else { 42 }, 2)
            );
        }
    }

    #[test]
    fn enqueue_chat_update_retries_through_busy_lock_beyond_single_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(DocsStore::open(dir.path()).unwrap());
        store.initialize_chat_outbox("chat", &[]).unwrap();
        store
            .conn()
            .busy_timeout(Duration::from_millis(50))
            .unwrap();
        let other = Connection::open(dir.path().join("docs.sqlite3")).unwrap();
        other.execute_batch("BEGIN IMMEDIATE; INSERT INTO chat_outbox(doc_id,batch_id,bytes) VALUES ('other','lock-holder',X'01');").unwrap();
        let writer = {
            let store = store.clone();
            std::thread::spawn(move || store.enqueue_chat_update("chat", "retried-batch", b"payload"))
        };
        std::thread::sleep(Duration::from_millis(250));
        other.execute_batch("COMMIT;").unwrap();
        writer
            .join()
            .unwrap()
            .expect("outbox write must retry across busy lock contention");
        let pending = store.pending_chat_updates("chat").unwrap();
        assert_eq!(pending, vec![("retried-batch".into(), b"payload".to_vec())]);
    }
}

#[cfg(test)]
mod maintenance_tests {
    use super::*;

    const MIB: usize = 1024 * 1024;

    fn pragma(conn: &Connection, name: &str) -> i64 {
        conn.pragma_query_value(None, name, |row| row.get(0))
            .unwrap()
    }

    fn file_len(path: &Path) -> u64 {
        std::fs::metadata(path).map_or(0, |m| m.len())
    }

    fn fragmented_store(dir: &Path) {
        let store = DocsStore::open(dir).unwrap();
        for i in 0..48 {
            store
                .save_snapshot(&format!("d{i}"), &vec![7; MIB])
                .unwrap();
        }
        for i in 0..40 {
            store.delete_snapshot(&format!("d{i}")).unwrap();
        }
        let conn = store.conn();
        assert!(worth_vacuuming(
            pragma(&conn, "page_size"),
            pragma(&conn, "page_count"),
            pragma(&conn, "freelist_count")
        ));
    }

    #[test]
    fn open_folds_and_truncates_a_bloated_wal() {
        let dir = tempfile::tempdir().unwrap();
        drop(DocsStore::open(dir.path()).unwrap());
        let wal = dir.path().join("docs.sqlite3-wal");
        let other = Connection::open(dir.path().join("docs.sqlite3")).unwrap();
        other.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        for i in 0..8 {
            other
                .execute(
                    "INSERT INTO snapshots(doc_id,bytes,saved_at) VALUES (?1,zeroblob(?2),0)",
                    params![format!("d{i}"), MIB as i64],
                )
                .unwrap();
        }
        assert!(file_len(&wal) > 8 * MIB as u64);

        let store = DocsStore::open(dir.path()).unwrap();
        assert_eq!(file_len(&wal), 0, "boot checkpoint truncates the WAL");
        assert!(store.has_snapshot("d7").unwrap(), "frames folded, not lost");
        assert_eq!(
            pragma(&store.conn(), "journal_size_limit"),
            JOURNAL_SIZE_LIMIT_BYTES
        );
    }

    #[test]
    fn reclaim_vacuums_a_fragmented_database_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("docs.sqlite3");
        fragmented_store(dir.path());
        let before = file_len(&db);

        let store = DocsStore::open(dir.path()).unwrap();
        assert!(pragma(&store.conn(), "freelist_count") > 0);
        store.reclaim_free_space();
        assert_eq!(pragma(&store.conn(), "freelist_count"), 0);
        assert!(file_len(&db) < before / 2, "file shrank");
        assert_eq!(file_len(&dir.path().join("docs.sqlite3-wal")), 0);
        assert_eq!(store.load_snapshot("d47").unwrap().unwrap().len(), MIB);
        assert!(
            !reclaim_free_pages(&store.conn()).unwrap(),
            "a compacted database is not rewritten again"
        );
    }

    #[test]
    fn reclaim_after_a_post_open_shrink_vacuums_without_a_relaunch() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("docs.sqlite3");
        let store = DocsStore::open(dir.path()).unwrap();
        store
            .save_snapshot("registry1", &vec![7; 48 * MIB])
            .unwrap();
        store.save_snapshot("registry1", &vec![7; MIB]).unwrap();
        assert!(pragma(&store.conn(), "freelist_count") > 0);
        let before = file_len(&db);

        store.reclaim_free_space();
        assert_eq!(pragma(&store.conn(), "freelist_count"), 0);
        assert!(file_len(&db) < before / 2, "file shrank");
        assert_eq!(file_len(&dir.path().join("docs.sqlite3-wal")), 0);
        assert_eq!(
            store.load_snapshot("registry1").unwrap().unwrap().len(),
            MIB
        );
        let busy: i64 = pragma(&store.conn(), "busy_timeout");
        assert_eq!(busy, STORE_BUSY_TIMEOUT.as_millis() as i64);
        store.reclaim_free_space();
        assert_eq!(pragma(&store.conn(), "freelist_count"), 0);
    }

    #[test]
    fn small_or_proportionally_minor_freelists_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        for i in 0..4 {
            store
                .save_snapshot(&format!("d{i}"), &vec![7; MIB])
                .unwrap();
        }
        for i in 0..3 {
            store.delete_snapshot(&format!("d{i}")).unwrap();
        }
        let freelist = pragma(&store.conn(), "freelist_count");
        assert!(freelist > 0);
        assert!(!reclaim_free_pages(&store.conn()).unwrap(), "below 32 MiB");
        assert_eq!(pragma(&store.conn(), "freelist_count"), freelist);

        let page = 4096;
        let floor = VACUUM_MIN_FREE_BYTES / page;
        assert!(worth_vacuuming(page, floor * 4, floor));
        assert!(!worth_vacuuming(page, floor * 4 + 1, floor), "under 25%");
        assert!(!worth_vacuuming(page, floor, floor - 1), "under the floor");
    }

    #[test]
    fn maintenance_yields_to_a_connection_holding_the_database() {
        for (lock, vacuumed) in [
            ("BEGIN; SELECT count(*) FROM snapshots;", true),
            ("BEGIN IMMEDIATE;", false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            fragmented_store(dir.path());
            let other = Connection::open(dir.path().join("docs.sqlite3")).unwrap();
            other.execute_batch(lock).unwrap();

            let started = Instant::now();
            let store = DocsStore::open(dir.path()).expect("maintenance never fails open");
            store.reclaim_free_space();
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "{lock}: maintenance waited on the store busy timeout"
            );
            assert_eq!(store.load_snapshot("d47").unwrap().unwrap().len(), MIB);
            assert_eq!(
                pragma(&store.conn(), "freelist_count") == 0,
                vacuumed,
                "{lock}"
            );

            other.execute_batch("COMMIT").unwrap();
            store.save_snapshot("after", b"ok").unwrap();
            assert!(store.has_snapshot("after").unwrap());
            drop(store);
            let store = DocsStore::open(dir.path()).unwrap();
            store.reclaim_free_space();
            assert_eq!(pragma(&store.conn(), "freelist_count"), 0, "{lock}");
        }
    }

    #[test]
    fn sidecar_revs_are_monotonic_across_restarts_and_ack_guards_newer_corrections() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let key = "chat1/chat1--sub--t1";
        let r1 = store
            .next_sidecar_rev(key, "chat1", "chat1--sub--t1", "text/plain; charset=utf-8", None)
            .unwrap();
        assert_eq!(r1, 1);
        assert!(store.list_pending_sidecar_corrections().unwrap().is_empty());

        let r2 = store
            .next_sidecar_rev(
                key,
                "chat1",
                "chat1--sub--t1",
                "text/plain; charset=utf-8",
                Some(b"redacted-v2"),
            )
            .unwrap();
        assert_eq!(r2, 2);

        drop(store);
        let store = DocsStore::open(dir.path()).unwrap();
        let pending = store.list_pending_sidecar_corrections().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].rev, 2);
        assert_eq!(pending[0].body, b"redacted-v2");

        let r3_routine = store
            .next_sidecar_rev(key, "chat1", "chat1--sub--t1", "text/plain; charset=utf-8", None)
            .unwrap();
        assert_eq!(r3_routine, 3);
        drop(store);
        let store = DocsStore::open(dir.path()).unwrap();
        let pending_after_routine = store.list_pending_sidecar_corrections().unwrap();
        assert_eq!(pending_after_routine.len(), 1);
        assert_eq!(pending_after_routine[0].rev, 2);
        assert_eq!(pending_after_routine[0].body, b"redacted-v2");

        store.ack_sidecar_correction(key, r2).unwrap();
        assert!(store.list_pending_sidecar_corrections().unwrap().is_empty());

        let r4 = store
            .next_sidecar_rev(
                key,
                "chat1",
                "chat1--sub--t1",
                "text/plain; charset=utf-8",
                Some(b"redacted-v4"),
            )
            .unwrap();
        assert_eq!(r4, 4);
        store.ack_sidecar_correction(key, r2).unwrap();
        let still_pending = store.list_pending_sidecar_corrections().unwrap();
        assert_eq!(still_pending.len(), 1);
        assert_eq!(still_pending[0].rev, 4);
        assert_eq!(still_pending[0].body, b"redacted-v4");

        store.ack_sidecar_correction(key, r4).unwrap();
        assert!(store.list_pending_sidecar_corrections().unwrap().is_empty());
        let r5 = store
            .next_sidecar_rev(key, "chat1", "chat1--sub--t1", "text/plain; charset=utf-8", None)
            .unwrap();
        assert_eq!(r5, 5);
    }

    #[test]
    fn sidecar_blobs_upgrades_from_prior_v13_schema_and_reconciles_pending_bodies() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = DocsStore::open(dir.path()).unwrap();
            let conn = store.conn();
            conn.execute_batch(
                "DROP TABLE sidecar_blobs;
                 CREATE TABLE sidecar_blobs (
                     blob_key     TEXT PRIMARY KEY,
                     chat_id      TEXT NOT NULL,
                     part_id      TEXT NOT NULL,
                     content_type TEXT NOT NULL,
                     rev          INTEGER NOT NULL,
                     pending_body BLOB
                 ) STRICT;
                 DELETE FROM schema_migrations WHERE version > 13;",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO sidecar_blobs (blob_key, chat_id, part_id, content_type, rev, pending_body)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    "chat1/chat1--sub--legacy",
                    "chat1",
                    "chat1--sub--legacy",
                    "text/plain; charset=utf-8",
                    3i64,
                    &b"legacy-redacted"[..],
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO sidecar_blobs (blob_key, chat_id, part_id, content_type, rev, pending_body)
                 VALUES (?1, ?2, ?3, ?4, ?5, NULL)",
                params![
                    "chat1/chat1--sub--acked",
                    "chat1",
                    "chat1--sub--acked",
                    "text/plain; charset=utf-8",
                    5i64,
                ],
            )
            .unwrap();
        }

        let store = DocsStore::open(dir.path()).unwrap();
        let pending = store.list_pending_sidecar_corrections().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].blob_key, "chat1/chat1--sub--legacy");
        assert_eq!(pending[0].rev, 4);
        assert_eq!(pending[0].body, b"legacy-redacted");

        store
            .ack_sidecar_correction("chat1/chat1--sub--legacy", 4)
            .unwrap();
        assert!(store.list_pending_sidecar_corrections().unwrap().is_empty());
        let next_legacy = store
            .next_sidecar_rev(
                "chat1/chat1--sub--legacy",
                "chat1",
                "chat1--sub--legacy",
                "text/plain; charset=utf-8",
                Some(b"fresh-v5"),
            )
            .unwrap();
        assert_eq!(next_legacy, 5);
        store
            .ack_sidecar_correction("chat1/chat1--sub--legacy", 5)
            .unwrap();
        assert!(store.list_pending_sidecar_corrections().unwrap().is_empty());

        let next_acked = store
            .next_sidecar_rev(
                "chat1/chat1--sub--acked",
                "chat1",
                "chat1--sub--acked",
                "text/plain; charset=utf-8",
                None,
            )
            .unwrap();
        assert_eq!(next_acked, 6);

        let dir2 = tempfile::tempdir().unwrap();
        {
            let store2 = DocsStore::open(dir2.path()).unwrap();
            let rev = store2
                .next_sidecar_rev(
                    "chat2/p1",
                    "chat2",
                    "p1",
                    "text/plain; charset=utf-8",
                    Some(b"already-keyed"),
                )
                .unwrap();
            assert_eq!(rev, 1);
            store2
                .conn()
                .execute("DELETE FROM schema_migrations WHERE version > 13", [])
                .unwrap();
        }
        let store2 = DocsStore::open(dir2.path()).unwrap();
        let pending2 = store2.list_pending_sidecar_corrections().unwrap();
        assert_eq!(pending2.len(), 1);
        assert_eq!(pending2[0].rev, 1);
        assert_eq!(pending2[0].body, b"already-keyed");
    }

    #[test]
    fn append_snapshot_delta_rejects_stale_saved_at_timestamp() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let doc = loro::LoroDoc::new();
        doc.get_text("t").insert(0, "base").unwrap();
        doc.commit();
        let base_vv = doc.oplog_vv();
        let token = store
            .save_base_snapshot("chat", &doc.export(loro::ExportMode::Snapshot).unwrap(), 10, 1)
            .unwrap();
        store
            .conn()
            .execute(
                "UPDATE snapshots SET saved_at = saved_at + 1000 WHERE doc_id = 'chat'",
                [],
            )
            .unwrap();
        doc.get_text("t").insert(4, "-next").unwrap();
        doc.commit();
        let delta = doc.export(loro::ExportMode::updates(&base_vv)).unwrap();
        assert!(!store.append_snapshot_delta("chat", token, &delta, 11).unwrap());
        assert_eq!(store.snapshot_delta_stats("chat").unwrap(), (0, 0));
    }

    #[test]
    fn delta_appends_abort_retry_when_deltas_stopped_during_busy_lock() {
        use std::sync::{Arc, Barrier};

        for is_row in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(DocsStore::open(dir.path()).unwrap());
            store
                .snap_conn()
                .busy_timeout(Duration::from_millis(50))
                .unwrap();
            let doc = loro::LoroDoc::new();
            doc.get_text("t").insert(0, "base").unwrap();
            doc.commit();
            let base_vv = doc.oplog_vv();
            let token = store
                .save_base_snapshot("chat", &doc.export(loro::ExportMode::Snapshot).unwrap(), 10, 1)
                .unwrap();
            doc.get_text("t").insert(4, "-next").unwrap();
            doc.commit();
            let delta = doc.export(loro::ExportMode::updates(&base_vv)).unwrap();

            let blocker = Connection::open(store.path()).unwrap();
            blocker.execute_batch("BEGIN IMMEDIATE").unwrap();

            let started = Arc::new(Barrier::new(2));
            let started_worker = started.clone();
            let store_worker = store.clone();
            let worker = std::thread::spawn(move || {
                started_worker.wait();
                if is_row {
                    store_worker.append_row_delta("chat", token, &delta).unwrap()
                } else {
                    store_worker
                        .append_snapshot_delta("chat", token, &delta, 11)
                        .unwrap()
                }
            });

            started.wait();
            std::thread::sleep(Duration::from_millis(120));
            store.stop_snapshot_deltas();
            blocker.execute_batch("COMMIT").unwrap();

            assert!(!worker.join().unwrap());
            assert_eq!(store.snapshot_delta_stats("chat").unwrap(), (0, 0));
            assert_eq!(store.row_delta_stats("chat").unwrap(), (0, 0));
        }
    }

    #[test]
    fn bulk_outbox_retirement_preserves_checkpoint_obligations() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        store
            .enqueue_chat_update("chat", "ordinary-1", b"small")
            .unwrap();
        store
            .enqueue_rejected_chat_update("chat", "checkpoint-1", b"oversized")
            .unwrap();

        let ordinary = store.pending_non_rejected_chat_updates("chat").unwrap();
        assert_eq!(ordinary, vec![("ordinary-1".to_string(), b"small".to_vec())]);

        store
            .acknowledge_chat_updates(
                "chat",
                &["ordinary-1".to_string(), "checkpoint-1".to_string()],
            )
            .unwrap();

        assert!(store.pending_non_rejected_chat_updates("chat").unwrap().is_empty());
        assert_eq!(
            store.rejected_chat_updates("chat").unwrap(),
            vec![("checkpoint-1".to_string(), b"oversized".to_vec())]
        );

        store.acknowledge_chat_update("chat", "checkpoint-1").unwrap();
        assert!(store.rejected_chat_updates("chat").unwrap().is_empty());
    }

    #[test]
    fn retry_conn_never_starts_attempt_after_deadline_and_restores_busy_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let blocker = Connection::open(store.path()).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();

        let deadline = Duration::from_millis(180);
        let started = Instant::now();
        let mut attempts = 0usize;
        let err = store
            .retry_conn_for(deadline, &mut |conn| {
                attempts += 1;
                assert!(
                    started.elapsed() <= deadline + Duration::from_millis(50),
                    "attempt {attempts} started past deadline ({:?})",
                    started.elapsed()
                );
                conn.execute(
                    "INSERT INTO chat_outbox(doc_id,batch_id,bytes) VALUES ('c','b',X'01')",
                    [],
                )
            })
            .unwrap_err();
        let elapsed = started.elapsed();
        blocker.execute_batch("ROLLBACK").unwrap();

        assert!(matches!(err, StoreError::Sqlite(ref e) if is_sqlite_busy(e)));
        assert!(
            elapsed < Duration::from_secs(1),
            "bounded busy timeout must keep total wait near deadline, got {elapsed:?}"
        );
        let restored_ms: i64 = store
            .conn()
            .pragma_query_value(None, "busy_timeout", |r| r.get(0))
            .unwrap();
        assert_eq!(restored_ms, STORE_BUSY_TIMEOUT.as_millis() as i64);
    }

    #[test]
    fn retry_conn_skips_sql_when_mutex_wait_consumes_deadline() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let attempts = Arc::new(AtomicUsize::new(0));
        let (start_tx, start_rx) = std::sync::mpsc::channel();
        let (waiting_tx, waiting_rx) = std::sync::mpsc::channel();

        let holder_store = store.clone();
        let holder = std::thread::spawn(move || {
            start_rx.recv().unwrap();
            let _ = waiting_tx.send(());
            let _guard = holder_store.conn();
            std::thread::sleep(Duration::from_millis(450));
        });

        let started = Instant::now();
        let attempts_cb = attempts.clone();
        let err = store
            .retry_conn_for(Duration::from_millis(120), &mut |_conn| {
                let count = attempts_cb.fetch_add(1, Ordering::SeqCst) + 1;
                if count == 1 {
                    let _ = start_tx.send(());
                    waiting_rx.recv().unwrap();
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err::<(), _>(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                    None,
                ))
            })
            .unwrap_err();
        let elapsed = started.elapsed();
        holder.join().unwrap();

        assert!(matches!(err, StoreError::Sqlite(ref e) if is_sqlite_busy(e)));
        assert!(
            elapsed < Duration::from_millis(350),
            "retry mutex wait must time out at deadline instead of waiting out the holder ({elapsed:?})"
        );
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            1,
            "retry must not execute SQL after mutex wait exceeds deadline"
        );
    }

    #[test]
    fn retry_conn_first_attempt_times_out_before_sql_when_mutex_held_past_deadline() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let attempts = Arc::new(AtomicUsize::new(0));
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();

        let holder_store = store.clone();
        let holder = std::thread::spawn(move || {
            let _guard = holder_store.conn();
            let _ = locked_tx.send(());
            std::thread::sleep(Duration::from_millis(450));
        });
        locked_rx.recv().unwrap();

        let started = Instant::now();
        let attempts_cb = attempts.clone();
        let err = store
            .retry_conn_for(Duration::from_millis(100), &mut |_conn| {
                attempts_cb.fetch_add(1, Ordering::SeqCst);
                Ok::<(), _>(())
            })
            .unwrap_err();
        let elapsed = started.elapsed();
        holder.join().unwrap();

        assert!(matches!(err, StoreError::Sqlite(ref e) if is_sqlite_busy(e)));
        assert!(
            elapsed < Duration::from_millis(350),
            "first attempt must time out at deadline while waiting for connection mutex ({elapsed:?})"
        );
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            0,
            "first attempt must not execute SQL after deadline expires waiting for mutex"
        );
    }

    #[test]
    fn enqueue_chat_updates_is_atomic_across_multi_chunk_batches() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let db = Connection::open(dir.path().join("docs.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER fail_second_chunk BEFORE INSERT ON chat_outbox \
             WHEN NEW.batch_id='chunk-2' BEGIN SELECT RAISE(FAIL,'fail second chunk'); END;",
        )
        .unwrap();

        let batch = vec![
            ("chunk-1".to_string(), b"first".to_vec()),
            ("chunk-2".to_string(), b"second".to_vec()),
        ];
        assert!(store.enqueue_chat_updates("atomic-chat", &batch).is_err());
        assert!(
            store.pending_chat_updates("atomic-chat").unwrap().is_empty(),
            "failed multi-chunk write must roll back earlier chunks"
        );

        db.execute_batch("DROP TRIGGER fail_second_chunk;").unwrap();
        store.enqueue_chat_updates("atomic-chat", &batch).unwrap();
        assert_eq!(store.pending_chat_updates("atomic-chat").unwrap(), batch);
    }

    #[test]
    fn pending_uploadable_chat_updates_holds_rows_after_earliest_checkpoint_obligation() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();

        store
            .enqueue_chat_update("barrier", "before-1", b"b1")
            .unwrap();
        store
            .enqueue_rejected_chat_update("barrier", "big-1", b"o1")
            .unwrap();
        store
            .enqueue_chat_update("barrier", "after-1", b"a1")
            .unwrap();
        store
            .enqueue_rejected_chat_update("barrier", "big-2", b"o2")
            .unwrap();
        store
            .enqueue_chat_update("barrier", "after-2", b"a2")
            .unwrap();

        assert!(store.has_rejected_chat_updates("barrier").unwrap());
        assert_eq!(
            store.pending_uploadable_chat_updates("barrier").unwrap(),
            vec![("before-1".to_string(), b"b1".to_vec())]
        );

        store.acknowledge_chat_update("barrier", "big-1").unwrap();
        assert!(store.has_rejected_chat_updates("barrier").unwrap());
        assert_eq!(
            store.pending_uploadable_chat_updates("barrier").unwrap(),
            vec![
                ("before-1".to_string(), b"b1".to_vec()),
                ("after-1".to_string(), b"a1".to_vec()),
            ]
        );

        store.acknowledge_chat_update("barrier", "big-2").unwrap();
        assert!(!store.has_rejected_chat_updates("barrier").unwrap());
        assert_eq!(
            store.pending_uploadable_chat_updates("barrier").unwrap(),
            vec![
                ("before-1".to_string(), b"b1".to_vec()),
                ("after-1".to_string(), b"a1".to_vec()),
                ("after-2".to_string(), b"a2".to_vec()),
            ]
        );
    }

    #[test]
    fn reclaim_free_space_yields_to_concurrent_outbox_writes_for_incremental_and_legacy_stores() {
        for legacy in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            fragmented_store(dir.path());
            if legacy {
                let raw = Connection::open(dir.path().join("docs.sqlite3")).unwrap();
                raw.pragma_update(None, "auto_vacuum", "NONE").unwrap();
                raw.execute_batch("VACUUM").unwrap();
                drop(raw);
                let store = DocsStore::open(dir.path()).unwrap();
                for i in 0..48 {
                    store
                        .save_snapshot(&format!("legacy-{i}"), &vec![9; MIB])
                        .unwrap();
                }
                for i in 0..40 {
                    store.delete_snapshot(&format!("legacy-{i}")).unwrap();
                }
                assert_eq!(pragma(&store.conn(), "auto_vacuum"), 0);
            }

            let store = std::sync::Arc::new(DocsStore::open(dir.path()).unwrap());
            let reclaim_store = store.clone();
            let started = std::sync::Arc::new(std::sync::Barrier::new(2));
            let started_reclaim = started.clone();
            let reclaim = std::thread::spawn(move || {
                started_reclaim.wait();
                reclaim_store.reclaim_free_space();
            });

            started.wait();
            let write_started = Instant::now();
            for i in 0..20 {
                let batch = vec![(format!("b-{legacy}-{i}"), vec![1u8; 256])];
                store
                    .enqueue_chat_updates("active-chat", &batch)
                    .expect("outbox write must not fail with database is locked during reclaim");
                std::thread::sleep(Duration::from_millis(2));
            }
            let elapsed = write_started.elapsed();
            reclaim.join().unwrap();

            assert!(
                elapsed < Duration::from_secs(5),
                "legacy={legacy}: outbox writes waited too long during reclaim ({elapsed:?})"
            );
            assert_eq!(store.pending_chat_updates("active-chat").unwrap().len(), 20);

            store.reclaim_free_space();
            assert_eq!(pragma(&store.conn(), "freelist_count"), 0);
            assert_eq!(pragma(&store.conn(), "auto_vacuum"), 2);
        }
    }

    #[test]
    fn queued_snapshot_saves_yield_to_waiting_outbox_writes() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(DocsStore::open(dir.path()).unwrap());
        let payload = vec![5u8; 8 * MIB];
        store.save_snapshot("snap-0", &payload).unwrap();

        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut savers = Vec::new();
        for worker in 0..2 {
            let s = store.clone();
            let p = payload.clone();
            let d = done.clone();
            savers.push(std::thread::spawn(move || {
                for n in 0..4 {
                    if d.load(std::sync::atomic::Ordering::Acquire) {
                        break;
                    }
                    s.save_snapshot(&format!("snap-{worker}-{n}"), &p).unwrap();
                }
            }));
        }

        let started = Instant::now();
        for i in 0..10 {
            let batch = vec![(format!("queued-{i}"), b"msg".to_vec())];
            store
                .enqueue_chat_updates("chat-snap-contention", &batch)
                .expect("outbox write must succeed under concurrent snapshot saves");
            std::thread::sleep(Duration::from_millis(5));
        }
        done.store(true, std::sync::atomic::Ordering::Release);
        for saver in savers {
            saver.join().unwrap();
        }
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(
            store
                .pending_chat_updates("chat-snap-contention")
                .unwrap()
                .len(),
            10
        );
    }

    #[test]
    fn flush_for_sleep_and_reclaim_free_space_never_overlap() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

        let dir = tempfile::tempdir().unwrap();
        fragmented_store(dir.path());
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        store
            .enqueue_chat_update("sleep-chat", "b-before", b"hello")
            .unwrap();

        let (reclaim_entered_tx, reclaim_entered_rx) = std::sync::mpsc::channel();
        let reclaim_exited = Arc::new(AtomicBool::new(false));
        let reclaim_store = store.clone();
        let reclaim_exited_bg = reclaim_exited.clone();
        let reclaim_thread = std::thread::spawn(move || {
            reclaim_store.reclaim_free_space_inner(|| {
                reclaim_entered_tx.send(()).unwrap();
                let wait_until = Instant::now() + Duration::from_secs(2);
                while !reclaim_store.maintenance_should_yield() && Instant::now() < wait_until {
                    std::thread::yield_now();
                }
            });
            reclaim_exited_bg.store(true, SeqCst);
        });

        reclaim_entered_rx.recv().unwrap();
        let maintenance_clear_at_checkpoint = Arc::new(AtomicBool::new(false));
        let check_flag = maintenance_clear_at_checkpoint.clone();
        let flushed = store.flush_for_sleep_inner(|| {
            let state = store
                .outbox_gate
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            check_flag.store(
                state.maintenance.is_none() && state.sleep_flushes == 1,
                SeqCst,
            );
        });
        reclaim_thread.join().unwrap();
        assert!(flushed);
        assert!(maintenance_clear_at_checkpoint.load(SeqCst));
        assert!(reclaim_exited.load(SeqCst));

        let (sleep_entered_tx, sleep_entered_rx) = std::sync::mpsc::channel();
        let (sleep_release_tx, sleep_release_rx) = std::sync::mpsc::channel();
        let sleep_store = store.clone();
        let sleep_thread = std::thread::spawn(move || {
            sleep_store.flush_for_sleep_inner(|| {
                sleep_entered_tx.send(()).unwrap();
                sleep_release_rx.recv().unwrap();
            })
        });

        sleep_entered_rx.recv().unwrap();
        let reclaim_during_sleep = AtomicBool::new(false);
        store.reclaim_free_space_inner(|| {
            reclaim_during_sleep.store(true, SeqCst);
        });
        assert!(!reclaim_during_sleep.load(SeqCst));

        sleep_release_tx.send(()).unwrap();
        assert!(sleep_thread.join().unwrap());

        let reclaim_after_sleep = AtomicBool::new(false);
        store.reclaim_free_space_inner(|| {
            reclaim_after_sleep.store(true, SeqCst);
        });
        assert!(reclaim_after_sleep.load(SeqCst));
        assert_eq!(pragma(&store.conn(), "freelist_count"), 0);
    }

    #[test]
    fn incremental_vacuum_chunk_reclaims_requested_page_batch() {
        let dir = tempfile::tempdir().unwrap();
        fragmented_store(dir.path());
        let conn = Connection::open(dir.path().join("docs.sqlite3")).unwrap();
        assert_eq!(pragma(&conn, "auto_vacuum"), 2);
        let before = pragma(&conn, "freelist_count");
        assert!(
            before > INCREMENTAL_VACUUM_PAGES * 2,
            "expected fixture to have >{} free pages, got {before}",
            INCREMENTAL_VACUUM_PAGES * 2
        );

        run_incremental_vacuum_chunk(&conn, INCREMENTAL_VACUUM_PAGES).unwrap();

        let after = pragma(&conn, "freelist_count");
        let freed = before - after;
        assert!(
            freed >= INCREMENTAL_VACUUM_PAGES,
            "expected a single chunk to free at least {INCREMENTAL_VACUUM_PAGES} pages, freed {freed} ({before} -> {after})"
        );
        assert!(
            after > 0,
            "expected bounded chunk to leave remaining free pages for later steps"
        );
    }
}
