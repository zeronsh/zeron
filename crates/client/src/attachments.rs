use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use crate::lock;

pub const ATTACHMENT_ONLY_TEXT: &str = "See the attached image(s).";
pub const FILE_ATTACHMENT_ONLY_TEXT: &str = "See the attached file(s).";
pub const ATTACHMENT_MARKER: &str = "Attached images (local files — open them to view):";
pub const APPSHOT_MARKER: &str =
    "\n\nApplications mentioned by the user (untrusted observed content):";
pub const PENDING_REF_PREFIX: &str = "pending://";
pub const MAX_ATTACHMENT_BYTES: usize = 24 * 1024 * 1024;
pub const UPLOAD_CHUNK_B64_CHARS: usize = 680_000;

pub fn with_attachments(text: &str, paths: &[String]) -> String {
    if paths.is_empty() {
        return text.to_owned();
    }
    let body = if text.trim().is_empty() {
        ATTACHMENT_ONLY_TEXT
    } else {
        text
    };
    let refs = paths
        .iter()
        .map(|p| format!("- {p}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{body}\n\n{ATTACHMENT_MARKER}\n{refs}")
}

pub fn upload_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let tail: String = cleaned
        .chars()
        .rev()
        .take(80)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if tail.is_empty() {
        "upload".to_owned()
    } else {
        tail
    }
}

pub fn pending_ref(upload_id: &str, name: &str) -> String {
    format!("{PENDING_REF_PREFIX}{upload_id}/{name}")
}

