use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Serialize;

use crate::EngineError;

const STAGING_TTL: Duration = Duration::from_secs(10 * 60);

pub const PENDING_REF_PREFIX: &str = "pending://";

pub fn is_pending_ref(path: &str) -> bool {
    path.starts_with(PENDING_REF_PREFIX)
}

pub fn pending_ref(upload_id: &str, file_name: &str) -> String {
    format!("{PENDING_REF_PREFIX}{upload_id}/{file_name}")
}

pub fn parse_pending_ref(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix(PENDING_REF_PREFIX)?;
    let (id, name) = rest.split_once('/')?;
    (!id.is_empty() && !name.is_empty()).then_some((id, name))
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentTransfer {
    pub upload_id: String,
    pub file_name: String,
}

pub fn rewrite_pending_ref(prompt: &str, reference: &str, absolute: &str) -> String {
    let attribute = |path: &str| format!("image=\"{}\"", xml_attribute_escape(path));
    prompt
        .replace(&attribute(reference), &attribute(absolute))
        .replace(reference, absolute)
}

fn xml_attribute_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\r' => escaped.push_str("&#13;"),
            '\n' => escaped.push_str("&#10;"),
            other => escaped.push(other),
        }
    }
    escaped
}

pub fn pending_refs_in(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let path = line.trim_start().strip_prefix("- ")?.trim();
            is_pending_ref(path).then(|| path.to_string())
        })
        .collect()
}
pub fn attachment_lines_in(text: &str) -> Vec<String> {
    let Some(at) = text.find("Attached images (local files") else {
        return Vec::new();
    };
    text[at..]
        .lines()
        .skip(1)
        .filter_map(|line| {
            let path = line.trim_start().strip_prefix("- ")?.trim();
            (!path.is_empty()).then(|| path.to_string())
        })
        .collect()
}

fn foreign_file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn is_upload_name(name: &str) -> bool {
    let Some((id8, rest)) = name.split_once('-') else {
        return false;
    };
    id8.len() == 8
        && id8.chars().all(|c| c.is_ascii_alphanumeric())
        && !rest.is_empty()
        && sanitize(name) == name
}

pub const ASK_IMAGE_MAX_BYTES: u64 = 15 * 1024 * 1024;
const IMAGE_EXTS_ASK: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const READ_CHUNK_BYTES: u64 = 45_000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentChunk {
    pub name: String,
    pub mime_type: String,
    pub data: String,
    pub next_offset: u64,
    pub done: bool,
}

struct UploadsInner {
    dir: PathBuf,
    tmp: PathBuf,
    read_only_roots: std::sync::RwLock<Vec<PathBuf>>,
}

#[derive(Clone)]
pub struct Uploads {
    inner: Arc<UploadsInner>,
}

impl Uploads {
    pub fn new(data_dir: &Path) -> Self {
        Self::from_root(&data_dir.join("uploads"))
    }

    pub fn from_root(dir: &Path) -> Self {
        Self::from_root_with_fallback(dir, None)
    }

