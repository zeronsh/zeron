use std::{
    collections::HashSet,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_NOTIFY_ENUM_DIR, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
    Storage::FileSystem::{
        CreateFileW, FILE_ACTION_ADDED, FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME,
        FILE_ACTION_RENAMED_OLD_NAME, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME,
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Threading::{CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects},
    },
};

pub struct FileEvents {
    shared: Arc<Shared>,
    readers: Vec<Reader>,
    roots: Vec<(PathBuf, bool)>,
    unread: bool,
    tell: zgx::task::LatestSender<()>,
    changed: zgx::task::LatestReceiver<()>,
}

struct Shared {
    wanted: Mutex<Wanted>,
    tell: zgx::task::LatestSender<()>,
}

#[derive(Default)]
struct Wanted {
    files: HashSet<String>,
    dirs: HashSet<String>,
}

impl FileEvents {
    pub fn new() -> Option<Self> {
        let (tell, changed) = zgx::task::latest::<()>();
        Some(Self {
            shared: Arc::new(Shared { wanted: Mutex::default(), tell: tell.clone() }),
            readers: Vec::new(),
            roots: Vec::new(),
            unread: false,
            tell,
            changed,
        })
    }

    pub fn watch(&mut self, files: Vec<PathBuf>, dirs: Vec<PathBuf>) {
        let wanted = Wanted {
            files: files.iter().map(|f| key(f)).collect(),
            dirs: dirs.iter().map(|d| key(d)).collect(),
        };
        *self.shared.wanted.lock().unwrap_or_else(PoisonError::into_inner) = wanted;
        let folders = files.iter().filter_map(|f| f.parent().map(Path::to_path_buf)).chain(dirs);
        let roots = roots(folders.map(|f| reachable(&absolute(&f))).collect());
        if roots != self.roots || self.degraded() {
            let mut readers = Vec::with_capacity(roots.len());
            let mut unread = false;
            for (root, tree) in &roots {
                match Reader::start(root, *tree, &self.shared) {
                    Some(reader) => readers.push(reader),
                    None => unread = true,
                }
            }
            self.readers = readers;
            self.roots = roots;
            self.unread = unread;
        }
    }

    pub fn degraded(&self) -> bool {
        self.unread || self.readers.iter().any(Reader::stopped)
    }

    pub fn poke(&self) -> zgx::task::LatestSender<()> {
        self.tell.clone()
    }

    pub async fn changed(&mut self) -> bool {
        self.changed.recv().await.is_some()
    }

