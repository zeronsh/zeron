//!   files.metadata { target, paths }
//!                                  what each path is on its device
//!                                  (GetPathsMetadata, any whole path;
//!                                  relative ones go from `target.root`):
//!                                  { { kind = "file"|"dir"|"other", size?,
//!                                  mime? } | false } (false: not there)
//!   files.read_host { target, path }
//!                                  a file anywhere on its device, read-only,
//!                                  by its whole path (ReadHostFile): like
//!                                  files.read, plus `absolute`; errors are
//!                                  the stable codes not_found | too_large |
//!                                  blocked | network_path | not_a_file | offline
//!   files.read_bytes { target, path, data? }
//!                                  a file's bytes on its device (the engine's
//!                                  ReadHostFileChunk, a chunk at a time, at
//!                                  most 10 MiB; one that changes under the
//!                                  read is read again once): { name, mime,
//!                                  size, image, src? (a picture, kept here
//!                                  like files.image's), base64? (with `data`,
//!                                  any file whole) }. Without `data` it stops
//!                                  at the first chunk of a file that isn't a
//!                                  picture. A relative `path` goes from
//!                                  `target.root`. Errors are read_host's codes
//!                                  and `unsupported` (a device from before
//!                                  it), `changed`, `garbled`, `no_root`
//!   files.read_cached { src }      the bytes of a picture kept here by
//!                                  `files.read_bytes` (`src` as it gave it,
//!                                  only a file of the picture cache): { base64 };
//!                                  an error when it's gone
//!                                  opened in its app: on this Mac only. With
//!                                  `absolute = true` the path is a whole one
//!                                  on this Mac, even outside the root — only
//!                                  ever from someone's click, never render.
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    path::{Component, Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use serde_json::{Map, Value as Json, json};
use zeron_proto::links::resolve::{HostMeta, NameHit, Searched};
use zgx_desktop::WindowContext;
use zgx_script::{ScriptHost, Shared, Value};

use crate::engine::{self, rpc};

const KEPT: usize = 256;
const MAX_PAGES: usize = 64;
const WATCH_WAIT: Duration = Duration::from_secs(20);

struct Slot {
    target: Value,
    generation: u64,
    watch: Option<rpc::Watch>,
    git_watch: Option<rpc::Watch>,
    release: u64,
    users: u32,
}

impl Slot {
    fn join(&mut self, target: Value) -> bool {
        self.users = if self.release != 0 { 1 } else { self.users + 1 };
        self.release = 0;
        self.target = target;
        self.watch.is_some()
    }

    fn leave(&mut self) -> bool {
        self.users = self.users.saturating_sub(1);
        self.users == 0 && self.release == 0
    }
}

const GRACE: Duration = Duration::from_secs(5);

struct Files {
    events: RefCell<Vec<Shared>>,
    git: RefCell<Vec<Shared>>,
    statuses: RefCell<HashMap<String, Value>>,
    frames: RefCell<HashMap<String, VecDeque<Value>>>,
    next: RefCell<HashMap<String, u64>>,
    watches: RefCell<HashMap<String, Slot>>,
    content_searches: Cell<u64>,
    device: RefCell<Option<String>>,
    started: Cell<bool>,
}

thread_local! {
    static FILES: Rc<Files> = Rc::new(Files::new());
}

pub fn install(cx: &mut WindowContext, host: &ScriptHost) {
    engine::install(cx);
    let files = FILES.with(Rc::clone);
    files.events.borrow_mut().push(host.shared("files.events", files.events_value()));
    files.git.borrow_mut().push(host.shared("files.git", files.git_value()));
    let f = files.clone();
    host.function("files.frames", move |arg| f.frames_since(&arg));
    if !files.started.get() {
        files.started.set(true);
        let f = files.clone();
        engine::get().on_connect(move |_| {
            f.device.borrow_mut().take();
            let keys: Vec<String> = f.watches.borrow().keys().cloned().collect();
            for key in keys {
                f.clone().restart(key, true);
            }
        });
    }

    let f = files.clone();
    host.async_action("files.list", move |arg| {
        let f = f.clone();
        async move { f.list(arg).await }
    });
    let f = files.clone();
    host.async_action("files.read", move |arg| {
        let f = f.clone();
        async move { f.read(arg).await }
    });
    let f = files.clone();
    host.async_action("files.chat_image", move |arg| {
        let f = f.clone();
        async move { f.chat_image(arg).await }
    });
    let f = files.clone();
    host.async_action("files.attachment", move |arg| {
        let f = f.clone();
        async move { f.attachment(arg).await }
    });
    let f = files.clone();
    host.async_action("files.image", move |arg| {
        let f = f.clone();
        async move { f.image(arg).await }
    });
    let f = files.clone();
    host.async_action("files.artwork", move |arg| {
        let f = f.clone();
        async move { f.artwork(arg).await }
    });
    let f = files.clone();
    host.async_action("files.write", move |arg| {
        let f = f.clone();
        { let allowed = crate::plugins::preview::refuse("files.write"); async move { allowed?; f.write(arg).await } }
    });
    let f = files.clone();
    host.async_action("files.move", move |arg| {
        let f = f.clone();
        { let allowed = crate::plugins::preview::refuse("files.move"); async move { allowed?; f.move_entry(arg).await } }
    });
    let f = files.clone();
    host.async_action("files.delete", move |arg| {
        let f = f.clone();
        { let allowed = crate::plugins::preview::refuse("files.delete"); async move { allowed?; f.delete(arg).await } }
    });
    let f = files.clone();
    host.async_action("files.metadata", move |arg| {
        let f = f.clone();
        async move { f.metadata(arg).await }
    });
    let f = files.clone();
    host.async_action("files.read_host", move |arg| {
        let f = f.clone();
        async move { f.read_host(arg).await }
    });
    let f = files.clone();
    host.async_action("files.read_bytes", move |arg| {
        let f = f.clone();
        async move { f.read_bytes(arg).await }
    });
    let f = files.clone();
    host.async_action("files.read_cached", move |arg| {
        let f = f.clone();
        async move { f.read_cached(arg).await }
    });
    let f = files.clone();
    host.async_action("files.search", move |arg| {
        let f = f.clone();
        async move { f.search(arg).await }
    });
    let f = files.clone();
    host.async_action("files.search_content", move |arg| {
        let f = f.clone();
        async move { f.search_content(arg).await }
    });
    let f = files.clone();
    host.async_action("files.create", move |arg| {
        let f = f.clone();
        { let allowed = crate::plugins::preview::refuse("files.create"); async move { allowed?; f.create(arg).await } }
    });
    let f = files.clone();
    host.async_action("files.reveal", move |arg| {
        let f = f.clone();
        async move { f.show(arg, true).await }
    });
    let f = files.clone();
    host.async_action("files.open_external", move |arg| {
        let f = f.clone();
        { let allowed = crate::plugins::preview::refuse("files.open_external"); async move { allowed?; f.show(arg, false).await } }
    });
    let f = files.clone();
    host.async_action("files.watch", move |arg| {
        let f = f.clone();
        async move {
            let key = text(arg.field("key"));
            let target = arg.field("target").cloned().ok_or("no target")?;
            if key.is_empty() {
                return Err("no key".into());
            }
            {
                let mut watches = f.watches.borrow_mut();
                if let Some(slot) = watches.get_mut(&key) {
                    let kept = slot.join(target);
                    return Ok(Value::record([("kept", Value::Bool(kept))]));
                }
                watches.insert(key.clone(), Slot { target, generation: 0, watch: None, git_watch: None, release: 0, users: 1 });
            }
            f.clone().restart(key, false);
            Ok(Value::record([("kept", Value::Bool(false))]))
        }
    });
    let f = files;
    host.action("files.unwatch", move |key| {
        let key = text(Some(&key));
        let token = {
            let mut watches = f.watches.borrow_mut();
            let Some(slot) = watches.get_mut(&key) else {
                return;
            };
            if !slot.leave() {
                return;
            }
            slot.release = operation_token();
            slot.release
        };
        let f = f.clone();
        engine::get().spawn(async move {
            zgx::timer::sleep(GRACE).await;
            let mut watches = f.watches.borrow_mut();
            if watches.get(&key).is_some_and(|slot| slot.release == token) {
                watches.remove(&key);
                drop(watches);
                f.set_git(&key, None);
                f.frames.borrow_mut().remove(&key);
            }
        });
    });
}

fn operation_token() -> u64 {
    thread_local! {
        static NEXT: Cell<u64> = const { Cell::new(0) };
    }
    NEXT.with(|next| {
        next.set(next.get() + 1);
        next.get()
    })
}

pub(crate) async fn route_to(device: Option<String>) -> Option<String> {
    let device = device.filter(|d| !d.is_empty())?;
    let files = FILES.with(Rc::clone);
    match files.local_device().await {
        Some(local) if local == device => None,
        _ => Some(device),
    }
}

fn text(value: Option<&Value>) -> String {
    match value {
        Some(value) => crate::auth::text(value),
        None => String::new(),
    }
}

fn host_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || path.starts_with("\\\\")
        || (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/'))
}

fn opt_text(value: Option<&Value>) -> Option<String> {
    let t = text(value);
    (!t.is_empty()).then_some(t)
}

const ARTWORK_PATHS: &[&str] = &[
    "public/apple-touch-icon.png",
    "apple-touch-icon.png",
    "public/favicon.png",
    "public/icon.png",
    "public/logo.png",
    "favicon.png",
    "app/icon.png",
    "src/app/icon.png",
    "src-tauri/icons/icon.png",
    "assets/icon.png",
    "src/assets/icon.png",
];
const ARTWORK_MAX: u64 = 2 * 1024 * 1024;

fn local_artwork(root: &Path) -> Option<PathBuf> {
    let canonical = root.canonicalize().ok()?;
    let top = canonical.ancestors().find(|p| p.join(".git").exists()).unwrap_or(&canonical);
    ARTWORK_PATHS.iter().map(|p| top.join(p)).find(|p| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() <= ARTWORK_MAX)
    })
}

const IMAGE_MAX: usize = 8 * 1024 * 1024;
const IMAGE_CHUNK: usize = 384 * 1024;
const PICTURE_MAX: usize = 24 * 1024 * 1024;

fn image_dir() -> Result<std::path::PathBuf, String> {
    engine::data_dir()
        .map(|d| d.join("picture-cache"))
        .ok_or_else(|| "The image couldn't be kept here.".to_string())
}

#[derive(Default)]
struct PictureRead {
    bytes: Vec<u8>,
    mime: String,
    offset: u64,
}

impl PictureRead {
    fn take(&mut self, chunk: &Json) -> Result<bool, String> {
        use base64::Engine as _;
        let mime = chunk["mimeType"].as_str().unwrap_or("");
        if !matches!(mime, "image/png" | "image/jpeg" | "image/webp" | "image/gif")
            || (!self.mime.is_empty() && self.mime != mime)
        {
            return Err("That isn't a picture this can show.".into());
        }
        mime.clone_into(&mut self.mime);
        let data = base64::engine::general_purpose::STANDARD
            .decode(chunk["data"].as_str().unwrap_or(""))
            .map_err(|_| "The image came back garbled.".to_string())?;
        self.bytes.extend_from_slice(&data);
        if self.bytes.len() > PICTURE_MAX {
            return Err("The image is too large to show.".into());
        }
        if chunk["done"].as_bool().unwrap_or(false) {
            return Ok(true);
        }
        let next = chunk["nextOffset"].as_u64().unwrap_or(0);
        if data.is_empty() || next <= self.offset {
            return Err("The image changed while it was read.".into());
        }
        self.offset = next;
        Ok(false)
    }
}

/// A name for `bytes` of a picture kept here: a hash of them and their length.
fn bytes_hash(bytes: &[u8]) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("r{:016x}{:x}", hasher.finish(), bytes.len())
}

/// The kinds of picture `ui.image` draws (what the engine says a file is
/// from its first bytes).
fn is_image_mime(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/webp" | "image/gif")
}

/// A file on its device as `ReadHostFileChunk` brought it.
#[derive(Debug, Default, PartialEq)]
struct HostBytes {
    /// The file's bytes; only its first chunk's when it was asked to stop at
    /// one that isn't a picture (`size` still says how big the file is).
    bytes: Vec<u8>,
    mime: String,
    name: String,
    size: u64,
}

/// Why one pass over a file's chunks stopped.
enum Pass {
    /// The file changed while it was read (a chunk of another revision or size).
    Changed,
    Failed(String),
}

/// (A code, as `host_file_error`'s: the screens say it in words.)
const CHANGED: &str = "changed";