    pub fn from_root_with_fallback(dir: &Path, legacy_read_root: Option<&Path>) -> Self {
        Self {
            inner: Arc::new(UploadsInner {
                tmp: dir.join("tmp"),
                dir: dir.to_path_buf(),
                read_only_roots: std::sync::RwLock::new(
                    legacy_read_root
                        .into_iter()
                        .map(Path::to_path_buf)
                        .collect(),
                ),
            }),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.inner.dir
    }

    pub fn add_read_only_root(&self, root: &Path) {
        let mut roots = self
            .inner
            .read_only_roots
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !roots.iter().any(|r| r == root) {
            roots.push(root.to_path_buf());
        }
    }

    pub fn append(&self, upload_id: &str, data: &str, seq: Option<u64>) -> Result<(), EngineError> {
        let dir = self.staging_dir(upload_id)?;
        if (data.len() as u64).saturating_mul(3) / 4 > MAX_BYTES {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(EngineError::Other("Upload too large".into()));
        }
        self.sweep();
        std::fs::create_dir_all(&dir)?;
        let at = match seq {
            Some(seq) => seq,
            None => next_free_seq(&dir)?,
        };
        if at > 1_000_000 {
            return Err(EngineError::Other("Invalid chunk index".into()));
        }
        let staged: u64 = chunk_files(&dir)?
            .iter()
            .filter(|(seq, _)| *seq != at)
            .map(|(_, path)| std::fs::metadata(path).map(|m| m.len()).unwrap_or(0))
            .sum();
        if staged
            .saturating_add(data.len() as u64)
            .saturating_mul(3)
            / 4
            > MAX_BYTES
        {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(EngineError::Other("Upload too large".into()));
        }
        std::fs::write(dir.join(format!("{at:06}.b64")), data)?;
        Ok(())
    }

    pub fn commit(&self, upload_id: &str, file_name: &str) -> Result<String, EngineError> {
        let dir = self.staging_dir(upload_id)?;
        let mut parts = chunk_files(&dir)?;
        if parts.is_empty() {
            return Err(EngineError::Other("Unknown or expired upload".into()));
        }
        parts.sort_by_key(|(seq, _)| *seq);
        for (i, (seq, _)) in parts.iter().enumerate() {
            if *seq != i as u64 {
                return Err(EngineError::Other("Upload is missing a chunk".into()));
            }
        }
        std::fs::create_dir_all(&self.inner.dir)?;
        std::fs::create_dir_all(&self.inner.tmp)?;
        let name = sanitize(file_name);
        let id8: String = upload_id.chars().take(8).collect();
        let path = self.inner.dir.join(format!("{id8}-{name}"));
        let part = self.inner.tmp.join(format!("{upload_id}.commit"));

        let result = decode_chunks_to_file(&parts, &part, MAX_BYTES);
        if let Err(err) = result {
            let _ = std::fs::remove_file(&part);
            if matches!(err, DecodeUploadError::TooLarge) {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(EngineError::Other("Upload too large".into()));
            }
            return Err(err.into_engine_error());
        }
        #[cfg(windows)]
        let _ = std::fs::remove_file(&path);
        if let Err(err) = std::fs::rename(&part, &path) {
            let _ = std::fs::remove_file(&part);
            return Err(err.into());
        }
        let _ = std::fs::remove_dir_all(&dir);
        Ok(path.to_string_lossy().to_string())
    }

    pub fn commit_fetched(
        &self,
        upload_id: &str,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<String, EngineError> {
        self.staging_dir(upload_id)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(EngineError::Other("Upload too large".into()));
        }
        std::fs::create_dir_all(&self.inner.dir)?;
        std::fs::create_dir_all(&self.inner.tmp)?;
        let target = self.pending_target(upload_id, file_name);
        let part = self.inner.tmp.join(format!("{upload_id}.fetched"));
        std::fs::write(&part, bytes)?;
        std::fs::rename(&part, &target)?;
        Ok(target.to_string_lossy().to_string())
    }

    pub fn pending_target(&self, upload_id: &str, file_name: &str) -> PathBuf {
        let id8: String = upload_id.chars().take(8).collect();
        let id8 = sanitize(&id8);
        self.inner
            .dir
            .join(format!("{id8}-{}", sanitize(file_name)))
    }

    pub fn local_copy(&self, path: &str) -> Option<String> {
        if is_pending_ref(path) || Path::new(path).is_file() {
            return None;
        }
        let name = foreign_file_name(path);
        if !is_upload_name(name) {
            return None;
        }
        let read_roots = self
            .inner
            .read_only_roots
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        std::iter::once(self.inner.dir.clone())
            .chain(read_roots)
            .map(|root| root.join(name))
            .find(|candidate| candidate.is_file())
            .map(|found| found.to_string_lossy().to_string())
    }

    pub fn localize(&self, path: &str) -> Option<String> {
        if is_pending_ref(path) {
            return self.resolve_pending(path);
        }
        self.local_copy(path)
    }

    pub fn resolve_pending(&self, path: &str) -> Option<String> {
        let (upload_id, file_name) = parse_pending_ref(path)?;
        let target = self.pending_target(upload_id, file_name);
        target
            .is_file()
            .then(|| target.to_string_lossy().to_string())
    }

    pub fn read_chunk(
        &self,
        path: &str,
        offset: u64,
        extra_roots: &[PathBuf],
    ) -> Result<AttachmentChunk, EngineError> {
        use std::io::{Read, Seek};
        let file = self.inspect(path, extra_roots)?;
        let size = file.size;
        let start = offset.min(size);
        let next_offset = (start + READ_CHUNK_BYTES).min(size);
        let mut buf = vec![0u8; (next_offset - start) as usize];
        let mut handle = std::fs::File::open(&file.resolved)?;
        handle.seek(std::io::SeekFrom::Start(start))?;
        let mut read = 0usize;
        while read < buf.len() {
            let n = handle.read(&mut buf[read..])?;
            if n == 0 {
                break;
            }
            read += n;
        }
        buf.truncate(read);
        Ok(AttachmentChunk {
            name: file.name,
            mime_type: file.mime_type,
            data: BASE64.encode(&buf),
            next_offset,
            done: next_offset >= size,
        })
    }

    fn staging_dir(&self, upload_id: &str) -> Result<PathBuf, EngineError> {
        let ok = !upload_id.is_empty()
            && upload_id.len() <= 64
            && upload_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if !ok {
            return Err(EngineError::Other("Invalid upload id".into()));
        }
        Ok(self.inner.tmp.join(upload_id))
    }

    fn sweep(&self) {
        let Ok(entries) = std::fs::read_dir(&self.inner.tmp) else {
            return;
        };
        for entry in entries.flatten() {
            let newest = std::fs::read_dir(entry.path())
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|f| f.metadata().ok()?.modified().ok())
                .max();
            let newest = newest.or_else(|| entry.metadata().ok()?.modified().ok());
            let expired = match newest {
                Some(at) => at.elapsed().map(|age| age > STAGING_TTL).unwrap_or(false),
                None => false,
            };
            if expired {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    fn inspect(&self, path: &str, extra_roots: &[PathBuf]) -> Result<InspectedFile, EngineError> {
        let outside = || EngineError::Other("Attachment is outside the upload cache".into());
        let resolved_ref;
        let path = if is_pending_ref(path) {
            resolved_ref = self.resolve_pending(path).ok_or_else(outside)?;
            resolved_ref.as_str()
        } else if let Some(local) = self.local_copy(path) {
            resolved_ref = local;
            resolved_ref.as_str()
        } else {
            path
        };
        let read_roots = self
            .inner
            .read_only_roots
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let roots: Vec<&Path> = std::iter::once(self.inner.dir.as_path())
            .chain(read_roots.iter().map(PathBuf::as_path))
            .chain(extra_roots.iter().map(PathBuf::as_path))
            .collect();
        let resolved = jail(path, &roots).ok_or_else(outside)?;
        let meta = std::fs::metadata(&resolved)?;
        if !meta.is_file() {
            return Err(EngineError::Other("Attachment is not a file".into()));
        }
        if meta.len() > MAX_BYTES {
            return Err(EngineError::Other("Attachment is too large".into()));
        }
        let mime_type = match mime_by_ext(&resolved) {
            Some(mime) => mime,
            None if std::fs::canonicalize(&self.inner.dir)
                .is_ok_and(|uploads| resolved.starts_with(uploads)) =>
            {
                "application/octet-stream"
            }
            None => {
                return Err(EngineError::Other(
                    "Attachment is not a supported image".into(),
                ));
            }
        };
        Ok(InspectedFile {
            name: resolved
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "attachment".into()),
            mime_type: mime_type.to_string(),
            size: meta.len(),
            resolved,
        })
    }
}

struct InspectedFile {
    resolved: PathBuf,
    name: String,
    mime_type: String,
    size: u64,
}

enum DecodeUploadError {
    TooLarge,
    InvalidBase64(String),
    Io(std::io::Error),
}

impl DecodeUploadError {
    fn into_engine_error(self) -> EngineError {
        match self {
            Self::TooLarge => EngineError::Other("Upload too large".into()),
            Self::InvalidBase64(msg) => EngineError::Other(format!("upload is not valid base64: {msg}")),
            Self::Io(err) => err.into(),
        }
    }
}

impl From<std::io::Error> for DecodeUploadError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

fn decode_chunks_to_file(
    parts: &[(u64, PathBuf)],
    dest: &Path,
    max_bytes: u64,
) -> Result<(), DecodeUploadError> {
    use std::io::Write as _;

    const DECODE_SLICE: usize = 64 * 1024;
    let file = std::fs::File::create(dest)?;
    let mut writer = std::io::BufWriter::with_capacity(64 * 1024, file);
    let mut carry = Vec::<u8>::with_capacity(4);
    let mut decoded = Vec::<u8>::with_capacity((DECODE_SLICE / 4) * 3);
    let mut written = 0u64;
    let mut saw_padding = false;

    let mut decode_quantum_slice = |slice: &[u8]| -> Result<(), DecodeUploadError> {
        decoded.clear();
        BASE64
            .decode_vec(slice, &mut decoded)
            .map_err(|e| DecodeUploadError::InvalidBase64(e.to_string()))?;
        written = written.saturating_add(decoded.len() as u64);
        if written > max_bytes {
            return Err(DecodeUploadError::TooLarge);
        }
        writer.write_all(&decoded)?;
        Ok(())
    };

    for (_, path) in parts {
        let text = std::fs::read_to_string(path)?;
        let mut bytes = text.trim().as_bytes();
        if bytes.is_empty() {
            continue;
        }
        if saw_padding {
            return Err(DecodeUploadError::InvalidBase64(
                "trailing data after padding".into(),
            ));
        }
        if !carry.is_empty() {
            let need = (4 - carry.len()).min(bytes.len());
            carry.extend_from_slice(&bytes[..need]);
            bytes = &bytes[need..];
            if carry.len() == 4 {
                if carry.ends_with(b"=") {
                    saw_padding = true;
                }
                decode_quantum_slice(&carry)?;
                carry.clear();
                if saw_padding && !bytes.is_empty() {
                    return Err(DecodeUploadError::InvalidBase64(
                        "trailing data after padding".into(),
                    ));
                }
            }
        }
        let full = (bytes.len() / 4) * 4;
        let rest = &bytes[full..];
        for piece in bytes[..full].chunks(DECODE_SLICE) {
            if saw_padding {
                return Err(DecodeUploadError::InvalidBase64(
                    "trailing data after padding".into(),
                ));
            }
            if piece.ends_with(b"=") {
                saw_padding = true;
            }
            decode_quantum_slice(piece)?;
        }
        if !rest.is_empty() {
            if saw_padding {
                return Err(DecodeUploadError::InvalidBase64(
                    "trailing data after padding".into(),
                ));
            }
            carry.extend_from_slice(rest);
        }
    }
    if !carry.is_empty() {
        decoded.clear();
        BASE64
            .decode_vec(&carry, &mut decoded)
            .map_err(|e| DecodeUploadError::InvalidBase64(e.to_string()))?;
    }
    writer.flush()?;
    Ok(())
}

fn jail(path: &str, roots: &[&Path]) -> Option<PathBuf> {
    let requested = lexical_components(Path::new(path))?;
    let lexically_allowed = roots.iter().any(|root| {
        let canonical = std::fs::canonicalize(root).ok();
        [Some(*root), canonical.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(lexical_components)
            .any(|root| requested.len() > root.len() && requested.starts_with(&root))
    });
    if !lexically_allowed {
        return None;
    }
    let resolved = std::fs::canonicalize(path).ok()?;
    roots
        .iter()
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .any(|root| resolved.starts_with(&root) && resolved != root)
        .then_some(resolved)
}

fn jail_without_links(path: &str, root: &Path) -> Option<PathBuf> {
    let requested = lexical_components(Path::new(path))?;
    let canonical_root = std::fs::canonicalize(root).ok()?;
    let depth = [root, canonical_root.as_path()]
        .into_iter()
        .filter_map(lexical_components)
        .find(|root| requested.len() > root.len() && requested.starts_with(root))?
        .len();
    let mut walked = canonical_root.clone();
    for name in &requested[depth..] {
        #[cfg(windows)]
        if is_windows_device_name(name) {
            return None;
        }
        walked.push(name);
        if std::fs::symlink_metadata(&walked)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
    }
    let resolved = std::fs::canonicalize(&walked).ok()?;
    (resolved.starts_with(&canonical_root) && resolved != canonical_root).then_some(resolved)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_windows_device_name(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    let stem = name
        .split(['.', ':'])
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix).is_some_and(|n| {
            let mut chars = n.chars();
            chars
                .next()
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
                && chars.next().is_none()
        })
    };
    matches!(stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || numbered("COM")
        || numbered("LPT")
}

pub fn read_chat_image_chunk(
    path: &str,
    offset: u64,
    root: &Path,
) -> Result<AttachmentChunk, EngineError> {
    use std::io::{Read, Seek};
    let refused = |why: &str| EngineError::Other(why.into());
    let resolved = jail_without_links(path, root)
        .ok_or_else(|| refused("Image is outside the chat's folder, or behind a link"))?;
    let meta = std::fs::metadata(&resolved)?;
    if !meta.is_file() {
        return Err(refused("Image is not a file"));
    }
    if meta.len() > zeron_proto::IMAGE_MAX_BYTES as u64 {
        return Err(refused("Image is too large"));
    }
    let mime_type = mime_by_ext(&resolved)
        .filter(|mime| {
            matches!(
                *mime,
                "image/png" | "image/jpeg" | "image/webp" | "image/gif"
            )
        })
        .ok_or_else(|| refused("Not a PNG, JPEG, WebP, or GIF image"))?;
    let mut file = std::fs::File::open(&resolved)?;
    let mut head = Vec::with_capacity(12);
    (&mut file).take(12).read_to_end(&mut head)?;
    if raster_signature(&head).map(|(_, mime)| mime) != Some(mime_type) {
        return Err(refused("Image content doesn't match its name"));
    }
    let size = meta.len();
    let start = offset.min(size);
    let next_offset = (start + READ_CHUNK_BYTES).min(size);
    file.seek(std::io::SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity((next_offset - start) as usize);
    file.take(next_offset - start).read_to_end(&mut buf)?;
    Ok(AttachmentChunk {
        name: resolved
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "image".into()),
        mime_type: mime_type.to_string(),
        data: BASE64.encode(&buf),
        next_offset,
        done: next_offset >= size,
    })
}

fn lexical_components(path: &Path) -> Option<Vec<std::ffi::OsString>> {
    use std::path::{Component, Prefix};
    if !path.is_absolute() {
        return None;
    }
    let mut out: Vec<std::ffi::OsString> = Vec::new();
    let mut anchor = 0;
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
                    out.push(format!("{}:", drive.to_ascii_uppercase() as char).into());
                    anchor = out.len();
                }
                _ => return None,
            },
            Component::RootDir => {
                out.push(std::path::MAIN_SEPARATOR_STR.into());
                anchor = out.len();
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if out.len() > anchor {
                    out.pop();
                }
            }
            Component::Normal(name) => {
                #[cfg(windows)]
                out.push(name.to_string_lossy().to_lowercase().into());
                #[cfg(not(windows))]
                out.push(name.to_os_string());
            }
        }
    }
    Some(out)
}

