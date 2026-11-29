//! Gate for absolute host paths read outside any workspace root
//! (`GetPathsMetadata`, `ReadHostFile` — see
//! `docs/plans/2026-11-29-transcript-file-links.md` §13 O2, §8.4).
//!
//! Like t3code's `serverInternalPaths`: no user-path blocklist — `~/.ssh` or
//! `.env` are readable after an explicit click — but Zeron's own state is
//! never served: the engine data dir (credentials under `cloud/`, the
//! sqlite DBs, device/account state) except the user workspaces it holds
//! (`repos/`, `scratch/`), plus `/dev/fd`. Network paths (`//host`,
//! `\\host`) are rejected outright.

use std::path::{Component, Path, PathBuf};

use crate::repos;

/// Why an absolute host path may not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostPathRejection {
    /// `//host/share` or `\\host\share`: network shares are never opened.
    Network,
    /// Zeron-internal state/credentials/DB, or `/dev/fd`.
    Internal,
    /// Not an absolute path after `~` expansion (caller contract violation).
    NotAbsolute,
}

impl HostPathRejection {
    /// RPC error code (`ReadHostFile`: `blocked` | `network_path`).
    pub fn code(self) -> &'static str {
        match self {
            Self::Network => "network_path",
            Self::Internal => "blocked",
            Self::NotAbsolute => "blocked",
        }
    }
}

/// Folders inside the engine data dir that hold user workspaces rather than
/// Zeron state, so files under them stay readable.
const DATA_DIR_USER_ROOTS: &[&str] = &["repos", "scratch"];

/// Validate an absolute host path (`~/` allowed) for workspace-independent
/// reads, returning the canonical path (symlinks resolved when it exists).
pub fn resolve_host_path(data_dir: &Path, written: &str) -> Result<PathBuf, HostPathRejection> {
    if written.starts_with("//") || written.starts_with("\\\\") || written.starts_with("\\/") {
        return Err(HostPathRejection::Network);
    }
    if written.contains('\0') {
        return Err(HostPathRejection::Internal);
    }
    let expanded = repos::expand_home(written).map_err(|_| HostPathRejection::NotAbsolute)?;
    let path = PathBuf::from(&expanded);
    if !path.is_absolute() {
        return Err(HostPathRejection::NotAbsolute);
    }
    let canonical = canonicalize_lenient(&path);
    if is_proc_fd(&canonical) {
        return Err(HostPathRejection::Internal);
    }
    let data_dir = canonicalize_lenient(data_dir);
    if let Ok(rel) = canonical.strip_prefix(&data_dir) {
        let first = rel.components().next().and_then(|c| match c {
            Component::Normal(name) => name.to_str(),
            _ => None,
        });
        // Everything in the data dir is Zeron state except cloned/created
        // user workspaces (`repos/`) and projectless scratch folders.
        if !first.is_some_and(|name| DATA_DIR_USER_ROOTS.contains(&name)) {
            return Err(HostPathRejection::Internal);
        }
    }
    Ok(canonical)
}

/// `std::fs::canonicalize` when the path exists; otherwise a lexical
/// normalization (`.`, `..`, duplicate separators) of the absolute path, so
/// missing files still get a stable blocked/not-blocked decision.
fn canonicalize_lenient(path: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return canonical;
    }
    // Missing file: canonicalize the deepest existing ancestor (so symlinks
    // like `/var` → `/private/var` still resolve) and re-append the rest
    // with `.`/`..` handled lexically.
    let mut rest = Vec::new();
    let mut cursor = path;
    while let Some(parent) = cursor.parent() {
        if let Ok(canonical) = std::fs::canonicalize(cursor) {
            let mut out = canonical;
            for component in rest.iter().rev() {
                match component {
                    Component::CurDir => {}
                    Component::ParentDir => {
                        out.pop();
                    }
                    other => out.push(other.as_os_str()),
                }
            }
            return out;
        }
        rest.push(cursor.components().next_back().unwrap_or(Component::CurDir));
        cursor = parent;
    }
    path.to_path_buf()
}

