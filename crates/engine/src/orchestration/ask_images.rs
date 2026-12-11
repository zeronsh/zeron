//! An ask's pictures (an option's screenshot, the ask's own), kept in the
//! engine's uploads store when the ask is raised, so they outlive the files
//! they came from and read like any attachment. Only uploaded/jailed local
//! pictures (`crate::uploads::Uploads::store_ask_image_bounded`) are accepted;
//! remote URLs are left out so agent-supplied image references can never
//! trigger unvalidated network fetches to private or loopback addresses.
//!
//! One aggregate image-count and total-byte budget applies across the entire
//! ask and all of its options (including embedded card asks) so a single
//! request cannot consume unbounded blocking-worker time or disk space.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use zeron_proto::orchestration::{Ask, ItemAsk};

use crate::rpc::EngineRpc;
use crate::uploads::Uploads;

/// Maximum total image references allowed across one ask and all its options.
pub(crate) const MAX_IMAGES_PER_ASK: usize = 16;

/// Maximum aggregate bytes read/stored across all distinct local images in a
/// single ask (spanning the ask itself and every option).
pub(crate) const MAX_TOTAL_IMAGE_BYTES_PER_ASK: u64 = 24 * 1024 * 1024;

/// Reject an [`Ask`] whose total image reference count across `ask.images` and
/// every option exceeds [`MAX_IMAGES_PER_ASK`] before scheduling blocking work.
pub(crate) fn check_ask_image_count(ask: &Ask) -> Result<(), String> {
    let total = ask.images.len() + ask.options.iter().map(|o| o.images.len()).sum::<usize>();
    if total > MAX_IMAGES_PER_ASK {
        return Err(format!(
            "An ask may attach at most {MAX_IMAGES_PER_ASK} images in total (got {total})"
        ));
    }
    Ok(())
}

/// Reject an embedded card [`ItemAsk`] whose total option image reference count
/// exceeds [`MAX_IMAGES_PER_ASK`] before scheduling blocking work.
pub(crate) fn check_item_ask_image_count(ask: &ItemAsk) -> Result<(), String> {
    let total: usize = ask.options.iter().map(|o| o.images.len()).sum();
    if total > MAX_IMAGES_PER_ASK {
        return Err(format!(
            "An ask may attach at most {MAX_IMAGES_PER_ASK} images in total (got {total})"
        ));
    }
    Ok(())
}

pub(crate) struct ImageBudget {
    remaining_count: usize,
    remaining_bytes: u64,
    seen_sources: HashMap<String, Option<String>>,
}

impl Default for ImageBudget {
    fn default() -> Self {
        Self::new(MAX_IMAGES_PER_ASK, MAX_TOTAL_IMAGE_BYTES_PER_ASK)
    }
}

impl ImageBudget {
    pub(crate) fn new(max_count: usize, max_bytes: u64) -> Self {
        Self {
            remaining_count: max_count,
            remaining_bytes: max_bytes,
            seen_sources: HashMap::new(),
        }
    }

    pub(crate) fn store_list(&mut self, uploads: &Uploads, cwd: Option<&Path>, images: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for raw in images {
            let image = raw.trim();
            if image.is_empty() {
                continue;
            }
            if image.contains("://") {
                tracing::info!("ask: remote picture URL left out (only uploaded local images are allowed)");
                continue;
            }
            let kept = if let Some(cached) = self.seen_sources.get(image) {
                cached.clone()
            } else if self.remaining_count == 0 {
                tracing::info!("ask: picture left out (per-ask image count budget reached)");
                None
            } else {
                self.remaining_count -= 1;
                let stored = match uploads.store_ask_image_bounded(image, cwd, &mut self.remaining_bytes) {
                    Ok(stored) => Some(stored),
                    Err(error) => {
                        tracing::info!(%error, "ask: a picture left out");
                        None
                    }
                };
                self.seen_sources.insert(image.to_owned(), stored.clone());
                stored
            };
            if let Some(kept) = kept
                && !out.contains(&kept)
            {
                out.push(kept);
            }
        }
        out
    }
}

/// `images` as an ask keeps them: only local pictures inside the thread's
/// folder (or already in the engine's uploads store), stored in `uploads`
/// within the aggregate count and byte budgets; remote URLs and anything
/// outside the attachment jail are left out. Each once, in order.
#[cfg(test)]
pub(crate) fn store_all(uploads: &Uploads, cwd: Option<&Path>, images: &[String]) -> Vec<String> {
    let mut budget = ImageBudget::new(MAX_IMAGES_PER_ASK, MAX_TOTAL_IMAGE_BYTES_PER_ASK);
    budget.store_list(uploads, cwd, images)
}

/// Store `ask`'s pictures (its own and each option's) for its thread in `cwd`
/// under a single aggregate count and byte budget.
pub(crate) fn store_in(uploads: &Uploads, cwd: Option<&Path>, ask: &mut Ask) {
    store_in_with_budget(uploads, cwd, ask, MAX_IMAGES_PER_ASK, MAX_TOTAL_IMAGE_BYTES_PER_ASK);
}

fn store_in_with_budget(
    uploads: &Uploads,
    cwd: Option<&Path>,
    ask: &mut Ask,
    max_count: usize,
    max_bytes: u64,
) {
    let mut budget = ImageBudget::new(max_count, max_bytes);
    ask.images = budget.store_list(uploads, cwd, &ask.images);
    for option in &mut ask.options {
        option.images = budget.store_list(uploads, cwd, &option.images);
    }
}