fn chunk_files(dir: &Path) -> Result<Vec<(u64, PathBuf)>, EngineError> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(Vec::new());
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let seq = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<u64>().ok());
        if let Some(seq) = seq
            && path.extension().and_then(|e| e.to_str()) == Some("b64")
        {
            files.push((seq, path));
        }
    }
    Ok(files)
}

fn next_free_seq(dir: &Path) -> Result<u64, EngineError> {
    Ok(chunk_files(dir)?
        .iter()
        .map(|(seq, _)| seq + 1)
        .max()
        .unwrap_or(0))
}

fn sanitize(file_name: &str) -> String {
    let base = Path::new(file_name)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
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
        "upload".into()
    } else {
        tail
    }
}

fn mime_by_ext(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "bmp" => Some("image/bmp"),
        "tif" | "tiff" => Some("image/tiff"),
        "avif" => Some("image/avif"),
        "heic" => Some("image/heic"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_asks_picture_is_kept_in_the_store_from_inside_its_folder_only() {
        let store = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        // The store reached through a link (as macOS' `/var` is, or a
        // Windows short name): what is kept is named by its real path.
        #[cfg(unix)]
        let root = {
            let link = elsewhere.path().join("store-link");
            std::os::unix::fs::symlink(store.path(), &link).unwrap();
            link
        };
        #[cfg(not(unix))]
        let root = store.path().to_path_buf();
        let uploads = Uploads::from_root(&root);
        let png = b"\x89PNG\r\n\x1a\nrest".to_vec();
        std::fs::create_dir_all(work.path().join("shots")).unwrap();
        std::fs::write(work.path().join("shots/tag.png"), &png).unwrap();
        std::fs::write(work.path().join("fake.png"), b"not a png").unwrap();
        std::fs::write(work.path().join("notes.txt"), b"x").unwrap();
        std::fs::write(elsewhere.path().join("out.png"), &png).unwrap();
        let cwd = Some(work.path());
        let stored = uploads.store_ask_image("shots/tag.png", cwd).unwrap();
        assert!(Path::new(&stored).starts_with(std::fs::canonicalize(store.path()).unwrap()), "{stored}");
        assert!(stored.ends_with("-tag.png"));
        assert_eq!(std::fs::read(&stored).unwrap(), png);
        // Again: the same file, not a copy.
        assert_eq!(uploads.store_ask_image(work.path().join("shots/tag.png").to_str().unwrap(), cwd).unwrap(), stored);
        // Already stored: where it is.
        assert_eq!(uploads.store_ask_image(&stored, None).unwrap(), stored);
        // Outside its folder, not a picture, or a picture in name only: refused.
        assert!(uploads.store_ask_image(elsewhere.path().join("out.png").to_str().unwrap(), cwd).is_err());
        assert!(uploads.store_ask_image("../out.png", cwd).is_err());
        assert!(uploads.store_ask_image("notes.txt", cwd).is_err());
        assert!(uploads.store_ask_image("fake.png", cwd).is_err());
        assert!(uploads.store_ask_image("missing.png", cwd).is_err());
        // Named by its bytes: another picture of the same name is another
        // file, and neither overwrites the other.
        let png2 = b"\x89PNG\r\n\x1a\nother".to_vec();
        std::fs::create_dir_all(work.path().join("b")).unwrap();
        std::fs::write(work.path().join("b/tag.png"), &png2).unwrap();
        let other = uploads.store_ask_image("b/tag.png", cwd).unwrap();
        assert_ne!(other, stored);
        assert_eq!(std::fs::read(&other).unwrap(), png2);
        assert_eq!(std::fs::read(&stored).unwrap(), png);
        let name = Path::new(&stored).file_name().unwrap().to_str().unwrap().to_owned();
        assert!(is_upload_name(&name), "{name}");
        // Over the cap: refused, read no further than it.
        let big = work.path().join("big.png");
        let mut bytes = png.clone();
        bytes.resize(ASK_IMAGE_MAX_BYTES as usize + 1, 0);
        std::fs::write(&big, &bytes).unwrap();
        assert!(uploads.store_ask_image("big.png", cwd).is_err());
        // A link inside the folder to a picture outside it: not followed.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(elsewhere.path().join("out.png"), work.path().join("link.png")).unwrap();
            assert!(uploads.store_ask_image("link.png", cwd).is_err());
            std::os::unix::fs::symlink(elsewhere.path(), work.path().join("dir")).unwrap();
            assert!(uploads.store_ask_image("dir/out.png", cwd).is_err());
        }
    }

    #[test]
    fn visual_assets_sit_beside_the_script_and_leave_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());
        let assets = vec![
            ("prism.glb".to_owned(), b"glb".to_vec()),
            ("sky.hdr".to_owned(), b"hdr".to_vec()),
        ];
        uploads.store_visual_assets("v:abc", &assets).unwrap();
        let script = uploads
            .store_visual("v:abc", "return ui.text 'hi'")
            .unwrap();
        let stem = script.strip_suffix("-visual.luau").unwrap();
        let names: Vec<String> =
            serde_json::from_slice(&std::fs::read(format!("{stem}-assets.json")).unwrap()).unwrap();
        assert_eq!(names, ["prism.glb", "sky.hdr"]);
        assert_eq!(
            std::fs::read(format!("{stem}-asset-sky.hdr")).unwrap(),
            b"hdr"
        );
        uploads.remove_visual("v:abc");
        assert_eq!(std::fs::read_dir(uploads.dir()).unwrap().count(), 0);
    }

    fn encoded(width: u32, height: u32, format: image::ImageFormat) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(width, height)
            .write_to(&mut bytes, format)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn shown_images_are_sniffed_and_stored_under_their_id() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());
        let png = encoded(3, 2, image::ImageFormat::Png);
        let image = uploads
            .store_shown_image("img:abc", "../shots/before fold.png", &png)
            .unwrap();
        assert!(image.path.ends_with("img_abc-image.png"), "{}", image.path);
        assert_eq!(std::fs::read(&image.path).unwrap(), png);
        assert_eq!(image.name, "before_fold.png");
        assert_eq!(image.mime_type, "image/png");
        let jpeg = uploads
            .store_shown_image(
                "img:def",
                "photo.png",
                &encoded(3, 2, image::ImageFormat::Jpeg),
            )
            .unwrap();
        assert!(jpeg.path.ends_with("-image.jpg") && jpeg.mime_type == "image/jpeg");
        let refuse = |bytes: &[u8]| {
            uploads
                .store_shown_image("img:ghi", "notes.png", bytes)
                .unwrap_err()
                .to_string()
        };
        let error = refuse(b"plain text");
        assert!(error.contains("not a PNG"), "{error}");
        let error = refuse(b"\x89PNG\r\n\x1a\ntruncated");
        assert!(error.contains("unreadable png image"), "{error}");
        let error = refuse(&encoded(4097, 1, image::ImageFormat::Png));
        assert!(
            error.contains("a 4097x1 image") && error.contains("downscale"),
            "{error}"
        );
        assert_eq!(std::fs::read_dir(uploads.dir()).unwrap().count(), 2);
    }

    #[test]
    fn sanitize_names() {
        assert_eq!(sanitize("../../etc/passwd"), "passwd");
        assert_eq!(sanitize("my photo (1).png"), "my_photo__1_.png");
        assert_eq!(sanitize(""), "upload");
    }

    #[test]
    fn sweep_spares_a_fresh_empty_staging_dir() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());
        let racing = dir.path().join("tmp").join("upload-racing");
        std::fs::create_dir_all(&racing).unwrap();

        uploads.append("upload-other", "aGk=", Some(0)).unwrap();
        assert!(racing.exists(), "fresh empty staging dir was reclaimed");

        let stale = std::time::SystemTime::now() - (STAGING_TTL + Duration::from_secs(60));
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x02000000).access_mode(0x100);
        }
        options.open(&racing).unwrap().set_modified(stale).unwrap();
        uploads.append("upload-other", "aGk=", Some(0)).unwrap();
        assert!(
            !racing.exists(),
            "abandoned empty staging dir must be swept"
        );
    }

    #[test]
    fn commit_assembles_chunks_into_a_durable_file() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());
        uploads
            .append("upload-1", &BASE64.encode(b"local"), Some(0))
            .unwrap();

        let path = uploads.commit("upload-1", "image.png").unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"local");
        assert!(!dir.path().join("tmp").join("upload-1").exists());
    }

    #[test]
    fn commit_streams_chunks_across_unaligned_base64_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());
        let payload: Vec<u8> = (0..200_000).map(|i| (i % 251) as u8).collect();
        let encoded = BASE64.encode(&payload);

        // Split deliberately at non-multiple-of-4 offsets with surrounding whitespace.
        let cuts = [0, 5, 7, 100_003, encoded.len()];
        for (seq, window) in cuts.windows(2).enumerate() {
            let chunk = format!("  {}\n", &encoded[window[0]..window[1]]);
            uploads
                .append("stream-1", &chunk, Some(seq as u64))
                .unwrap();
        }

        let path = uploads.commit("stream-1", "blob.bin").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), payload);
        assert!(!dir.path().join("tmp").join("stream-1").exists());
        assert!(!dir.path().join("tmp").join("stream-1.commit").exists());
    }

    #[test]
    fn commit_rejects_trailing_data_after_padding_and_oversized_decode() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());

        uploads.append("bad-pad", "SGVsbG8=", Some(0)).unwrap();
        uploads.append("bad-pad", "AAAA", Some(1)).unwrap();
        assert!(uploads.commit("bad-pad", "a.bin").is_err());
        assert!(!dir.path().join("tmp").join("bad-pad.commit").exists());

        uploads.append("bad-len", "SGV", Some(0)).unwrap();
        assert!(uploads.commit("bad-len", "a.bin").is_err());
        assert!(!dir.path().join("tmp").join("bad-len.commit").exists());

        // Single chunk over MAX_BYTES is rejected before writing staging files.
        let huge = "A".repeat(((MAX_BYTES as usize) * 4 / 3) + 16);
        assert!(uploads.append("too-big", &huge, Some(0)).is_err());
        assert!(!dir.path().join("tmp").join("too-big").exists());

        // Streaming decoder enforces exact byte limit and cleans up on error.
        let chunk_file = dir.path().join("c0.b64");
        std::fs::write(&chunk_file, BASE64.encode(b"0123456789")).unwrap();
        let dest = dir.path().join("out.bin");
        let err = decode_chunks_to_file(&[(0, chunk_file)], &dest, 8);
        assert!(matches!(err, Err(DecodeUploadError::TooLarge)));
    }

    #[test]
    fn pending_refs_round_trip_and_resolve_after_commit() {
        assert_eq!(
            pending_ref("abcd1234-rest", "my photo (1).png"),
            "pending://abcd1234-rest/my photo (1).png"
        );
        assert_eq!(
            parse_pending_ref("pending://abcd1234-rest/my photo (1).png"),
            Some(("abcd1234-rest", "my photo (1).png"))
        );
        assert_eq!(parse_pending_ref("pending://no-slash"), None);
        assert_eq!(parse_pending_ref("/tmp/plain.png"), None);

        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());
        let r = pending_ref("abcd1234-rest", "my photo (1).png");
        assert_eq!(uploads.resolve_pending(&r), None);
        uploads
            .append("abcd1234-rest", &BASE64.encode(b"img"), Some(0))
            .unwrap();
        let committed = uploads.commit("abcd1234-rest", "my photo (1).png").unwrap();
        assert_eq!(uploads.resolve_pending(&r), Some(committed));
    }

    fn committed_here(uploads: &Uploads) -> String {
        uploads
            .append(
                "2fbd2b3b-9c1e",
                &BASE64.encode(b"\x89PNG\r\n\x1a\n"),
                Some(0),
            )
            .unwrap();
        uploads.commit("2fbd2b3b-9c1e", "image.png").unwrap()
    }

    #[test]
    fn another_users_windows_path_finds_this_devices_copy() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::new(dir.path());
        let here = committed_here(&uploads);
        let theirs = r"C:\Users\ADMIN\AppData\Local\Zeron\uploads\2fbd2b3b-image.png";
        assert_eq!(uploads.local_copy(theirs), Some(here.clone()));
        assert_eq!(uploads.localize(theirs), Some(here.clone()));
        let other = "/Users/someone/.zeron/uploads/2fbd2b3b-image.png";
        assert_eq!(uploads.local_copy(other), Some(here.clone()));
        let mixed = "C:/Users/ADMIN/AppData/Local/Zeron/uploads/2fbd2b3b-image.png";
        assert_eq!(uploads.local_copy(mixed), Some(here));
    }

    #[test]
    fn a_path_that_reads_here_or_isnt_an_upload_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::new(dir.path());
        let here = committed_here(&uploads);
        assert_eq!(uploads.local_copy(&here), None, "already this device's");
        assert_eq!(
            uploads.local_copy(r"C:\Users\ADMIN\Pictures\image.png"),
            None
        );
        assert_eq!(
            uploads.local_copy(r"C:\Users\ADMIN\uploads\0badf00d-image.png"),
            None
        );
        assert_eq!(
            uploads.local_copy(r"C:\Users\ADMIN\uploads\2fbd2b3b-image (1).png"),
            None
        );
        assert_eq!(uploads.local_copy(r"C:\x\..\2fbd2b3b-image.png\.."), None);
    }

    #[test]
    fn another_users_path_reads_back_from_this_devices_copy() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::new(dir.path());
        committed_here(&uploads);
        let theirs = r"C:\Users\ADMIN\AppData\Local\Zeron\uploads\2fbd2b3b-image.png";
        let chunk = uploads.read_chunk(theirs, 0, &[]).unwrap();
        assert_eq!(chunk.name, "2fbd2b3b-image.png");
        assert_eq!(BASE64.decode(chunk.data).unwrap(), b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn attachment_lines_are_every_listed_path() {
        let text = "Look\n\nAttached images (local files — open them to view):\n- C:\\Users\\ADMIN\\uploads\\2fbd2b3b-image.png\n- pending://u2/c.png";
        assert_eq!(
            attachment_lines_in(text),
            vec![
                "C:\\Users\\ADMIN\\uploads\\2fbd2b3b-image.png".to_string(),
                "pending://u2/c.png".to_string()
            ]
        );
        assert!(attachment_lines_in("- a list item with no trailer").is_empty());
    }

    #[test]
    fn a_capture_attribute_and_the_trailer_each_get_their_own_spelling() {
        let reference = "pending://u1/a&b.png";
        let prompt = "look\n\n<appshot app=\"Notes\" image=\"pending://u1/a&amp;b.png\">\nbody\n</appshot>\n\n- pending://u1/a&b.png";
        assert_eq!(
            rewrite_pending_ref(prompt, reference, "/home/o'neil/u1-a_b.png"),
            "look\n\n<appshot app=\"Notes\" image=\"/home/o&apos;neil/u1-a_b.png\">\nbody\n</appshot>\n\n- /home/o'neil/u1-a_b.png"
        );
        let plain = "<appshot image=\"pending://u1/a.png\">\n- pending://u1/a.png";
        assert_eq!(
            rewrite_pending_ref(plain, "pending://u1/a.png", "/a&b/a.png"),
            "<appshot image=\"/a&amp;b/a.png\">\n- /a&b/a.png"
        );
    }

    #[test]
    fn fetched_bytes_land_where_the_ref_resolves() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::new(dir.path());
        let reference = pending_ref("abcd1234-rest", "my photo (1).png");
        assert_eq!(uploads.resolve_pending(&reference), None);

        let path = uploads
            .commit_fetched("abcd1234-rest", "my photo (1).png", b"png")
            .unwrap();
        assert_eq!(uploads.resolve_pending(&reference).as_deref(), Some(path.as_str()));
        assert_eq!(std::fs::read(&path).unwrap(), b"png");
        assert_eq!(std::fs::read_dir(dir.path().join("uploads/tmp")).unwrap().count(), 0);
        assert!(uploads.commit_fetched("../evil", "a.png", b"png").is_err());
    }

    #[test]
    fn pending_refs_in_scans_ref_lines_only() {
        let text = "See the attached image(s).\n\nAttached images (local files — open them to view):\n- pending://u1/a b.png\n- /abs/other.png\n- pending://u2/c.png";
        assert_eq!(
            pending_refs_in(text),
            vec![
                "pending://u1/a b.png".to_string(),
                "pending://u2/c.png".to_string()
            ]
        );
        assert!(pending_refs_in("mentions pending://u1/x.png inline only").is_empty());
    }

    #[test]
    fn uploaded_files_of_any_type_read_back_but_other_roots_stay_image_only() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());
        for (id, name, bytes) in [
            ("u1", "notes.md", &b"# notes"[..]),
            ("u2", "empty.bin", b""),
        ] {
            uploads.append(id, &BASE64.encode(bytes), Some(0)).unwrap();
            let path = uploads.commit(id, name).unwrap();
            let chunk = uploads.read_chunk(&path, 0, &[]).unwrap();
            assert_eq!(chunk.mime_type, "application/octet-stream");
            assert!(chunk.done);
        }
        let notes = workspace.path().join("notes.md");
        std::fs::write(&notes, "# not an upload").unwrap();
        assert!(
            uploads
                .read_chunk(
                    notes.to_str().unwrap(),
                    0,
                    &[workspace.path().to_path_buf()]
                )
                .is_err()
        );
    }

    #[test]
    fn pending_ref_traversal_cannot_escape_the_jail() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());
        let target = uploads.pending_target("../../../etc", "../../passwd");
        assert!(target.starts_with(dir.path()));
        assert!(!target.to_string_lossy().contains(".."));
    }

    #[test]
    fn network_and_escaping_paths_are_refused_before_touching_the_filesystem() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());
        let roots = [workspace.path().to_path_buf()];
        std::fs::write(workspace.path().join("shot.png"), b"png").unwrap();
        std::fs::write(elsewhere.path().join("shot.png"), b"png").unwrap();
        let inside = workspace.path().join("shot.png");
        assert!(
            uploads
                .read_chunk(inside.to_str().unwrap(), 0, &roots)
                .is_ok()
        );
        let escape = workspace
            .path()
            .join("..")
            .join(elsewhere.path().file_name().unwrap())
            .join("shot.png");
        let mut paths = vec![
            r"\\host\share\x.png".to_string(),
            "//host/share/x.png".into(),
            r"\\?\UNC\host\share\x.png".into(),
            r"\\.\pipe\x.png".into(),
            "file:////host/share/x.png".into(),
            "/net/somehost/x.png".into(),
            "C:x.png".into(),
            "shot.png".into(),
            escape.to_string_lossy().into_owned(),
        ];
        #[cfg(unix)]
        {
            let link = elsewhere.path().join("link");
            std::os::unix::fs::symlink(workspace.path(), &link).unwrap();
            paths.push(link.join("shot.png").to_string_lossy().into_owned());
        }
        for path in paths {
            let error = uploads
                .read_chunk(&path, 0, &roots)
                .expect_err(&format!("accepted {path:?}"));
            assert!(
                error.to_string().contains("outside the upload cache"),
                "{path:?}: {error}"
            );
        }
    }

    #[test]
    fn chat_images_read_only_raster_files_inside_the_chat_folder() {
        let folder = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let png = encoded(3, 2, image::ImageFormat::Png);
        std::fs::create_dir(folder.path().join("shots")).unwrap();
        let inside = folder.path().join("shots").join("before.png");
        std::fs::write(&inside, &png).unwrap();
        let chunk = read_chat_image_chunk(inside.to_str().unwrap(), 0, folder.path()).unwrap();
        assert_eq!(BASE64.decode(&chunk.data).unwrap(), png);
        assert!(chunk.done && chunk.mime_type == "image/png" && chunk.name == "before.png");

        let mut long = png.clone();
        long.resize(100_000, 7);
        std::fs::write(folder.path().join("long.png"), &long).unwrap();
        let long_path = folder.path().join("long.png");
        let (mut offset, mut read) = (0, Vec::new());
        loop {
            let chunk =
                read_chat_image_chunk(long_path.to_str().unwrap(), offset, folder.path()).unwrap();
            read.extend(BASE64.decode(&chunk.data).unwrap());
            if chunk.done {
                break;
            }
            offset = chunk.next_offset;
        }
        assert_eq!(read, long);

        std::fs::write(elsewhere.path().join("x.png"), &png).unwrap();
        std::fs::write(folder.path().join("notes.txt"), b"secret").unwrap();
        std::fs::write(folder.path().join("fake.png"), b"secret, not a png").unwrap();
        std::fs::write(
            folder.path().join("photo.png"),
            encoded(3, 2, image::ImageFormat::Jpeg),
        )
        .unwrap();
        std::fs::write(folder.path().join("logo.svg"), b"<svg/>").unwrap();
        let big = folder.path().join("big.png");
        std::fs::File::create(&big)
            .unwrap()
            .set_len(zeron_proto::IMAGE_MAX_BYTES as u64 + 1)
            .unwrap();
        let escape = folder
            .path()
            .join("..")
            .join(elsewhere.path().file_name().unwrap())
            .join("x.png");
        let mut refused = vec![
            (elsewhere.path().join("x.png"), "outside the chat's folder"),
            (escape, "outside the chat's folder"),
            (folder.path().to_path_buf(), "outside the chat's folder"),
            (PathBuf::from("before.png"), "outside the chat's folder"),
            (
                PathBuf::from(r"\\host\share\x.png"),
                "outside the chat's folder",
            ),
            (
                PathBuf::from("//host/share/x.png"),
                "outside the chat's folder",
            ),
            (folder.path().join("shots"), "not a file"),
            (folder.path().join("notes.txt"), "Not a PNG"),
            (folder.path().join("logo.svg"), "Not a PNG"),
            (folder.path().join("fake.png"), "doesn't match its name"),
            (folder.path().join("photo.png"), "doesn't match its name"),
            (big, "too large"),
        ];
        #[cfg(unix)]
        {
            let link = |target: &Path, name: &str| {
                let link = folder.path().join(name);
                std::os::unix::fs::symlink(target, &link).unwrap();
                link
            };
            refused.extend([
                (
                    link(&elsewhere.path().join("x.png"), "out.png"),
                    "behind a link",
                ),
                (link(&inside, "alias.png"), "behind a link"),
                (
                    link(&folder.path().join("shots"), "linked").join("before.png"),
                    "behind a link",
                ),
            ]);
            let fifo = folder.path().join("pipe.png");
            if std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .is_ok_and(|status| status.success())
            {
                refused.push((fifo, "not a file"));
            }
        }
        for (path, why) in refused {
            let error = read_chat_image_chunk(&path.to_string_lossy(), 0, folder.path())
                .expect_err(&format!("read {path:?}"))
                .to_string();
            assert!(error.contains(why), "{path:?}: {error}");
        }

        #[cfg(unix)]
        {
            let real = std::fs::canonicalize(&inside).unwrap();
            let via = elsewhere.path().join("chat-folder");
            std::os::unix::fs::symlink(folder.path(), &via).unwrap();
            for (root, path) in [
                (folder.path(), inside.clone()),
                (folder.path(), real.clone()),
                (via.as_path(), via.join("shots").join("before.png")),
                (via.as_path(), real.clone()),
            ] {
                let chunk = read_chat_image_chunk(path.to_str().unwrap(), 0, root)
                    .unwrap_or_else(|e| panic!("{path:?} in {root:?}: {e}"));
                assert_eq!(BASE64.decode(&chunk.data).unwrap(), png);
            }
        }
    }

    #[test]
    fn windows_device_names_are_recognized_whatever_their_extension() {
        let device = |name: &str| is_windows_device_name(std::ffi::OsStr::new(name));
        for name in [
            "CON",
            "nul.png",
            "Aux.jpg",
            "prn .gif",
            "com1.png",
            "LPT9.webp",
            "com¹.png",
            "conin$.png",
            "CONOUT$",
            "con:x.png",
        ] {
            assert!(device(name), "{name}");
        }
        for name in [
            "console.png",
            "com10.png",
            "lpt.png",
            "nul2.png",
            "before.png",
            "aux_",
        ] {
            assert!(!device(name), "{name}");
        }
    }

    #[test]
    fn lexical_components_resolve_dots_and_refuse_non_disk_prefixes() {
        let lexical = |path: &str| lexical_components(Path::new(path));
        assert_eq!(lexical("/a/./b/../c/../../.."), lexical("/"));
        assert_eq!(lexical("/a/b/../c.png"), lexical("/a/c.png"));
        assert_eq!(lexical("relative/c.png"), None);
        #[cfg(windows)]
        {
            assert_eq!(lexical(r"\\?\c:\A\b.png"), lexical(r"C:\a\B.PNG"));
            assert_eq!(lexical(r"C:\..\..\a.png"), lexical(r"C:\a.png"));
            for path in [
                r"\\host\share\x.png",
                "//host/share/x.png",
                r"\\?\UNC\host\share\x.png",
                r"\\.\pipe\x.png",
                r"\\?\pipe\x.png",
                "C:x.png",
                r"\x.png",
            ] {
                assert_eq!(lexical(path), None, "{path}");
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedImage {
    pub path: String,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
}

const MAX_GENERATED_IMAGE_BYTES: u64 = 24 * 1024 * 1024;

fn raster_signature(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("png", "image/png"))
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some(("jpg", "image/jpeg"))
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some(("webp", "image/webp"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(("gif", "image/gif"))
    } else {
        None
    }
}

fn same_generated_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if a.dev() != b.dev()
            || a.ino() != b.ino()
            || a.ctime() != b.ctime()
            || a.ctime_nsec() != b.ctime_nsec()
        {
            return false;
        }
    }
    a.is_file() && b.is_file() && a.len() == b.len() && a.modified().ok() == b.modified().ok()
}

#[cfg(unix)]
fn open_generated_file(
    root: &Path,
    relative: &Path,
) -> std::io::Result<(std::fs::File, Vec<std::fs::File>)> {
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    };
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root)?;
    let components: Vec<_> = relative.components().collect();
    for (i, component) in components.iter().enumerate() {
        let std::path::Component::Normal(name) = component else {
            return Err(std::io::Error::other("Invalid generated image path"));
        };
        let name = std::ffi::CString::new(name.as_bytes())?;
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | if i + 1 < components.len() {
                libc::O_DIRECTORY
            } else {
                0
            };
        let fd = unsafe { libc::openat(file.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        file = unsafe { std::fs::File::from_raw_fd(fd) };
    }
    Ok((file, Vec::new()))
}

#[cfg(not(any(unix, windows)))]
fn open_generated_file(
    root: &Path,
    relative: &Path,
) -> std::io::Result<(std::fs::File, Vec<std::fs::File>)> {
    Ok((std::fs::File::open(root.join(relative))?, Vec::new()))
}

#[cfg(windows)]
fn open_generated_file(
    root: &Path,
    relative: &Path,
) -> std::io::Result<(std::fs::File, Vec<std::fs::File>)> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_SHARE_READ: u32 = 1;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x02000000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let invalid = || std::io::Error::other("Invalid generated image path");
    let open_directory = |path: &Path| -> std::io::Result<std::fs::File> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid());
        }
        Ok(file)
    };
    let mut parents = vec![open_directory(root)?];
    let mut path = root.to_path_buf();
    let components: Vec<_> = relative.components().collect();
    if components.is_empty() {
        return Err(invalid());
    }
    for (index, component) in components.iter().enumerate() {
        let std::path::Component::Normal(name) = component else {
            return Err(invalid());
        };
        path.push(name);
        if index + 1 < components.len() {
            parents.push(open_directory(&path)?);
        }
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(invalid());
    }
    Ok((file, parents))
}

