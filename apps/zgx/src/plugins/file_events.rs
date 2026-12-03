use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, OsString, c_char, c_void},
    os::unix::{ffi::OsStrExt, fs::DirEntryExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

pub struct FileEvents {
    shared: Arc<Shared>,
    stream: Option<Stream>,
    tell: zgx::task::LatestSender<()>,
    changed: zgx::task::LatestReceiver<()>,
}

struct Shared {
    wanted: Mutex<Wanted>,
    tell: zgx::task::LatestSender<()>,
}

#[derive(Default)]
struct Wanted {
    files: HashSet<PathBuf>,
    dirs: HashMap<PathBuf, HashMap<OsString, u64>>,
}

impl FileEvents {
    pub fn new() -> Option<Self> {
        let (tell, changed) = zgx::task::latest::<()>();
        Some(Self { shared: Arc::new(Shared { wanted: Mutex::default(), tell: tell.clone() }), stream: None, tell, changed })
    }

    pub fn watch(&mut self, files: Vec<PathBuf>, dirs: Vec<PathBuf>) {
        let (wanted, roots) = resolve(&files, &dirs);
        *self.shared.wanted.lock().unwrap_or_else(PoisonError::into_inner) = wanted;
        if self.stream.as_ref().map(|s| &s.roots) != Some(&roots) {
            self.stream = (!roots.is_empty()).then(|| Stream::start(roots, &self.shared)).flatten();
        }
    }

    pub fn poke(&self) -> zgx::task::LatestSender<()> {
        self.tell.clone()
    }

    pub async fn changed(&mut self) -> bool {
        self.changed.recv().await.is_some()
    }
}

fn resolve(files: &[PathBuf], dirs: &[PathBuf]) -> (Wanted, Vec<PathBuf>) {
    let mut wanted = Wanted::default();
    let mut folders = Vec::new();
    let mut resolved: HashMap<&Path, PathBuf> = HashMap::new();
    for file in files {
        let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else { continue };
        let dir = resolved.entry(dir).or_insert_with(|| real(if dir.as_os_str().is_empty() { Path::new(".") } else { dir })).clone();
        if std::fs::symlink_metadata(file).is_ok_and(|m| m.file_type().is_symlink())
            && let Ok(target) = std::fs::canonicalize(file)
        {
            if let Some(parent) = target.parent() {
                folders.push(parent.to_path_buf());
            }
            wanted.files.insert(target);
        }
        wanted.files.insert(dir.join(name));
        folders.push(dir);
    }
    for dir in dirs {
        let dir = real(dir);
        wanted.dirs.insert(dir.clone(), entries(&dir));
        folders.push(dir);
    }
    (wanted, roots(folders))
}

fn real(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut rest = Vec::new();
    let mut at = path.as_path();
    loop {
        if let Ok(found) = std::fs::canonicalize(at) {
            return rest.into_iter().rev().fold(found, |p, name| p.join(name));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                at = parent;
            }
            _ => return path,
        }
    }
}

fn roots(mut folders: Vec<PathBuf>) -> Vec<PathBuf> {
    folders.sort();
    folders.dedup();
    let mut kept: Vec<PathBuf> = Vec::new();
    for folder in folders {
        if !kept.last().is_some_and(|k| folder.starts_with(k)) {
            kept.push(folder);
        }
    }
    kept
}

impl Wanted {
    fn concerns(&mut self, path: &Path, flags: u32) -> bool {
        if flags & (MUST_SCAN_SUB_DIRS | USER_DROPPED | KERNEL_DROPPED | ROOT_CHANGED) != 0 {
            return true;
        }
        if self.files.contains(path) {
            return true;
        }
        if self.dirs.contains_key(path) {
            return flags & (ITEM_CREATED | ITEM_REMOVED | ITEM_RENAMED) != 0;
        }
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return false;
        };
        let Some(entries) = self.dirs.get_mut(dir).filter(|_| name != ".DS_Store") else {
            return false;
        };
        let now = std::fs::symlink_metadata(path).ok().map(|m| m.ino());
        if now == entries.get(name).copied() {
            return false;
        }
        match now {
            Some(inode) => entries.insert(name.to_owned(), inode),
            None => entries.remove(name),
        };
        true
    }
}

fn entries(dir: &Path) -> HashMap<OsString, u64> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| (entry.file_name(), entry.ino()))
        .collect()
}

