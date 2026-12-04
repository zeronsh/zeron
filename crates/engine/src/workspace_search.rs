use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use fff_search::file_picker::FilePicker;
use fff_search::{
    Casing, ContentCacheBudget, DirSearchConfig, FFFMode, FilePickerOptions, FuzzySearchOptions,
    GrepMode, GrepSearchOptions, MixedItemRef, MixedSearchConfig, PaginationArgs, QueryParser,
    SharedFilePicker, SharedFrecency, WatchOptions,
};

use crate::home_index::HomeIndex;

pub const IDLE_EVICT: Duration = Duration::from_secs(15 * 60);
pub const MAX_LIVE: usize = 7;
pub const CACHE_BUDGET_BYTES: u64 = 16 * 1024 * 1024;
pub const SCAN_WAIT: Duration = Duration::from_millis(300);
pub const NAME_SCAN_WAIT: Duration = Duration::from_millis(2000);
pub const CONTENT_TIME_BUDGET: Duration = Duration::from_secs(2);
const REAPER_INTERVAL: Duration = Duration::from_secs(60);
const HOME_REFRESH: Duration = Duration::from_secs(60);
const SCAN_LOG_WAIT: Duration = Duration::from_secs(10 * 60);
const OVERFLOW_RESCAN_THRESHOLD: usize = 512;
const OVERFLOW_RESCAN_COOLDOWN: Duration = Duration::from_secs(15);

