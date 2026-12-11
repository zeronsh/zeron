use serde::{Deserialize, Serialize};

pub mod capabilities {
    pub const COMPOSER_REFERENCES_V1: &str = "composer-references-v1";
    pub const MESSAGE_QUEUE_V1: &str = "message-queue-v1";
    pub const MESSAGE_QUEUE_ACTIONS_V1: &str = "message-queue-actions-v1";
    pub const MESSAGE_QUEUE_ATTACHMENTS_V1: &str = "message-queue-attachments-v1";
    pub const MESSAGE_QUEUE_CLEAN_ATTACHMENT_TEXT_V1: &str =
        "message-queue-clean-attachment-text-v1";
    pub const MESSAGE_QUEUE_EDIT_LEASE_V1: &str = "message-queue-edit-lease-v1";
    pub const HARNESS_UPDATES_V1: &str = "harness-updates-v1";
    pub const PROJECTLESS_SCRATCH_V1: &str = "projectless-scratch-v1";
    pub const SIDEBAR_SECTION_ORDER_V1: &str = "sidebar-section-order-v1";
    pub const DESKTOP_NOTIFICATIONS_V1: &str = "desktop-notifications-v1";
    pub const PROVIDER_SWITCH_V1: &str = "provider-switch-v1";
    pub const BACKGROUND_TASKS_V1: &str = "background-tasks-v1";
    pub const ZGX_INTERFACE_V1: &str = "zgx-interface-v1";
    pub const UPDATE_ABILITY_V1: &str = "update-ability-v1";
    pub const ATTACHMENT_STORE_V1: &str = "attachment-store-v1";

    pub const ASYNC_DELEGATION_V1: &str = "async-delegation-v1";
    pub const MULTIPLAYER_V1: &str = "multiplayer-v1";
    pub const SESSION_COMMENTS_V1: &str = "session-comments-v1";

    pub const CURRENT: &[&str] = &[
        COMPOSER_REFERENCES_V1,
        MESSAGE_QUEUE_V1,
        MESSAGE_QUEUE_ACTIONS_V1,
        MESSAGE_QUEUE_ATTACHMENTS_V1,
        MESSAGE_QUEUE_CLEAN_ATTACHMENT_TEXT_V1,
        MESSAGE_QUEUE_EDIT_LEASE_V1,
        HARNESS_UPDATES_V1,
        PROJECTLESS_SCRATCH_V1,
        SIDEBAR_SECTION_ORDER_V1,
        PROVIDER_SWITCH_V1,
        BACKGROUND_TASKS_V1,
        ZGX_INTERFACE_V1,
        UPDATE_ABILITY_V1,
        ATTACHMENT_STORE_V1,
        ASYNC_DELEGATION_V1,
        MULTIPLAYER_V1,
        SESSION_COMMENTS_V1,
        crate::voice::remote::CAPABILITY,
    ];

    pub fn current() -> Vec<String> {
        CURRENT.iter().map(|value| (*value).to_string()).collect()
    }
}

pub const KEEP_CHATS_LOCAL_FILE: &str = "keep-chats-local";
pub const DISABLE_ERROR_REPORTING_FILE: &str = "disable-error-reporting";

pub fn keeps_chats_local(data_dir: &std::path::Path) -> bool {
    data_dir.join(KEEP_CHATS_LOCAL_FILE).exists()
}

