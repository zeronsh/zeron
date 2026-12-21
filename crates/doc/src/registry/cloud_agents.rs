use super::*;

pub const KIND_CLOUD_AGENTS: &str = "cloudAgents";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudAgentChoice {
    NativeSubagents,
    CodeMode,
    ZeronMcpOnly,
}

impl CloudAgentChoice {
    pub fn field(self) -> &'static str {
        match self {
            Self::NativeSubagents => "nativeSubagents",
            Self::CodeMode => "codeMode",
            Self::ZeronMcpOnly => "zeronMcpOnly",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CloudAgentChoices {
    pub native_subagents: Option<bool>,
    pub code_mode: Option<bool>,
    pub zeron_mcp_only: Option<bool>,
}

impl CloudAgentChoices {
    fn of_row(row: &RegistryRow) -> Self {
        let read = |choice: CloudAgentChoice| row.fields.get(choice.field()).and_then(Value::as_bool);
        Self {
            native_subagents: read(CloudAgentChoice::NativeSubagents),
            code_mode: read(CloudAgentChoice::CodeMode),
            zeron_mcp_only: read(CloudAgentChoice::ZeronMcpOnly),
        }
    }

    pub fn get(&self, choice: CloudAgentChoice) -> Option<bool> {
        match choice {
            CloudAgentChoice::NativeSubagents => self.native_subagents,
            CloudAgentChoice::CodeMode => self.code_mode,
            CloudAgentChoice::ZeronMcpOnly => self.zeron_mcp_only,
        }
    }
}

impl RegistryDoc {
    pub fn cloud_agent_choices(&self, agent: &str) -> CloudAgentChoices {
        self.overlay_row(KIND_CLOUD_AGENTS, agent)
            .map(|row| CloudAgentChoices::of_row(&row))
            .unwrap_or_default()
    }

    pub fn all_cloud_agent_choices(&self) -> Vec<(String, CloudAgentChoices)> {
        self.overlay_rows(KIND_CLOUD_AGENTS)
            .into_iter()
            .map(|row| {
                let choices = CloudAgentChoices::of_row(&row);
                (row.id, choices)
            })
            .collect()
    }

    pub fn set_cloud_agent_choice(&mut self, agent: &str, choice: CloudAgentChoice, on: bool) {
        if self.cloud_agent_choices(agent).get(choice) == Some(on) {
            return;
        }
        self.write(KIND_CLOUD_AGENTS, agent, OpKind::Upsert, fields([(choice.field(), json!(on))]));
    }
}
