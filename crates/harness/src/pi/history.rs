use crate::{HarnessError, process::Command, scratch::ScratchDir};
use serde_json::{Value, json};

const FILE_SENTINEL: &str = "const HISTORY_FILE = null;";

/// Earlier conversation to add to the session before its first prompt, without
/// a model turn.
pub(crate) struct PriorHistory {
    id: String,
    text: String,
}

impl PriorHistory {
    pub(crate) fn new(text: String) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            text,
        }
    }

    pub(super) fn configure(
        &self,
        cmd: &mut Command,
        scratch: &ScratchDir,
    ) -> Result<(), HarnessError> {
        let file = scratch.path().join("zeron-history.json");
        let body = json!({"id": self.id, "text": self.text}).to_string();
        super::mcp::write_private_file(&file, body.as_bytes())?;
        let literal = serde_json::to_string(&file.to_string_lossy()).expect("serializable path");
        let template = include_str!("history.mjs");
        debug_assert!(template.contains(FILE_SENTINEL));
        let source = template.replacen(
            FILE_SENTINEL,
            &format!("const HISTORY_FILE = {literal};"),
            1,
        );
        let extension = scratch.path().join("zeron-history.mjs");
        super::mcp::write_private_file(&extension, source.as_bytes())?;
        cmd.arg("--extension").arg(extension);
        Ok(())
    }

    /// Whether `get_entries` lists this very message: a resumed session may
    /// hold ones from earlier runs.
    pub(crate) fn added_to(&self, entries: &Value) -> bool {
        entries["entries"].as_array().is_some_and(|entries| {
            entries.iter().any(|entry| {
                entry["type"] == "custom_message" && entry["details"]["id"] == self.id.as_str()
            })
        })
    }
}