pub fn set_keep_chats_local(data_dir: &std::path::Path, on: bool) -> std::io::Result<()> {
    let marker = data_dir.join(KEEP_CHATS_LOCAL_FILE);
    if on {
        std::fs::create_dir_all(data_dir)?;
        std::fs::write(marker, b"")
    } else {
        match std::fs::remove_file(marker) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
}

pub fn error_reporting_disabled_by_env() -> bool {
    matches!(
        std::env::var("ZERON_DISABLE_ERROR_REPORTING")
            .ok()
            .as_deref()
            .map(str::trim),
        Some("1" | "true" | "TRUE" | "yes" | "YES")
    )
}

pub fn error_reporting_preference(data_dir: &std::path::Path) -> bool {
    !data_dir.join(DISABLE_ERROR_REPORTING_FILE).exists()
}

pub fn error_reporting_enabled(data_dir: &std::path::Path) -> bool {
    !error_reporting_disabled_by_env() && error_reporting_preference(data_dir)
}

pub fn set_error_reporting_enabled(data_dir: &std::path::Path, on: bool) -> std::io::Result<()> {
    let marker = data_dir.join(DISABLE_ERROR_REPORTING_FILE);
    if on {
        match std::fs::remove_file(marker) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    } else {
        std::fs::create_dir_all(data_dir)?;
        std::fs::write(marker, b"")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceScope {
    Local,
    Synced,
    Development,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    pub device_id: String,
    pub workspace_scope: WorkspaceScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_sdk_version: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
}

impl EngineInfo {
    pub fn supports(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|value| value == capability)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_scope_uses_wire_safe_names() {
        for (scope, encoded) in [
            (WorkspaceScope::Local, "\"local\""),
            (WorkspaceScope::Synced, "\"synced\""),
            (WorkspaceScope::Development, "\"development\""),
        ] {
            assert_eq!(serde_json::to_string(&scope).unwrap(), encoded);
            assert_eq!(
                serde_json::from_str::<WorkspaceScope>(encoded).unwrap(),
                scope
            );
        }
    }

    #[test]
    fn engine_info_uses_camel_case_fields() {
        let info = EngineInfo {
            device_id: "device-1".into(),
            workspace_scope: WorkspaceScope::Local,
            cursor_sdk_version: Some("1.0.31".into()),
            capabilities: capabilities::current(),
            build: None,
        };
        assert_eq!(
            serde_json::to_value(&info).unwrap(),
            serde_json::json!({
                "deviceId": "device-1",
                "workspaceScope": "local",
                "cursorSdkVersion": "1.0.31",
                "capabilities": [
                    "composer-references-v1",
                    "message-queue-v1",
                    "message-queue-actions-v1",
                    "message-queue-attachments-v1",
                    "message-queue-clean-attachment-text-v1",
                    "message-queue-edit-lease-v1",
                    "harness-updates-v1",
                    "projectless-scratch-v1",
                    "sidebar-section-order-v1",
                    "provider-switch-v1",
                    "background-tasks-v1",
                    "zgx-interface-v1",
                    "update-ability-v1",
                    "attachment-store-v1",
                    "async-delegation-v1",
                    "multiplayer-v1",
                    "session-comments-v1",
                    "voice-client-media-v1"
                ],
            })
        );
    }

    #[test]
    fn old_engine_info_defaults_to_no_capabilities() {
        let info: EngineInfo = serde_json::from_value(serde_json::json!({
            "deviceId": "old",
            "workspaceScope": "synced"
        }))
        .unwrap();
        assert!(info.capabilities.is_empty());
        assert!(info.cursor_sdk_version.is_none());
        assert!(!info.supports(capabilities::MESSAGE_QUEUE_V1));
        assert!(!info.supports(capabilities::COMPOSER_REFERENCES_V1));
    }

    #[test]
    fn error_reporting_preference_persists_with_marker_file() {
        let dir = std::env::temp_dir().join(format!(
            "zeron-proto-err-pref-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(error_reporting_preference(&dir));
        set_error_reporting_enabled(&dir, false).unwrap();
        assert!(!error_reporting_preference(&dir));
        assert!(dir.join(DISABLE_ERROR_REPORTING_FILE).exists());
        set_error_reporting_enabled(&dir, true).unwrap();
        assert!(error_reporting_preference(&dir));
        assert!(!dir.join(DISABLE_ERROR_REPORTING_FILE).exists());
        set_error_reporting_enabled(&dir, true).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