    pub async fn changed_or_every(&mut self, every: Duration) -> bool {
        if !self.degraded() {
            return self.changed().await;
        }
        let mut changed = std::pin::pin!(self.changed.recv());
        let mut timer = std::pin::pin!(zgx::timer::sleep(every));
        std::future::poll_fn(|cx| {
            if let Poll::Ready(more) = changed.as_mut().poll(cx) {
                return Poll::Ready(more.is_some());
            }
            if timer.as_mut().poll(cx).is_ready() {
                return Poll::Ready(true);
            }
            Poll::Pending
        })
        .await
    }
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn key(path: &Path) -> String {
    let text = absolute(path).to_string_lossy().replace('/', "\\");
    text.strip_prefix(r"\\?\").unwrap_or(&text).trim_end_matches('\\').to_lowercase()
}

fn under(path: &Path, root: &Path) -> bool {
    key(path).starts_with(&format!("{}\\", key(root)))
}

fn reachable(folder: &Path) -> (PathBuf, bool) {
    if folder.is_dir() {
        return (folder.to_path_buf(), true);
    }
    let mut at = folder;
    while let Some(parent) = at.parent() {
        if parent.is_dir() {
            return (parent.to_path_buf(), false);
        }
        at = parent;
    }
    (folder.to_path_buf(), false)
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

fn through_link(root: &Path, folder: &Path) -> bool {
    let root = key(root);
    let mut at = Some(folder);
    while let Some(dir) = at {
        if key(dir) == root {
            return false;
        }
        if is_link(dir) {
            return true;
        }
        at = dir.parent();
    }
    false
}

fn roots(mut folders: Vec<(PathBuf, bool)>) -> Vec<(PathBuf, bool)> {
    folders.sort_by_key(|(f, tree)| (key(f), !tree));
    folders.dedup_by(|b, a| key(&a.0) == key(&b.0));
    let mut kept: Vec<(PathBuf, bool)> = Vec::new();
    for (folder, tree) in folders {
        let heard = kept.iter().any(|(k, k_tree)| *k_tree && under(&folder, k) && !through_link(k, &folder));
        if !heard {
            kept.push((folder, tree));
        }
    }
    kept
}

impl Wanted {
    fn concerns(&self, path: &Path, action: u32) -> bool {
        let entry = matches!(
            action,
            FILE_ACTION_ADDED | FILE_ACTION_REMOVED | FILE_ACTION_RENAMED_OLD_NAME | FILE_ACTION_RENAMED_NEW_NAME
        );
        let at = key(path);
        if self.files.contains(&at) {
            return true;
        }
        if self.dirs.contains(&at) {
            return entry;
        }
        if entry && path.parent().is_some_and(|dir| self.dirs.contains(&key(dir))) {
            return true;
        }
        if matches!(action, FILE_ACTION_ADDED | FILE_ACTION_RENAMED_NEW_NAME) {
            let inside = format!("{at}\\");
            return self.dirs.iter().chain(&self.files).any(|watched| watched.starts_with(&inside));
        }
        false
    }
}

struct Reader {
    stop: usize,
    stopped: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

const BUFFER: usize = 64 * 1024;

struct Io {
    handle: HANDLE,
    done: HANDLE,
    tree: bool,
    buffer: Vec<u32>,
    overlapped: OVERLAPPED,
}
unsafe impl Send for Io {}

impl Io {
    fn issue(&mut self) -> bool {
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SIZE;
        unsafe {
            ResetEvent(self.done);
            self.overlapped = std::mem::zeroed();
            self.overlapped.hEvent = self.done;
            ReadDirectoryChangesW(
                self.handle,
                self.buffer.as_mut_ptr().cast(),
                (self.buffer.len() * 4) as u32,
                self.tree as i32,
                filter,
                std::ptr::null_mut(),
                &mut self.overlapped,
                None,
            ) != 0
        }
    }
}

impl Drop for Io {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
            CloseHandle(self.done);
        }
    }
}

impl Reader {
    fn start(root: &Path, tree: bool, shared: &Arc<Shared>) -> Option<Self> {
        let wide: Vec<u16> = root.as_os_str().encode_wide_nul();
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return None;
        }
        let (done, stop) = unsafe {
            (CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()), CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()))
        };
        if done.is_null() || stop.is_null() {
            unsafe {
                CloseHandle(handle);
                if !done.is_null() {
                    CloseHandle(done);
                }
                if !stop.is_null() {
                    CloseHandle(stop);
                }
            }
            return None;
        }
        let overlapped = unsafe { std::mem::zeroed() };
        let mut io = Box::new(Io { handle, done, tree, buffer: vec![0u32; BUFFER / 4], overlapped });
        if !io.issue() {
            unsafe { CloseHandle(stop) };
            return None;
        }
        let stopped = Arc::new(AtomicBool::new(false));
        let (by_itself, shared, root) = (stopped.clone(), shared.clone(), root.to_path_buf());
        let stop_value = stop as usize;
        let spawned = std::thread::Builder::new()
            .name("zeron-zgx templates".into())
            .spawn(move || read(io, stop_value as HANDLE, &root, &shared, &by_itself));
        match spawned {
            Ok(thread) => Some(Self { stop: stop_value, stopped, thread: Some(thread) }),
            Err(_) => {
                unsafe { CloseHandle(stop) };
                None
            }
        }
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
}

fn read(mut io: Box<Io>, stop: HANDLE, root: &Path, shared: &Shared, stopped: &AtomicBool) {
    loop {
        let waits = [io.done, stop];
        let woke = unsafe { WaitForMultipleObjects(2, waits.as_ptr(), 0, INFINITE) };
        if woke != WAIT_OBJECT_0 {
            let mut read = 0u32;
            unsafe {
                CancelIoEx(io.handle, &io.overlapped);
                GetOverlappedResult(io.handle, &io.overlapped, &mut read, 1);
            }
            return;
        }
        let mut read = 0u32;
        let ok = unsafe { GetOverlappedResult(io.handle, &io.overlapped, &mut read, 0) } != 0;
        let concerned = if ok {
            read == 0 || {
                let wanted = shared.wanted.lock().unwrap_or_else(PoisonError::into_inner);
                records(&io.buffer, read as usize).any(|(rel, action)| wanted.concerns(&root.join(rel), action))
            }
        } else {
            let error = unsafe { GetLastError() };
            if error != ERROR_NOTIFY_ENUM_DIR {
                stopped.store(true, Ordering::Release);
                shared.tell.send(());
                return;
            }
            true
        };
        if concerned {
            shared.tell.send(());
        }
        if !io.issue() {
            stopped.store(true, Ordering::Release);
            shared.tell.send(());
            return;
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        unsafe { SetEvent(self.stop as HANDLE) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        unsafe { CloseHandle(self.stop as HANDLE) };
    }
}

fn records(buffer: &[u32], len: usize) -> impl Iterator<Item = (PathBuf, u32)> + '_ {
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), buffer.len() * 4) };
    let bytes = &bytes[..len.min(bytes.len())];
    let field = |at: usize| -> Option<u32> { Some(u32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().ok()?)) };
    const NAME: usize = 12;
    let mut at = Some(0usize);
    std::iter::from_fn(move || {
        let offset = at?;
        let (next, action, name_len) = (field(offset)?, field(offset + 4)?, field(offset + 8)? as usize);
        let name = bytes.get(offset + NAME..offset + NAME + name_len)?;
        let units: Vec<u16> = name.chunks_exact(2).map(|pair| u16::from_ne_bytes([pair[0], pair[1]])).collect();
        at = (next != 0).then(|| offset + next as usize);
        Some((PathBuf::from(String::from_utf16_lossy(&units)), action))
    })
}