impl Uploads {
    pub fn store_visual(&self, id: &str, script: &str) -> Result<String, EngineError> {
        use std::io::Write;
        std::fs::create_dir_all(self.dir())?;
        let path = self.dir().join(format!("{}-visual.luau", sanitize(id)));
        let mut temporary = tempfile::NamedTempFile::new_in(self.dir())?;
        temporary.write_all(script.as_bytes())?;
        temporary
            .persist(&path)
            .map_err(|err| EngineError::Other(err.to_string()))?;
        Ok(path.to_string_lossy().to_string())
    }

    pub fn store_visual_assets(
        &self,
        id: &str,
        assets: &[(String, Vec<u8>)],
    ) -> Result<(), EngineError> {
        use std::io::Write;
        if assets.is_empty() {
            return Ok(());
        }
        std::fs::create_dir_all(self.dir())?;
        let id = sanitize(id);
        let write = |name: &str, bytes: &[u8]| -> Result<(), EngineError> {
            let mut temporary = tempfile::NamedTempFile::new_in(self.dir())?;
            temporary.write_all(bytes)?;
            temporary
                .persist(self.dir().join(name))
                .map_err(|err| EngineError::Other(err.to_string()))?;
            Ok(())
        };
        let mut written = Vec::with_capacity(assets.len() + 1);
        let stored = (|| {
            let mut names = Vec::with_capacity(assets.len());
            for (name, bytes) in assets {
                let name = sanitize(name);
                let file = format!("{id}-asset-{name}");
                write(&file, bytes)?;
                written.push(file);
                names.push(name);
            }
            let manifest =
                serde_json::to_vec(&names).map_err(|err| EngineError::Other(err.to_string()))?;
            write(&format!("{id}-assets.json"), &manifest)
        })();
        if stored.is_err() {
            for file in written {
                let _ = std::fs::remove_file(self.dir().join(file));
            }
        }
        stored
    }