/// An engine failure of `ReadHostFileChunk` as the stable code a script
/// toasts by: as `host_file_error`'s, and `unsupported` for a device from
/// before the call (it keeps what it did, which is to say it's not text).
fn host_bytes_error(error: &str) -> String {
    if error.to_ascii_lowercase().contains("unknown method") {
        return "unsupported".into();
    }
    host_file_error(error)
}

/// A file's bytes from `device` (this one when none) a chunk at a time,
/// every chunk of one revision and size, the whole at most
/// `HOST_FILE_BYTES_MAX`: a file that changes under the read is read again
/// once, then fails. With `images_only` it stops at the first chunk of a file
/// that isn't a picture, having asked no more of the device than that.
async fn read_host_bytes(
    call: &dyn Fn(&str, Json) -> EngineCall,
    device: Option<&str>,
    path: &str,
    images_only: bool,
) -> Result<HostBytes, String> {
    for attempt in 0..2 {
        match read_host_bytes_once(call, device, path, images_only).await {
            Ok(file) => return Ok(file),
            Err(Pass::Failed(error)) => return Err(error),
            Err(Pass::Changed) if attempt == 1 => return Err(CHANGED.into()),
            Err(Pass::Changed) => {}
        }
    }
    Err(CHANGED.into())
}

async fn read_host_bytes_once(
    call: &dyn Fn(&str, Json) -> EngineCall,
    device: Option<&str>,
    path: &str,
    images_only: bool,
) -> Result<HostBytes, Pass> {
    use base64::Engine as _;
    let mut file = HostBytes::default();
    let mut revision: Option<String> = None;
    loop {
        let mut params = json!({ "path": path, "offset": file.bytes.len() });
        if let Some(device) = device {
            params["targetDeviceId"] = json!(device);
        }
        let chunk = call("ReadHostFileChunk", params).await.map_err(|e| Pass::Failed(host_bytes_error(&e)))?;
        let this_revision = chunk["revision"].as_str().unwrap_or("");
        let size = chunk["size"].as_u64().unwrap_or(0);
        let mime = chunk["mimeType"].as_str().unwrap_or("");
        if size > zeron_proto::HOST_FILE_BYTES_MAX as u64 {
            return Err(Pass::Failed("too_large".into()));
        }
        if let Some(first) = &revision
            && (first != this_revision || size != file.size || mime != file.mime)
        {
            return Err(Pass::Changed);
        }
        let data = base64::engine::general_purpose::STANDARD
            .decode(chunk["data"].as_str().unwrap_or(""))
            .ok()
            .filter(|d| d.len() <= zeron_proto::HOST_FILE_CHUNK_BYTES)
            .ok_or_else(|| Pass::Failed("garbled".into()))?;
        file.bytes.extend_from_slice(&data);
        if file.bytes.len() as u64 > size {
            return Err(Pass::Changed);
        }
        revision = Some(this_revision.to_owned());
        file.size = size;
        mime.clone_into(&mut file.mime);
        chunk["name"].as_str().unwrap_or("").clone_into(&mut file.name);
        if images_only && !is_image_mime(mime) {
            return Ok(file);
        }
        if chunk["done"].as_bool().unwrap_or(false) {
            return if file.bytes.len() as u64 == size { Ok(file) } else { Err(Pass::Changed) };
        }
        // (A chunk that brings nothing, or doesn't pick up where this one
        // ends, would never end.)
        if data.is_empty() || chunk["nextOffset"].as_u64() != Some(file.bytes.len() as u64) {
            return Err(Pass::Changed);
        }
    }
}

/// What `src` holds, a file directly in the picture cache `dir` (a path that
/// leads anywhere else, through `..` or a link, is gone as far as a script
/// can tell); `gone` when it can't be read.
fn cached_bytes(dir: &Path, src: &str) -> Result<Vec<u8>, String> {
    let gone = || "gone".to_string();
    let dir = dir.canonicalize().map_err(|_| gone())?;
    let file = PathBuf::from(src).canonicalize().map_err(|_| gone())?;
    if file.parent() != Some(dir.as_path()) || std::fs::metadata(&file).map_or(true, |m| !m.is_file()) {
        return Err(gone());
    }
    let bytes = std::fs::read(&file).map_err(|_| gone())?;
    if bytes.len() > zeron_proto::HOST_FILE_BYTES_MAX {
        return Err(gone());
    }
    Ok(bytes)
}

fn keep_image(hash: &str, mime: &str, bytes: &[u8]) -> Result<std::path::PathBuf, String> {
    thread_local! {
        static PRUNED: Cell<bool> = const { Cell::new(false) };
    }
    let dir = image_dir()?;
    if !PRUNED.with(|p| p.replace(true))
        && let Ok(entries) = std::fs::read_dir(&dir)
    {
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        for entry in entries.flatten() {
            let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if old.is_some_and(|age| age > day) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let name: String = hash.chars().filter(char::is_ascii_alphanumeric).take(64).collect();
    if name.is_empty() {
        return Err("The image came back without its hash.".into());
    }
    let ext = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        _ => "img",
    };
    let file = dir.join(format!("{name}.{ext}"));
    if std::fs::metadata(&file).is_ok_and(|m| m.len() == bytes.len() as u64) {
        return Ok(file);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("The image couldn't be kept: {e}"))?;
    let part = dir.join(format!("{name}.{}.part", std::process::id()));
    std::fs::write(&part, bytes)
        .and_then(|_| std::fs::rename(&part, &file))
        .map_err(|e| format!("The image couldn't be kept: {e}"))?;
    Ok(file)
}

fn content_matches(found: &Json) -> Value {
    let matches = found["matches"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let ranges = m["ranges"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| {
                    let (a, b) = (r.get(0)?.as_u64()?, r.get(1)?.as_u64()?);
                    Some(Value::record([("from", Value::Num(a as f64)), ("to", Value::Num(b as f64))]))
                })
                .collect();
            Value::record([
                ("path", json_text(m, "path")),
                ("line", num(m["line"].as_u64())),
                ("column", num(m["column"].as_u64().map(|c| c + 1))),
                ("text", json_text(m, "preview")),
                ("ranges", list(ranges)),
            ])
        })
        .collect();
    Value::record([
        ("matches", list(matches)),
        ("truncated", Value::Bool(found["truncated"].as_bool().unwrap_or(false))),
        ("indexing", Value::Bool(found["indexing"].as_bool().unwrap_or(false))),
    ])
}

fn num(n: Option<u64>) -> Value {
    n.map_or(Value::Nil, |n| Value::Num(n as f64))
}

fn json_text(value: &Json, key: &str) -> Value {
    value[key].as_str().map_or(Value::Nil, Value::from)
}

fn list(items: Vec<Value>) -> Value {
    Value::List(items.into())
}

fn said(error: String) -> String {
    if engine::outcome(&error) == "offline" {
        "offline".into()
    } else if error.to_ascii_lowercase().contains("unknown method") {
        "Update Zeron to use this here.".into()
    } else {
        error
    }
}

impl Files {
    fn new() -> Self {
        Self {
            events: RefCell::default(),
            git: RefCell::default(),
            statuses: RefCell::default(),
            frames: RefCell::default(),
            next: RefCell::default(),
            watches: RefCell::default(),
            content_searches: Cell::new(0),
            device: RefCell::default(),
            started: Cell::new(false),
        }
    }

    fn git_value(&self) -> Value {
        let statuses = self.statuses.borrow();
        Value::record(statuses.iter().map(|(k, v)| (k.as_str(), v.clone())))
    }

    fn set_git(&self, key: &str, files: Option<Value>) {
        {
            let mut statuses = self.statuses.borrow_mut();
            match files {
                Some(files) => {
                    statuses.insert(key.to_owned(), files);
                }
                None => {
                    if statuses.remove(key).is_none() {
                        return;
                    }
                }
            }
        }
        let value = self.git_value();
        for shared in self.git.borrow().iter() {
            shared.set(value.clone());
        }
    }

    fn events_value(&self) -> Value {
        Value::record(self.next.borrow().iter().map(|(key, n)| (key.as_str(), Value::Num(*n as f64))))
    }

    fn frames_since(&self, arg: &Value) -> Value {
        let key = text(arg.field("key"));
        let since = match arg.field("since") {
            Some(Value::Num(n)) => *n,
            _ => 0.,
        };
        let frames = self.frames.borrow();
        let out: Vec<Value> = frames
            .get(&key)
            .into_iter()
            .flatten()
            .filter(|f| matches!(f.field("n"), Some(Value::Num(n)) if *n > since))
            .cloned()
            .collect();
        list(out)
    }

    fn push_frame(&self, key: &str, sequence: Option<u64>, resync: bool, changes: Vec<Value>) {
        let n = {
            let mut next = self.next.borrow_mut();
            let at = next.entry(key.to_string()).or_insert(1);
            let n = *at;
            *at += 1;
            n
        };
        let frame = Value::record([
            ("n", Value::Num(n as f64)),
            ("key", Value::from(key)),
            ("sequence", num(sequence)),
            ("resync", Value::Bool(resync)),
            ("changes", list(changes)),
        ]);
        {
            let mut all = self.frames.borrow_mut();
            let frames = all.entry(key.to_string()).or_default();
            frames.push_back(frame);
            while frames.len() > KEPT {
                frames.pop_front();
            }
        }
        let value = self.events_value();
        for shared in self.events.borrow().iter() {
            shared.set(value.clone());
        }
    }

    async fn local_device(&self) -> Option<String> {
        if let Some(id) = self.device.borrow().clone() {
            return Some(id);
        }
        let info = engine::get().call("EngineInfo", json!({})).await.ok()?;
        let id = info["deviceId"].as_str()?.to_string();
        *self.device.borrow_mut() = Some(id.clone());
        Some(id)
    }

    async fn is_local(&self, target: &Value) -> bool {
        match opt_text(target.field("device")) {
            None => true,
            Some(device) => self.local_device().await.is_some_and(|local| local == device),
        }
    }

    async fn params(&self, target: Option<&Value>) -> Result<Map<String, Json>, String> {
        let target = target.ok_or("no target")?;
        let mut out = Map::new();
        if let Some(chat) = opt_text(target.field("chat")) {
            out.insert("chatId".into(), Json::String(chat));
        } else if let Some(space) = opt_text(target.field("space")) {
            out.insert("spaceId".into(), Json::String(space));
        } else {
            return Err("no session or project".into());
        }
        if let Some(device) = opt_text(target.field("device"))
            && self.local_device().await.is_none_or(|local| local != device)
        {
            out.insert("targetDeviceId".into(), Json::String(device));
        }
        Ok(out)
    }

    async fn call(&self, method: &str, params: Map<String, Json>) -> Result<Json, String> {
        engine::get().call(method, Json::Object(params)).await.map_err(said)
    }

    async fn list(&self, arg: Value) -> Result<Value, String> {
        let mut params = self.params(arg.field("target")).await?;
        params.insert("directory".into(), Json::String(text(arg.field("dir"))));
        params.insert("includeIgnored".into(), Json::Bool(true));
        let mut entries = Vec::new();
        let mut first: Option<Json> = None;
        let mut truncated = false;
        for page_number in 0.. {
            let page = self.call("ListWorkspaceDirectory", params.clone()).await?;
            for entry in page["entries"].as_array().into_iter().flatten() {
                entries.push(entry_value(entry));
            }
            truncated = page["truncated"].as_bool().unwrap_or(false);
            let cursor = page["nextCursor"].as_str().map(str::to_owned);
            if first.is_none() {
                first = Some(page);
            }
            match cursor {
                Some(cursor) if page_number + 1 < MAX_PAGES => {
                    params.insert("cursor".into(), Json::String(cursor));
                }
                Some(_) => {
                    truncated = true;
                    break;
                }
                None => break,
            }
        }
        let first = first.unwrap_or(Json::Null);
        let caps = &first["mutationCapabilities"];
        let here = match arg.field("target") {
            Some(target) => self.is_local(target).await,
            None => false,
        };
        Ok(Value::record([
            ("here", Value::Bool(here)),
            ("checkout", json_text(&first, "checkoutId")),
            ("can_move", Value::Bool(caps["moveEntry"].as_bool().unwrap_or(false))),
            ("can_delete", Value::Bool(caps["deleteEntry"].as_bool().unwrap_or(false))),
            ("truncated", Value::Bool(truncated)),
            ("entries", list(entries)),
        ]))
    }

    async fn read(&self, arg: Value) -> Result<Value, String> {
        let mut params = self.params(arg.field("target")).await?;
        params.insert("path".into(), Json::String(text(arg.field("path"))));
        let file = self.call("ReadWorkspaceFile", params).await?;
        let here = match arg.field("target") {
            Some(target) => self.is_local(target).await,
            None => false,
        };
        Ok(file_value(&file, here, None))
    }

