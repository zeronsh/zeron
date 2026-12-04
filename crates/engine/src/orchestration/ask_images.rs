//! An ask's pictures (an option's screenshot, the ask's own), kept in the
//! engine's uploads store when the ask is raised, so they outlive the files
//! they came from and read like any attachment. Only uploaded/jailed local
//! pictures (`crate::uploads::Uploads::store_ask_image`) are accepted; remote
//! URLs are left out so agent-supplied image references can never trigger
//! unvalidated network fetches to private or loopback addresses.

use std::path::{Path, PathBuf};

use zeron_proto::orchestration::{Ask, ItemAsk};

use crate::rpc::EngineRpc;
use crate::uploads::Uploads;

/// `images` as an ask keeps them: only local pictures inside the thread's
/// folder (or already in the engine's uploads store), stored in `uploads`;
/// remote URLs and anything outside the attachment jail are left out.
/// Each once, in order.
pub(crate) fn store_all(uploads: &Uploads, cwd: Option<&Path>, images: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for image in images {
        let image = image.trim();
        let kept = if image.is_empty() || image.contains("://") {
            if !image.is_empty() {
                tracing::info!("ask: remote picture URL left out (only uploaded local images are allowed)");
            }
            None
        } else {
            match uploads.store_ask_image(image, cwd) {
                Ok(stored) => Some(stored),
                Err(error) => {
                    tracing::info!(%error, "ask: a picture left out");
                    None
                }
            }
        };
        if let Some(kept) = kept
            && !out.contains(&kept)
        {
            out.push(kept);
        }
    }
    out
}

/// Store `ask`'s pictures (its own and each option's) for its thread in
/// `cwd`.
pub(crate) fn store_in(uploads: &Uploads, cwd: Option<&Path>, ask: &mut Ask) {
    ask.images = store_all(uploads, cwd, &ask.images);
    for option in &mut ask.options {
        option.images = store_all(uploads, cwd, &option.images);
    }
}

/// Store an embedded card ask's option pictures through the exact same
/// upload-only validation path as [`store_in`].
pub(crate) fn store_item_ask(uploads: &Uploads, cwd: Option<&Path>, ask: &mut ItemAsk) {
    for option in &mut ask.options {
        option.images = store_all(uploads, cwd, &option.images);
    }
}

/// Whether `ask` names any picture that needs validation/storage.
pub(crate) fn any(ask: &Ask) -> bool {
    !ask.images.is_empty() || ask.options.iter().any(|o| !o.images.is_empty())
}

/// Whether an embedded card `ItemAsk` names any option pictures.
pub(crate) fn item_ask_has_images(ask: &ItemAsk) -> bool {
    ask.options.iter().any(|o| !o.images.is_empty())
}

/// `chat`'s folder, its pictures' jail (`~` its home's).
pub(crate) fn cwd_of(rpc: &EngineRpc, chat: &str) -> Option<PathBuf> {
    let cwd = rpc.workspace_host().chat(chat).ok().flatten().and_then(|c| c.cwd)?;
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    match cwd.strip_prefix('~') {
        Some("") => home(),
        Some(rest) if rest.starts_with('/') => home().map(|h| h.join(rest.trim_start_matches('/'))),
        _ => Some(PathBuf::from(cwd)),
    }
}

#[cfg(test)]
mod tests {
    use super::store_all;

    #[test]
    fn remote_urls_are_rejected_and_only_uploaded_local_pictures_are_kept() {
        let store_dir = tempfile::tempdir().unwrap();
        let work_dir = tempfile::tempdir().unwrap();
        let uploads = crate::uploads::Uploads::new(store_dir.path());
        let png: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
            0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 0x90, 0x77, 0x53, 0xde,
        ];
        std::fs::write(work_dir.path().join("shot.png"), png).unwrap();
        let inputs: Vec<String> = [
            "shot.png",
            "https://x.dev/a.png",
            "https://cdn.example.com:8443/a/b.webp?raw=1",
            "http://x.dev/a.png",
            "file:///etc/a.png",
            "https://localhost/a.png",
            "https://127.0.0.1/a.png",
            "https://169.254.169.254/latest.png",
            "https://[::1]/a.png",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let kept = store_all(&uploads, Some(work_dir.path()), &inputs);
        assert_eq!(kept.len(), 1, "only the jailed local picture must be kept: {kept:?}");
        assert!(kept[0].ends_with("-shot.png"), "{kept:?}");
    }
}