pub(crate) fn normalize_name_query(query: &str) -> Cow<'_, str> {
    #[cfg(windows)]
    if query.contains('\\') {
        return Cow::Owned(query.replace('\\', "/"));
    }
    Cow::Borrowed(query)
}

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceSearchError {
    #[error("workspace search is unavailable: {0}")]
    Unavailable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexState {
    Building,
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameKinds {
    FilesAndDirectories,
    Files,
    Directories,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameMatch {
    pub path: String,
    pub is_dir: bool,
    pub score: i64,
}

#[derive(Debug, Clone, Default)]
pub struct NameSearch {
    pub matches: Vec<NameMatch>,
    pub indexing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentMatch {
    pub path: String,
    pub line: u64,
    pub column: u64,
    pub preview: String,
    pub ranges: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, Default)]
pub struct ContentSearch {
    pub matches: Vec<ContentMatch>,
    pub truncated: bool,
    pub indexing: bool,
}

type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

#[derive(Clone)]
pub struct WorkspaceSearch {
    inner: Arc<Inner>,
}

struct Inner {
    entries: Mutex<HashMap<PathBuf, Entry>>,
    next_entry_id: AtomicU64,
    home: Option<PathBuf>,
    home_index: Mutex<HomeEntry>,
    home_built: Condvar,
    clock: Clock,
    watch: bool,
    reaper_started: std::sync::Once,
    reaper_wake: Arc<(Mutex<bool>, Condvar)>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let entries: Vec<_> = lock(&self.entries).drain().collect();
        for (_, entry) in entries {
            entry.released.store(true, Ordering::Release);
            entry.picker.cancel();
            entry.picker.shutdown_watches_and_wait();
            if let Ok(mut guard) = entry.picker.write()
                && let Some(fff) = guard.as_mut()
            {
                fff.stop_background_monitor();
            }
        }
        let (woken, wake) = &*self.reaper_wake;
        *lock(woken) = true;
        wake.notify_all();
    }
}

struct Entry {
    id: u64,
    picker: SharedFilePicker,
    released: Arc<AtomicBool>,
    #[cfg(test)]
    watch_registered: Arc<AtomicBool>,
    last_used: Instant,
    last_rescan: Option<Instant>,
    handled_throttled: usize,
    warmed: bool,
}

#[derive(Default)]
struct HomeEntry {
    index: Option<Arc<HomeIndex>>,
    building: Option<Arc<crate::home_index::WalkCancel>>,
    building_protected: bool,
    last_used: Option<Instant>,
    warmed: bool,
}

impl Default for WorkspaceSearch {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceSearch {
    pub fn new() -> Self {
        let home = crate::repos::session_home_dir()
            .ok()
            .and_then(|home| std::fs::canonicalize(home).ok());
        Self::with_clock(Arc::new(Instant::now), true, home)
    }

    fn with_clock(clock: Clock, watch: bool, home: Option<PathBuf>) -> Self {
        Self {
            inner: Arc::new(Inner {
                entries: Mutex::new(HashMap::new()),
                next_entry_id: AtomicU64::new(1),
                home,
                home_index: Mutex::new(HomeEntry::default()),
                home_built: Condvar::new(),
                clock,
                watch,
                reaper_started: std::sync::Once::new(),
                reaper_wake: Arc::default(),
            }),
        }
    }

    pub fn warm(&self, root: &Path) -> Result<IndexState, WorkspaceSearchError> {
        if self.is_home(root) {
            return Ok(match self.home_index(root, true, Duration::ZERO, false) {
                Some(_) => IndexState::Ready,
                None => IndexState::Building,
            });
        }
        let picker = self.acquire(root, true)?;
        Ok(if picker.wait_for_scan(Duration::ZERO) {
            IndexState::Ready
        } else {
            IndexState::Building
        })
    }

    pub fn search_names(
        &self,
        root: &Path,
        query: &str,
        limit: usize,
        kinds: NameKinds,
    ) -> Result<NameSearch, WorkspaceSearchError> {
        self.search_names_within(root, query, limit, kinds, SCAN_WAIT)
    }

    pub fn search_names_within(
        &self,
        root: &Path,
        query: &str,
        limit: usize,
        kinds: NameKinds,
        wait: Duration,
    ) -> Result<NameSearch, WorkspaceSearchError> {
        if self.is_home(root) {
            let protected = !query.trim().is_empty();
            let index = self.home_index(root, false, wait, protected);
            return Ok(NameSearch {
                matches: index
                    .as_ref()
                    .map(|index| index.search(query, limit, kinds))
                    .unwrap_or_default(),
                indexing: index
                    .as_ref()
                    .is_none_or(|index| protected && !index.protected),
            });
        }
        let query = normalize_name_query(query);
        let query = query.as_ref();
        let picker = self.acquire(root, false)?;
        let indexing = !picker.wait_for_scan(wait);
        if limit == 0 {
            return Ok(NameSearch {
                matches: Vec::new(),
                indexing,
            });
        }
        let guard = picker.read().map_err(unavailable)?;
        let Some(fff) = guard.as_ref() else {
            return Ok(NameSearch {
                matches: Vec::new(),
                indexing: true,
            });
        };
        let options = FuzzySearchOptions {
            pagination: PaginationArgs { offset: 0, limit },
            ..Default::default()
        };
        let mut matches = Vec::with_capacity(limit);
        if kinds == NameKinds::Directories {
            if query.trim().is_empty() {
                return Ok(NameSearch { matches, indexing });
            }
            let parsed = QueryParser::new(DirSearchConfig).parse(query);
            let result = fff.fuzzy_search_directories(&parsed, options);
            for (dir, score) in result.items.into_iter().zip(result.scores) {
                let path = dir.relative_path(fff).trim_end_matches('/').to_owned();
                if path.is_empty() {
                    continue;
                }
                matches.push(NameMatch {
                    path,
                    is_dir: true,
                    score: i64::from(score.total),
                });
            }
        } else if kinds == NameKinds::Files || query.trim().is_empty() {
            let parsed = QueryParser::default().parse(query);
            let result = fff.fuzzy_search(&parsed, None, options);
            for (item, score) in result.items.into_iter().zip(result.scores) {
                matches.push(NameMatch {
                    path: item.relative_path(fff),
                    is_dir: false,
                    score: i64::from(score.total),
                });
            }
        } else {
            let parsed = QueryParser::new(MixedSearchConfig).parse(query);
            let result = fff.fuzzy_search_mixed(&parsed, None, options);
            for (item, score) in result.items.into_iter().zip(result.scores) {
                let (path, is_dir) = match item {
                    MixedItemRef::File(file) => (file.relative_path(fff), false),
                    MixedItemRef::Dir(dir) => {
                        let path = dir.relative_path(fff);
                        (path.trim_end_matches('/').to_owned(), true)
                    }
                };
                if path.is_empty() {
                    continue;
                }
                matches.push(NameMatch {
                    path,
                    is_dir,
                    score: i64::from(score.total),
                });
            }
        }
        matches.truncate(limit);
        Ok(NameSearch { matches, indexing })
    }

    pub fn search_content(
        &self,
        root: &Path,
        query: &str,
        limit: usize,
        per_file: usize,
    ) -> Result<ContentSearch, WorkspaceSearchError> {
        if self.is_home(root) {
            return Ok(ContentSearch::default());
        }
        let picker = self.acquire(root, false)?;
        let indexing = !picker.wait_for_scan(SCAN_WAIT);
        if limit == 0 || per_file == 0 || query.trim().is_empty() {
            return Ok(ContentSearch {
                indexing,
                ..Default::default()
            });
        }
        let guard = picker.read().map_err(unavailable)?;
        let Some(fff) = guard.as_ref() else {
            return Ok(ContentSearch {
                indexing: true,
                ..Default::default()
            });
        };
        let options = GrepSearchOptions {
            max_matches_per_file: per_file,
            casing: Some(Casing::Smart),
            page_limit: limit,
            mode: GrepMode::PlainText,
            time_budget_ms: CONTENT_TIME_BUDGET.as_millis() as u64,
            enforce_time_budget: true,
            ..Default::default()
        };
        let result = fff.multi_grep(&[query], &[], &options);
        let mut truncated = result.next_file_offset != 0 || result.matches.len() > limit;
        let mut matches = Vec::with_capacity(result.matches.len().min(limit));
        for found in result.matches {
            if matches.len() == limit {
                truncated = true;
                break;
            }
            let Some(file) = result.files.get(found.file_index) else {
                continue;
            };
            let indent = found.line_content.len() - found.line_content.trim_start().len();
            let shift = indent as u32;
            matches.push(ContentMatch {
                path: file.relative_path(fff),
                line: found.line_number,
                column: found.col as u64,
                preview: found.line_content[indent..].to_owned(),
                ranges: found
                    .match_byte_offsets
                    .iter()
                    .map(|(start, end)| (start.saturating_sub(shift), end.saturating_sub(shift)))
                    .collect(),
            });
        }
        Ok(ContentSearch {
            matches,
            truncated,
            indexing,
        })
    }

    pub fn wait_until_indexed(&self, root: &Path, timeout: Duration) -> bool {
        let picker = lock(&self.inner.entries)
            .get(root)
            .map(|entry| entry.picker.clone());
        picker.is_some_and(|picker| picker.wait_for_indexing_complete(timeout))
    }

    #[doc(hidden)]
    pub fn release_all(&self) {
        let entries: Vec<_> = lock(&self.inner.entries).drain().collect();
        for (root, entry) in entries {
            release(&root, entry, "explicit");
        }
        self.release_home(|_| true);
    }

    pub fn release_unless_warmed(&self, root: &Path) -> bool {
        if self.is_home(root) {
            return self.release_home(|home| !home.warmed);
        }
        let removed = {
            let mut entries = lock(&self.inner.entries);
            let warmed = entries.get(root).is_some_and(|entry| entry.warmed);
            if warmed { None } else { entries.remove(root) }
        };
        let Some(entry) = removed else {
            return false;
        };
        release(root, entry, "released");
        true
    }

    pub fn live(&self) -> usize {
        let home = lock(&self.inner.home_index).index.is_some();
        lock(&self.inner.entries).len() + usize::from(home)
    }

    pub fn evict_idle(&self) {
        let now = (self.inner.clock)();
        let expired: Vec<(PathBuf, Entry)> = {
            let mut entries = lock(&self.inner.entries);
            let roots: Vec<PathBuf> = entries
                .iter()
                .filter(|(_, entry)| now.saturating_duration_since(entry.last_used) >= IDLE_EVICT)
                .map(|(root, _)| root.clone())
                .collect();
            roots
                .into_iter()
                .filter_map(|root| entries.remove(&root).map(|entry| (root, entry)))
                .collect()
        };
        for (root, entry) in expired {
            release(&root, entry, "idle");
        }
        self.compact_overflowing_entries();
        self.release_home(|home| {
            home.last_used
                .is_some_and(|used| now.saturating_duration_since(used) >= IDLE_EVICT)
        });
    }

    fn submit_compaction_rescan(&self, root: &Path, entry_id: u64, now: Instant) -> bool {
        let mut entries = lock(&self.inner.entries);
        let Some(entry) = entries.get_mut(root) else {
            return false;
        };
        if entry.id != entry_id || entry.released.load(Ordering::Acquire) {
            return false;
        }
        if entry
            .last_rescan
            .is_some_and(|at| now.saturating_duration_since(at) < OVERFLOW_RESCAN_COOLDOWN)
        {
            return false;
        }
        let observed_throttled = entry.picker.rescan_stats().throttled;
        if entry
            .picker
            .trigger_full_rescan_async(&SharedFrecency::noop())
            .is_ok()
        {
            entry.handled_throttled = entry.handled_throttled.max(observed_throttled);
            entry.last_rescan = Some(now);
            drop(entries);
            tracing::info!(
                root = %root.display(),
                "workspace search triggered proactive overflow compaction rescan"
            );
            return true;
        }
        false
    }

    fn maybe_compact_picker(
        &self,
        root: &Path,
        entry_id: u64,
        picker: &SharedFilePicker,
        released: &AtomicBool,
        handled_throttled: usize,
        now: Instant,
    ) {
        if released.load(Ordering::Acquire) || !needs_overflow_rescan(picker, handled_throttled) {
            return;
        }
        let _ = self.submit_compaction_rescan(root, entry_id, now);
    }

    pub(crate) fn compact_overflowing_entries(&self) {
        let now = (self.inner.clock)();
        let candidates: Vec<(PathBuf, u64, SharedFilePicker, Arc<AtomicBool>, usize)> = {
            let entries = lock(&self.inner.entries);
            if entries.is_empty() {
                return;
            }
            entries
                .iter()
                .filter(|(_, entry)| {
                    entry
                        .last_rescan
                        .is_none_or(|at| now.saturating_duration_since(at) >= OVERFLOW_RESCAN_COOLDOWN)
                })
                .map(|(root, entry)| {
                    (
                        root.clone(),
                        entry.id,
                        entry.picker.clone(),
                        entry.released.clone(),
                        entry.handled_throttled,
                    )
                })
                .collect()
        };
        for (root, entry_id, picker, released, handled_throttled) in candidates {
            self.maybe_compact_picker(&root, entry_id, &picker, &released, handled_throttled, now);
        }
    }

    fn is_home(&self, root: &Path) -> bool {
        self.inner.home.as_deref() == Some(root)
    }

    fn home_index(
        &self,
        root: &Path,
        warm: bool,
        wait: Duration,
        protected: bool,
    ) -> Option<Arc<HomeIndex>> {
        self.start_reaper();
        let now = (self.inner.clock)();
        let mut home = lock(&self.inner.home_index);
        home.last_used = Some(now);
        home.warmed |= warm;
        let short = |index: &HomeIndex| protected && !index.protected;
        let stale = home
            .index
            .as_ref()
            .is_none_or(|index| index.built.elapsed() >= HOME_REFRESH || short(index));
        let walking_short = home.building.is_some() && protected && !home.building_protected;
        if stale && (home.building.is_none() || walking_short) {
            if let Some(cancel) = home.building.take() {
                cancel.cancel();
            }
            let protected = protected || home.index.as_ref().is_some_and(|index| index.protected);
            let cancel = Arc::new(crate::home_index::WalkCancel::default());
            home.building = Some(cancel.clone());
            home.building_protected = protected;
            let inner = Arc::downgrade(&self.inner);
            let root = root.to_path_buf();
            let spawned = std::thread::Builder::new()
                .name("workspace-search-home".into())
                .spawn(move || build_home(inner, root, cancel, protected));
            if let Err(error) = spawned {
                home.building = None;
                tracing::warn!(%error, "home search index did not start");
            }
        }
        let waiting = |home: &HomeEntry| {
            home.building.is_some() && home.index.as_deref().is_none_or(|index| short(index))
        };
        if waiting(&home) && !wait.is_zero() {
            home = self
                .inner
                .home_built
                .wait_timeout_while(home, wait, |home| waiting(home))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        home.index.clone()
    }

    fn release_home(&self, drop: impl FnOnce(&HomeEntry) -> bool) -> bool {
        let mut home = lock(&self.inner.home_index);
        if (home.index.is_none() && home.building.is_none()) || !drop(&home) {
            return false;
        }
        if let Some(cancel) = home.building.take() {
            cancel.cancel();
        }
        let dropped = std::mem::take(&mut *home);
        self.inner.home_built.notify_all();
        std::mem::drop(home);
        std::mem::drop(dropped);
        crate::heap::trim();
        tracing::info!("workspace search home index evicted");
        true
    }

    fn acquire(&self, root: &Path, warm: bool) -> Result<SharedFilePicker, WorkspaceSearchError> {
        self.start_reaper();
        let now = (self.inner.clock)();
        let mut evicted = None;
        let mut rescan_candidate: Option<(u64, Arc<AtomicBool>, usize)> = None;
        let picker = {
            let mut entries = lock(&self.inner.entries);
            if let Some(entry) = entries.get_mut(root) {
                entry.last_used = now;
                entry.warmed |= warm;
                if entry
                    .last_rescan
                    .is_none_or(|at| now.saturating_duration_since(at) >= OVERFLOW_RESCAN_COOLDOWN)
                {
                    rescan_candidate =
                        Some((entry.id, entry.released.clone(), entry.handled_throttled));
                }
                entry.picker.clone()
            } else {
                let id = self.inner.next_entry_id.fetch_add(1, Ordering::Relaxed);
                let created = create_picker(
                    Arc::downgrade(&self.inner),
                    root,
                    id,
                    self.inner.watch,
                )?;
                if entries.len() >= MAX_LIVE {
                    evicted = lru_victim(&entries)
                        .and_then(|victim| entries.remove(&victim).map(|entry| (victim, entry)));
                }
                let picker = created.picker;
                entries.insert(
                    root.to_path_buf(),
                    Entry {
                        id,
                        picker: picker.clone(),
                        released: created.released,
                        #[cfg(test)]
                        watch_registered: created.watch_registered,
                        last_used: now,
                        last_rescan: None,
                        handled_throttled: 0,
                        warmed: warm,
                    },
                );
                picker
            }
        };
        if let Some((victim, entry)) = evicted {
            release(&victim, entry, "capacity");
        }
        if let Some((entry_id, released, handled_throttled)) = rescan_candidate {
            self.maybe_compact_picker(root, entry_id, &picker, &released, handled_throttled, now);
        }
        Ok(picker)
    }

    fn start_reaper(&self) {
        let (woken, wake) = &*self.inner.reaper_wake;
        *lock(woken) = true;
        wake.notify_all();
        let weak = Arc::downgrade(&self.inner);
        self.inner.reaper_started.call_once(move || {
            let spawned = std::thread::Builder::new()
                .name("workspace-search-reaper".into())
                .spawn(move || reap(weak));
            if let Err(error) = spawned {
                tracing::warn!(%error, "workspace search reaper did not start");
            }
        });
    }
}

fn build_home(
    inner: Weak<Inner>,
    root: PathBuf,
    cancel: Arc<crate::home_index::WalkCancel>,
    protected: bool,
) {
    let started = Instant::now();
    let index = HomeIndex::build_for(&root, &cancel, protected);
    let Some(inner) = inner.upgrade() else {
        return;
    };
    let mut home = lock(&inner.home_index);
    if !home
        .building
        .as_ref()
        .is_some_and(|building| Arc::ptr_eq(building, &cancel))
    {
        return;
    }
    tracing::info!(
        root = %root.display(),
        entries = index.len(),
        protected = index.protected,
        scan_ms = started.elapsed().as_millis() as u64,
        "workspace search home index scanned"
    );
    home.index = Some(Arc::new(index));
    home.building = None;
    inner.home_built.notify_all();
    drop(home);
    std::thread::sleep(Duration::from_millis(200));
    crate::heap::trim();
}

fn reap(inner: Weak<Inner>) {
    loop {
        let Some(strong) = inner.upgrade() else {
            return;
        };
        let held = !lock(&strong.entries).is_empty() || {
            let home = lock(&strong.home_index);
            home.index.is_some() || home.building.is_some()
        };
        let park = strong.reaper_wake.clone();
        drop(strong);
        if !held {
            let (woken, wake) = &*park;
            let mut woken = lock(woken);
            while !*woken {
                woken = wake
                    .wait(woken)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            *woken = false;
        }
        std::thread::sleep(REAPER_INTERVAL);
        let Some(inner) = inner.upgrade() else {
            return;
        };
        WorkspaceSearch { inner }.evict_idle();
    }
}

fn lru_victim(entries: &HashMap<PathBuf, Entry>) -> Option<PathBuf> {
    entries
        .iter()
        .min_by_key(|(_, entry)| entry.last_used)
        .map(|(root, _)| root.clone())
}

fn overflow_counts(fff: &FilePicker) -> (usize, usize) {
    let overflow_files = fff.get_overflow_files().len();
    let overflow_dirs = fff
        .get_dirs()
        .iter()
        .rev()
        .take_while(|dir| dir.is_overflow())
        .count();
    (overflow_files, overflow_dirs)
}

fn has_pending_rescan(
    overflow_files: usize,
    overflow_dirs: usize,
    throttled: usize,
    handled_throttled: usize,
) -> bool {
    overflow_files >= OVERFLOW_RESCAN_THRESHOLD
        || overflow_dirs >= OVERFLOW_RESCAN_THRESHOLD
        || throttled > handled_throttled
}

fn needs_overflow_rescan(picker: &SharedFilePicker, handled_throttled: usize) -> bool {
    let Ok(guard) = picker.read() else {
        return false;
    };
    let Some(fff) = guard.as_ref() else {
        return false;
    };
    if fff.is_scan_active() || fff.is_post_scan_active() {
        return false;
    }
    let (overflow_files, overflow_dirs) = overflow_counts(fff);
    has_pending_rescan(
        overflow_files,
        overflow_dirs,
        picker.rescan_stats().throttled,
        handled_throttled,
    )
}

struct CreatedPicker {
    picker: SharedFilePicker,
    released: Arc<AtomicBool>,
    #[cfg(test)]
    watch_registered: Arc<AtomicBool>,
}

fn compact_from_watcher(
    weak: &Weak<Inner>,
    root: &Path,
    entry_id: u64,
    picker: &SharedFilePicker,
    released: &AtomicBool,
) {
    if released.load(Ordering::Acquire) {
        return;
    }
    let Some(inner) = weak.upgrade() else {
        return;
    };
    let search = WorkspaceSearch { inner };
    let now = (search.inner.clock)();
    let handled_throttled = {
        let entries = lock(&search.inner.entries);
        let Some(entry) = entries.get(root) else {
            return;
        };
        if entry.id != entry_id
            || entry
                .last_rescan
                .is_some_and(|at| now.saturating_duration_since(at) < OVERFLOW_RESCAN_COOLDOWN)
        {
            return;
        }
        entry.handled_throttled
    };
    search.maybe_compact_picker(root, entry_id, picker, released, handled_throttled, now);
}

fn wait_for_watcher_until_released(
    picker: &SharedFilePicker,
    released: &AtomicBool,
    timeout: Duration,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if released.load(Ordering::Acquire) {
            return false;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        if picker.wait_for_watcher(left.min(Duration::from_millis(50))) {
            return !released.load(Ordering::Acquire);
        }
    }
}

fn create_picker(
    weak: Weak<Inner>,
    root: &Path,
    entry_id: u64,
    watch: bool,
) -> Result<CreatedPicker, WorkspaceSearchError> {
    let picker = SharedFilePicker::default();
    let released = Arc::new(AtomicBool::new(false));
    #[cfg(test)]
    let watch_registered = Arc::new(AtomicBool::new(false));
    let started = Instant::now();
    FilePicker::new_with_shared_state(
        picker.clone(),
        SharedFrecency::noop(),
        FilePickerOptions {
            base_path: root.to_string_lossy().into_owned(),
            enable_mmap_cache: false,
            enable_content_indexing: false,
            mode: FFFMode::Neovim,
            cache_budget: ContentCacheBudget::from_overrides(0, CACHE_BUDGET_BYTES, 0),
            watch,
            follow_symlinks: false,
            enable_fs_root_scanning: false,
            enable_home_dir_scanning: false,
            ..Default::default()
        },
    )
    .map_err(unavailable)?;
    tracing::info!(root = %root.display(), "workspace search index created");
    let logged = picker.clone();
    let logged_released = released.clone();
    #[cfg(test)]
    let logged_watch_registered = watch_registered.clone();
    let root_for_log = root.to_path_buf();
    let _ = std::thread::Builder::new()
        .name("workspace-search-scan-log".into())
        .spawn(move || {
            if !logged.wait_for_scan(SCAN_LOG_WAIT) || logged_released.load(Ordering::Acquire) {
                return;
            }
            {
                let Ok(guard) = logged.read() else {
                    return;
                };
                if let Some(fff) = guard.as_ref() {
                    tracing::info!(
                        root = %root_for_log.display(),
                        files = fff.live_file_count(),
                        scan_ms = started.elapsed().as_millis() as u64,
                        arena_bytes = fff.arena_bytes().0,
                        "workspace search index scanned"
                    );
                }
            }
            if !watch || !wait_for_watcher_until_released(&logged, &logged_released, SCAN_LOG_WAIT) {
                return;
            }
            let cb_weak = weak.clone();
            let cb_root = root_for_log.clone();
            let cb_picker = logged.clone();
            let cb_released = logged_released.clone();
            match logged.watch("", WatchOptions::default(), move |_id, _events| {
                compact_from_watcher(&cb_weak, &cb_root, entry_id, &cb_picker, &cb_released);
            }) {
                Ok(watch_id) => {
                    if logged_released.load(Ordering::Acquire) {
                        let _ = logged.unwatch(watch_id);
                        return;
                    }
                    #[cfg(test)]
                    logged_watch_registered.store(true, Ordering::Release);
                    compact_from_watcher(
                        &weak,
                        &root_for_log,
                        entry_id,
                        &logged,
                        &logged_released,
                    );
                }
                Err(error) => {
                    tracing::debug!(
                        root = %root_for_log.display(),
                        %error,
                        "workspace search overflow watch subscription skipped"
                    );
                }
            }
        });
    Ok(CreatedPicker {
        picker,
        released,
        #[cfg(test)]
        watch_registered,
    })
}

fn release(root: &Path, entry: Entry, reason: &'static str) {
    let root = root.to_path_buf();
    let picker = entry.picker;
    entry.released.store(true, Ordering::Release);
    picker.cancel();
    picker.shutdown_watches();
    let _ = std::thread::Builder::new()
        .name("workspace-search-release".into())
        .spawn(move || {
            picker.shutdown_watches_and_wait();
            let stats = picker.write().ok().and_then(|mut guard| {
                guard.as_mut().map(|fff| {
                    let files = fff.live_file_count();
                    let arena_bytes = fff.arena_bytes().0;
                    fff.stop_background_monitor();
                    (files, arena_bytes)
                })
            });
            drop(picker);
            if let Some((files, arena_bytes)) = stats {
                #[cfg(all(target_os = "linux", target_env = "gnu"))]
                unsafe {
                    libc::malloc_trim(0);
                }
                tracing::info!(
                    root = %root.display(),
                    reason,
                    files,
                    arena_bytes,
                    "workspace search index evicted"
                );
            }
        });
}

fn unavailable(error: impl std::fmt::Display) -> WorkspaceSearchError {
    WorkspaceSearchError::Unavailable(error.to_string())
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {

    #[cfg(unix)]
    #[test]
    fn results_reached_through_a_symlink_are_outside_the_root() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), "token").unwrap();
        let root = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(root.path()).unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("leak")).unwrap();
        std::os::unix::fs::symlink(root.join("src/main.rs"), root.join("alias.rs")).unwrap();

        assert!(!escapes_through_symlink(&root, "src/main.rs", false));
        assert!(escapes_through_symlink(&root, "leak/secret", true));
        assert!(escapes_through_symlink(&root, "leak/secret", false));
        assert!(!escapes_through_symlink(&root, "alias.rs", true));
        assert!(escapes_through_symlink(&root, "alias.rs", false));
        assert!(escapes_through_symlink(&root, "src/missing.rs", false));
        assert!(escapes_through_symlink(&root, "../outside", false));
    }

    use super::*;

    struct ManualClock(Mutex<Instant>);

    impl ManualClock {
        fn advance(&self, by: Duration) {
            *lock(&self.0) += by;
        }
    }

    fn manual() -> (WorkspaceSearch, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock(Mutex::new(Instant::now())));
        let reader = clock.clone();
        (
            WorkspaceSearch::with_clock(Arc::new(move || *lock(&reader.0)), false, None),
            clock,
        )
    }

    fn folder(files: &[(&str, &[u8])]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        for (path, contents) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        let root = std::fs::canonicalize(dir.path()).unwrap();
        (dir, root)
    }

    fn ready(search: &WorkspaceSearch, root: &Path) -> SharedFilePicker {
        search.warm(root).unwrap();
        let picker = lock(&search.inner.entries)[root].picker.clone();
        assert!(picker.wait_for_indexing_complete(Duration::from_secs(20)));
        picker
    }

    fn names(search: &WorkspaceSearch, root: &Path, query: &str) -> Vec<String> {
        search
            .search_names(root, query, 20, NameKinds::FilesAndDirectories)
            .unwrap()
            .matches
            .into_iter()
            .map(|found| found.path)
            .collect()
    }

    #[test]
    fn creates_an_index_and_finds_files_and_directories() {
        let (_dir, root) = folder(&[("src/composer.rs", b""), ("README.md", b"")]);
        let search = WorkspaceSearch::new();
        ready(&search, &root);

        let found = search
            .search_names(&root, "composer", 20, NameKinds::FilesAndDirectories)
            .unwrap();
        assert!(!found.indexing);
        assert_eq!(found.matches[0].path, "src/composer.rs");
        assert!(!found.matches[0].is_dir);
        let dirs = search
            .search_names(&root, "src", 20, NameKinds::FilesAndDirectories)
            .unwrap();
        assert!(dirs.matches.iter().any(|m| m.path == "src" && m.is_dir));
        let files = search
            .search_names(&root, "src", 20, NameKinds::Files)
            .unwrap();
        assert!(files.matches.iter().all(|m| !m.is_dir));
        assert_eq!(search.live(), 1);
    }

    #[test]
    fn directory_search_returns_only_directories() {
        let (_dir, root) = folder(&[
            ("projects/comet/src/main.rs", b""),
            ("projects/comet.md", b""),
        ]);
        let search = WorkspaceSearch::new();
        ready(&search, &root);
        let found = search
            .search_names(&root, "comet", 20, NameKinds::Directories)
            .unwrap();
        assert_eq!(found.matches[0].path, "projects/comet");
        assert!(found.matches.iter().all(|m| m.is_dir));
        assert!(
            search
                .search_names(&root, "", 20, NameKinds::Directories)
                .unwrap()
                .matches
                .is_empty()
        );
    }

    #[test]
    #[cfg(windows)]
    fn name_search_accepts_both_windows_separators() {
        let (_dir, root) = folder(&[("aa/bb/cc/dd/file.rs", b"")]);
        let search = WorkspaceSearch::new();
        ready(&search, &root);

        for (kinds, query, expected) in [
            (
                NameKinds::Files,
                "aa/bb/cc/dd/file.rs",
                "aa/bb/cc/dd/file.rs",
            ),
            (NameKinds::Directories, "aa/bb/cc/dd", "aa/bb/cc/dd"),
            (NameKinds::FilesAndDirectories, "aa/bb/cc/dd", "aa/bb/cc/dd"),
        ] {
            let forward = search.search_names(&root, query, 20, kinds).unwrap();
            assert!(forward.matches.iter().any(|m| m.path == expected));
            for alternative in [query.replace('/', "\\"), query.replacen('/', "\\", 2)] {
                let found = search.search_names(&root, &alternative, 20, kinds).unwrap();
                assert_eq!(found.matches, forward.matches);
            }
        }
    }

    #[test]
    #[cfg(not(windows))]
    fn name_search_preserves_literal_posix_backslashes() {
        let literal = r"aa\bb\cc\dd";
        let (_dir, root) = folder(&[(r"aa\bb\cc\dd/file.rs", b""), ("aa/bb/cc/dd/file.rs", b"")]);
        let search = WorkspaceSearch::new();
        ready(&search, &root);

        for kinds in [NameKinds::Directories, NameKinds::FilesAndDirectories] {
            let found = search.search_names(&root, literal, 20, kinds).unwrap();
            assert_eq!(found.matches[0].path, literal);
        }
        let found = search
            .search_names(&root, &format!("{literal}/file.rs"), 20, NameKinds::Files)
            .unwrap();
        assert_eq!(found.matches[0].path, format!("{literal}/file.rs"));
        let forward = search
            .search_names(&root, "aa/bb/cc/dd", 20, NameKinds::Directories)
            .unwrap();
        assert_eq!(forward.matches[0].path, "aa/bb/cc/dd");
    }

    #[test]
    fn releasing_spares_an_index_a_chat_warmed() {
        let (_a, a) = folder(&[("a.rs", b"")]);
        let (_b, b) = folder(&[("b.rs", b"")]);
        let search = WorkspaceSearch::new();
        search.warm(&a).unwrap();
        search
            .search_names(&b, "b", 5, NameKinds::Directories)
            .unwrap();

        assert!(!search.release_unless_warmed(&a));
        assert!(search.release_unless_warmed(&b));
        assert!(!search.release_unless_warmed(&b));
        let entries = lock(&search.inner.entries);
        assert!(entries.contains_key(&a));
        assert!(!entries.contains_key(&b));
    }

    #[test]
    fn the_watcher_picks_up_new_files() {
        let (_dir, root) = folder(&[("alpha.rs", b"")]);
        let search = WorkspaceSearch::new();
        let picker = ready(&search, &root);
        assert!(picker.wait_for_watcher(Duration::from_secs(20)));
        assert!(!names(&search, &root, "beta").contains(&"beta.rs".to_owned()));

        std::fs::write(root.join("beta.rs"), b"").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !names(&search, &root, "beta").contains(&"beta.rs".to_owned()) {
            assert!(Instant::now() < deadline, "watcher never indexed beta.rs");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn idle_indexes_are_evicted() {
        let (_a, a) = folder(&[("a.rs", b"")]);
        let (_b, b) = folder(&[("b.rs", b"")]);
        let (search, clock) = manual();
        search.warm(&a).unwrap();
        clock.advance(IDLE_EVICT / 2);
        search.warm(&b).unwrap();
        clock.advance(IDLE_EVICT / 2);

        search.evict_idle();

        let entries = lock(&search.inner.entries);
        assert!(!entries.contains_key(&a));
        assert!(entries.contains_key(&b));
    }

    #[test]
    fn creating_past_the_cap_evicts_the_least_recently_used() {
        let folders: Vec<_> = (0..=MAX_LIVE).map(|_| folder(&[("x.rs", b"")])).collect();
        let (search, clock) = manual();
        for (_, root) in &folders[..MAX_LIVE] {
            search.warm(root).unwrap();
            clock.advance(Duration::from_secs(1));
        }
        search.warm(&folders[0].1).unwrap();
        clock.advance(Duration::from_secs(1));

        search.warm(&folders[MAX_LIVE].1).unwrap();

        let entries = lock(&search.inner.entries);
        assert_eq!(entries.len(), MAX_LIVE);
        assert!(!entries.contains_key(&folders[1].1));
    }

    #[test]
    fn content_search_skips_binaries_and_caps_matches_per_file() {
        let (_dir, root) = folder(&[
            (
                "notes.md",
                b"needle one\nneedle two\nneedle three\nneedle four\n",
            ),
            ("other.txt", b"  indented needle\n"),
            ("blob.bin", b"needle\0\0\0binary"),
        ]);
        let search = WorkspaceSearch::new();
        ready(&search, &root);

        let found = search.search_content(&root, "needle", 50, 3).unwrap();
        assert!(!found.matches.iter().any(|m| m.path == "blob.bin"));
        assert_eq!(
            found
                .matches
                .iter()
                .filter(|m| m.path == "notes.md")
                .count(),
            3
        );
        let other = found
            .matches
            .iter()
            .find(|m| m.path == "other.txt")
            .unwrap();
        assert_eq!(other.line, 1);
        assert_eq!(other.preview, "indented needle");
        assert_eq!(other.ranges, vec![(9, 15)]);
        assert_eq!(other.column, 11);
    }

    #[test]
    fn home_is_walked_for_names_and_never_indexed_by_fff() {
        let (_dir, home) = folder(&[("dev/plan.md", b"needle"), ("OneDrive/plan.md", b"needle")]);
        let search = WorkspaceSearch::with_clock(Arc::new(Instant::now), false, Some(home.clone()));
        let found = search
            .search_names_within(&home, "plan", 20, NameKinds::Files, NAME_SCAN_WAIT)
            .unwrap();
        assert!(!found.indexing);
        let paths: Vec<_> = found.matches.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(paths, ["dev/plan.md"]);
        assert!(
            lock(&search.inner.entries).is_empty(),
            "no fff picker for home"
        );
        assert_eq!(search.live(), 1);
        assert!(
            search
                .search_content(&home, "needle", 50, 3)
                .unwrap()
                .matches
                .is_empty()
        );
        assert!(search.release_unless_warmed(&home));
        assert_eq!(search.live(), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn home_reads_the_protected_folders_only_once_someone_searches() {
        let (_dir, home) = folder(&[
            ("dev/plan.md", b""),
            ("Documents/proj/plan.md", b""),
            ("Music/plan.md", b""),
        ]);
        let search = WorkspaceSearch::with_clock(Arc::new(Instant::now), false, Some(home.clone()));
        let paths = |found: &NameSearch| -> Vec<String> {
            found.matches.iter().map(|m| m.path.clone()).collect()
        };
        search.warm(&home).unwrap();
        let opened = search
            .search_names_within(&home, "", 20, NameKinds::Directories, NAME_SCAN_WAIT)
            .unwrap();
        assert!(!opened.indexing);
        assert!(
            !lock(&search.inner.home_index)
                .index
                .as_ref()
                .is_some_and(|index| index.protected)
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let found = loop {
            let found = search
                .search_names_within(&home, "plan", 20, NameKinds::Files, NAME_SCAN_WAIT)
                .unwrap();
            if !found.indexing {
                break found;
            }
            assert!(Instant::now() < deadline, "the search's walk finished");
        };
        assert_eq!(paths(&found), ["dev/plan.md", "Documents/proj/plan.md"]);
        search.warm(&home).unwrap();
        assert!(
            lock(&search.inner.home_index)
                .index
                .as_ref()
                .is_some_and(|index| index.protected)
        );
    }

    #[test]
    fn content_search_rejects_blank_queries_without_searching() {
        let (_dir, root) = folder(&[("notes.md", b"   \n")]);
        let search = WorkspaceSearch::new();
        ready(&search, &root);
        assert!(
            search
                .search_content(&root, "  ", 50, 3)
                .unwrap()
                .matches
                .is_empty()
        );
    }

    #[test]
    fn release_keeps_picker_populated_for_in_flight_git_status_workers() {
        let (_dir, root) = folder(&[("src/main.rs", b"fn main() {}")]);
        let search = WorkspaceSearch::new();
        let in_flight = ready(&search, &root);
        assert!(in_flight.wait_for_watcher(Duration::from_secs(20)));

        search.release_all();
        let deadline = Instant::now() + Duration::from_secs(5);
        while in_flight
            .read()
            .unwrap()
            .as_ref()
            .is_some_and(|fff| fff.is_watcher_ready())
        {
            assert!(
                Instant::now() < deadline,
                "release did not stop background watcher in time"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        assert!(
            in_flight.refresh_git_status(&SharedFrecency::noop()).is_ok(),
            "in-flight worker holding SharedFilePicker must never observe FilePickerMissing"
        );
    }

    #[test]
    fn overflow_pressure_triggers_proactive_compaction_rescan() {
        let (_dir, root) = folder(&[("base.rs", b"")]);
        let (search, _clock) = manual();
        let picker = ready(&search, &root);

        for i in 0..OVERFLOW_RESCAN_THRESHOLD {
            let dir = root.join(format!("d{i:04}"));
            std::fs::create_dir(&dir).unwrap();
            let file = dir.join("f.rs");
            std::fs::write(&file, b"").unwrap();
            let mut guard = picker.write().unwrap();
            let fff = guard.as_mut().unwrap();
            assert!(fff.handle_create_or_modify(&file).is_some());
        }
        assert!(needs_overflow_rescan(&picker, 0));

        search.compact_overflowing_entries();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let _ = picker.wait_for_indexing_complete(Duration::from_millis(100));
            let (overflow_files, overflow_dirs) = {
                let guard = picker.read().unwrap();
                overflow_counts(guard.as_ref().unwrap())
            };
            if overflow_files == 0 && overflow_dirs == 0 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "proactive rescan did not compact overflow ({overflow_files} files, {overflow_dirs} dirs)"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn submit_compaction_rescan_serializes_with_cooldown_and_eviction() {
        let (_dir, root) = folder(&[("base.rs", b"")]);
        let (search, clock) = manual();
        let first = ready(&search, &root);
        let first_id = lock(&search.inner.entries).get(&root).unwrap().id;
        let t0 = (search.inner.clock)();

        assert!(search.submit_compaction_rescan(&root, first_id, t0));
        assert!(
            !search.submit_compaction_rescan(&root, first_id, t0),
            "second caller inside cooldown must not admit another rescan"
        );
        let _ = first.wait_for_indexing_complete(Duration::from_secs(10));

        search.release_all();
        assert!(
            !search.submit_compaction_rescan(&root, first_id, t0 + OVERFLOW_RESCAN_COOLDOWN),
            "evicted picker id must never submit a rescan after release"
        );

        let replacement = ready(&search, &root);
        let replacement_id = lock(&search.inner.entries).get(&root).unwrap().id;
        assert_ne!(first_id, replacement_id);

        clock.advance(OVERFLOW_RESCAN_COOLDOWN);
        let t1 = (search.inner.clock)();
        assert!(
            !search.submit_compaction_rescan(&root, first_id, t1),
            "stale picker id must never trigger or stamp cooldown on replacement picker"
        );
        assert!(
            lock(&search.inner.entries)
                .get(&root)
                .unwrap()
                .last_rescan
                .is_none()
        );

        assert!(search.submit_compaction_rescan(&root, replacement_id, t1));
        assert_eq!(
            lock(&search.inner.entries).get(&root).unwrap().last_rescan,
            Some(t1)
        );
        let _ = replacement.wait_for_indexing_complete(Duration::from_secs(10));
        assert!(has_pending_rescan(0, 0, 2, 1));
        assert!(!has_pending_rescan(0, 0, 2, 2));
        assert!(has_pending_rescan(OVERFLOW_RESCAN_THRESHOLD, 0, 0, 0));
        assert!(has_pending_rescan(0, OVERFLOW_RESCAN_THRESHOLD, 0, 0));
    }

    #[test]
    fn watcher_burst_triggers_compaction_without_acquire_or_reaper() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("seed.txt"), "seed\n").unwrap();

        let search = WorkspaceSearch::with_clock(Arc::new(Instant::now), true, None);
        let picker = search.acquire(&root, false).unwrap();
        assert!(picker.wait_for_indexing_complete(Duration::from_secs(10)));
        assert!(picker.wait_for_watcher(Duration::from_secs(10)));

        let watch_registered = lock(&search.inner.entries)
            .get(&root)
            .unwrap()
            .watch_registered
            .clone();
        let reg_deadline = Instant::now() + Duration::from_secs(10);
        while !watch_registered.load(Ordering::Acquire) {
            assert!(
                Instant::now() < reg_deadline,
                "overflow watch callback did not register in time"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        let burst = OVERFLOW_RESCAN_THRESHOLD + 64;
        for i in 0..burst {
            std::fs::write(root.join(format!("burst_{i:04}.txt")), "x").unwrap();
        }

        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let compacted = {
                let rescan_triggered = lock(&search.inner.entries)
                    .get(&root)
                    .is_some_and(|entry| entry.last_rescan.is_some());
                let (overflow_files, live_files, active) = picker
                    .read()
                    .ok()
                    .and_then(|guard| {
                        guard.as_ref().map(|fff| {
                            (
                                fff.get_overflow_files().len(),
                                fff.live_file_count(),
                                fff.is_scan_active() || fff.is_post_scan_active(),
                            )
                        })
                    })
                    .unwrap_or((usize::MAX, 0, true));
                rescan_triggered && !active && overflow_files == 0 && live_files >= burst
            };
            if compacted {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "watcher burst did not trigger compaction rescan without acquire or reaper"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

pub fn escapes_through_symlink(root: &Path, relative: &str, allow_final_link: bool) -> bool {
    let components: Vec<_> = Path::new(relative).components().collect();
    let mut current = root.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        let std::path::Component::Normal(component) = component else {
            return true;
        };
        current.push(component);
        let Ok(metadata) = std::fs::symlink_metadata(&current) else {
            return true;
        };
        let last = index + 1 == components.len();
        if metadata.file_type().is_symlink() && !(last && allow_final_link) {
            return true;
        }
    }
    false
}
