use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use zeron_doc::RegistryDoc;
use zeron_sync::DocsStore;

use crate::EngineError;
use crate::chat2_host::CHAT2_DOC_EPOCH;
use crate::run_journal::journal_paths;
use crate::uploads::Uploads;
use crate::workspace_host::WorkspaceHost;

const MARKER_FILE: &str = "local-import.json";

fn marker_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Marker {
    #[serde(default)]
    imports: Vec<MarkerEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarkerEntry {
    org_id: String,
    user_id: String,
    imported_at_ms: i64,
    imported_chats: usize,
    imported_spaces: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalImportStatus {
    pub available_chats: usize,
    pub available_spaces: usize,
    pub imported_before: bool,
}

#[derive(Debug, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ImportEvent {
    Start { chats: usize, spaces: usize },
    Chat {
        index: usize,
        total: usize,
        chat_id: String,
        title: Option<String>,
    },
    Summary {
        imported_chats: usize,
        imported_spaces: usize,
        skipped_chats: usize,
        skipped_spaces: usize,
        journals_copied: usize,
        ledger_rows_merged: usize,
        errors: Vec<String>,
    },
}

#[derive(Clone)]
pub struct LocalImporter {
    inner: Arc<ImporterInner>,
}

struct ImporterInner {
    data_dir: PathBuf,
    device_id: String,
    org_id: String,
    user_id: String,
    target_store: Arc<DocsStore>,
    target_journals: PathBuf,
    workspace: WorkspaceHost,
    uploads: Uploads,
}

impl LocalImporter {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        data_dir: &Path,
        device_id: &str,
        org_id: &str,
        user_id: &str,
        target_store: Arc<DocsStore>,
        target_journals: PathBuf,
        workspace: WorkspaceHost,
        uploads: Uploads,
    ) -> Self {
        Self {
            inner: Arc::new(ImporterInner {
                data_dir: data_dir.to_path_buf(),
                device_id: device_id.to_string(),
                org_id: org_id.to_string(),
                user_id: user_id.to_string(),
                target_store,
                target_journals,
                workspace,
                uploads,
            }),
        }
    }

    fn source_root(&self) -> PathBuf {
        self.inner.data_dir.join("profiles").join("local")
    }

    fn source_uploads(&self) -> PathBuf {
        self.source_root().join("uploads")
    }

    fn marker_path(&self) -> PathBuf {
        self.inner.data_dir.join(MARKER_FILE)
    }

    fn load_marker_locked(&self) -> Marker {
        let path = self.marker_path();
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(_) => return Marker::default(),
        };
        match serde_json::from_str(&raw) {
            Ok(marker) => marker,
            Err(err) => {
                let aside = path.with_extension("json.corrupt");
                tracing::warn!(error = %err, aside = %aside.display(),
                    "local-import marker is corrupt; moving it aside");
                if let Err(err) = std::fs::rename(&path, &aside) {
                    tracing::warn!(error = %err, "corrupt marker aside failed");
                }
                Marker::default()
            }
        }
    }

    fn imported_before(&self) -> bool {
        let _guard = marker_lock();
        self.load_marker_locked()
            .imports
            .iter()
            .any(|e| e.org_id == self.inner.org_id && e.user_id == self.inner.user_id)
    }

    fn record_import(&self, chats: usize, spaces: usize) -> Result<(), EngineError> {
        let _guard = marker_lock();
        let mut marker = self.load_marker_locked();
        marker
            .imports
            .retain(|e| !(e.org_id == self.inner.org_id && e.user_id == self.inner.user_id));
        marker.imports.push(MarkerEntry {
            org_id: self.inner.org_id.clone(),
            user_id: self.inner.user_id.clone(),
            imported_at_ms: crate::now_ms(),
            imported_chats: chats,
            imported_spaces: spaces,
        });
        let bytes = serde_json::to_vec_pretty(&marker)
            .map_err(|err| EngineError::Other(format!("marker serialize: {err}")))?;
        let path = self.marker_path();
        let tmp = path.with_extension("json.tmp");
        let publish = || -> std::io::Result<()> {
            {
                use std::io::Write;
                let mut file = std::fs::File::create(&tmp)?;
                file.write_all(&bytes)?;
                file.sync_all()?;
            }
            std::fs::rename(&tmp, &path)
        };
        publish().map_err(|err| {
            let _ = std::fs::remove_file(&tmp);
            EngineError::Other(format!("marker write: {err}"))
        })
    }

    fn open_source(&self) -> Result<Option<(DocsStore, RegistryDoc)>, EngineError> {
        let root = self.source_root();
        if !root.join("docs.sqlite3").is_file() {
            return Ok(None);
        }
        let store = DocsStore::open(&root)?;
        let Some(registry) =
            crate::workspace_host::load_registry(&store, &self.inner.device_id)?
        else {
            return Ok(None);
        };
        Ok(Some((store, registry)))
    }

    pub fn status(&self) -> Result<LocalImportStatus, EngineError> {
        let imported_before = self.imported_before();
        let Some((_, registry)) = self.open_source()? else {
            return Ok(LocalImportStatus {
                available_chats: 0,
                available_spaces: 0,
                imported_before,
            });
        };
        let mut available_chats = 0;
        for chat in registry.read_chats()? {
            if self.inner.workspace.chat(&chat.id)?.is_none() {
                available_chats += 1;
            }
        }
        let mut available_spaces = 0;
        for space in registry.read_spaces()? {
            if self.inner.workspace.space(&space.id)?.is_none() {
                available_spaces += 1;
            }
        }
        Ok(LocalImportStatus {
            available_chats,
            available_spaces,
            imported_before,
        })
    }

    // Only called for a private account profile under the device instance
    // lock, before any sessions can open. Existing local rows win on re-entry.
    // The shared profiles/local -> synced importer never reads this directory.
    pub(crate) fn carry_down(&self, source: &Path) -> Result<(), EngineError> {
        let db = source.join("docs.sqlite3");
        if !db.is_file() {
            return Ok(());
        }
        let stamp = self
            .inner
            .target_store
            .path()
            .with_file_name("account-cache.json");
        let mut bytes = 0;
        let mut signature = Vec::new();
        for path in [db, source.join("docs.sqlite3-wal")] {
            if path.try_exists()? {
                let meta = path.symlink_metadata()?;
                if !meta.is_file() {
                    return Err(EngineError::Other(
                        "expected a regular account database".into(),
                    ));
                }
                signature.push((meta.len(), meta.modified()?));
                bytes += meta.len();
            }
        }
        let signature =
            serde_json::to_vec(&signature).map_err(|e| EngineError::Other(e.to_string()))?;
        if std::fs::read(&stamp).is_ok_and(|v| v == signature) {
            return Ok(());
        }
        // Bound work on a switch, including the WAL and journal files.
        // Uploads stay in place and are granted read-only by the caller.
        const LIMIT: u64 = 512 * 1024 * 1024;
        if bytes > LIMIT {
            return Err(EngineError::Other(
                "account cache exceeds the local copy limit".into(),
            ));
        }
        let store = DocsStore::open_read_only(source)?;
        let Some(registry) = crate::workspace_host::load_registry(&store, &self.inner.device_id)?
        else {
            return Ok(());
        };
        let chats = registry.read_chats()?;
        let spaces = registry.read_spaces()?;
        if chats.len() + spaces.len() > 10_000 {
            return Err(EngineError::Other("too many rows for a local copy".into()));
        }
        let journals = source.join("journals");
        let mut missing = Vec::new();
        for chat in chats {
            if self.inner.workspace.chat(&chat.id)?.is_some() {
                continue;
            }
            let files = journal_paths(&journals, &chat.id)?;
            for path in [files.events, files.tool_policy] {
                if path.try_exists()? {
                    let meta = path.symlink_metadata()?;
                    if !meta.is_file() || meta.len() > LIMIT - bytes {
                        return Err(EngineError::Other(
                            "account journal exceeds the local copy limit".into(),
                        ));
                    }
                    bytes += meta.len();
                }
            }
            missing.push(chat);
        }
        self.inner
            .target_store
            .import_processed_commands(&store.processed_commands()?)?;
        for space in spaces {
            if self.inner.workspace.space(&space.id)?.is_none() {
                self.inner.workspace.import_space_row(&space)?;
            }
        }
        for chat in missing {
            self.import_chat(&store, &chat, &journals, true)?;
        }
        self.inner.workspace.flush_import()?;
        std::fs::write(stamp, signature)?;
        Ok(())
    }

    pub fn run(&self, mut emit: impl FnMut(ImportEvent)) -> Result<(), EngineError> {
        let Some((source_store, registry)) = self.open_source()? else {
            emit(ImportEvent::Start {
                chats: 0,
                spaces: 0,
            });
            emit(ImportEvent::Summary {
                imported_chats: 0,
                imported_spaces: 0,
                skipped_chats: 0,
                skipped_spaces: 0,
                journals_copied: 0,
                ledger_rows_merged: 0,
                errors: Vec::new(),
            });
            return Ok(());
        };

        let mut errors: Vec<String> = Vec::new();

        let spaces = registry.read_spaces()?;
        let chats = registry.read_chats()?;
        let (total_chats, total_spaces) = (chats.len(), spaces.len());
        let pending_chats: Vec<_> = chats
            .into_iter()
            .filter(|chat| !matches!(self.inner.workspace.chat(&chat.id), Ok(Some(_))))
            .collect();
        let pending_spaces: Vec<_> = spaces
            .into_iter()
            .filter(|space| !matches!(self.inner.workspace.space(&space.id), Ok(Some(_))))
            .collect();
        let skipped_chats = total_chats - pending_chats.len();
        let skipped_spaces = total_spaces - pending_spaces.len();

        emit(ImportEvent::Start {
            chats: pending_chats.len(),
            spaces: pending_spaces.len(),
        });

        let mut imported_spaces = 0;
        for space in &pending_spaces {
            match self.inner.workspace.import_space_row(space) {
                Ok(()) => imported_spaces += 1,
                Err(err) => errors.push(format!("space {}: {err}", space.id)),
            }
        }

        let source_journals = self.source_root().join("journals");
        let total = pending_chats.len();
        let mut imported_chats = 0;
        let mut journals_copied = 0;
        for (index, chat) in pending_chats.iter().enumerate() {
            emit(ImportEvent::Chat {
                index,
                total,
                chat_id: chat.id.clone(),
                title: chat.title.clone(),
            });
            match self.import_chat(&source_store, chat, &source_journals, false) {
                Ok(journal) => {
                    imported_chats += 1;
                    if journal {
                        journals_copied += 1;
                    }
                }
                Err(err) => errors.push(format!("chat {}: {err}", chat.id)),
            }
        }

        let ledger_rows_merged = source_store
            .processed_commands()
            .and_then(|rows| self.inner.target_store.import_processed_commands(&rows))
            .unwrap_or_else(|err| {
                errors.push(format!("command ledger: {err}"));
                0
            });

        if self.source_uploads().is_dir() {
            self.inner
                .uploads
                .add_read_only_root(&self.source_uploads());
        }
        if let Err(err) = self.record_import(imported_chats, imported_spaces) {
            errors.push(format!("import marker: {err}"));
        }

        emit(ImportEvent::Summary {
            imported_chats,
            imported_spaces,
            skipped_chats,
            skipped_spaces,
            journals_copied,
            ledger_rows_merged,
            errors,
        });
        Ok(())
    }

    fn import_chat(
        &self,
        source_store: &DocsStore,
        chat: &zeron_proto::Chat,
        source_journals: &Path,
        from_account: bool,
    ) -> Result<bool, EngineError> {
        if let Some(bytes) = source_store.load_snapshot(&chat.id)?
            && !self.inner.target_store.has_snapshot(&chat.id)?
        {
            let bytes = if from_account {
                history_only(bytes)?
            } else {
                bytes
            };
            self.inner.target_store.save_snapshot_with_cursor(
                &chat.id,
                &bytes,
                0,
                CHAT2_DOC_EPOCH,
            )?;
        }

        if from_account {
            for sub in source_store.subagent_snapshot_ids(&chat.id)? {
                if !self.inner.target_store.has_snapshot(&sub)?
                    && let Some(bytes) = source_store.load_snapshot(&sub)?
                {
                    let bytes = history_only(bytes)?;
                    self.inner.target_store.save_snapshot_with_cursor(
                        &sub,
                        &bytes,
                        0,
                        CHAT2_DOC_EPOCH,
                    )?;
                }
            }
        }
        let src_files = journal_paths(source_journals, &chat.id)?;
        let dst_files = journal_paths(&self.inner.target_journals, &chat.id)?;
        let copied = if from_account {
            // Never revive a synced turn or propagate its resume marker.
            if crate::run_journal::finished_journal(&src_files.events)? {
                copy_file_atomically(&src_files.tool_policy, &dst_files.tool_policy)?;
                copy_file_atomically(&src_files.events, &dst_files.events)?
            } else {
                false
            }
        } else {
            let copied = copy_file_atomically(&src_files.events, &dst_files.events)?;
            copy_file_atomically(&src_files.resume, &dst_files.resume)?;
            copy_file_atomically(&src_files.tool_policy, &dst_files.tool_policy)?;
            copied
        };

        let mut row = chat.clone();
        row.room_gen = Some(CHAT2_DOC_EPOCH);
        self.inner.workspace.import_chat_row(&row)?;
        Ok(copied)
    }
}

