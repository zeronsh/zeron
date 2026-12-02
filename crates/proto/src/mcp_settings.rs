//! Local preferences for Zeron's built-in MCP server.
//! Marker files in the engine's data folder are read when an agent starts.

use std::path::{Path, PathBuf};

pub const DISABLED_MARKER: &str = "zeron-mcp-disabled";
const CREATED_CHATS_DISABLED_MARKER: &str = "zeron-mcp-created-chats-disabled";
const MCP_CHAT_SUFFIX: &str = "-mcp";
pub const CUSTOMIZATIONS_DISABLED_MARKER: &str = "zeron-mcp-customizations-disabled";

/// Snapshot of local built-in MCP toggles resolved against one data dir.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct McpSettings {
    pub user_enabled: bool,
    pub created_chats_enabled: bool,
    pub customizations_enabled: bool,
}

impl McpSettings {
    pub fn load(data_dir: Option<&Path>) -> Self {
        let dir = settings_dir(data_dir);
        let user_enabled = dir
            .as_deref()
            .is_none_or(|d| !d.join(DISABLED_MARKER).exists());
        let created_chats_enabled = dir
            .as_deref()
            .is_none_or(|d| !d.join(CREATED_CHATS_DISABLED_MARKER).exists());
        let customizations_enabled = dir
            .as_deref()
            .is_none_or(|d| !d.join(CUSTOMIZATIONS_DISABLED_MARKER).exists());
        Self {
            user_enabled,
            created_chats_enabled,
            customizations_enabled,
        }
    }
}

pub fn settings_dir(data_dir: Option<&Path>) -> Option<PathBuf> {
    data_dir.map(Path::to_path_buf).or_else(|| {
        std::env::var_os("ZERON_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".zeron")))
    })
}

fn set_marker(data_dir: &Path, marker_name: &str, enabled: bool) -> std::io::Result<()> {
    let marker = data_dir.join(marker_name);
    if enabled {
        match std::fs::remove_file(marker) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    } else {
        std::fs::create_dir_all(data_dir)?;
        std::fs::write(marker, b"")
    }
}

/// Missing marker preserves the existing default: chat and visual tools enabled.
pub fn user_enabled(data_dir: Option<&Path>) -> bool {
    settings_dir(data_dir).is_none_or(|dir| !dir.join(DISABLED_MARKER).exists())
}

pub fn set_user_enabled(data_dir: &Path, enabled: bool) -> std::io::Result<()> {
    set_marker(data_dir, DISABLED_MARKER, enabled)
}

/// The first run on another device can arrive before the registry row.
/// Keep the origin on the id and the random prefix usable for chat lookup.
pub fn new_mcp_chat_id() -> String {
    format!("{}{MCP_CHAT_SUFFIX}", uuid::Uuid::new_v4())
}

pub fn created_chats_enabled(data_dir: Option<&Path>) -> bool {
    settings_dir(data_dir).is_none_or(|dir| !dir.join(CREATED_CHATS_DISABLED_MARKER).exists())
}

pub fn set_created_chats_enabled(data_dir: &Path, enabled: bool) -> std::io::Result<()> {
    set_marker(data_dir, CREATED_CHATS_DISABLED_MARKER, enabled)
}

/// Older MCP-created children are identifiable by their explicit child kind.
pub fn inject_in_chat(
    data_dir: Option<&Path>,
    chat_id: &str,
    legacy_mcp_child: impl FnOnce() -> bool,
) -> bool {
    user_enabled(data_dir)
        && (created_chats_enabled(data_dir)
            || !(chat_id.ends_with(MCP_CHAT_SUFFIX) || legacy_mcp_child()))
}

/// Customization tools (plugins, templates, themes). Enabled by default while
/// built-in MCP tools are enabled; disabling hides those 21 tools.
pub fn customizations_enabled(data_dir: Option<&Path>) -> bool {
    settings_dir(data_dir).is_none_or(|dir| !dir.join(CUSTOMIZATIONS_DISABLED_MARKER).exists())
}

pub fn set_customizations_enabled(data_dir: &Path, enabled: bool) -> std::io::Result<()> {
    set_marker(data_dir, CUSTOMIZATIONS_DISABLED_MARKER, enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn created_chats_switch_skips_only_their_server() {
        let dir = std::env::temp_dir().join(new_mcp_chat_id());
        let path = Some(dir.as_path());
        let chat = new_mcp_chat_id();
        assert!(inject_in_chat(path, &chat, || false));
        set_created_chats_enabled(&dir, false).unwrap();
        assert!(!inject_in_chat(path, &chat, || panic!("row not synced yet")));
        assert!(!inject_in_chat(path, "old-mcp-child", || true));
        assert!(inject_in_chat(path, "manual-side-chat", || false));
        set_created_chats_enabled(&dir, true).unwrap();
        assert!(inject_in_chat(path, &chat, || false));
        set_user_enabled(&dir, false).unwrap();
        assert!(!inject_in_chat(path, &chat, || false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mcp_settings_persist_independently() {
        let dir = std::env::temp_dir().join(format!("zeron-mcp-setting-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let initial = McpSettings::load(Some(&dir));
        assert!(initial.user_enabled);
        assert!(initial.created_chats_enabled);
        assert!(initial.customizations_enabled);

        set_customizations_enabled(&dir, false).unwrap();
        assert!(!customizations_enabled(Some(&dir)));
        assert!(user_enabled(Some(&dir)));

        set_user_enabled(&dir, false).unwrap();
        assert!(!user_enabled(Some(&dir)));

        set_user_enabled(&dir, true).unwrap();
        assert!(user_enabled(Some(&dir)));
        assert!(!customizations_enabled(Some(&dir)));

        set_customizations_enabled(&dir, true).unwrap();
        assert!(customizations_enabled(Some(&dir)));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