    pub fn remove_visual(&self, id: &str) {
        let id = sanitize(id);
        let _ = std::fs::remove_file(self.dir().join(format!("{id}-visual.luau")));
        let manifest = self.dir().join(format!("{id}-assets.json"));
        if let Some(names) = std::fs::read(&manifest)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
        {
            for name in names {
                let _ = std::fs::remove_file(
                    self.dir().join(format!("{id}-asset-{}", sanitize(&name))),
                );
            }
        }
        let _ = std::fs::remove_file(manifest);
    }

    pub fn store_ask_image(&self, source: &str, cwd: Option<&Path>) -> Result<String, EngineError> {
        let mut budget = ASK_IMAGE_MAX_BYTES;
        self.store_ask_image_bounded(source, cwd, &mut budget)
    }

    /// Like [`Self::store_ask_image`], bounding the file read by both
    /// [`ASK_IMAGE_MAX_BYTES`] and the caller's remaining aggregate byte
    /// budget (`remaining_bytes`). Every byte actually read from disk is
    /// deducted from `remaining_bytes` immediately so an ask with multiple
    /// distinct local files cannot exceed its aggregate I/O or storage budget.
    pub fn store_ask_image_bounded(
        &self,
        source: &str,
        cwd: Option<&Path>,
        remaining_bytes: &mut u64,
    ) -> Result<String, EngineError> {
        let refuse = |why: &str| EngineError::Other(format!("{source}: {why}"));
        let expanded: PathBuf = match source.strip_prefix("~/") {
            Some(rest) => std::env::var_os("HOME")
                .map(|home| Path::new(&home).join(rest))
                .ok_or_else(|| refuse("no home directory"))?,
            None if Path::new(source).is_absolute() => PathBuf::from(source),
            None => cwd.ok_or_else(|| refuse("a relative path with no folder"))?.join(source),
        };
        let path = expanded.to_string_lossy().to_string();
        if !IMAGE_EXTS_ASK.iter().any(|e| path.to_ascii_lowercase().ends_with(&format!(".{e}"))) {
            return Err(refuse("not a picture"));
        }
        let store: &Path = self.dir();
        if let Some(stored) = jail_without_links(&path, store) {
            return Ok(stored.to_string_lossy().to_string());
        }
        let limit = (*remaining_bytes).min(ASK_IMAGE_MAX_BYTES);
        if limit == 0 {
            return Err(refuse("ask image byte budget exhausted"));
        }
        let root = cwd.ok_or_else(|| refuse("outside the thread's folder"))?;
        let resolved = jail_without_links(&path, root).ok_or_else(|| refuse("outside the thread's folder"))?;
        let canonical_root = std::fs::canonicalize(root)?;
        let relative = resolved.strip_prefix(&canonical_root).map_err(|_| refuse("outside the thread's folder"))?;
        let (file, _held) = open_generated_file(&canonical_root, relative).map_err(|e| refuse(&format!("can't open it: {e}")))?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(refuse("not a file"));
        }
        if meta.len() > limit {
            return Err(refuse("too large"));
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        {
            use std::io::Read;
            (&file).take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
        }
        let bytes_read = bytes.len() as u64;
        *remaining_bytes = remaining_bytes.saturating_sub(bytes_read);
        if bytes_read > limit {
            return Err(refuse("too large"));
        }
        if raster_signature(&bytes).is_none() {
            return Err(refuse("not a PNG, JPEG, WebP or GIF"));
        }
        use sha2::{Digest, Sha256};
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let name = resolved.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let name = sanitize(&name);
        let name: String = name.chars().rev().take(55).collect::<Vec<_>>().into_iter().rev().collect();
        std::fs::create_dir_all(store)?;
        let destination = store.join(format!("{}-{}-{name}", &hash[..8], &hash[8..32]));
        if !destination.is_file() {
            use std::io::Write;
            let mut temporary = tempfile::NamedTempFile::new_in(store)?;
            temporary.write_all(&bytes)?;
            temporary.as_file().sync_all()?;
            match temporary.persist_noclobber(&destination) {
                Ok(_) => {}
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(EngineError::Io(e.error)),
            }
        }
        Ok(std::fs::canonicalize(&destination)?.to_string_lossy().to_string())
    }