/// Store an embedded card ask's option pictures through the exact same
/// upload-only validation and aggregate budget path as [`store_in`].
pub(crate) fn store_item_ask(uploads: &Uploads, cwd: Option<&Path>, ask: &mut ItemAsk) {
    store_item_ask_with_budget(uploads, cwd, ask, MAX_IMAGES_PER_ASK, MAX_TOTAL_IMAGE_BYTES_PER_ASK);
}

fn store_item_ask_with_budget(
    uploads: &Uploads,
    cwd: Option<&Path>,
    ask: &mut ItemAsk,
    max_count: usize,
    max_bytes: u64,
) {
    let mut budget = ImageBudget::new(max_count, max_bytes);
    for option in &mut ask.options {
        option.images = budget.store_list(uploads, cwd, &option.images);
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
    use chrono::Utc;
    use zeron_proto::orchestration::{Ask, AskKind, AskOption, AskState, ItemAsk};

    use super::{
        MAX_IMAGES_PER_ASK, check_ask_image_count, check_item_ask_image_count, store_all,
        store_in_with_budget, store_item_ask_with_budget,
    };

    fn tiny_png(pad: usize) -> Vec<u8> {
        let mut bytes = vec![
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
            0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 0x90, 0x77, 0x53, 0xde,
        ];
        bytes.resize(bytes.len() + pad, 0);
        bytes
    }

    #[test]
    fn remote_urls_are_rejected_and_only_uploaded_local_pictures_are_kept() {
        let store_dir = tempfile::tempdir().unwrap();
        let work_dir = tempfile::tempdir().unwrap();
        let uploads = crate::uploads::Uploads::new(store_dir.path());
        std::fs::write(work_dir.path().join("shot.png"), tiny_png(0)).unwrap();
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

    #[test]
    fn aggregate_image_count_and_byte_budgets_span_ask_and_all_options() {
        let store_dir = tempfile::tempdir().unwrap();
        let work_dir = tempfile::tempdir().unwrap();
        let uploads = crate::uploads::Uploads::new(store_dir.path());

        // 1. Pre-blocking reference-count checks reject excessive total refs across ask + options.
        let mut big_ask = Ask {
            id: "a1".into(),
            from_chat: "c1".into(),
            orchestrator_id: None,
            item_id: None,
            kind: AskKind::Decision,
            question: "Pick one".into(),
            options: vec![
                AskOption {
                    images: (0..MAX_IMAGES_PER_ASK).map(|i| format!("o{i}.png")).collect(),
                    ..AskOption::new("A")
                },
            ],
            urgent: false,
            state: AskState::Open,
            answer: None,
            created_at: Utc::now(),
            answered_at: None,
            dump_id: None,
            route_id: None,
            quiet: false,
            origin: Default::default(),
            turn_id: None,
            updated_at: None,
            escalated_at: None,
            answered_via: None,
            images: vec!["top.png".into()],
            recommendation: None,
            links: Vec::new(),
            context: None,
            deferred_until: None,
            action: None,
            proposal: None,
        };
        assert!(check_ask_image_count(&big_ask).is_err());

        let big_embedded = ItemAsk {
            question: "Pick".into(),
            options: vec![
                AskOption {
                    images: (0..10).map(|i| format!("a{i}.png")).collect(),
                    ..AskOption::new("A")
                },
                AskOption {
                    images: (0..7).map(|i| format!("b{i}.png")).collect(),
                    ..AskOption::new("B")
                },
            ],
            urgent: false,
            recommendation: None,
            context: None,
        };
        assert!(check_item_ask_image_count(&big_embedded).is_err());

        // 2. Shared byte budget spans ask.images and option.images and deduplicates repeated sources.
        let img = tiny_png(67); // 100 bytes each
        assert_eq!(img.len(), 100);
        for name in ["p1.png", "p2.png", "p3.png"] {
            std::fs::write(work_dir.path().join(name), &img).unwrap();
        }
        big_ask.images = vec!["p1.png".into(), "p1.png".into()];
        big_ask.options = vec![
            AskOption {
                images: vec!["p2.png".into()],
                ..AskOption::new("A")
            },
            AskOption {
                images: vec!["p3.png".into(), "p1.png".into()],
                ..AskOption::new("B")
            },
        ];
        // 220-byte aggregate budget fits p1 (100B) + p2 (100B), rejects p3 (would need 300B),
        // and still allows reusing the already-stored p1 in option B without re-reading.
        store_in_with_budget(&uploads, Some(work_dir.path()), &mut big_ask, 16, 220);
        assert_eq!(big_ask.images.len(), 1);
        assert_eq!(big_ask.options[0].images.len(), 1);
        assert_eq!(
            big_ask.options[1].images.len(),
            1,
            "p3 must be dropped once byte budget is exhausted, while cached p1 stays"
        );
        assert_eq!(big_ask.options[1].images[0], big_ask.images[0]);

        // 3. Embedded card asks enforce the same aggregate count and byte budgets across options.
        let mut embedded = ItemAsk {
            question: "Pick".into(),
            options: vec![
                AskOption {
                    images: vec!["p1.png".into()],
                    ..AskOption::new("A")
                },
                AskOption {
                    images: vec!["p2.png".into(), "p3.png".into()],
                    ..AskOption::new("B")
                },
            ],
            urgent: false,
            recommendation: None,
            context: None,
        };
        store_item_ask_with_budget(&uploads, Some(work_dir.path()), &mut embedded, 2, 1000);
        assert_eq!(embedded.options[0].images.len(), 1);
        assert_eq!(
            embedded.options[1].images.len(),
            1,
            "aggregate count cap of 2 must stop before p3"
        );
    }
}