struct Stream {
    roots: Vec<PathBuf>,
    stream: FSEventStreamRef,
    _queue: DispatchQueue,
}

const LATENCY: f64 = 0.01;

impl Stream {
    fn start(roots: Vec<PathBuf>, shared: &Arc<Shared>) -> Option<Self> {
        let paths: Vec<CFTypeRef> = roots
            .iter()
            .filter_map(|root| std::ffi::CString::new(root.as_os_str().as_bytes()).ok())
            .map(|c| unsafe { CFStringCreateWithFileSystemRepresentation(std::ptr::null(), c.as_ptr()) })
            .filter(|s| !s.is_null())
            .collect();
        let array = unsafe { CFArrayCreate(std::ptr::null(), paths.as_ptr(), paths.len() as isize, &kCFTypeArrayCallBacks) };
        for path in &paths {
            unsafe { CFRelease(*path) };
        }
        if array.is_null() {
            return None;
        }
        let context = FSEventStreamContext {
            version: 0,
            info: Arc::as_ptr(shared).cast_mut().cast(),
            retain: Some(retain),
            release: Some(release),
            copy_description: None,
        };
        let stream =
            unsafe { FSEventStreamCreate(std::ptr::null(), callback, &context, array, SINCE_NOW, LATENCY, FILE_EVENTS | NO_DEFER) };
        unsafe { CFRelease(array) };
        if stream.is_null() {
            return None;
        }
        let queue = DispatchQueue(unsafe { dispatch_queue_create(c"zeron-zgx templates".as_ptr(), std::ptr::null()) });
        let started = unsafe {
            FSEventStreamSetDispatchQueue(stream, queue.0);
            FSEventStreamStart(stream) != 0
        };
        let stream = Self { roots, stream, _queue: queue };
        started.then_some(stream)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            FSEventStreamStop(self.stream);
            FSEventStreamInvalidate(self.stream);
            FSEventStreamRelease(self.stream);
        }
    }
}

struct DispatchQueue(*mut c_void);

impl Drop for DispatchQueue {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { dispatch_release(self.0) };
        }
    }
}

extern "C" fn retain(info: *const c_void) -> *const c_void {
    unsafe { Arc::increment_strong_count(info.cast::<Shared>()) };
    info
}

extern "C" fn release(info: *const c_void) {
    unsafe { Arc::decrement_strong_count(info.cast::<Shared>()) };
}

extern "C" fn callback(_stream: FSEventStreamRef, info: *mut c_void, count: usize, paths: *mut c_void, flags: *const u32, _ids: *const u64) {
    let shared = unsafe { &*info.cast::<Shared>() };
    let paths = paths.cast::<*const c_char>();
    let mut wanted = shared.wanted.lock().unwrap_or_else(PoisonError::into_inner);
    let concerned = (0..count).any(|i| {
        let (path, flags) = unsafe { (CStr::from_ptr(*paths.add(i)), *flags.add(i)) };
        wanted.concerns(Path::new(std::ffi::OsStr::from_bytes(path.to_bytes())), flags)
    });
    drop(wanted);
    if concerned {
        shared.tell.send(());
    }
}

type CFTypeRef = *const c_void;
type FSEventStreamRef = *mut c_void;

#[repr(C)]
struct FSEventStreamContext {
    version: isize,
    info: *mut c_void,
    retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<extern "C" fn(*const c_void)>,
    copy_description: Option<extern "C" fn(*const c_void) -> CFTypeRef>,
}

type FSEventStreamCallback = extern "C" fn(FSEventStreamRef, *mut c_void, usize, *mut c_void, *const u32, *const u64);

