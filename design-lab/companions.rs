// Read companions for a user-selected design project or explicit CLI path. Never grant
// chosen() access to siblings or let a service supply a filesystem path.
#[cfg(target_os = "linux")]
mod design_companions {
    use base64::Engine as _;
    use serde_json::Value as Json;
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    const MB: u64 = 1024 * 1024;

    const IMAGES: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];
    // Lane 09's accepted font files (WOFF2 it refuses by name).
    const FONTS: &[&str] = &["ttf", "otf", "ttc", "otc", "woff"];
    const MAX_NAMES: usize = 512;
    const MAX_FONT_FAMILIES: usize = 64;
    const MAX_FONT_STYLES: usize = 32;
    // Entries of the root `fonts` list looked at, as lane 09's reader stops at 4096.
    const MAX_FONT_ENTRIES: usize = 4096;

    /// `url` when it names one file directly in `dir` with one of `types`.
    fn companion<'a>(url: &'a str, dir: &str, types: &[&str]) -> Option<&'a str> {
        let rel = url.strip_prefix("./").unwrap_or(url);
        let (folder, file) = rel.split_once('/')?;
        let ext = file.rsplit_once('.')?.1.to_ascii_lowercase();
        (folder == dir
            && !file.is_empty()
            && file.len() <= 255
            && !file.starts_with('.')
            && !file.contains(['/', '\\', ':'])
            && !file.chars().any(char::is_control)
            && types.contains(&ext.as_str()))
        .then_some(url)
    }

    fn references(value: &Json, names: &mut BTreeSet<String>) {
        match value {
            Json::Array(xs) => xs.iter().for_each(|v| references(v, names)),
            Json::Object(xs) => {
                let (field, dir, types) = match value["type"].as_str() {
                    Some("image") => ("url", "images", IMAGES),
                    Some("shader") => ("url", "shaders", &["glsl"][..]),
                    Some("script") => ("scriptUri", "scripts", &["js"][..]),
                    _ => ("", "", &[][..]),
                };
                if let Some(url) = value[field].as_str().and_then(|u| companion(u, dir, types))
                    && names.len() < MAX_NAMES
                {
                    names.insert(url.to_owned());
                }
                xs.values().for_each(|v| references(v, names));
            }
            _ => {}
        }
    }

    /// The document's own font files: only the root `fonts` list's urls, under
    /// fonts/, a bounded number of them; never a font named elsewhere. version 2.0.2
    /// writes one flat entry per face (`{ name, url, style?, weight?, axes? }`);
    /// earlier Lab builds wrote entries grouped by family (`{ name, styles: [{ url }] }`).
    /// As lane 09's reader: an entry needs a name, a string `url` makes it a face
    /// (any `styles` beside it ignored), else its `styles` are. Faces count by
    /// family name in either shape: at most 64 families of 32 faces.
    fn font_references(doc: &Json, names: &mut BTreeSet<String>) {
        let Some(entries) = doc.get("fonts").and_then(Json::as_array) else { return };
        let mut families: BTreeMap<&str, usize> = BTreeMap::new();
        for entry in entries.iter().take(MAX_FONT_ENTRIES) {
            let Some(name) = entry.get("name").and_then(Json::as_str) else { continue };
            let faces: Vec<&Json> = match (entry.get("url"), entry.get("styles")) {
                (Some(Json::String(_)), _) => vec![entry],
                (_, Some(Json::Array(styles))) => styles.iter().take(MAX_FONT_STYLES).collect(),
                _ => continue,
            };
            if !families.contains_key(name) && families.len() >= MAX_FONT_FAMILIES {
                continue;
            }
            let taken = families.entry(name).or_insert(0);
            for face in faces {
                if *taken >= MAX_FONT_STYLES {
                    break;
                }
                *taken += 1;
                if let Some(url) = face.get("url").and_then(Json::as_str).and_then(|u| companion(u, "fonts", FONTS))
                    && names.len() < MAX_NAMES
                {
                    names.insert(url.to_owned());
                }
            }
        }
    }

    // Pin each directory while reading its child. O_NOFOLLOW on both opens
    // prevents a project symlink (or a concurrent replacement) escaping it.
    fn child(dir: &File, name: &str, directory: bool) -> Option<File> {
        let path = format!("/proc/self/fd/{}/{name}", dir.as_raw_fd());
        let flags = 0o400000 | 0o4000 | if directory { 0o200000 } else { 0 }; // NOFOLLOW | NONBLOCK | DIRECTORY
        File::options()
            .read(true)
            .custom_flags(flags)
            .open(path)
            .ok()
    }

    #[allow(dead_code)] // Only the desktop picker needs the companions alone.
    pub(super) fn read(path: &Path) -> Option<Vec<(String, String)>> {
        project(path).map(|(_, files)| files)
    }

    pub(super) fn project(path: &Path) -> Option<(String, Vec<(String, String)>)> {
        let directory = path.parent()?;
        let parent = File::open(if directory.as_os_str().is_empty() {
            Path::new(".")
        } else {
            directory
        }).ok()?;
        let doc = child(&parent, path.file_name()?.to_str()?, false)?;
        let meta = doc.metadata().ok()?;
        if !meta.is_file() || meta.len() > 24 * MB {
            return None;
        }
        let mut text = String::new();
        doc.take(24 * MB + 1).read_to_string(&mut text).ok()?;
        if text.len() as u64 > 24 * MB {
            return None;
        }
        let mut names = BTreeSet::new();
        let doc: Json = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        references(&doc, &mut names);
        font_references(&doc, &mut names);
        let mut budget = 32 * MB;
        let mut result = vec![];
        for url in names {
            let rel = url.strip_prefix("./").unwrap_or(&url);
            let (folder, file) = rel.split_once('/')?;
            let Some(f) = child(&parent, folder, true).and_then(|dir| child(&dir, file, false))
            else {
                continue;
            };
            let Ok(meta) = f.metadata() else { continue };
            // pictures and fonts go as base64; shaders and scripts as text
            let binary = folder == "images" || folder == "fonts";
            let limit = budget.min(match folder {
                "images" => 15 * MB,
                "fonts" => 10 * MB,
                _ => MB,
            });
            if !meta.is_file() || meta.len() > limit {
                continue;
            }
            let mut bytes = Vec::new();
            if f.take(limit + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > limit {
                continue;
            }
            budget -= bytes.len() as u64;
            let data = if binary {
                base64::engine::general_purpose::STANDARD.encode(bytes)
            } else if let Ok(text) = String::from_utf8(bytes) {
                text
            } else {
                continue;
            };
            result.push((url, data));
        }
        Some((text, result))
    }
}