    pub fn store_shown_image(
        &self,
        id: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<ImportedImage, EngineError> {
        use std::io::Write;
        use zeron_proto::{IMAGE_MAX_BYTES, IMAGE_MAX_SIDE};
        let (ext, mime) = raster_signature(bytes)
            .ok_or_else(|| EngineError::Other("not a PNG, JPEG, WebP, or GIF image".into()))?;
        if bytes.len() > IMAGE_MAX_BYTES {
            return Err(EngineError::Other(format!(
                "an image is at most {} MB",
                IMAGE_MAX_BYTES / (1024 * 1024)
            )));
        }
        let (width, height) = image::ImageReader::with_format(
            std::io::Cursor::new(bytes),
            image::ImageFormat::from_extension(ext).expect("a sniffed raster format"),
        )
        .into_dimensions()
        .map_err(|e| EngineError::Other(format!("unreadable {ext} image: {e}")))?;
        if width.max(height) > IMAGE_MAX_SIDE {
            return Err(EngineError::Other(format!(
                "a {width}x{height} image; images show at most {IMAGE_MAX_SIDE} pixels on a \
                 side, so downscale it first"
            )));
        }
        std::fs::create_dir_all(self.dir())?;
        let destination = self.dir().join(format!("{}-image.{ext}", sanitize(id)));
        let mut temporary = tempfile::NamedTempFile::new_in(self.dir())?;
        temporary.write_all(bytes)?;
        temporary.as_file().sync_all()?;
        temporary
            .persist(&destination)
            .map_err(|e| EngineError::Io(e.error))?;
        Ok(ImportedImage {
            path: destination.to_string_lossy().into_owned(),
            name: sanitize(name),
            mime_type: mime.into(),
            size: bytes.len() as u64,
        })
    }

    pub fn import_generated_image(
        &self,
        source: &Path,
        allowed_root: &Path,
        stable_key: &str,
    ) -> Result<ImportedImage, EngineError> {
        self.import_generated_image_after_copy(source, allowed_root, stable_key, || {})
    }

    fn import_generated_image_after_copy(
        &self,
        source: &Path,
        allowed_root: &Path,
        stable_key: &str,
        after_copy: impl FnOnce(),
    ) -> Result<ImportedImage, EngineError> {
        use sha2::{Digest, Sha256};
        use std::io::{Read, Write};
        let invalid = || EngineError::Other("Generated image source is invalid or changed".into());
        if !source.is_absolute() {
            return Err(invalid());
        }
        let root = allowed_root.canonicalize()?;
        let canonical = source.canonicalize()?;
        let relative = canonical.strip_prefix(&root).map_err(|_| invalid())?;
        if relative.as_os_str().is_empty() {
            return Err(invalid());
        }
        let (mut input, _pinned_directories) = open_generated_file(&root, relative)?;
        let before = input.metadata()?;
        if !before.is_file() || before.len() > MAX_GENERATED_IMAGE_BYTES {
            return Err(invalid());
        }
        let mut header = [0u8; 12];
        let count = input.read(&mut header)?;
        let (ext, mime) = raster_signature(&header[..count]).ok_or_else(invalid)?;
        std::fs::create_dir_all(self.dir())?;
        let uploads_root = self.dir().canonicalize()?;
        let name = format!("generated.{ext}");
        let hash = format!("{:x}", Sha256::digest(stable_key.as_bytes()));
        let destination = uploads_root.join(format!("{hash}-{name}"));
        let mut temporary = tempfile::NamedTempFile::new_in(&uploads_root)?;
        temporary.write_all(&header[..count])?;
        let copied = std::io::copy(
            &mut (&mut input).take(MAX_GENERATED_IMAGE_BYTES + 1 - count as u64),
            &mut temporary,
        )? + count as u64;
        after_copy();
        if copied != before.len()
            || copied > MAX_GENERATED_IMAGE_BYTES
            || !same_generated_file(&before, &input.metadata()?)
            || source.canonicalize()? != canonical
            || !same_generated_file(&before, &std::fs::metadata(&canonical)?)
        {
            return Err(invalid());
        }
        temporary.flush()?;
        temporary.as_file().sync_all()?;
        temporary
            .persist(&destination)
            .map_err(|e| EngineError::Io(e.error))?;
        Ok(ImportedImage {
            path: destination.to_string_lossy().into_owned(),
            name,
            mime_type: mime.into(),
            size: copied,
        })
    }
}

#[cfg(test)]
mod generated_image_tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfixture";