const SINCE_NOW: u64 = u64::MAX;
const NO_DEFER: u32 = 0x02;
const FILE_EVENTS: u32 = 0x10;
const MUST_SCAN_SUB_DIRS: u32 = 0x01;
const USER_DROPPED: u32 = 0x02;
const KERNEL_DROPPED: u32 = 0x04;
const ROOT_CHANGED: u32 = 0x20;
const ITEM_CREATED: u32 = 0x100;
const ITEM_REMOVED: u32 = 0x200;
const ITEM_RENAMED: u32 = 0x800;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeArrayCallBacks: c_void;
    fn CFStringCreateWithFileSystemRepresentation(allocator: CFTypeRef, path: *const c_char) -> CFTypeRef;
    fn CFArrayCreate(allocator: CFTypeRef, values: *const CFTypeRef, count: isize, callbacks: *const c_void) -> CFTypeRef;
    fn CFRelease(object: CFTypeRef);
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: CFTypeRef,
        callback: FSEventStreamCallback,
        context: *const FSEventStreamContext,
        paths: CFTypeRef,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> FSEventStreamRef;
    fn FSEventStreamSetDispatchQueue(stream: FSEventStreamRef, queue: *mut c_void);
    fn FSEventStreamStart(stream: FSEventStreamRef) -> u8;
    fn FSEventStreamStop(stream: FSEventStreamRef);
    fn FSEventStreamInvalidate(stream: FSEventStreamRef);
    fn FSEventStreamRelease(stream: FSEventStreamRef);
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> *mut c_void;
    fn dispatch_release(object: *mut c_void);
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
        quiet(&mut events);
        assert!(!heard(&mut events, QUIET));
        std::fs::write(&file, "return 2").unwrap();
        assert!(heard(&mut events, SOON));
        quiet(&mut events);
        std::fs::write(screens.join("chat.luau"), "return 3").unwrap();
        assert!(heard(&mut events, SOON));
        quiet(&mut events);
        std::fs::create_dir(screens.join("shell")).unwrap();
        assert!(heard(&mut events, SOON));
        quiet(&mut events);
        std::fs::remove_file(screens.join("chat.luau")).unwrap();
        assert!(heard(&mut events, SOON));
        quiet(&mut events);
        events.poke().send(());
        assert!(heard(&mut events, SOON));
        drop(events);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_saved_by_replacing_it_is_still_heard_when_next_written_in_place() {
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
        drop(events);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_isn_t_watched_under_a_watched_folder_wakes_nothing() {
        let dir = scratch("unrelated");
        let (screens, art) = (dir.join("screens"), dir.join("art"));
        std::fs::create_dir_all(&screens).unwrap();
        std::fs::create_dir_all(art.join("deep")).unwrap();
        let file = screens.join("home.luau");
        std::fs::write(&file, "return 1").unwrap();
        std::fs::write(screens.join("notes.txt"), "beside").unwrap();
        std::fs::write(art.join("deep").join("icon.svg"), "<svg/>").unwrap();
        let mut events = FileEvents::new().unwrap();
        events.watch(vec![file.clone()], vec![screens.clone()]);
        quiet(&mut events);
        std::fs::write(screens.join(".DS_Store"), "finder").unwrap();
        std::fs::write(screens.join("notes.txt"), "changed").unwrap();
        std::fs::write(art.join("deep").join("icon.svg"), "<svg></svg>").unwrap();
        std::fs::write(art.join("deep").join("new.svg"), "<svg/>").unwrap();
        assert!(!heard(&mut events, QUIET));
        std::fs::write(&file, "return 2").unwrap();
        assert!(heard(&mut events, SOON));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_reached_by_a_link_is_heard() {
        let dir = scratch("links");
        let real = dir.join("real");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, dir.join("linked")).unwrap();
        let file = dir.join("linked").join("home.luau");
        std::fs::write(&file, "return 1").unwrap();
        let mut events = FileEvents::new().unwrap();
        events.watch(vec![file.clone()], vec![dir.join("linked")]);
        quiet(&mut events);
        std::fs::write(real.join("home.luau"), "return 2").unwrap();
        assert!(heard(&mut events, SOON));
        quiet(&mut events);
        std::fs::write(real.join("other.luau"), "").unwrap();
        assert!(heard(&mut events, SOON));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watched_files_hold_nothing_open() {
        let dir = scratch("many");
        let open = || std::fs::read_dir("/dev/fd").unwrap().count();
        let mut dirs = vec![dir.clone()];
        let files: Vec<PathBuf> = (0..1000)
            .map(|i| {
                let sub = dir.join(format!("d{}", i % 40));
                if std::fs::create_dir(&sub).is_ok() {
                    dirs.push(sub.clone());
                }
                let file = sub.join(format!("{i}.luau"));
                std::fs::write(&file, "").unwrap();
                file
            })
            .collect();
        let before = open();
        let mut events = FileEvents::new().unwrap();
        events.watch(files.clone(), dirs);
        assert!(open() < before + 100, "{} open for {} files", open().saturating_sub(before), files.len());
        quiet(&mut events);
        std::fs::write(&files[567], "changed").unwrap();
        assert!(heard(&mut events, SOON));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