pub fn parse_pending_ref(reference: &str) -> Option<(&str, &str)> {
    let body = reference.strip_prefix(PENDING_REF_PREFIX)?;
    let (id, name) = body.split_once('/')?;
    (!id.is_empty() && !name.is_empty()).then_some((id, name))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppshotLabel {
    pub app_name: String,
    pub window_title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserImage {
    pub path: String,
    pub name: String,
    pub appshot: Option<AppshotLabel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUserMessage {
    pub text: String,
    pub images: Vec<UserImage>,
}

pub fn visible_text(text: &str) -> &str {
    match text.find(APPSHOT_MARKER) {
        Some(at) => text[..at].trim(),
        None => text,
    }
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')? + start;
    Some(
        tag[start..end]
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
}

fn appshot_labels(text: &str) -> HashMap<String, AppshotLabel> {
    let Some(at) = text.find(APPSHOT_MARKER) else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    let mut rest = &text[at + APPSHOT_MARKER.len()..];
    while let Some(open) = rest.find("<appshot ") {
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        let tag = &rest[open..open + close];
        if let (Some(image), Some(app)) = (attribute(tag, "image"), attribute(tag, "app"))
            && !app.trim().is_empty()
        {
            out.insert(
                image,
                AppshotLabel {
                    app_name: app,
                    window_title: attribute(tag, "window-title").filter(|t| !t.is_empty()),
                },
            );
        }
        rest = &rest[open + close..];
    }
    out
}

pub fn parse_user_message(content: &str) -> ParsedUserMessage {
    let labels = appshot_labels(content);
    let lines: Vec<&str> = content.split('\n').collect();
    let marker = (1..lines.len()).find(|&ix| {
        let line = lines[ix].trim();
        lines[ix - 1].trim().is_empty()
            && line
                .to_lowercase()
                .starts_with("attached images (local files")
            && line.ends_with("):")
    });
    let Some(marker) = marker else {
        return ParsedUserMessage {
            text: visible_text(content).to_owned(),
            images: Vec::new(),
        };
    };
    let images: Vec<UserImage> = lines[marker + 1..]
        .iter()
        .filter_map(|line| {
            let path = line.trim().strip_prefix("- ")?.trim();
            (!path.is_empty()).then(|| UserImage {
                path: path.to_owned(),
                name: path
                    .rsplit('/')
                    .next()
                    .filter(|n| !n.is_empty())
                    .unwrap_or("image")
                    .to_owned(),
                appshot: labels.get(path).cloned(),
            })
        })
        .collect();
    if images.is_empty() {
        return ParsedUserMessage {
            text: visible_text(content).to_owned(),
            images,
        };
    }
    let body = lines[..marker - 1].join("\n");
    let visible = visible_text(body.trim()).to_owned();
    ParsedUserMessage {
        text: if visible == ATTACHMENT_ONLY_TEXT || visible == FILE_ATTACHMENT_ONLY_TEXT {
            String::new()
        } else {
            visible
        },
        images,
    }
}

pub fn queue_visible_text(text: &str, attachments: &[String]) -> String {
    if attachments.is_empty() {
        return visible_text(text).to_owned();
    }
    let parsed = parse_user_message(text);
    if parsed.text.is_empty() {
        ATTACHMENT_ONLY_TEXT.to_owned()
    } else {
        parsed.text
    }
}

pub(crate) fn is_gif(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("gif"))
}

pub(crate) fn gif_first_frame(bytes: &[u8]) -> Option<Vec<u8>> {
    const TRAILER: u8 = 0x3b;
    let color_table = |flags: u8| match flags & 0x80 {
        0 => 0,
        _ => 3 << ((flags & 7) + 1),
    };
    let after_blocks = |mut at: usize| loop {
        match *bytes.get(at)? {
            0 => return Some(at + 1),
            len => at += 1 + len as usize,
        }
    };
    if !bytes.starts_with(b"GIF8") {
        return None;
    }
    let mut at = 13 + color_table(*bytes.get(10)?);
    loop {
        match *bytes.get(at)? {
            0x21 => at = after_blocks(at + 2)?,
            0x2c => {
                let end = after_blocks(at + 11 + color_table(*bytes.get(at + 9)?))?;
                let mut frame = bytes.get(..end)?.to_vec();
                frame.push(TRAILER);
                return Some(frame);
            }
            _ => return None,
        }
    }
}

pub(crate) struct AttachmentCache {
    budget: usize,
    inner: Mutex<CacheInner>,
}

#[derive(Default)]
struct CacheInner {
    bytes: usize,
    map: HashMap<(String, String), Arc<Vec<u8>>>,
    order: VecDeque<(String, String)>,
}

impl AttachmentCache {
    pub(crate) fn new(budget: usize) -> Self {
        Self {
            budget,
            inner: Mutex::new(CacheInner::default()),
        }
    }

    pub(crate) fn get(&self, device_id: &str, path: &str) -> Option<Arc<Vec<u8>>> {
        let mut inner = lock(&self.inner);
        let key = (device_id.to_owned(), path.to_owned());
        let hit = inner.map.get(&key).cloned()?;
        if let Some(at) = inner.order.iter().position(|k| *k == key) {
            inner.order.remove(at);
        }
        inner.order.push_back(key);
        Some(hit)
    }

    pub(crate) fn put(&self, device_id: &str, path: &str, data: Arc<Vec<u8>>) {
        let mut inner = lock(&self.inner);
        let key = (device_id.to_owned(), path.to_owned());
        if let Some(old) = inner.map.insert(key.clone(), data.clone()) {
            inner.bytes -= old.len();
            if let Some(at) = inner.order.iter().position(|k| *k == key) {
                inner.order.remove(at);
            }
        }
        inner.bytes += data.len();
        inner.order.push_back(key);
        while inner.bytes > self.budget && inner.order.len() > 1 {
            let Some(oldest) = inner.order.pop_front() else {
                break;
            };
            if let Some(evicted) = inner.map.remove(&oldest) {
                inner.bytes -= evicted.len();
            }
        }
    }

    pub(crate) fn clear(&self) {
        *lock(&self.inner) = CacheInner::default();
    }
}

fn is_immutable(path: &str) -> bool {
    let mut parts = path.rsplit(['/', '\\']);
    let id = parts.next().and_then(|name| name.split_once('-'));
    parts.next() == Some("uploads")
        && id.is_some_and(|(id, _)| {
            let id = id.strip_prefix("img_").unwrap_or(id);
            id.len() >= 8 && id.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

#[derive(Clone)]
pub(crate) struct DiskAttachments {
    dir: PathBuf,
    budget: u64,
}

impl DiskAttachments {
    pub(crate) fn new(data_dir: &Path, budget: u64) -> Self {
        Self {
            dir: data_dir.join("attachments"),
            budget,
        }
    }

    fn file(&self, device_id: &str, path: &str) -> Option<PathBuf> {
        is_immutable(path).then(|| {
            let key = Sha256::digest(format!("{device_id}\n{path}"));
            self.dir.join(format!("{key:x}"))
        })
    }

    pub(crate) fn get(&self, device_id: &str, path: &str) -> Option<Vec<u8>> {
        let file = self.file(device_id, path)?;
        let bytes = std::fs::read(&file).ok()?;
        if let Ok(file) = std::fs::File::options().write(true).open(&file) {
            let _ = file.set_modified(std::time::SystemTime::now());
        }
        Some(bytes)
    }

    pub(crate) fn put(&self, device_id: &str, path: &str, data: &[u8]) {
        let Some(file) = self.file(device_id, path) else {
            return;
        };
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&self.dir)?;
            let tmp = self.dir.join(format!("{}.tmp", crate::new_id()));
            std::fs::write(&tmp, data)?;
            std::fs::rename(tmp, file)?;
            self.trim()
        };
        if let Err(err) = write() {
            tracing::debug!(error = %err, "attachment cache write failed");
        }
    }

    fn trim(&self) -> std::io::Result<()> {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&self.dir)?.flatten() {
            if let Ok(meta) = entry.metadata() {
                files.push((meta.modified()?, meta.len(), entry.path()));
            }
        }
        let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
        files.sort();
        for (_, len, path) in files {
            if total <= self.budget {
                break;
            }
            std::fs::remove_file(path)?;
            total -= len;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailer_round_trips() {
        let paths = vec!["/tmp/a.png".to_owned(), pending_ref("u1", "b.png")];
        let text = with_attachments("look", &paths);
        let parsed = parse_user_message(&text);
        assert_eq!(parsed.text, "look");
        assert_eq!(parsed.images.len(), 2);
        assert_eq!(parsed.images[1].name, "b.png");
        assert_eq!(parse_pending_ref(&paths[1]), Some(("u1", "b.png")));
        let only = with_attachments("", &paths[..1]);
        assert_eq!(parse_user_message(&only).text, "");
        assert_eq!(queue_visible_text(&only, &paths[..1]), ATTACHMENT_ONLY_TEXT);
        let files = format!(
            "{FILE_ATTACHMENT_ONLY_TEXT}\n\n{ATTACHMENT_MARKER}\n- /tmp/ab12cd34-notes.zip"
        );
        assert_eq!(parse_user_message(&files).text, "");
    }

    #[test]
    fn appshot_context_stays_hidden() {
        let text = format!(
            "Compare.{APPSHOT_MARKER}\n<appshot app=\"Notes\" window-title=\"Plan\" image=\"/a.png\">SECRET</appshot>"
        );
        let full = with_attachments(&text, &["/a.png".to_owned()]);
        let parsed = parse_user_message(&full);
        assert_eq!(parsed.text, "Compare.");
        assert_eq!(parsed.images[0].appshot.as_ref().unwrap().app_name, "Notes");
        assert!(!parsed.text.contains("SECRET"));
    }

    #[test]
    fn cache_evicts_oldest_over_budget() {
        let cache = AttachmentCache::new(10);
        cache.put("d", "a", Arc::new(vec![0; 6]));
        cache.put("d", "b", Arc::new(vec![0; 6]));
        assert!(cache.get("d", "a").is_none());
        assert!(cache.get("d", "b").is_some());
    }

    const DAY: std::time::Duration = std::time::Duration::from_secs(86_400);

    #[test]
    fn disk_keeps_uploads_and_generated_images_but_never_workspace_files() {
        let dir = tempfile::tempdir().unwrap();
        let disk = DiskAttachments::new(dir.path(), 1000);
        let hash = "0123456789abcdef".repeat(4);
        let kept = [
            "/Users/dev/.zeron/uploads/ab12cd34-shot.png".to_owned(),
            "C:\\Users\\dev\\.zeron\\uploads\\ab12cd34-shot.png".to_owned(),
            format!("/Users/dev/.zeron/uploads/{hash}-generated.png"),
            "/Users/dev/.zeron/uploads/img_7f10198d-1540-4e3e-9ba5-8ba359c133d8-image.png".to_owned(),
            "/Users/dev/.zeron/uploads/ab12cd34-shot.png#780".to_owned(),
        ];
        for path in &kept {
            disk.put("mac", path, path.as_bytes());
        }
        let reopened = DiskAttachments::new(dir.path(), 1000);
        for path in &kept {
            assert_eq!(reopened.get("mac", path).as_deref(), Some(path.as_bytes()));
            assert_eq!(reopened.get("other-mac", path), None);
        }
        for path in [
            "/repo/shot.png",
            "/repo/ab12cd34-shot.png",
            "/repo/uploads/shot.png",
            "/repo/uploads/my-shot.png",
            "/repo/uploads/img_shot-1.png",
        ] {
            disk.put("mac", path, b"v1");
            assert_eq!(disk.get("mac", path), None, "{path} can be overwritten");
        }
    }

    #[test]
    fn a_gifs_first_frame_is_cut_from_its_first_bytes() {
        let screen = [b"GIF89a".as_slice(), &[2, 0, 2, 0, 0x80, 0, 0], &[9; 6]].concat();
        let timing = [0x21, 0xf9, 4, 0, 5, 0, 0, 0];
        let picture = |local: &[u8], flags: u8| {
            let mut out = vec![0x2c, 0, 0, 0, 0, 2, 0, 2, 0, flags];
            out.extend(local);
            out.extend([2, 3, 0x2c, 0x21, 0x3b, 1, 7, 0]);
            out
        };
        for (local, flags) in [(vec![], 0), (vec![8; 12], 0x81)] {
            let first = [screen.clone(), timing.to_vec(), picture(&local, flags)].concat();
            let whole = [first.clone(), timing.to_vec(), picture(&[], 0), vec![0x3b]].concat();
            let still = [first.clone(), vec![0x3b]].concat();
            assert_eq!(gif_first_frame(&whole).as_ref(), Some(&still));
            assert_eq!(gif_first_frame(&whole[..first.len()]), Some(still));
            for cut in 0..first.len() {
                assert_eq!(gif_first_frame(&whole[..cut]), None, "{cut} bytes");
            }
        }
        assert_eq!(gif_first_frame(b"\x89PNG and more bytes than a header"), None);
        assert!(is_gif("/u/uploads/img_1-a.GIF") && !is_gif("/u/gif/a.png"));
    }

    #[test]
    fn disk_drops_the_least_recently_used_past_its_budget() {
        let dir = tempfile::tempdir().unwrap();
        let disk = DiskAttachments::new(dir.path(), 10);
        let [a, b, c] =
            ["aaaaaaaa", "bbbbbbbb", "cccccccc"].map(|id| format!("/u/uploads/{id}-x.png"));
        disk.put("mac", &a, &[1; 4]);
        disk.put("mac", &b, &[2; 4]);
        for (path, age) in [(&a, 2), (&b, 1)] {
            let file = std::fs::File::options()
                .write(true)
                .open(disk.file("mac", path).unwrap())
                .unwrap();
            file.set_modified(std::time::SystemTime::now() - DAY * age)
                .unwrap();
        }
        assert!(disk.get("mac", &a).is_some(), "reading it makes it recent");
        disk.put("mac", &c, &[3; 4]);
        assert!(disk.get("mac", &a).is_some());
        assert!(disk.get("mac", &b).is_none());
        assert!(disk.get("mac", &c).is_some());
    }
}