// A copy may carry history, but queued prompts and pending commands
// belong to the original host. Opening a doc can otherwise run them twice.
fn history_only(bytes: Vec<u8>) -> Result<Vec<u8>, EngineError> {
    use zeron_doc::{SessionCommandStatus, SessionDoc};

    let raw = loro::LoroDoc::new();
    raw.import(&bytes)
        .map_err(|e| EngineError::Other(format!("account snapshot import failed: {e}")))?;
    let doc = SessionDoc::from_doc(raw);
    let mut changed = false;
    for entry in doc.read_commands_whole()? {
        if entry.status == SessionCommandStatus::Pending {
            doc.set_command_status(&entry.id, SessionCommandStatus::Cancelled, None)?;
            changed = true;
        }
    }
    for item in doc.read_queue()? {
        doc.remove_queued(&item.id)?;
        changed = true;
    }
    if !changed {
        return Ok(bytes);
    }
    if !doc.read_queue()?.is_empty()
        || doc
            .read_commands_whole()?
            .iter()
            .any(|c| c.status == SessionCommandStatus::Pending)
    {
        return Err(EngineError::Other(
            "account copy still has pending work".into(),
        ));
    }
    Ok(doc.export_snapshot()?)
}

#[cfg(target_os = "linux")]
fn rename_noreplace(src: &Path, dst: &Path) -> std::io::Result<bool> {
    use std::os::unix::ffi::OsStrExt;
    let src_c = std::ffi::CString::new(src.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let dst_c = std::ffi::CString::new(dst.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            src_c.as_ptr(),
            libc::AT_FDCWD,
            dst_c.as_ptr(),
            libc::RENAME_NOREPLACE as libc::c_uint,
        )
    };
    if rc == 0 {
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::EEXIST) {
        return Ok(false);
    }
    Err(err)
}