    /// What each path is on the target's device (`files.metadata`):
    /// one entry per path asked, `false` where there's nothing.
    async fn metadata(&self, arg: Value) -> Result<Value, String> {
        let target = arg.field("target").ok_or("no target")?;
        let paths: Vec<String> = match arg.field("paths") {
            Some(Value::List(items)) => items.iter().map(|v| crate::auth::text(v)).collect(),
            _ => return Err("no paths".into()),
        };
        Ok(metadata_value(&paths_metadata(target, &paths).await?))
    }

    /// A file anywhere on the target's device (`files.read_host`),
    /// read-only, by its whole path: like `read`, plus `absolute`. Its
    /// failures are the stable codes a script toasts by (`not_found`,
    /// `too_large`, `blocked`, `network_path`, `offline`).
    async fn read_host(&self, arg: Value) -> Result<Value, String> {
        let target = arg.field("target").ok_or("no target")?;
        let path = text(arg.field("path"));
        if !host_absolute(&path) && !path.starts_with("~/") {
            return Err("That isn't a whole path on its device.".into());
        }
        // Not the workspace's: the whole path stands alone, only the device
        // (`targetDeviceId`) says where it is.
        let mut params = Map::new();
        if let Some(device) = route_to(opt_text(target.field("device"))).await {
            params.insert("targetDeviceId".into(), Json::String(device));
        }
        params.insert("path".into(), Json::String(path.clone()));
        let file = engine::get()
            .call("ReadHostFile", Json::Object(params))
            .await
            .map_err(|e| host_file_error(&e))?;
        let here = self.is_local(target).await;
        Ok(file_value(&file, here, Some(&path)))
    }

    /// A file's bytes on its device (`files.read_bytes`, `ReadHostFileChunk`),
    /// by its whole path (or, with `target.root`, one of the folder's): an
    /// image is kept as a file here (`src`, which `ui.image` shows); with
    /// `data = true` any file comes whole as `base64`. Failures are the stable
    /// codes of `read_host`, plus `not_a_file`, `unsupported` (a device from
    /// before the call), `changed` (it kept changing while it was read),
    /// `garbled` and `no_root` (a relative path with no folder to go from).
    async fn read_bytes(&self, arg: Value) -> Result<Value, String> {
        use base64::Engine as _;
        let target = arg.field("target").ok_or("no target")?;
        let root = opt_text(target.field("root"));
        let path = absolutize(root.as_deref(), &text(arg.field("path")))
            .ok_or_else(|| "no_root".to_string())?;
        let device = route_to(opt_text(target.field("device"))).await;
        let data = matches!(arg.field("data"), Some(Value::Bool(true)));
        let engine = engine::get();
        let call = move |method: &str, params: Json| {
            let engine = engine.clone();
            let method = method.to_owned();
            Box::pin(async move { engine.call(&method, params).await }) as EngineCall
        };
        let file = read_host_bytes(&call, device.as_deref(), &path, !data).await?;
        let mut fields = vec![
            ("name", Value::from(file.name.as_str())),
            ("mime", Value::from(file.mime.as_str())),
            ("size", num(Some(file.size))),
            ("image", Value::Bool(is_image_mime(&file.mime))),
        ];
        if data {
            let encoded = base64::engine::general_purpose::STANDARD.encode(&file.bytes);
            fields.push(("base64", Value::from(encoded.as_str())));
        } else if is_image_mime(&file.mime) {
            let kept = keep_image(&bytes_hash(&file.bytes), &file.mime, &file.bytes)?;
            fields.push(("src", Value::from(kept.to_string_lossy().as_ref())));
        }
        Ok(Value::record(fields))
    }

    /// A picture kept here (`src` of `read_bytes`), whole in base64: what a
    /// download saves without asking its device again. Only a file directly
    /// in the picture cache is read, whatever `src` says.
    async fn read_cached(&self, arg: Value) -> Result<Value, String> {
        use base64::Engine as _;
        let bytes = cached_bytes(&image_dir()?, &text(arg.field("src")))?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        Ok(Value::record([("base64", Value::from(encoded.as_str()))]))
    }

    async fn image(&self, arg: Value) -> Result<Value, String> {
        use base64::Engine as _;
        let mut params = self.params(arg.field("target")).await?;
        let path = text(arg.field("path"));
        let checkout = text(arg.field("checkout"));
        if checkout.is_empty() && !host_absolute(&path) {
            return Err("The project's checkout isn't known.".into());
        }
        params.insert("path".into(), Json::String(path));
        params.insert("expectedCheckoutId".into(), Json::String(checkout.clone()));
        params.insert("offset".into(), json!(0));
        params.insert("expectedContentHash".into(), Json::Null);
        let mut bytes = Vec::new();
        let (mut mime, mut size, mut hash) = (None::<String>, None::<u64>, None::<String>);
        for _ in 0..=IMAGE_MAX / IMAGE_CHUNK {
            let chunk = self.call("ReadWorkspaceImage", params.clone()).await?;
            let this_hash = chunk["contentHash"].as_str().unwrap_or("").to_owned();
            let this_mime = chunk["mimeType"].as_str().unwrap_or("").to_owned();
            let this_size = chunk["size"].as_u64().unwrap_or(0);
            let data = base64::engine::general_purpose::STANDARD
                .decode(chunk["data"].as_str().unwrap_or(""))
                .map_err(|_| "The image came back garbled.".to_string())?;
            if chunk["checkoutId"].as_str().unwrap_or("") != checkout
                || this_hash.is_empty()
                || this_size > IMAGE_MAX as u64
                || data.len() > IMAGE_CHUNK
                || hash.as_ref().is_some_and(|h| *h != this_hash)
                || mime.as_ref().is_some_and(|m| *m != this_mime)
                || size.is_some_and(|s| s != this_size)
            {
                return Err("The image changed while it was read.".into());
            }
            bytes.extend_from_slice(&data);
            if bytes.len() as u64 > this_size {
                return Err("The image changed while it was read.".into());
            }
            (mime, size, hash) = (Some(this_mime), Some(this_size), Some(this_hash));
            if chunk["done"].as_bool().unwrap_or(false) {
                if bytes.len() as u64 != this_size {
                    return Err("The image changed while it was read.".into());
                }
                let file = keep_image(hash.as_deref().unwrap_or(""), mime.as_deref().unwrap_or(""), &bytes)?;
                return Ok(Value::record([
                    ("src", Value::from(file.to_string_lossy().as_ref())),
                    ("size", num(size)),
                ]));
            }
            params.insert("offset".into(), json!(chunk["nextOffset"].as_u64().unwrap_or(0)));
            params.insert("expectedContentHash".into(), Json::String(hash.clone().unwrap_or_default()));
        }
        Err("The image is too large to show.".into())
    }

    async fn artwork(&self, arg: Value) -> Result<Value, String> {
        let target = arg.field("target").ok_or("no target")?;
        let found = |path: PathBuf| Value::record([("src", Value::from(path.to_string_lossy().as_ref()))]);
        if self.is_local(target).await {
            let root = PathBuf::from(text(target.field("root")));
            if !root.is_absolute() {
                return Ok(Value::Nil);
            }
            return Ok(local_artwork(&root).map_or(Value::Nil, found));
        }
        let params = self.params(Some(target)).await?;
        for path in ARTWORK_PATHS {
            let mut read = params.clone();
            read.insert("path".into(), Json::String((*path).into()));
            let file = match self.call("ReadWorkspaceFile", read).await {
                Ok(file) => file,
                Err(_) => continue,
            };
            if file["size"].as_u64().is_some_and(|n| n > ARTWORK_MAX) {
                continue;
            }
            let checkout = json_text(&file, "checkoutId");
            let arg = Value::record([
                ("target", target.clone()),
                ("path", Value::from(*path)),
                ("checkout", checkout),
            ]);
            if let Ok(image) = self.image(arg).await
                && let Some(src) = image.field("src")
            {
                return Ok(Value::record([("src", src.clone())]));
            }
        }
        Ok(Value::Nil)
    }

    async fn chat_image(&self, arg: Value) -> Result<Value, String> {
        self.picture(arg, "ReadChatImageChunk").await
    }

    async fn attachment(&self, arg: Value) -> Result<Value, String> {
        self.picture(arg, "ReadAttachmentChunk").await
    }

    async fn picture(&self, arg: Value, method: &str) -> Result<Value, String> {
        let mut params = self.params(arg.field("target")).await?;
        if !params.contains_key("chatId") {
            return Err("no chat".into());
        }
        if method == "ReadAttachmentChunk" {
            params.remove("chatId");
        }
        let path = text(arg.field("path"));
        if !host_absolute(&path) {
            return Err("That picture isn't a path on the chat's device.".into());
        }
        params.insert("path".into(), Json::String(path));
        let mut read = PictureRead::default();
        loop {
            params.insert("offset".into(), json!(read.offset));
            let chunk = self.call(method, params.clone()).await?;
            if read.take(&chunk)? {
                break;
            }
        }
        let file = keep_image(&bytes_hash(&read.bytes), &read.mime, &read.bytes)?;
        Ok(Value::record([
            ("src", Value::from(file.to_string_lossy().as_ref())),
            ("size", num(Some(read.bytes.len() as u64))),
        ]))
    }

    async fn search_content(&self, arg: Value) -> Result<Value, String> {
        let mine = self.content_searches.get() + 1;
        self.content_searches.set(mine);
        let mut params = self.params(arg.field("target")).await?;
        let cap = |key: &str, fallback: u64, most: u64| {
            arg.field(key).and_then(Value::as_f64).map_or(fallback, |n| (n.max(1.) as u64).min(most))
        };
        params.insert("query".into(), Json::String(text(arg.field("query"))));
        params.insert("limit".into(), json!(cap("limit", 100, 500)));
        params.insert("perFileLimit".into(), json!(cap("per_file", 3, 50)));
        let found = self.call("SearchWorkspaceContent", params).await?;
        if self.content_searches.get() != mine {
            return Err("superseded".into());
        }
        Ok(content_matches(&found))
    }