/// `/dev/fd` (macOS) and its Linux resolution `/proc/self/fd`: reading them
/// would expose the engine's own open descriptors.
fn is_proc_fd(path: &Path) -> bool {
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return false;
    }
    let first = components.next().and_then(|c| match c {
        Component::Normal(name) => name.to_str(),
        _ => None,
    });
    match first {
        Some("dev") => components.next() == Some(Component::Normal(std::ffi::OsStr::new("fd"))),
        Some("proc") => {
            let second = components.next().and_then(|c| match c {
                Component::Normal(name) => name.to_str(),
                _ => None,
            });
            second == Some("self")
                && components.next() == Some(Component::Normal(std::ffi::OsStr::new("fd")))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn network_paths_rejected() {
        let dir = data_dir();
        assert_eq!(
            resolve_host_path(dir.path(), "//host/share/file.txt"),
            Err(HostPathRejection::Network)
        );
        assert_eq!(
            resolve_host_path(dir.path(), "\\\\host\\share\\file.txt"),
            Err(HostPathRejection::Network)
        );
    }

    #[test]
    fn engine_state_and_credentials_blocked() {
        let dir = data_dir();
        let cloud = dir.path().join("cloud");
        std::fs::create_dir_all(&cloud).unwrap();
        std::fs::write(dir.path().join("docs.sqlite3"), b"x").unwrap();
        std::fs::write(cloud.join("git-credentials"), b"x").unwrap();
        for path in [
            dir.path().join("docs.sqlite3"),
            dir.path().join("pull-requests.sqlite3-wal"),
            dir.path().join("repos.json"),
            cloud.join("git-credentials"),
            cloud.join("codex-home").join("auth.json"),
            dir.path().to_path_buf(),
        ] {
            let written = path.to_string_lossy().into_owned();
            assert_eq!(
                resolve_host_path(dir.path(), &written),
                Err(HostPathRejection::Internal),
                "{written}"
            );
        }
    }

    #[test]
    fn user_workspaces_in_data_dir_allowed() {
        let dir = data_dir();
        let file = dir.path().join("repos").join("repo").join("src/a.rs");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"x").unwrap();
        let written = file.to_string_lossy().into_owned();
        let resolved = resolve_host_path(dir.path(), &written).unwrap();
        assert!(resolved.ends_with("src/a.rs"));
    }

    #[test]
    fn ssh_and_env_not_blocked() {
        let dir = data_dir();
        // `~/` expands; `~/.ssh/x` is a user file, never blocked (§13 O2).
        let resolved = resolve_host_path(dir.path(), "~/.ssh/x").unwrap();
        assert!(resolved.ends_with(".ssh/x"), "{}", resolved.display());
        let home = repos::home_dir().join(".env");
        assert!(resolve_host_path(dir.path(), &home.to_string_lossy()).is_ok());
    }

    #[test]
    fn dev_fd_blocked() {
        let dir = data_dir();
        assert_eq!(
            resolve_host_path(dir.path(), "/dev/fd/3"),
            Err(HostPathRejection::Internal)
        );
    }

    #[test]
    fn relative_path_rejected() {
        let dir = data_dir();
        assert_eq!(
            resolve_host_path(dir.path(), "src/a.rs"),
            Err(HostPathRejection::NotAbsolute)
        );
    }

    #[test]
    fn symlink_into_state_dir_blocked() {
        let dir = data_dir();
        let cloud = dir.path().join("cloud");
        std::fs::create_dir_all(&cloud).unwrap();
        std::fs::write(cloud.join("git-credentials"), b"x").unwrap();
        // A link outside the data dir pointing into it still canonicalizes in.
        let outside = tempfile::tempdir().unwrap();
        let link = outside.path().join("innocent");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&cloud, &link).unwrap();
        #[cfg(unix)]
        assert_eq!(
            resolve_host_path(dir.path(), &link.join("git-credentials").to_string_lossy()),
            Err(HostPathRejection::Internal)
        );
    }

    #[test]
    fn dot_segments_normalized_for_missing_files() {
        let dir = data_dir();
        let written = format!("{}/../docs.sqlite3", dir.path().join("sub").display());
        assert_eq!(
            resolve_host_path(dir.path(), &written),
            Err(HostPathRejection::Internal)
        );
    }

    #[test]
    fn rejection_codes() {
        assert_eq!(HostPathRejection::Network.code(), "network_path");
        assert_eq!(HostPathRejection::Internal.code(), "blocked");
    }
}