    #[test]
    fn generated_image_formats_are_sniffed_and_replays_are_idempotent() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(store.path());
        for (bytes, ext, mime) in [
            (PNG, "png", "image/png"),
            (b"\xff\xd8\xfffixture".as_slice(), "jpg", "image/jpeg"),
            (b"RIFFxxxxWEBPfixture".as_slice(), "webp", "image/webp"),
            (b"GIF89afixture".as_slice(), "gif", "image/gif"),
        ] {
            let source = root.path().join("wrong.extension");
            std::fs::write(&source, bytes).unwrap();
            let key = format!("chat\0{ext}:image");
            let image = uploads
                .import_generated_image(&source, root.path(), &key)
                .unwrap();
            let again = uploads
                .import_generated_image(&source, root.path(), &key)
                .unwrap();
            assert_eq!(image, again);
            assert_eq!(image.mime_type, mime);
            assert_eq!(image.name, format!("generated.{ext}"));
            assert_eq!(image.size, bytes.len() as u64);
            assert_eq!(std::fs::read(&image.path).unwrap(), bytes);
            assert!(source.exists());
            let reply = uploads.read_chunk(&image.path, 0, &[]).unwrap();
            assert_eq!(BASE64.decode(reply.data).unwrap(), bytes);
            assert_eq!(reply.mime_type, mime);
            assert!(reply.done);
        }
        assert_eq!(std::fs::read_dir(store.path()).unwrap().count(), 4);
    }

    #[test]
    fn generated_image_rejects_untrusted_sources_without_publishing_files() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(outside.path(), PNG).unwrap();
        let uploads = Uploads::from_root(store.path());
        let unknown = root.path().join("bad.png");
        std::fs::write(&unknown, b"not a raster").unwrap();
        let big = root.path().join("big.png");
        let file = std::fs::File::create(&big).unwrap();
        file.set_len(MAX_GENERATED_IMAGE_BYTES + 1).unwrap();
        let mut paths = vec![
            PathBuf::from("relative.png"),
            outside.path().into(),
            root.path().into(),
            unknown,
            big,
        ];
        #[cfg(unix)]
        {
            let link = root.path().join("escape.png");
            std::os::unix::fs::symlink(outside.path(), &link).unwrap();
            paths.push(link);
        }
        for source in paths {
            assert!(
                uploads
                    .import_generated_image(&source, root.path(), "key")
                    .is_err(),
                "accepted {source:?}"
            );
        }
        assert_eq!(std::fs::read_dir(store.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn generated_image_changed_during_copy_leaves_no_partial_final_or_temp() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(store.path());
        let source = root.path().join("source.png");
        for replace in [false, true] {
            std::fs::write(&source, PNG).unwrap();
            let result =
                uploads.import_generated_image_after_copy(&source, root.path(), "key", || {
                    if replace {
                        let replacement = root.path().join("replacement.png");
                        std::fs::write(&replacement, PNG).unwrap();
                        std::fs::rename(replacement, &source).unwrap();
                    } else {
                        std::fs::write(&source, b"changed").unwrap();
                    }
                });
            assert!(result.is_err());
            assert_eq!(std::fs::read_dir(store.path()).unwrap().count(), 0);
        }
    }
    #[cfg(windows)]
    #[test]
    fn generated_image_copy_locks_source_and_parent_against_mutation() {
        let root = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let parent = root.path().join("nested");
        std::fs::create_dir(&parent).unwrap();
        let source = parent.join("source.png");
        let replacement = root.path().join("replacement.png");
        std::fs::write(&source, PNG).unwrap();
        std::fs::write(&replacement, PNG).unwrap();
        let uploads = Uploads::from_root(store.path());
        let result = uploads
            .import_generated_image_after_copy(&source, root.path(), "key", || {
                assert!(std::fs::write(&source, b"changed").is_err());
                assert!(std::fs::rename(&replacement, &source).is_err());
                assert!(std::fs::rename(&parent, root.path().join("moved")).is_err());
            })
            .unwrap();
        assert_eq!(std::fs::read(&result.path).unwrap(), PNG);
        assert_eq!(std::fs::read_dir(store.path()).unwrap().count(), 1);
        std::fs::write(&source, b"changed").unwrap();
        std::fs::rename(&parent, root.path().join("moved")).unwrap();
    }

    #[test]
    fn shown_image_is_sniffed_idempotent_and_readable_from_uploads() {
        let store = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(store.path());
        let png = BASE64
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==")
            .unwrap();
        let first = uploads.store_shown_image("same-id", "1.png", &png).unwrap();
        let again = uploads.store_shown_image("same-id", "1.png", &png).unwrap();
        assert_eq!(first, again);
        assert_eq!(first.mime_type, "image/png");
        assert!(first.path.ends_with("-image.png"));
        let chunk = uploads.read_chunk(&first.path, 0, &[]).unwrap();
        assert!(chunk.done);
        assert_eq!(BASE64.decode(chunk.data).unwrap(), png);
        assert!(
            uploads
                .store_shown_image("text", "x.bin", b"hello")
                .is_err()
        );
        assert!(
            uploads
                .store_shown_image("bad-png", "x.png", b"\x89PNG\r\n\x1a\nnot a png")
                .is_err()
        );
    }
}