#[cfg(target_os = "macos")]
fn rename_noreplace(src: &Path, dst: &Path) -> std::io::Result<bool> {
    use std::os::unix::ffi::OsStrExt;
    let src_c = std::ffi::CString::new(src.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let dst_c = std::ffi::CString::new(dst.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let rc = unsafe { libc::renamex_np(src_c.as_ptr(), dst_c.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 {
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::EEXIST) {
        return Ok(false);
    }
    Err(err)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn rename_noreplace(_src: &Path, _dst: &Path) -> std::io::Result<bool> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "atomic no-replace rename is unavailable on this platform",
    ))
}

fn copy_file_atomically(src: &Path, dst: &Path) -> std::io::Result<bool> {
    if !src.is_file() || dst.exists() {
        return Ok(false);
    }
    let Some(parent) = dst.parent() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destination path has no parent directory",
        ));
    };
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".imp-{}.tmp", uuid::Uuid::new_v4().simple()));
    let write_res = (|| -> std::io::Result<()> {
        let mut reader = std::fs::File::open(src)?;
        let mut writer = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        std::io::copy(&mut reader, &mut writer)?;
        writer.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    match std::fs::hard_link(&tmp, dst) {
        Ok(()) => {
            let _ = std::fs::remove_file(&tmp);
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&tmp);
            Ok(false)
        }
        Err(hard_link_err) => match rename_noreplace(&tmp, dst) {
            Ok(true) => Ok(true),
            Ok(false) => {
                let _ = std::fs::remove_file(&tmp);
                Ok(false)
            }
            Err(_) => {
                let _ = std::fs::remove_file(&tmp);
                Err(hard_link_err)
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::ImportEvent;

    #[test]
    fn import_events_serialize_camel_case() {
        let summary = serde_json::to_value(ImportEvent::Summary {
            imported_chats: 2,
            imported_spaces: 1,
            skipped_chats: 0,
            skipped_spaces: 0,
            journals_copied: 2,
            ledger_rows_merged: 3,
            errors: Vec::new(),
        })
        .expect("serialize");
        assert_eq!(summary["kind"], "summary");
        assert_eq!(
            summary["importedChats"], 2,
            "fields must be camelCase: {summary}"
        );
        let chat = serde_json::to_value(ImportEvent::Chat {
            index: 0,
            total: 2,
            chat_id: "c1".into(),
            title: None,
        })
        .expect("serialize");
        assert_eq!(chat["chatId"], "c1", "fields must be camelCase: {chat}");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn rename_noreplace_never_clobbers_existing_destination() {
        let dir = tempfile::tempdir().unwrap();
        let src_new = dir.path().join("src_new");
        let dst_new = dir.path().join("dst_new");
        std::fs::write(&src_new, b"fresh").unwrap();
        assert!(super::rename_noreplace(&src_new, &dst_new).unwrap());
        assert!(!src_new.exists());
        assert_eq!(std::fs::read(&dst_new).unwrap(), b"fresh");

        let src_race = dir.path().join("src_race");
        std::fs::write(&src_race, b"stale-overwrite").unwrap();
        assert!(
            !super::rename_noreplace(&src_race, &dst_new).unwrap(),
            "rename_noreplace must refuse to overwrite an already-present destination"
        );
        assert_eq!(std::fs::read(&dst_new).unwrap(), b"fresh");
        assert!(src_race.exists());
    }
}

pub fn marker_grants_read_root(data_dir: &Path, org_id: &str, user_id: &str) -> Option<PathBuf> {
    let marker: Marker = std::fs::read_to_string(data_dir.join(MARKER_FILE))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())?;
    let hit = marker
        .imports
        .iter()
        .any(|e| e.org_id == org_id && e.user_id == user_id);
    let uploads = data_dir.join("profiles").join("local").join("uploads");
    (hit && uploads.is_dir()).then_some(uploads)
}