    async fn search(&self, arg: Value) -> Result<Value, String> {
        let mut params = self.params(arg.field("target")).await?;
        params.insert("query".into(), Json::String(text(arg.field("query"))));
        params.insert("includeIgnored".into(), Json::Bool(false));
        params.insert("limit".into(), json!(200));
        let found = self.call("SearchWorkspaceFiles", params).await?;
        let items = found
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| {
                Value::record([
                    ("path", json_text(m, "path")),
                    ("dir", Value::Bool(m["kind"].as_str() == Some("directory"))),
                ])
            })
            .collect();
        Ok(list(items))
    }

    async fn write(&self, arg: Value) -> Result<Value, String> {
        let mut params = self.params(arg.field("target")).await?;
        let encoding = match text(arg.field("encoding")).as_str() {
            "utf8Bom" => "utf8Bom",
            _ => "utf8",
        };
        let line_ending = match text(arg.field("line_ending")).as_str() {
            "crlf" => "crlf",
            _ => "lf",
        };
        params.insert("path".into(), Json::String(text(arg.field("path"))));
        params.insert("text".into(), Json::String(text(arg.field("text"))));
        params.insert("expectedContentHash".into(), Json::String(text(arg.field("hash"))));
        params.insert("expectedCheckoutId".into(), Json::String(text(arg.field("checkout"))));
        params.insert("encoding".into(), Json::String(encoding.into()));
        params.insert("lineEnding".into(), Json::String(line_ending.into()));
        let outcome = self.call("WriteWorkspaceFile", params).await?;
        Ok(match outcome["status"].as_str() {
            Some("written") => {
                let file = &outcome["file"];
                Value::record([
                    ("status", Value::from("written")),
                    ("hash", json_text(file, "contentHash")),
                    ("size", num(file["size"].as_u64())),
                ])
            }
            _ => Value::record([
                ("status", Value::from("conflict")),
                ("reason", json_text(&outcome, "reason")),
                ("hash", json_text(&outcome, "currentContentHash")),
            ]),
        })
    }

    fn mutation(outcome: &Json) -> Value {
        match outcome["status"].as_str() {
            Some("applied") => Value::record([("status", Value::from("applied"))]),
            _ => Value::record([
                ("status", Value::from("rejected")),
                ("reason", json_text(outcome, "reason")),
                ("message", json_text(outcome, "message")),
            ]),
        }
    }

    async fn move_entry(&self, arg: Value) -> Result<Value, String> {
        let mut params = self.params(arg.field("target")).await?;
        params.insert("operationId".into(), Json::String(operation_id()));
        params.insert("expectedCheckoutId".into(), Json::String(text(arg.field("checkout"))));
        params.insert("sourcePath".into(), Json::String(text(arg.field("from"))));
        params.insert("destinationPath".into(), Json::String(text(arg.field("to"))));
        params.insert("expectedSourceRevision".into(), Json::String(text(arg.field("rev"))));
        params.insert("expectedKind".into(), Json::String(kind(arg.field("kind"))));
        let outcome = self.call("MoveWorkspaceEntry", params).await?;
        Ok(Self::mutation(&outcome))
    }

    async fn delete(&self, arg: Value) -> Result<Value, String> {
        let mut params = self.params(arg.field("target")).await?;
        params.insert("operationId".into(), Json::String(operation_id()));
        params.insert("expectedCheckoutId".into(), Json::String(text(arg.field("checkout"))));
        params.insert("path".into(), Json::String(text(arg.field("path"))));
        params.insert("expectedSourceRevision".into(), Json::String(text(arg.field("rev"))));
        params.insert("expectedKind".into(), Json::String(kind(arg.field("kind"))));
        params.insert(
            "recursive".into(),
            Json::Bool(arg.field("recursive").is_some_and(Value::truthy)),
        );
        let outcome = self.call("DeleteWorkspaceEntry", params).await?;
        Ok(Self::mutation(&outcome))
    }

    async fn create(&self, arg: Value) -> Result<Value, String> {
        let target = arg.field("target").ok_or("no target")?;
        let relative = text(arg.field("path"));
        let dir = arg.field("dir").is_some_and(Value::truthy);
        let mut params = self.params(Some(target)).await?;
        params.insert("operationId".into(), Json::String(operation_id()));
        params.insert("expectedCheckoutId".into(), Json::String(text(arg.field("checkout"))));
        params.insert("path".into(), Json::String(relative.clone()));
        params.insert("kind".into(), Json::String(if dir { "directory" } else { "file" }.into()));
        match engine::get().call("CreateWorkspaceEntry", Json::Object(params)).await {
            Ok(outcome) => Ok(Self::mutation(&outcome)),
            Err(error) if error.to_ascii_lowercase().contains("unknown method") => {
                if !self.is_local(target).await {
                    return Err("That device's Zeron is too old to make files. Update it, then try again.".into());
                }
                let root = opt_text(target.field("root")).ok_or("This session has no folder to make files in")?;
                make(Path::new(&root), &relative, dir)?;
                Ok(Value::record([("status", Value::from("applied"))]))
            }
            Err(error) => Err(said(error)),
        }
    }

    /// With `absolute` the path is a whole one on this Mac — outside the
    /// root too — which only a click ever asks for, never render.
    async fn show(&self, arg: Value, reveal: bool) -> Result<Value, String> {
        let target = arg.field("target").ok_or("no target")?;
        let local = self.is_local(target).await;
        let absolute = arg.field("absolute").is_some_and(Value::truthy);
        let full = show_path(local, absolute, opt_text(target.field("root")).as_deref(), &text(arg.field("path")))?;
        let opened = if reveal { reveal_in_finder(&full) } else { open::that_detached(&full) };
        opened.map_err(|error| error.to_string())?;
        Ok(Value::Nil)
    }

    fn restart(self: Rc<Self>, key: String, resync: bool) {
        let generation = {
            let mut watches = self.watches.borrow_mut();
            let Some(slot) = watches.get_mut(&key) else {
                return;
            };
            slot.generation += 1;
            slot.watch = None;
            slot.git_watch = None;
            slot.generation
        };
        let me = self.clone();
        engine::get().spawn(async move {
            let current = |me: &Files| {
                me.watches.borrow().get(&key).filter(|s| s.generation == generation).map(|s| s.target.clone())
            };
            let Some(target) = current(&me) else {
                return;
            };
            let Some(rpc) = engine::get().connection(WATCH_WAIT).await else {
                return;
            };
            let params = match me.params(Some(&target)).await {
                Ok(params) => params,
                Err(error) => {
                    eprintln!("zeron-zgx: files: can't follow {key}: {error}");
                    return;
                }
            };
            if current(&me).is_none() {
                return;
            }
            let (told, git_key) = (me.clone(), key.clone());
            let git_watch = rpc.watch("WatchWorkspaceGitStatus", Json::Object(params.clone()), move |item| {
                told.set_git(&git_key, git_files(&item["status"]));
            });
            let (heard, frame_key) = (me.clone(), key.clone());
            let watch = rpc.watch("WatchWorkspaceFiles", Json::Object(params), move |item| {
                let changes = item["changes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|change| {
                        Value::record([
                            ("kind", json_text(change, "kind")),
                            ("path", json_text(change, "path")),
                            ("old_path", json_text(change, "oldPath")),
                        ])
                    })
                    .collect();
                heard.push_frame(
                    &frame_key,
                    item["sequence"].as_u64(),
                    item["resyncRequired"].as_bool().unwrap_or(false),
                    changes,
                );
            });
            let mut watches = me.watches.borrow_mut();
            if let Some(slot) = watches.get_mut(&key)
                && slot.generation == generation
            {
                slot.watch = Some(watch);
                slot.git_watch = Some(git_watch);
                drop(watches);
                if resync {
                    me.push_frame(&key, None, true, Vec::new());
                }
            }
        });
    }
}

fn git_kind(index: &str, worktree: &str) -> &'static str {
    let states = [index, worktree];
    let has = |s: &str| states.contains(&s);
    if has("unmerged") || matches!((index, worktree), ("added", "added") | ("deleted", "deleted")) {
        "conflict"
    } else if has("deleted") && has("untracked") {
        "modified"
    } else if has("deleted") {
        "deleted"
    } else if has("renamed") || has("copied") {
        "renamed"
    } else if has("modified") || has("typeChanged") {
        "modified"
    } else if has("untracked") {
        "untracked"
    } else {
        "added"
    }
}

fn git_files(status: &Json) -> Option<Value> {
    if !status.is_object() || !status["complete"].as_bool().unwrap_or(false) {
        return None;
    }
    let fields: Vec<(Rc<str>, Value)> = status["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| {
            let path = file["path"].as_str().filter(|p| !p.is_empty() && !p.starts_with('/'))?;
            let kind = git_kind(file["index"].as_str().unwrap_or(""), file["worktree"].as_str().unwrap_or(""));
            Some((Rc::from(path), Value::from(kind)))
        })
        .collect();
    Some(Value::record(fields))
}

fn entry_value(entry: &Json) -> Value {
    let kind = entry["kind"].as_str().unwrap_or("file");
    Value::record([
        ("name", json_text(entry, "name")),
        ("path", json_text(entry, "path")),
        ("dir", Value::Bool(kind == "directory")),
        ("kind", Value::from(kind)),
        ("size", num(entry["size"].as_u64())),
        ("ignored", Value::Bool(entry["ignored"].as_bool().unwrap_or(false))),
        ("readonly", Value::Bool(entry["readOnly"].as_bool().unwrap_or(false))),
        ("rev", json_text(entry, "mutationRevision")),
    ])
}

fn operation_id() -> String {
    thread_local! {
        static NEXT: Cell<u64> = const { Cell::new(0) };
    }
    let n = NEXT.with(|next| {
        next.set(next.get() + 1);
        next.get()
    });
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("zgx-{:x}-{nanos:x}-{n}", std::process::id())
}

fn kind(value: Option<&Value>) -> String {
    match text(value).as_str() {
        "directory" => "directory",
        "symlink" => "symlink",
        _ => "file",
    }
    .into()
}

fn inside(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative);
    if !rel.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err("That path can't be used".into());
    }
    let root = root.canonicalize().map_err(|_| "This session's folder isn't there".to_string())?;
    let path = root.join(rel).canonicalize().map_err(|_| "That file isn't there any more".to_string())?;
    if !path.starts_with(&root) {
        return Err("That's outside this project".into());
    }
    Ok(path)
}

/// Where `files.reveal` / `files.open_external` go, or why not. Relative:
/// inside the target's root (`inside`). `absolute`: a whole path on this Mac,
/// outside the root too — which is the OS opening anything it's given, so a
/// network path (`\\server\…`, `//host/…`: Windows would reach out to it
/// and give away its login) is refused as the engine's `HostPathPolicy`
/// does, and only a path that exists is opened, by its canonical name.
fn show_path(local: bool, absolute: bool, root: Option<&str>, path: &str) -> Result<PathBuf, String> {
    if !local {
        return Err("That file is on another device".into());
    }
    if !absolute {
        let root = root.filter(|r| !r.is_empty()).ok_or("This session's folder isn't known")?;
        return inside(Path::new(root), path);
    }
    const NETWORK: &str = "That's a network path, which isn't opened from here";
    if ["//", "\\\\", "\\/", "/\\"].iter().any(|prefix| path.starts_with(prefix)) {
        return Err(NETWORK.into());
    }
    if !host_absolute(path) {
        return Err("That isn't a whole path on this Mac".into());
    }
    let canonical = std::fs::canonicalize(path).map_err(|_| "That file isn't there".to_string())?;
    // Windows names a share's file `\\?\UNC\server\…` once resolved.
    if canonical.to_string_lossy().to_ascii_uppercase().starts_with("\\\\?\\UNC\\") {
        return Err(NETWORK.into());
    }
    Ok(canonical)
}

/// A file read reply (ReadWorkspaceFile / ReadHostFile) as the scripts read
/// it. `asked` is the whole path a `files.read_host` went by: `absolute` is
/// the engine's own (canonical) `path`, the one asked only where it's
/// missing; nil for a workspace read.
fn file_value(file: &Json, here: bool, asked: Option<&str>) -> Value {
    Value::record([
        ("here", Value::Bool(here)),
        ("checkout", json_text(file, "checkoutId")),
        ("path", json_text(file, "path")),
        ("absolute", asked.map_or(Value::Nil, |asked| Value::from(file["path"].as_str().unwrap_or(asked)))),
        ("text", json_text(file, "text")),
        ("hash", json_text(file, "contentHash")),
        ("size", num(file["size"].as_u64())),
        ("encoding", json_text(file, "encoding")),
        ("line_ending", json_text(file, "lineEnding")),
        ("readonly", json_text(file, "readOnlyReason")),
        ("truncated", Value::Bool(file["truncated"].as_bool().unwrap_or(false))),
    ])
}

/// What `GetPathsMetadata` says of one path, as `HostMeta` (`kind` as the
/// scripts say it: "dir", where the engine says "directory").
fn host_meta(entry: &Json) -> Option<HostMeta> {
    if entry.is_null() {
        return None;
    }
    let kind = match entry["kind"].as_str() {
        Some("file") => "file",
        Some("directory") => "dir",
        _ => "other",
    };
    Some(HostMeta { kind, size: entry["size"].as_u64(), mime: entry["mime"].as_str().map(str::to_owned) })
}

fn meta_value(meta: &HostMeta) -> Value {
    let mut fields = vec![("kind", Value::from(meta.kind))];
    if let Some(size) = meta.size {
        fields.push(("size", Value::Num(size as f64)));
    }
    if let Some(mime) = &meta.mime {
        fields.push(("mime", Value::from(mime.as_str())));
    }
    Value::record(fields)
}

/// `files.metadata`'s list: one entry per path, `false` (Luau has no nil in
/// an array) where there's nothing.
fn metadata_value(entries: &[Option<HostMeta>]) -> Value {
    list(entries.iter().map(|entry| entry.as_ref().map_or(Value::Bool(false), meta_value)).collect())
}

/// A ReadHostFile (or ReadHostFileChunk) failure as its stable code
/// (`not_found` | `too_large` | `blocked` | `network_path` | `not_a_file` |
/// `offline`: the engine's is "capability error: <code>"), so a script
/// toasts the right words; anything else as said.
fn host_file_error(error: &str) -> String {
    if engine::outcome(error) == "offline" {
        return "offline".into();
    }
    if let Some(code) = error.strip_prefix("capability error: ") {
        return code.trim().to_string();
    }
    said(error.to_string())
}

/// `path` as a whole path on its device: whole already (`/…`, `~/…`, a
/// Windows drive or share), else joined onto the target's root; `None` for
/// a relative one with no root to go from (and for no path at all).
fn absolutize(root: Option<&str>, path: &str) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    if host_absolute(path) || path.starts_with("~/") {
        return Some(path.to_string());
    }
    let root = root.filter(|r| !r.is_empty())?;
    Some(format!("{}/{path}", root.trim_end_matches('/')))
}