trait WideNul {
    fn encode_wide_nul(&self) -> Vec<u16>;
}
impl WideNul for std::ffi::OsStr {
    fn encode_wide_nul(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().chain(std::iter::once(0)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::FileEvents;
    use std::{
        future::Future,
        path::PathBuf,
        pin::pin,
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
        time::{Duration, Instant},
    };

    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    fn heard(events: &mut FileEvents, limit: Duration) -> bool {
        let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        let mut changed = pin!(events.changed());
        let until = Instant::now() + limit;
        loop {
            if let Poll::Ready(more) = changed.as_mut().poll(&mut cx) {
                return more;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            std::thread::park_timeout(left);
        }
    }

    fn quiet(events: &mut FileEvents) {
        while heard(events, Duration::from_millis(200)) {}
    }

    const SOON: Duration = Duration::from_secs(5);
    const QUIET: Duration = Duration::from_millis(300);

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zeron-zgx-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn writes_new_files_and_folders_are_heard_and_quiet_is_quiet() {
        let dir = scratch("templates");
        let screens = dir.join("screens");
        std::fs::create_dir_all(&screens).unwrap();
        let file = screens.join("home.luau");
        std::fs::write(&file, "return 1").unwrap();
        let mut events = FileEvents::new().unwrap();
        events.watch(vec![file.clone()], vec![dir.clone(), screens.clone()]);
        assert!(!events.degraded());
        quiet(&mut events);
        assert!(!heard(&mut events, QUIET), "nothing changed, nothing heard");
        std::fs::write(&file, "return 2").unwrap();
        assert!(heard(&mut events, SOON), "written in place");
        quiet(&mut events);
        std::fs::write(screens.join("chat.luau"), "return 3").unwrap();
        assert!(heard(&mut events, SOON), "a new file beside it");
        quiet(&mut events);
        std::fs::create_dir(screens.join("shell")).unwrap();
        assert!(heard(&mut events, SOON), "a new folder");
        quiet(&mut events);
        std::fs::remove_file(screens.join("chat.luau")).unwrap();
        assert!(heard(&mut events, SOON), "removed");
        quiet(&mut events);
        events.poke().send(());
        assert!(heard(&mut events, SOON), "a poke");
        drop(events);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_one_letter_name_is_heard() {
        let dir = scratch("letter");
        let mut events = FileEvents::new().unwrap();
        events.watch(vec![], vec![dir.clone()]);
        quiet(&mut events);
        std::fs::write(dir.join("a"), "").unwrap();
        assert!(heard(&mut events, SOON), "a file named `a`");
        quiet(&mut events);
        std::fs::create_dir(dir.join("b")).unwrap();
        assert!(heard(&mut events, SOON), "a folder named `b`");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_saved_by_replacing_it_is_heard() {
        let dir = scratch("replaced");
        let file = dir.join("sidebar.luau");
        std::fs::write(&file, "return 1").unwrap();
        let mut events = FileEvents::new().unwrap();
        events.watch(vec![file.clone()], vec![dir.clone()]);
        quiet(&mut events);
        let aside = dir.join(".sidebar.luau.tmp");
        std::fs::write(&aside, "return 2").unwrap();
        std::fs::rename(&aside, &file).unwrap();
        assert!(heard(&mut events, SOON));
        quiet(&mut events);
        events.watch(vec![file.clone()], vec![dir.clone()]);
        quiet(&mut events);
        std::fs::write(&file, "return 3").unwrap();
        assert!(heard(&mut events, SOON), "a write to the replaced file went unheard");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_isn_t_watched_under_a_watched_folder_wakes_nothing() {
        let dir = scratch("unrelated");
        let (screens, live) = (dir.join("screens"), dir.join(".live"));
        std::fs::create_dir_all(&screens).unwrap();
        std::fs::create_dir_all(live.join("deep")).unwrap();
        let file = screens.join("home.luau");
        std::fs::write(&file, "return 1").unwrap();
        std::fs::write(screens.join("notes.txt"), "beside").unwrap();
        std::fs::write(live.join("deep").join("app.luau"), "return 1").unwrap();
        let mut events = FileEvents::new().unwrap();
        events.watch(vec![file.clone()], vec![dir.clone(), screens.clone()]);
        quiet(&mut events);
        std::fs::write(screens.join("notes.txt"), "changed").unwrap();
        std::fs::write(live.join("deep").join("app.luau"), "return 2").unwrap();
        std::fs::write(live.join("deep").join("new.luau"), "return 3").unwrap();
        assert!(!heard(&mut events, QUIET), "a write beside, or under an unwatched folder, woke it");
        std::fs::write(&file, "return 2").unwrap();
        assert!(heard(&mut events, SOON));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_not_made_yet_is_heard_once_it_is() {
        let dir = scratch("later");
        let templates = dir.join("data").join("zeron").join("templates");
        let watch = |events: &mut FileEvents| events.watch(vec![templates.join(".active")], vec![templates.clone()]);
        let mut events = FileEvents::new().unwrap();
        watch(&mut events);
        quiet(&mut events);
        std::fs::write(dir.join("engine.log"), "busy").unwrap();
        assert!(!heard(&mut events, QUIET), "a file beside the missing folders woke it");
        for made in [dir.join("data"), dir.join("data").join("zeron"), templates.clone()] {
            std::fs::create_dir(&made).unwrap();
            assert!(heard(&mut events, SOON), "{} made", made.display());
            watch(&mut events);
            quiet(&mut events);
        }
        std::fs::write(templates.join(".active"), "mine").unwrap();
        assert!(heard(&mut events, SOON), "its .active written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_root_removed_and_made_again_is_read_again() {
        let dir = scratch("again");
        let templates = dir.join("templates");
        std::fs::create_dir(&templates).unwrap();
        let file = templates.join(".active");
        std::fs::write(&file, "one").unwrap();
        let mut events = FileEvents::new().unwrap();
        events.watch(vec![file.clone()], vec![templates.clone()]);
        quiet(&mut events);
        std::fs::remove_dir_all(&templates).unwrap();
        std::fs::create_dir(&templates).unwrap();
        assert!(heard(&mut events, SOON), "the removal");
        quiet(&mut events);
        events.watch(vec![file.clone()], vec![templates.clone()]);
        assert!(!events.degraded(), "read again");
        quiet(&mut events);
        std::fs::write(&file, "two").unwrap();
        assert!(heard(&mut events, SOON), "a write in the folder made again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_reached_through_a_junction_is_heard() {
        let dir = scratch("junction");
        let (templates, checkout) = (dir.join("templates"), dir.join("checkout"));
        std::fs::create_dir_all(&templates).unwrap();
        std::fs::create_dir_all(checkout.join("screens")).unwrap();
        let linked = templates.join("mine");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&linked)
            .arg(&checkout)
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink /J: {}", String::from_utf8_lossy(&made.stdout));
        let file = linked.join("screens").join("home.luau");
        std::fs::write(&file, "return 1").unwrap();
        let mut events = FileEvents::new().unwrap();
        events.watch(vec![templates.join(".active"), file.clone()], vec![templates.clone(), linked.clone(), linked.join("screens")]);
        quiet(&mut events);
        std::fs::write(checkout.join("screens").join("home.luau"), "return 2").unwrap();
        assert!(heard(&mut events, SOON), "a write behind the junction");
        quiet(&mut events);
        std::fs::write(checkout.join("screens").join("chat.luau"), "").unwrap();
        assert!(heard(&mut events, SOON), "a new file behind the junction");
        drop(events);
        let _ = std::fs::remove_dir(&linked);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_watch_of_other_folders_replaces_its_readers() {
        let (first, second) = (scratch("first"), scratch("second"));
        let mut events = FileEvents::new().unwrap();
        events.watch(vec![], vec![first.clone()]);
        quiet(&mut events);
        events.watch(vec![], vec![second.clone()]);
        quiet(&mut events);
        std::fs::write(first.join("old.luau"), "").unwrap();
        assert!(!heard(&mut events, QUIET), "the folder no longer watched");
        std::fs::write(second.join("new.luau"), "").unwrap();
        assert!(heard(&mut events, SOON), "the folder watched now");
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    #[test]
    fn a_root_that_can_t_be_read_is_degraded() {
        let missing = ('D'..='Z').rev().map(|d| PathBuf::from(format!("{d}:\\"))).find(|p| !p.exists()).expect("a free drive letter");
        let mut events = FileEvents::new().unwrap();
        events.watch(vec![missing.join("templates").join(".active")], vec![missing.join("templates")]);
        assert!(events.degraded());
        let dir = scratch("readable");
        events.watch(vec![], vec![dir.clone()]);
        assert!(!events.degraded(), "readable again");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
