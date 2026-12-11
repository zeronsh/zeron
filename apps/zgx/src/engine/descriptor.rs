//! Per-profile engine descriptor and path resolution, backed by `zeron_launch`.

use std::path::{Path, PathBuf};

#[allow(unused_imports)]
pub use zeron_launch::{
    DESCRIPTOR_FILE, EngineDescriptor, descriptor_path, local_profile_root, profile_held,
    read_descriptor, sanitize_path_id, synced_profile_root,
};

pub fn valid_profile_id(id: &str) -> bool {
    let trimmed = id.trim();
    !trimmed.is_empty() && trimmed != "." && !trimmed.contains("..")
}

pub fn token_file_for(desc: &EngineDescriptor, profile_root: &Path) -> PathBuf {
    let file = &desc.ipc_token_file;
    if file.as_os_str().is_empty() {
        profile_root.join("ipc-token")
    } else if file.is_absolute() {
        file.clone()
    } else {
        profile_root.join(file)
    }
}

/// True when either a legacy root lock, an active descriptor bound to `primary_port`,
/// or the primary profile's own `engine.lock` is currently held.
pub fn primary_profile_held(data_dir: &Path, primary_port: u16) -> bool {
    if zeron_launch::data_dir_held(data_dir) {
        return true;
    }
    if zeron_launch::list_active_descriptors(data_dir)
        .iter()
        .any(|desc| desc.port == primary_port)
    {
        return true;
    }
    if zeron_proto::keeps_chats_local(data_dir) {
        return profile_held(&local_profile_root(data_dir));
    }
    let session_path = data_dir.join("session.json");
    if let Ok(raw) = std::fs::read_to_string(&session_path)
        && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw)
        && let (Some(org_id), Some(user_id)) = (
            parsed.get("orgId").and_then(|v| v.as_str()),
            parsed.pointer("/user/id").and_then(|v| v.as_str()),
        )
        && valid_profile_id(org_id)
        && valid_profile_id(user_id)
    {
        return profile_held(&synced_profile_root(data_dir, org_id, user_id));
    }
    if !session_path.exists() {
        return profile_held(&local_profile_root(data_dir));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

    #[test]
    fn sanitize_path_id_matches_engine_profile_and_blocks_traversal() {
        assert_eq!(sanitize_path_id("org_01ABC-xyz"), "org_01ABC-xyz");
        assert_eq!(sanitize_path_id("org/example"), "org_example");
        assert_eq!(sanitize_path_id("user@example.com"), "user_example_com");
        assert_eq!(sanitize_path_id("../escape"), "___escape");
        assert!(!valid_profile_id(""));
        assert!(!valid_profile_id("."));
        assert!(!valid_profile_id(".."));
        assert!(!valid_profile_id("org/../other"));
        assert!(valid_profile_id("org_01HXYZ"));
    }

    #[test]
    fn profile_roots_match_expected_layout() {
        let base = Path::new("/tmp/zeron-data");
        assert_eq!(
            local_profile_root(base),
            PathBuf::from("/tmp/zeron-data/profiles/local")
        );
        assert_eq!(
            synced_profile_root(base, "org/example", "user@example.com"),
            PathBuf::from("/tmp/zeron-data/orgs/org_example/user_example_com")
        );
    }

    #[test]
    fn reads_descriptor_camel_case_and_resolves_token_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = synced_profile_root(dir.path(), "org_a", "user_1");
        std::fs::create_dir_all(&root).unwrap();
        let json = serde_json::json!({
            "pid": 4242,
            "port": 51234,
            "buildId": "abc123",
            "orgId": "org_a",
            "userId": "user_1",
            "scope": "synced",
            "ipcTokenFile": root.join("ipc-token"),
            "startedAtMs": 1_700_000_000_000i64
        });
        std::fs::write(descriptor_path(&root), json.to_string()).unwrap();

        let desc = read_descriptor(&root).expect("descriptor parsed");
        assert_eq!(desc.pid, 4242);
        assert_eq!(desc.port, 51234);
        assert_eq!(desc.build_id.as_deref(), Some("abc123"));
        assert_eq!(desc.org_id.as_deref(), Some("org_a"));
        assert_eq!(desc.user_id.as_deref(), Some("user_1"));
        assert_eq!(desc.scope, "synced");
        assert_eq!(desc.started_at_ms, 1_700_000_000_000);
        assert_eq!(token_file_for(&desc, &root), root.join("ipc-token"));
    }

    #[test]
    fn profile_held_detects_exclusive_engine_lock() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!profile_held(dir.path()));

        let lock = File::options()
            .create(true)
            .read(true)
            .write(true)
            .open(dir.path().join("engine.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        assert!(profile_held(dir.path()));
        drop(lock);
        assert!(!profile_held(dir.path()));
    }
}