/// What `paths` are on the target's device (links.rs asks this to check
/// existence): one entry per path, `None` where there's nothing.
/// Relative paths go from the target's `root`. Only the device is needed
/// (`GetPathsMetadata` is no workspace's); a chat or project, when the
/// target has one, only serves an engine too old for it.
pub(crate) async fn paths_metadata(target: &Value, paths: &[String]) -> Result<Vec<Option<HostMeta>>, String> {
    let files = FILES.with(Rc::clone);
    let device = route_to(opt_text(target.field("device"))).await;
    let workspace = files.params(Some(target)).await.ok();
    let root = opt_text(target.field("root"));
    let engine = engine::get();
    let call = move |method: &str, params: Json| {
        let engine = engine.clone();
        let method = method.to_owned();
        Box::pin(async move { engine.call(&method, params).await }) as EngineCall
    };
    metadata_entries(&call, device.as_deref(), workspace.as_ref(), root.as_deref(), paths).await
}

type EngineCall = std::pin::Pin<Box<dyn std::future::Future<Output = Result<Json, String>>>>;

/// `paths_metadata` with the engine's call handed in (a test's fake): the
/// engine asked in batches of at most 64 (`GetPathsMetadata`); an engine
/// from before it asked by name through `SearchWorkspaceFiles`, inside the
/// root only (a path outside it is `None`).
async fn metadata_entries(
    call: &dyn Fn(&str, Json) -> EngineCall,
    device: Option<&str>,
    workspace: Option<&Map<String, Json>>,
    root: Option<&str>,
    paths: &[String],
) -> Result<Vec<Option<HostMeta>>, String> {
    let whole: Vec<Option<String>> = paths.iter().map(|p| absolutize(root, p)).collect();
    let mut entries: Vec<Option<HostMeta>> = vec![None; paths.len()];
    // (index in `paths`, whole path): what the engine is asked, in order.
    let asked: Vec<(usize, &String)> = whole.iter().enumerate().filter_map(|(i, p)| p.as_ref().map(|p| (i, p))).collect();
    for chunk in asked.chunks(zeron_proto::MAX_GET_PATHS_METADATA) {
        let mut params = Map::new();
        if let Some(device) = device {
            params.insert("targetDeviceId".into(), Json::String(device.to_string()));
        }
        params.insert("paths".into(), Json::Array(chunk.iter().map(|(_, p)| Json::String((*p).clone())).collect()));
        match call("GetPathsMetadata", Json::Object(params)).await {
            Ok(reply) => {
                let got = reply["entries"].as_array();
                for (k, (i, _)) in chunk.iter().enumerate() {
                    entries[*i] = got.and_then(|e| e.get(k)).and_then(host_meta);
                }
            }
            Err(error) if error.to_ascii_lowercase().contains("unknown method") => {
                return legacy_metadata(call, workspace, root, &whole).await;
            }
            Err(error) => return Err(said(error)),
        }
    }
    Ok(entries)
}

/// The most searches the fallback makes, however many paths: the rest are
/// `None` (links ask for a screenful, and an old engine is searched by name,
/// not stat).
const MAX_LEGACY_SEARCHES: usize = 8;

/// Metadata from an engine too old for `GetPathsMetadata`: each path inside
/// the root found by name (`SearchWorkspaceFiles`, one search for all that
/// share a name, at most `MAX_LEGACY_SEARCHES`) and matched by its exact
/// relative path. A path outside the root, not searched for, or with no
/// project or session to search in is `None`; a symlink is "other".
async fn legacy_metadata(
    call: &dyn Fn(&str, Json) -> EngineCall,
    workspace: Option<&Map<String, Json>>,
    root: Option<&str>,
    whole: &[Option<String>],
) -> Result<Vec<Option<HostMeta>>, String> {
    let root = root.filter(|r| !r.is_empty()).map(|r| r.trim_end_matches('/'));
    let mut out: Vec<Option<HostMeta>> = vec![None; whole.len()];
    // (index, path from the root) of each inside it.
    let mut inside_root: Vec<(usize, &str)> = Vec::new();
    for (i, path) in whole.iter().enumerate() {
        let (Some(root), Some(path)) = (root, path.as_deref()) else { continue };
        let Some(rest) = path.strip_prefix(root) else { continue };
        if rest.is_empty() {
            // The root itself: a directory.
            out[i] = Some(HostMeta { kind: "dir", size: None, mime: None });
        } else if let Some(relative) = rest.strip_prefix('/').filter(|r| !r.is_empty()) {
            // ("/a/bc" isn't inside the root "/a/b".)
            inside_root.push((i, relative));
        }
    }
    let Some(workspace) = workspace else { return Ok(out) };
    let name_of = |relative: &str| relative.rsplit('/').next().unwrap_or(relative).to_string();
    let mut names: Vec<String> = Vec::new();
    for (_, relative) in &inside_root {
        let name = name_of(relative);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.truncate(MAX_LEGACY_SEARCHES);
    let mut found: std::collections::HashMap<String, Json> = std::collections::HashMap::new();
    for name in names {
        let mut params = workspace.clone();
        params.insert("query".into(), Json::String(name.clone()));
        params.insert("includeIgnored".into(), Json::Bool(false));
        params.insert("limit".into(), json!(200));
        found.insert(name, call("SearchWorkspaceFiles", Json::Object(params)).await.map_err(said)?);
    }
    for (i, relative) in inside_root {
        out[i] = found
            .get(&name_of(relative))
            .and_then(Json::as_array)
            .and_then(|matches| matches.iter().find(|m| m["path"].as_str() == Some(relative)))
            .map(|m| HostMeta {
                kind: match m["kind"].as_str() {
                    Some("file") => "file",
                    Some("directory") => "dir",
                    _ => "other",
                },
                size: None,
                mime: None,
            });
    }
    Ok(out)
}

/// `names` searched for in the target's root, one search each, together
/// (ignored files aren't in the index). Never fails: no workspace to
/// search in, an engine without search or a search that fails find nothing.
pub(crate) async fn search_names(target: &Value, names: &[String]) -> Searched {
    let files = FILES.with(Rc::clone);
    let workspace = files.params(Some(target)).await.ok();
    let engine = engine::get();
    let call = move |method: &str, params: Json| {
        let engine = engine.clone();
        let method = method.to_owned();
        Box::pin(async move { engine.call(&method, params).await }) as EngineCall
    };
    search_entries(&call, workspace.as_ref(), names).await
}

/// `search_names` with the engine's call handed in (a test's fake). The
/// index is asked about (`WarmWorkspaceSearch`, which doesn't wait) in
/// the same breath as the searches, for a search can't say it answered from
/// a half-built index: if it says `building`, the answer is that, at once,
/// and the searches (which would wait for the scan) are let go; if it says
/// ready, or an engine doesn't know the call, the searches' answers are
/// the answer.
async fn search_entries(
    call: &dyn Fn(&str, Json) -> EngineCall,
    workspace: Option<&Map<String, Json>>,
    names: &[String],
) -> Searched {
    use std::task::Poll;
    let Some(workspace) = workspace else {
        return Searched { building: false, hits: vec![Vec::new(); names.len()] };
    };
    let mut warm = call("WarmWorkspaceSearch", Json::Object(workspace.clone()));
    let mut searches: Vec<EngineCall> = names
        .iter()
        .map(|name| {
            let mut params = workspace.clone();
            params.insert("query".into(), Json::String(name.clone()));
            params.insert("includeIgnored".into(), Json::Bool(false));
            params.insert("limit".into(), json!(200));
            call("SearchWorkspaceFiles", Json::Object(params))
        })
        .collect();
    let mut building: Option<bool> = None;
    let mut found: Vec<Option<Result<Json, String>>> = names.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        if building.is_none()
            && let Poll::Ready(reply) = warm.as_mut().poll(cx)
        {
            building = Some(reply.is_ok_and(|r| r["state"].as_str() == Some("building")));
        }
        if building == Some(true) {
            return Poll::Ready(());
        }
        let mut all = building.is_some();
        for (search, slot) in searches.iter_mut().zip(found.iter_mut()) {
            if slot.is_none() {
                match search.as_mut().poll(cx) {
                    Poll::Ready(reply) => *slot = Some(reply),
                    Poll::Pending => all = false,
                }
            }
        }
        if all { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
    if building == Some(true) {
        return Searched { building: true, hits: vec![Vec::new(); names.len()] };
    }
    let hits = found
        .into_iter()
        .map(|reply| {
            let Some(Ok(found)) = reply else { return Vec::new() };
            found
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    let kind = match m["kind"].as_str() {
                        Some("file") => "file",
                        Some("directory") => "dir",
                        _ => return None,
                    };
                    Some(NameHit { path: m["path"].as_str()?.to_string(), kind })
                })
                .collect()
        })
        .collect();
    Searched { building: false, hits }
}

#[cfg(target_os = "macos")]
fn reveal_in_finder(path: &Path) -> std::io::Result<()> {
    spawn_reaped(std::process::Command::new("/usr/bin/open").arg("-R").arg(path)).map(|_| ())
}

#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn spawn_reaped(command: &mut std::process::Command) -> std::io::Result<u32> {
    let mut child = command.spawn()?;
    let pid = child.id();
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(pid)
}

#[cfg(not(target_os = "macos"))]
fn reveal_in_finder(path: &Path) -> std::io::Result<()> {
    open::that_detached(path.parent().unwrap_or(path))
}

fn make(root: &Path, relative: &str, dir: bool) -> Result<(), String> {
    if !root.is_absolute() {
        return Err("This session's folder isn't known".into());
    }
    let rel = Path::new(relative);
    let plain = !relative.is_empty()
        && rel.components().all(|c| matches!(c, Component::Normal(_)))
        && !rel.components().any(|c| c.as_os_str() == ".git");
    if !plain {
        return Err("That name can't be used".into());
    }
    let root = root.canonicalize().map_err(|_| "This session's folder isn't there".to_string())?;
    let target: PathBuf = root.join(rel);
    let parent = target.parent().ok_or("That name can't be used")?;
    let parent = parent.canonicalize().map_err(|_| "Its folder isn't there any more".to_string())?;
    if !parent.starts_with(&root) {
        return Err("That's outside this project".into());
    }
    let name = target.file_name().ok_or("That name can't be used")?;
    let target = parent.join(name);
    let made = if dir {
        std::fs::create_dir(&target)
    } else {
        std::fs::OpenOptions::new().write(true).create_new(true).open(&target).map(|_| ())
    };
    made.map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => "Something already has that name".to_string(),
        std::io::ErrorKind::PermissionDenied => "Zeron isn't allowed to write there".to_string(),
        _ => error.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::make;

    use serde_json::{json, Value as Json};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// An engine fake for metadata: records each call, answers from
    /// `handler`.
    #[derive(Clone)]
    struct Fake {
        calls: Rc<RefCell<Vec<(String, Json)>>>,
        handler: Rc<dyn Fn(&str, &Json) -> Result<Json, String>>,
    }

    impl Fake {
        fn of(handler: impl Fn(&str, &Json) -> Result<Json, String> + 'static) -> Fake {
            Fake { calls: Rc::default(), handler: Rc::new(handler) }
        }
        fn handle(&self, method: &str, params: &Json) -> Result<Json, String> {
            self.calls.borrow_mut().push((method.to_string(), params.clone()));
            (self.handler)(method, params)
        }
        /// `metadata_entries`'s boxed call.
        fn caller(&self) -> impl Fn(&str, Json) -> super::EngineCall {
            let fake = self.clone();
            move |method, params| {
                let answer = fake.handle(method, &params);
                Box::pin(std::future::ready(answer))
            }
        }
    }

    fn workspace() -> serde_json::Map<String, Json> {
        let mut map = serde_json::Map::new();
        map.insert("chatId".into(), Json::String("c1".into()));
        map.insert("targetDeviceId".into(), Json::String("d2".into()));
        map
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        use std::task::{Context, Poll, Waker};
        // (Same-thread futures that are ready: a noop waker and a poll loop.)
        let mut cx = Context::from_waker(Waker::noop());
        let mut pinned = Box::pin(future);
        loop {
            if let Poll::Ready(out) = pinned.as_mut().poll(&mut cx) {
                return out;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Entries as the engine sends them, order kept, `directory` read as
    /// `dir`, null as nothing (Luau's `false`).
    #[test]
    fn metadata_reads_shapes_order_and_kinds() {
        let fake = Fake::of(|_, _| {
            Ok(json!({ "entries": [
                { "kind": "file", "size": 10, "mime": "text/plain" },
                { "kind": "directory" },
                { "kind": "other" },
                null,
            ] }))
        });
        let call = fake.caller();
        let paths = vec!["a.rs".to_string(), "src".to_string(), "/dev/null".to_string(), "missing.rs".to_string()];
        let out = block_on(super::metadata_entries(&call, Some("d2"), Some(&workspace()), Some("/work"), &paths)).unwrap();
        assert_eq!(
            out,
            vec![
                Some(super::HostMeta { kind: "file", size: Some(10), mime: Some("text/plain".into()) }),
                Some(super::HostMeta { kind: "dir", size: None, mime: None }),
                Some(super::HostMeta { kind: "other", size: None, mime: None }),
                None,
            ]
        );
        let (method, params) = &fake.calls.borrow()[0];
        assert_eq!(method, "GetPathsMetadata");
        // Relative paths went from the root; whole ones stayed.
        assert_eq!(params["paths"], json!(["/work/a.rs", "/work/src", "/dev/null", "/work/missing.rs"]));
        assert_eq!(params["targetDeviceId"], json!("d2"), "routed to its device");
        assert!(params.get("chatId").is_none() && params.get("spaceId").is_none(), "no workspace's: {params}");
    }

    /// Past 64 paths the engine is asked in batches, each within its cap.
    #[test]
    fn metadata_over_sixty_four_paths_goes_in_batches() {
        let fake = Fake::of(|_, params| {
            let n = params["paths"].as_array().unwrap().len();
            Ok(json!({ "entries": vec![serde_json::Value::Null; n] }))
        });
        let call = fake.caller();
        let paths: Vec<String> = (0..150).map(|i| format!("f{i}.rs")).collect();
        let out = block_on(super::metadata_entries(&call, Some("d2"), Some(&workspace()), Some("/w"), &paths)).unwrap();
        assert_eq!(out.len(), 150);
        let counts: Vec<usize> = fake.calls.borrow().iter().map(|(_, p)| p["paths"].as_array().unwrap().len()).collect();
        assert_eq!(counts, vec![64, 64, 22]);
    }

    /// An engine too old for GetPathsMetadata: paths inside the root are
    /// searched by name and matched exactly; outside the root, nothing.
    #[test]
    fn an_old_engine_falls_back_to_search_inside_the_root_only() {
        let fake = Fake::of(|method, params| {
            if method == "GetPathsMetadata" {
                return Err("unknown method: GetPathsMetadata".into());
            }
            assert_eq!(method, "SearchWorkspaceFiles");
            match params["query"].as_str().unwrap() {
                "a.rs" => Ok(json!([{ "path": "src/a.rs", "kind": "file" }])),
                "src" => Ok(json!([{ "path": "src", "kind": "directory" }])),
                _ => Ok(json!([])),
            }
        });
        let call = fake.caller();
        let paths = vec![
            "src/a.rs".to_string(),
            "src".to_string(),
            "/etc/hosts".to_string(),
            "missing.rs".to_string(),
        ];
        let out = block_on(super::metadata_entries(&call, Some("d2"), Some(&workspace()), Some("/w"), &paths)).unwrap();
        assert_eq!(out[0].as_ref().map(|m| m.kind), Some("file"));
        assert_eq!(out[1].as_ref().map(|m| m.kind), Some("dir"));
        assert_eq!(out[2], None, "outside the root is never searched");
        assert_eq!(out[3], None, "not found");
        // Outside the root asked nothing.
        let queries: Vec<String> = fake
            .calls
            .borrow()
            .iter()
            .filter(|(m, _)| m == "SearchWorkspaceFiles")
            .map(|(_, p)| p["query"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(queries, vec!["a.rs", "src", "missing.rs"]);
    }

    /// Paths sharing a name are one search; a symlink is "other"; past eight
    /// searches the rest of the names aren't asked (`None`); with no project
    /// or session to search in, nothing is.
    #[test]
    fn the_old_engine_fallback_batches_names_caps_searches_and_needs_a_workspace() {
        let old = |method: &str, params: &Json| -> Result<Json, String> {
            if method == "GetPathsMetadata" {
                return Err("unknown method: GetPathsMetadata".into());
            }
            match params["query"].as_str().unwrap() {
                "a.rs" => Ok(json!([
                    { "path": "src/a.rs", "kind": "file" },
                    { "path": "lib/a.rs", "kind": "symlink" },
                ])),
                _ => Ok(json!([])),
            }
        };
        let fake = Fake::of(old);
        let call = fake.caller();
        let mut paths = vec!["src/a.rs".to_string(), "lib/a.rs".to_string(), "other/a.rs".to_string()];
        paths.extend((0..10).map(|i| format!("d/n{i}.rs")));
        let out = block_on(super::metadata_entries(&call, Some("d2"), Some(&workspace()), Some("/w"), &paths)).unwrap();
        assert_eq!(out[0].as_ref().map(|m| m.kind), Some("file"));
        assert_eq!(out[1].as_ref().map(|m| m.kind), Some("other"), "a symlink");
        assert_eq!(out[2], None, "same name, not that path");
        let queries: Vec<String> = fake
            .calls
            .borrow()
            .iter()
            .filter(|(m, _)| m == "SearchWorkspaceFiles")
            .map(|(_, p)| p["query"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(queries, vec!["a.rs", "n0.rs", "n1.rs", "n2.rs", "n3.rs", "n4.rs", "n5.rs", "n6.rs"]);
        assert!(out[3..].iter().all(Option::is_none));

        let fake = Fake::of(old);
        let call = fake.caller();
        let out = block_on(super::metadata_entries(&call, None, None, Some("/w"), &["src/a.rs".to_string(), "/w".to_string()])).unwrap();
        assert_eq!(out[0], None);
        assert_eq!(out[1].as_ref().map(|m| m.kind), Some("dir"));
        assert!(fake.calls.borrow().iter().all(|(m, _)| m != "SearchWorkspaceFiles"));
    }

    /// The root itself is a directory; a sibling sharing its prefix isn't
    /// inside it.
    #[test]
    fn the_root_itself_is_a_directory_and_its_prefix_twins_are_outside() {
        let fake = Fake::of(|method, _| {
            if method == "GetPathsMetadata" {
                return Err("unknown method: GetPathsMetadata".into());
            }
            Ok(json!([]))
        });
        let call = fake.caller();
        let paths = vec!["/w".to_string(), "/w2/a.rs".to_string()];
        let out = block_on(super::metadata_entries(&call, Some("d2"), Some(&workspace()), Some("/w"), &paths)).unwrap();
        assert_eq!(out[0].as_ref().map(|m| m.kind), Some("dir"));
        assert_eq!(out[1], None);
    }

    /// The engine unreachable: `offline`, as every files call says it.
    #[test]
    fn metadata_offline_is_said_offline() {
        let fake = Fake::of(|_, _| Err("offline".into()));
        let call = fake.caller();
        let paths = vec!["a.rs".to_string()];
        assert_eq!(block_on(super::metadata_entries(&call, Some("d2"), Some(&workspace()), Some("/w"), &paths)).err().as_deref(), Some("offline"));
    }

    /// A device serving `bytes` in chunks of `step` as ReadHostFileChunk
    /// does: `revision` on every chunk, `mime` from the first bytes.
    fn chunk_of(bytes: &[u8], mime: &str, revision: &str, step: usize, offset: u64) -> Json {
        use base64::Engine as _;
        let from = (offset as usize).min(bytes.len());
        let to = (from + step).min(bytes.len());
        json!({
            "name": "shot.png",
            "mimeType": mime,
            "data": base64::engine::general_purpose::STANDARD.encode(&bytes[from..to]),
            "size": bytes.len(),
            "revision": revision,
            "nextOffset": to,
            "done": to == bytes.len(),
        })
    }

    fn bytes_fake(bytes: Vec<u8>, mime: &'static str, step: usize) -> Fake {
        Fake::of(move |method, params| {
            assert_eq!(method, "ReadHostFileChunk");
            Ok(chunk_of(&bytes, mime, "7-abc", step, params["offset"].as_u64().unwrap_or(0)))
        })
    }

    fn read_bytes(fake: &Fake, device: Option<&str>, images_only: bool) -> Result<super::HostBytes, String> {
        block_on(super::read_host_bytes(&fake.caller(), device, "/tmp/shot.png", images_only))
    }

    #[test]
    fn a_files_bytes_come_in_chunks_to_the_device_asked() {
        let bytes: Vec<u8> = (0..1000u32).map(|n| (n % 251) as u8).collect();
        let fake = bytes_fake(bytes.clone(), "image/png", 300);
        let got = read_bytes(&fake, Some("d2"), true).unwrap();
        assert_eq!(got.bytes, bytes);
        assert_eq!((got.mime.as_str(), got.name.as_str(), got.size), ("image/png", "shot.png", 1000));
        let calls = fake.calls.borrow();
        let offsets: Vec<u64> = calls.iter().map(|(_, p)| p["offset"].as_u64().unwrap()).collect();
        assert_eq!(offsets, [0, 300, 600, 900]);
        assert!(calls.iter().all(|(_, p)| p["targetDeviceId"] == "d2" && p["path"] == "/tmp/shot.png"));
        // (This Mac's own engine: no device to route to.)
        let fake = bytes_fake(bytes, "image/png", 1000);
        read_bytes(&fake, None, true).unwrap();
        assert!(fake.calls.borrow()[0].1.get("targetDeviceId").is_none());
    }

    #[test]
    fn an_empty_file_is_one_empty_chunk() {
        let fake = bytes_fake(Vec::new(), "application/octet-stream", 100);
        let got = read_bytes(&fake, None, false).unwrap();
        assert!(got.bytes.is_empty());
        assert_eq!(fake.calls.borrow().len(), 1);
    }

    /// Only a picture is read whole when that is all that's wanted: a file
    /// that isn't one costs the device its first chunk and no more.
    #[test]
    fn a_file_that_is_not_a_picture_stops_at_its_first_chunk_when_only_pictures_are_wanted() {
        let bytes = vec![0u8; 1000];
        let fake = bytes_fake(bytes.clone(), "application/octet-stream", 300);
        let got = read_bytes(&fake, None, true).unwrap();
        assert_eq!((got.mime.as_str(), got.size, got.bytes.len()), ("application/octet-stream", 1000, 300));
        assert_eq!(fake.calls.borrow().len(), 1);
        // (Wanted whole, as a download is: every chunk.)
        let fake = bytes_fake(bytes.clone(), "application/octet-stream", 300);
        assert_eq!(read_bytes(&fake, None, false).unwrap().bytes, bytes);
        assert_eq!(fake.calls.borrow().len(), 4);
    }

    /// A file swapped between chunks (another revision, or another size) is
    /// read from the start once; swapped again, it fails.
    #[test]
    fn a_file_that_changes_while_it_is_read_is_read_again_once() {
        let first: Vec<u8> = vec![1; 500];
        let second: Vec<u8> = vec![2; 500];
        let reads = Rc::new(RefCell::new(0));
        let n = reads.clone();
        let (a, b) = (first.clone(), second.clone());
        let fake = Fake::of(move |_, params| {
            let offset = params["offset"].as_u64().unwrap_or(0);
            *n.borrow_mut() += 1;
            // (The first chunk of the first pass is the old file's; every
            // later one the new file's.)
            let (bytes, revision) = if *n.borrow() == 1 { (&a, "1-a") } else { (&b, "1-b") };
            Ok(chunk_of(bytes, "image/png", revision, 300, offset))
        });
        let got = read_bytes(&fake, None, true).unwrap();
        assert_eq!(got.bytes, second, "the second pass is whole and of one revision");
        let offsets: Vec<u64> = fake.calls.borrow().iter().map(|(_, p)| p["offset"].as_u64().unwrap()).collect();
        assert_eq!(offsets, [0, 300, 0, 300]);

        // Changing on every call: two passes, then it says so.
        let n = Rc::new(RefCell::new(0));
        let fake = Fake::of({
            let n = n.clone();
            move |_, params| {
                *n.borrow_mut() += 1;
                let revision = format!("r{}", *n.borrow());
                Ok(chunk_of(&[9; 500], "image/png", &revision, 300, params["offset"].as_u64().unwrap_or(0)))
            }
        });
        assert_eq!(read_bytes(&fake, None, true).err().as_deref(), Some(super::CHANGED));
        assert_eq!(fake.calls.borrow().len(), 4, "two chunks, twice: never a third pass");
    }

    #[test]
    fn a_file_that_grows_or_shrinks_under_the_read_is_a_change() {
        // Another size with the same revision, mid-read.
        let n = Rc::new(RefCell::new(0));
        let fake = Fake::of({
            let n = n.clone();
            move |_, params| {
                *n.borrow_mut() += 1;
                let len = if *n.borrow() % 2 == 1 { 500 } else { 400 };
                Ok(chunk_of(&vec![3; len], "image/png", "same", 300, params["offset"].as_u64().unwrap_or(0)))
            }
        });
        assert_eq!(read_bytes(&fake, None, true).err().as_deref(), Some(super::CHANGED));
        // Done before the bytes the size promised.
        let fake = Fake::of(|_, _| {
            let mut chunk = chunk_of(&[1; 100], "image/png", "r", 100, 0);
            chunk["size"] = json!(500);
            Ok(chunk)
        });
        assert_eq!(read_bytes(&fake, None, true).err().as_deref(), Some(super::CHANGED));
    }

    /// A device that sends nothing, or the same bytes again, never gets read forever.
    #[test]
    fn chunks_that_do_not_move_on_end_the_read() {
        let stuck = Fake::of(|_, _| {
            let mut chunk = chunk_of(&[1; 600], "image/png", "r", 300, 0);
            chunk["nextOffset"] = json!(0);
            Ok(chunk)
        });
        assert_eq!(read_bytes(&stuck, None, true).err().as_deref(), Some(super::CHANGED));
        let empty = Fake::of(|_, _| {
            let mut chunk = chunk_of(&[1; 600], "image/png", "r", 300, 0);
            chunk["data"] = json!("");
            Ok(chunk)
        });
        assert_eq!(read_bytes(&empty, None, true).err().as_deref(), Some(super::CHANGED));
    }

    #[test]
    fn a_file_over_the_cap_is_too_large_from_its_first_chunk() {
        let over = zeron_proto::HOST_FILE_BYTES_MAX as u64 + 1;
        let fake = Fake::of(move |_, _| {
            let mut chunk = chunk_of(&[1; 100], "image/png", "r", 100, 0);
            chunk["size"] = json!(over);
            chunk["done"] = json!(false);
            Ok(chunk)
        });
        assert_eq!(read_bytes(&fake, None, true).err().as_deref(), Some("too_large"));
        assert_eq!(fake.calls.borrow().len(), 1);
        // (At the cap exactly, it's read: 10 MiB in the engine's chunks.)
        let cap = zeron_proto::HOST_FILE_BYTES_MAX;
        let fake = bytes_fake(vec![7; cap], "image/png", zeron_proto::HOST_FILE_CHUNK_BYTES);
        assert_eq!(read_bytes(&fake, None, true).unwrap().bytes.len(), cap);
    }

    #[test]
    fn a_chunk_bigger_than_the_engine_sends_or_not_base64_is_refused() {
        let big = zeron_proto::HOST_FILE_CHUNK_BYTES + 3;
        let fake = bytes_fake(vec![1; big], "image/png", big);
        assert_eq!(read_bytes(&fake, None, true).err().as_deref(), Some("garbled"));
        let fake = Fake::of(|_, _| {
            let mut chunk = chunk_of(&[1; 10], "image/png", "r", 10, 0);
            chunk["data"] = json!("not base64!");
            Ok(chunk)
        });
        assert_eq!(read_bytes(&fake, None, true).err().as_deref(), Some("garbled"));
    }

    #[test]
    fn the_bytes_of_a_file_fail_by_stable_codes() {
        for (error, code) in [
            ("capability error: not_found", "not_found"),
            ("capability error: too_large", "too_large"),
            ("capability error: blocked", "blocked"),
            ("capability error: network_path", "network_path"),
            ("capability error: not_a_file", "not_a_file"),
            ("offline", "offline"),
            ("relay: device unreachable", "offline"),
            // (A device from before the call: what it showed then goes on.)
            ("unknown method: ReadHostFileChunk", "unsupported"),
            ("Unknown method ReadHostFileChunk", "unsupported"),
        ] {
            let fake = Fake::of(move |_, _| Err(error.to_string()));
            assert_eq!(read_bytes(&fake, Some("d2"), true).err().as_deref(), Some(code), "{error}");
            assert_eq!(fake.calls.borrow().len(), 1, "{error}: asked once, never again");
        }
    }

    /// A download reads back only what the picture cache holds.
    #[test]
    fn only_a_file_of_the_picture_cache_is_read_back() {
        let root = std::env::temp_dir().join(format!("zgx-cached-{}", std::process::id()));
        let cache = root.join("picture-cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("a.png"), [1, 2, 3]).unwrap();
        std::fs::write(root.join("secret.txt"), "no").unwrap();
        let src = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
        assert_eq!(super::cached_bytes(&cache, &src(cache.join("a.png"))), Ok(vec![1, 2, 3]));
        // Outside it, up through `..`, a folder, a file that isn't there.
        for other in [root.join("secret.txt"), cache.join("../secret.txt"), cache.clone(), cache.join("b.png")] {
            assert_eq!(super::cached_bytes(&cache, &src(other.clone())), Err("gone".into()), "{other:?}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("secret.txt"), cache.join("link.png")).unwrap();
            assert_eq!(super::cached_bytes(&cache, &src(cache.join("link.png"))), Err("gone".into()));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_picture_kept_here_is_named_by_its_bytes() {
        let a = super::bytes_hash(&[1, 2, 3]);
        assert_eq!(a, super::bytes_hash(&[1, 2, 3]));
        assert_ne!(a, super::bytes_hash(&[1, 2, 4]));
        assert!(super::is_image_mime("image/png") && super::is_image_mime("image/webp"));
        assert!(!super::is_image_mime("image/svg+xml") && !super::is_image_mime("application/octet-stream"));
    }

    /// ReadHostFile failures keep their stable codes for the toast.
    #[test]
    fn host_file_errors_keep_their_codes() {
        for (error, code) in [
            ("capability error: not_found", "not_found"),
            ("capability error: too_large", "too_large"),
            ("capability error: blocked", "blocked"),
            ("capability error: network_path", "network_path"),
            ("capability error: not_a_file", "not_a_file"),
            ("offline", "offline"),
            ("relay: device unreachable", "offline"),
        ] {
            assert_eq!(super::host_file_error(error), code, "{error}");
        }
    }

    #[test]
    fn whole_paths_and_roots() {
        use super::absolutize;
        let some = |p: &str| Some(p.to_string());
        assert_eq!(absolutize(Some("/w"), "src/a.rs"), some("/w/src/a.rs"));
        assert_eq!(absolutize(Some("/w/"), "a.rs"), some("/w/a.rs"));
        assert_eq!(absolutize(Some("/w"), "/tmp/x"), some("/tmp/x"));
        assert_eq!(absolutize(Some("/w"), "~/notes.md"), some("~/notes.md"));
        assert_eq!(absolutize(None, "/tmp/x"), some("/tmp/x"), "a whole path needs no root");
        assert_eq!(absolutize(None, "a.rs"), None, "a relative one has nothing to go from");
        assert_eq!(absolutize(Some(""), "a.rs"), None);
        assert_eq!(absolutize(Some("/w"), ""), None);
        assert!(super::host_absolute("/tmp/x"));
        assert!(!super::host_absolute("src/a.rs"));
    }

    /// Only the device and the paths: no root ⇒ relative paths aren't sent
    /// (one of them would fail the engine's whole batch); none to ask ⇒ the
    /// engine isn't asked.
    #[test]
    fn metadata_without_a_root_asks_only_whole_paths() {
        let fake = Fake::of(|_, _| Ok(json!({ "entries": [{ "kind": "file" }] })));
        let call = fake.caller();
        let paths = vec!["a.rs".to_string(), "/etc/hosts".to_string()];
        let out = block_on(super::metadata_entries(&call, None, None, None, &paths)).unwrap();
        assert_eq!(out[0], None);
        assert_eq!(out[1].as_ref().map(|m| m.kind), Some("file"));
        let (_, params) = &fake.calls.borrow()[0];
        assert_eq!(params["paths"], json!(["/etc/hosts"]));
        assert!(params.get("targetDeviceId").is_none(), "this Mac's engine isn't routed");

        let none = Fake::of(|_, _| panic!("nothing to ask"));
        let call = none.caller();
        assert_eq!(block_on(super::metadata_entries(&call, None, None, None, &["a.rs".to_string()])).unwrap(), vec![None]);
        assert!(block_on(super::metadata_entries(&call, None, None, Some("/w"), &[])).unwrap().is_empty());
    }

    /// A name search for links (L5): the index asked about with each name
    /// searched with the engine's cap, ignored files left out, routed to the
    /// device; files and folders kept, a symlink dropped, a failed search
    /// nothing.
    #[test]
    fn a_name_search_asks_the_index_and_each_name() {
        let fake = Fake::of(|method, params| match method {
            "WarmWorkspaceSearch" => Ok(json!({ "state": "ready" })),
            "SearchWorkspaceFiles" => match params["query"].as_str().unwrap() {
                "a.rs" => Ok(json!([
                    { "path": "src/a.rs", "name": "a.rs", "kind": "file", "score": 9 },
                    { "path": "lib", "name": "lib", "kind": "directory", "score": 5 },
                    { "path": "ln/a.rs", "name": "a.rs", "kind": "symlink", "score": 4 },
                ])),
                "bad.rs" => Err("search failed".into()),
                _ => Ok(json!([])),
            },
            other => panic!("{other}"),
        });
        let call = fake.caller();
        let names = vec!["a.rs".to_string(), "bad.rs".to_string(), "c.rs".to_string()];
        let out = block_on(super::search_entries(&call, Some(&workspace()), &names));
        assert!(!out.building);
        assert_eq!(
            out.hits,
            vec![
                vec![
                    super::NameHit { path: "src/a.rs".into(), kind: "file" },
                    super::NameHit { path: "lib".into(), kind: "dir" },
                ],
                vec![],
                vec![],
            ]
        );
        let calls = fake.calls.borrow();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0].0, "WarmWorkspaceSearch");
        assert_eq!(calls[0].1["chatId"], json!("c1"));
        for (method, params) in &calls[1..] {
            assert_eq!(method, "SearchWorkspaceFiles");
            assert_eq!(params["includeIgnored"], json!(false));
            assert_eq!(params["limit"], json!(200));
            assert_eq!(params["chatId"], json!("c1"));
            assert_eq!(params["targetDeviceId"], json!("d2"));
        }
        assert_eq!(calls.iter().skip(1).map(|(_, p)| p["query"].as_str().unwrap()).collect::<Vec<_>>(), ["a.rs", "bad.rs", "c.rs"]);
    }

    /// An index still building is the whole answer, given at once: the
    /// searches (which would wait for the scan, two seconds each) are not
    /// waited for, and what they might have said isn't used.
    #[test]
    fn a_building_index_answers_without_waiting_for_the_searches() {
        let call = |method: &str, _params: Json| -> super::EngineCall {
            if method == "WarmWorkspaceSearch" {
                Box::pin(std::future::ready(Ok(json!({ "state": "building" }))))
            } else {
                Box::pin(std::future::pending())
            }
        };
        let names = vec!["a.rs".to_string(), "b.rs".to_string()];
        let out = block_on(super::search_entries(&call, Some(&workspace()), &names));
        assert_eq!(out, super::Searched { building: true, hits: vec![vec![], vec![]] });
        // Answered meanwhile or not, building wins.
        let quick = |method: &str, _params: Json| -> super::EngineCall {
            if method == "WarmWorkspaceSearch" {
                Box::pin(std::future::ready(Ok(json!({ "state": "building" }))))
            } else {
                Box::pin(std::future::ready(Ok(json!([{ "path": "a.rs", "kind": "file" }]))))
            }
        };
        let out = block_on(super::search_entries(&quick, Some(&workspace()), &names));
        assert_eq!(out, super::Searched { building: true, hits: vec![vec![], vec![]] });
    }

    /// An engine that doesn't know the index's call is taken as ready; no
    /// workspace, nothing searched; a ready index says so.
    #[test]
    fn a_name_search_without_a_warm_call_or_a_workspace() {
        let old = Fake::of(|method, _| match method {
            "WarmWorkspaceSearch" => Err("unknown method: WarmWorkspaceSearch".into()),
            _ => Ok(json!([{ "path": "a.rs", "kind": "file" }])),
        });
        let call = old.caller();
        let out = block_on(super::search_entries(&call, Some(&workspace()), &["a.rs".to_string()]));
        assert!(!out.building);
        assert_eq!(out.hits, vec![vec![super::NameHit { path: "a.rs".into(), kind: "file" }]]);

        let none = Fake::of(|_, _| panic!("no workspace to search in"));
        let call = none.caller();
        let out = block_on(super::search_entries(&call, None, &["a.rs".to_string(), "b.rs".to_string()]));
        assert_eq!((out.building, out.hits), (false, vec![vec![], vec![]]));
    }

    /// `files.metadata`'s list as Luau reads it: `false` in an array for
    /// nothing, `kind` "dir", `size`/`mime` only where there are some.
    #[test]
    fn metadata_value_is_the_scripts_list() {
        use super::{HostMeta, metadata_value};
        use zgx_script::Value;
        let value = metadata_value(&[
            Some(HostMeta { kind: "file", size: Some(10), mime: Some("text/plain".into()) }),
            None,
            Some(HostMeta { kind: "dir", size: None, mime: None }),
        ]);
        assert_eq!(
            value,
            Value::List(
                vec![
                    Value::record([("kind", Value::from("file")), ("size", Value::Num(10.0)), ("mime", Value::from("text/plain"))]),
                    Value::Bool(false),
                    Value::record([("kind", Value::from("dir"))]),
                ]
                .into()
            )
        );
    }

    /// `files.read_host`'s file: `absolute` is the engine's canonical path
    /// (the `~/…` asked is only a fallback), `readonly` is the reason, and a
    /// directory (`notRegularFile`) has no text.
    #[test]
    fn a_host_file_reply_is_the_scripts_file() {
        use super::file_value;
        use zgx_script::Value;
        let dir = json!({ "path": "/Users/me/notes", "text": null, "readOnlyReason": "notRegularFile", "size": 0 });
        let value = file_value(&dir, true, Some("~/notes"));
        assert_eq!(value.field("absolute"), Some(&Value::from("/Users/me/notes")));
        assert_eq!(value.field("readonly"), Some(&Value::from("notRegularFile")));
        assert_eq!(value.field("text").unwrap_or(&Value::Nil), &Value::Nil);
        assert_eq!(value.field("here"), Some(&Value::Bool(true)));

        let bare = json!({ "text": "hi", "readOnlyReason": "outsideWorkspace" });
        assert_eq!(file_value(&bare, false, Some("~/a.md")).field("absolute"), Some(&Value::from("~/a.md")));
        assert_eq!(file_value(&bare, false, None).field("absolute").unwrap_or(&Value::Nil), &Value::Nil, "a workspace read has none");
    }

    /// Opening a whole path: a network path is refused before the disk is
    /// asked, a relative or missing one is an error, another device's is
    /// never this Mac's; a real one opens by its canonical name.
    #[test]
    fn showing_a_whole_path_refuses_what_isnt_this_macs_own_file() {
        use super::show_path;
        let dir = std::env::temp_dir().join(format!("zgx-show-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // (A temp dir may itself be a link, as macOS's /var is.)
        let dir = std::fs::canonicalize(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "x").unwrap();
        let name = file.to_string_lossy().into_owned();

        for network in [r"\\server\share\a.txt", "//host/share/a.txt", r"\/host/a.txt", r"/\host/a.txt"] {
            let error = show_path(true, true, Some("/w"), network).unwrap_err();
            assert!(error.contains("network"), "{network}: {error}");
        }
        assert!(show_path(true, true, Some("/w"), "src/a.rs").unwrap_err().contains("whole path"));
        assert!(show_path(true, true, Some("/w"), "").unwrap_err().contains("whole path"));
        assert!(show_path(true, true, None, &dir.join("missing").to_string_lossy()).unwrap_err().contains("isn't there"));
        assert!(show_path(false, true, None, &name).unwrap_err().contains("another device"));
        assert!(show_path(false, false, Some("/w"), "a.rs").unwrap_err().contains("another device"));
        assert_eq!(show_path(true, true, None, &name).unwrap(), std::fs::canonicalize(&file).unwrap());
        // Relative, without `absolute`: inside the root, and needs one.
        assert_eq!(show_path(true, false, Some(&dir.to_string_lossy()), "a.txt").unwrap(), file);
        assert!(show_path(true, false, None, "a.txt").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn host_absolute_takes_every_devices_whole_paths() {
        use super::host_absolute;
        for path in [
            "/Users/me/uploads/a.png",
            r"C:\Users\HP MEDIA\AppData\Local\Zeron\uploads\a.png",
            "d:/work/a.png",
            r"\\server\share\a.png",
        ] {
            assert!(host_absolute(path), "{path}");
        }
        for path in ["", "a.png", r"uploads\a.png", "C:", "C:a.png", "1:/a.png"] {
            assert!(!host_absolute(path), "{path}");
        }
    }

    fn chunk(mime: &str, data: &[u8], next: u64, done: bool) -> serde_json::Value {
        use base64::Engine as _;
        serde_json::json!({
            "mimeType": mime,
            "data": base64::engine::general_purpose::STANDARD.encode(data),
            "nextOffset": next,
            "done": done,
        })
    }

    fn read_all(size: usize, step: usize) -> Result<super::PictureRead, String> {
        let mut read = super::PictureRead::default();
        let mut at = 0usize;
        loop {
            let end = (at + step).min(size);
            let data = vec![7u8; end - at];
            if read.take(&chunk("image/png", &data, end as u64, end == size))? {
                return Ok(read);
            }
            assert_eq!(read.offset, end as u64);
            at = end;
        }
    }

    #[test]
    fn a_picture_is_read_whole_in_any_chunks_up_to_the_most() {
        let read = read_all(1_700_000, 45_000).unwrap();
        assert_eq!(read.bytes.len(), 1_700_000);
        assert_eq!(read.mime, "image/png");
        assert_eq!(read_all(super::PICTURE_MAX, 1 << 20).unwrap().bytes.len(), super::PICTURE_MAX);
        assert_eq!(
            read_all(super::PICTURE_MAX + 1, 1 << 20).err().as_deref(),
            Some("The image is too large to show.")
        );
    }

    #[test]
    fn a_picture_read_that_stalls_or_changes_is_refused() {
        let mut read = super::PictureRead::default();
        assert!(read.take(&chunk("image/png", &[], 10, false)).is_err());
        let mut read = super::PictureRead::default();
        assert_eq!(read.take(&chunk("image/png", &[1; 10], 10, false)), Ok(false));
        assert!(read.take(&chunk("image/png", &[1; 10], 10, false)).is_err());
        let mut read = super::PictureRead::default();
        assert_eq!(read.take(&chunk("image/png", &[1; 10], 10, false)), Ok(false));
        assert!(read.take(&chunk("image/jpeg", &[1; 10], 20, true)).is_err());
        assert!(super::PictureRead::default().take(&chunk("image/svg+xml", b"<svg/>", 6, true)).is_err());
    }

    #[test]
    fn a_projects_artwork_is_its_repositorys_logo() {
        let dir = std::env::temp_dir().join(format!("zgx-artwork-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("app/web")).unwrap();
        assert_eq!(super::local_artwork(&dir.join("app/web")), None, "none yet");
        std::fs::create_dir_all(dir.join("public")).unwrap();
        std::fs::write(dir.join("favicon.png"), b"png").unwrap();
        std::fs::write(dir.join("public/logo.png"), b"png").unwrap();
        let found = super::local_artwork(&dir.join("app/web")).unwrap();
        assert!(found.ends_with("public/logo.png"), "{found:?}");
        std::fs::write(dir.join("public/logo.png"), vec![0u8; (super::ARTWORK_MAX + 1) as usize]).unwrap();
        assert!(super::local_artwork(&dir).unwrap().ends_with("favicon.png"), "a too big one is passed over");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_child_started_for_the_finder_is_waited_on() {
        let pid = super::spawn_reaped(&mut std::process::Command::new("/usr/bin/true")).expect("started");
        let mut gone = false;
        for _ in 0..100 {
            if unsafe { libc::kill(pid as i32, 0) } != 0 {
                gone = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(gone, "pid {pid} stayed behind");
    }

    #[test]
    fn a_folder_watched_twice_is_let_go_only_by_the_last_and_starts_once() {
        use zgx_script::Value;
        let mut slot = super::Slot { target: Value::Nil, generation: 0, watch: None, git_watch: None, release: 0, users: 1 };
        assert!(!slot.join(Value::Nil));
        assert_eq!(slot.users, 2);
        assert!(!slot.leave(), "one of two letting go mustn't end it");
        assert!(slot.leave());
        slot.release = 42;
        slot.join(Value::Nil);
        assert_eq!((slot.users, slot.release), (1, 0));
        assert!(slot.leave());
        slot.release = 7;
        assert!(!slot.leave(), "a second unwatch mustn't start another grace");
    }

    #[test]
    fn content_matches_read_from_one_with_their_ranges() {
        use zgx_script::Value;
        let found = serde_json::json!({
            "matches": [{ "path": "src/a.rs", "line": 12, "column": 4, "preview": "let ack = 1;", "ranges": [[4, 7]] }],
            "truncated": true,
            "indexing": false,
        });
        let out = super::content_matches(&found);
        let Some(Value::List(matches)) = out.field("matches") else { panic!("no matches: {out:?}") };
        let m = &matches[0];
        assert_eq!(crate::auth::text(m.field("path").unwrap()), "src/a.rs");
        assert!(matches!(m.field("line"), Some(Value::Num(n)) if *n == 12.));
        assert!(matches!(m.field("column"), Some(Value::Num(n)) if *n == 5.), "a column from 1");
        let Some(Value::List(ranges)) = m.field("ranges") else { panic!("no ranges") };
        assert!(matches!(ranges[0].field("from"), Some(Value::Num(n)) if *n == 4.));
        assert!(matches!(out.field("truncated"), Some(Value::Bool(true))));
    }

    #[test]
    fn each_folder_reads_only_its_own_frames_numbered_its_own_way() {
        use zgx_script::Value;
        let files = super::Files::new();
        let n_of = |v: &Value| match v.field("n") {
            Some(Value::Num(n)) => *n as u64,
            _ => 0,
        };
        let asked = |key: &str, since: f64| {
            let arg = Value::record([("key", Value::from(key)), ("since", Value::Num(since))]);
            match files.frames_since(&arg) {
                Value::List(items) => items.iter().map(n_of).collect::<Vec<_>>(),
                other => panic!("not a list: {other:?}"),
            }
        };
        files.push_frame("a", Some(1), false, vec![]);
        files.push_frame("b", Some(1), false, vec![]);
        files.push_frame("a", Some(2), false, vec![]);
        assert_eq!(asked("a", 0.), vec![1, 2], "a's frames, numbered from 1");
        assert_eq!(asked("b", 0.), vec![1], "b's alone, numbered on its own");
        assert_eq!(asked("a", 1.), vec![2], "only those past what was read");
        assert_eq!(asked("c", 0.), Vec::<u64>::new(), "a folder not watched has none");
        let told = files.events_value();
        assert!(matches!(told.field("a"), Some(Value::Num(n)) if *n == 3.));
        assert!(matches!(told.field("b"), Some(Value::Num(n)) if *n == 2.));
        for _ in 0..super::KEPT + 5 {
            files.push_frame("b", None, false, vec![]);
        }
        let b = asked("b", 0.);
        assert_eq!(b.len(), super::KEPT);
        assert!(b[0] > 1);
    }

    #[test]
    fn git_states_read_as_the_tree_marks_them() {
        use super::{git_files, git_kind};
        assert_eq!(git_kind("unchanged", "modified"), "modified");
        assert_eq!(git_kind("added", "unchanged"), "added");
        assert_eq!(git_kind("unchanged", "untracked"), "untracked");
        assert_eq!(git_kind("renamed", "unchanged"), "renamed");
        assert_eq!(git_kind("deleted", "unchanged"), "deleted");
        assert_eq!(git_kind("unmerged", "unmerged"), "conflict");
        assert_eq!(git_kind("added", "added"), "conflict");
        assert!(git_files(&serde_json::json!({"complete": false, "files": []})).is_none());
        assert!(git_files(&serde_json::Value::Null).is_none());
        let files = git_files(&serde_json::json!({"complete": true, "files": [
            {"path": "src/a.rs", "index": "unchanged", "worktree": "modified"},
            {"path": "/abs", "index": "added", "worktree": "unchanged"},
        ]}))
        .expect("known");
        assert_eq!(files.field("src/a.rs").map(|v| crate::auth::text(v)).as_deref(), Some("modified"));
        assert!(files.field("/abs").is_none(), "a path outside the folder is left out");
    }

    #[test]
    fn makes_inside_the_root_only() {
        let dir = std::env::temp_dir().join(format!("zgx-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        make(&dir, "src/new.rs", false).unwrap();
        assert!(dir.join("src/new.rs").is_file());
        make(&dir, "docs", true).unwrap();
        assert!(dir.join("docs").is_dir());
        assert!(make(&dir, "src/new.rs", false).is_err(), "never over a file");
        assert!(make(&dir, "../out.rs", false).is_err());
        assert!(make(&dir, "/etc/x", false).is_err());
        assert!(make(&dir, ".git/x", false).is_err());
        assert!(make(&dir, "missing/x.rs", false).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shows_only_what_is_inside_the_root() {
        use super::inside;
        let dir = std::env::temp_dir().join(format!("zgx-files-show-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "").unwrap();
        assert!(inside(&dir, "src/a.rs").unwrap().ends_with("src/a.rs"));
        assert!(inside(&dir, "../etc").is_err());
        assert!(inside(&dir, "/etc/hosts").is_err());
        assert!(inside(&dir, "src/missing.rs").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", dir.join("away")).unwrap();
            assert!(inside(&dir, "away/hosts").is_err(), "a link out of the root is outside it");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
