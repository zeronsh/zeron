use serde::{Deserialize, Serialize};

pub const CLOUD_PLATFORM: &str = "cloud";

pub const CLOUD_DEVICE_PREFIX: &str = "cloud-";

pub const CLOUD_ACCOUNT_CAPABILITY: &str = "cloud-account";

pub const CLOUD_SESSION_CAPABILITY: &str = "cloud-session";

pub const CLOUD_HARNESSES: &[&str] = &[
    "codex",
    "claude-code",
    "cursor",
    "devin",
    "grok",
    "hermes",
    "fx",
    "pi",
    "opencode",
    "antigravity",
    "muse",
];

pub const CLOUD_SETUP_KEY: &str = "cloudSetup";

pub const CLOUD_STAGE_UPDATING: &str = "updating";
pub const CLOUD_STAGE_SLOW: &str = "slow";

pub fn cloud_setup_step(call: &crate::ToolCall) -> Option<&str> {
    match call {
        crate::ToolCall::Unknown {
            input: Some(input), ..
        } => input.get(CLOUD_SETUP_KEY)?.as_str(),
        _ => None,
    }
}

const CLOUD_SETUP_ENTRY_SUFFIX: &str = ".cloud-setup";

pub fn cloud_setup_entry_id(message_id: &str) -> String {
    format!("{message_id}{CLOUD_SETUP_ENTRY_SUFFIX}")
}

pub fn cloud_setup_message_id(entry_id: &str) -> Option<&str> {
    entry_id.strip_suffix(CLOUD_SETUP_ENTRY_SUFFIX)
}

pub fn cloud_setup_part_id(message_id: &str, slot: &str) -> String {
    format!("{message_id}.cloud-{slot}")
}

pub fn is_cloud_device(device_id: &str, platform: &str) -> bool {
    platform == CLOUD_PLATFORM || device_id.starts_with(CLOUD_DEVICE_PREFIX)
}

pub const CLOUD_STATES_HEADER: &str = "x-zeron-cloud-states";

pub const CLOUD_STATES_UNDERSTOOD: &str = "data_expired";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudState {
    #[default]
    Off,
    Provisioning,
    Starting,
    Ready,
    Sleeping,
    Stopping,
    Deleting,
    Error,
    #[serde(rename = "data_expired", alias = "dataExpired")]
    DataExpired,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudMachine {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub vcpu: f64,
    #[serde(default, rename = "memoryGB")]
    pub memory_gb: f64,
    #[serde(default, rename = "diskGiB")]
    pub disk_gib: f64,
    #[serde(default)]
    pub credit_multiplier: f64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudDisk {
    #[serde(default, rename = "usedGiB")]
    pub used_gib: f64,
    #[serde(default, rename = "capacityGiB")]
    pub capacity_gib: f64,
    #[serde(default)]
    pub level: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudWakeBlocked {
    #[serde(default)]
    pub reason: String,
    #[serde(default, rename = "neededGiB", skip_serializing_if = "Option::is_none")]
    pub needed_gib: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudStatus {
    pub state: CloudState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<i64>,
    #[serde(default)]
    pub awake_sessions: u32,
    #[serde(default)]
    pub max_awake_sessions: u32,
    #[serde(default)]
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub machines: Vec<CloudMachine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<CloudReach>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloudReach {
    #[default]
    Devices,
    Isolated,
}

impl CloudReach {
    pub fn as_str(self) -> &'static str {
        match self {
            CloudReach::Devices => "devices",
            CloudReach::Isolated => "isolated",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSession {
    pub chat_id: String,
    pub device_id: String,
    pub space_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub state: CloudState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<i64>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<CloudReach>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<CloudDisk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_blocked: Option<CloudWakeBlocked>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_recovered_at: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSessions {
    #[serde(default)]
    pub sessions: Vec<CloudSession>,
    #[serde(default)]
    pub available: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudUsageDay {
    pub day: String,
    pub credits: f64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudUsage {
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub days: Vec<CloudUsageDay>,
    #[serde(default)]
    pub credits: f64,
    #[serde(default)]
    pub balance: f64,
    #[serde(default)]
    pub available: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillingPlan {
    pub id: String,
    pub name: String,
    pub price_cents: u32,
    pub monthly_credits: f64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillingSubscription {
    #[serde(flatten)]
    pub plan: BillingPlan,
    pub status: String,
    pub period_end: i64,
    pub cancel_at_period_end: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillingCredits {
    #[serde(default)]
    pub monthly: f64,
    #[serde(default)]
    pub monthly_total: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_ends_at: Option<i64>,
    #[serde(default)]
    pub extra: f64,
    #[serde(default)]
    pub total: f64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillingPack {
    pub price_cents: u32,
    pub credits: f64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillingStatus {
    #[serde(default)]
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<BillingSubscription>,
    #[serde(default)]
    pub credits: BillingCredits,
    #[serde(default)]
    pub plans: Vec<BillingPlan>,
    #[serde(default)]
    pub pack: BillingPack,
    #[serde(default)]
    pub has_customer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillingLink {
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VaultProvider {
    Codex,
    Claude,
    Github,
    AnthropicKey,
    OpenaiKey,
    OpenrouterKey,
    GeminiKey,
    XaiKey,
    DeepseekKey,
    AiGatewayKey,
    MetaKey,
    CursorKey,
    Copilot,
    Devin,
    Grok,
    XaiOauth,
    Nous,
    Antigravity,
    Muse,
}

impl VaultProvider {
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == value)
    }

    pub const ALL: [VaultProvider; 19] = [
        VaultProvider::Codex,
        VaultProvider::Claude,
        VaultProvider::Github,
        VaultProvider::AnthropicKey,
        VaultProvider::OpenaiKey,
        VaultProvider::OpenrouterKey,
        VaultProvider::GeminiKey,
        VaultProvider::XaiKey,
        VaultProvider::DeepseekKey,
        VaultProvider::AiGatewayKey,
        VaultProvider::MetaKey,
        VaultProvider::CursorKey,
        VaultProvider::Copilot,
        VaultProvider::Devin,
        VaultProvider::Grok,
        VaultProvider::XaiOauth,
        VaultProvider::Nous,
        VaultProvider::Antigravity,
        VaultProvider::Muse,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            VaultProvider::Codex => "codex",
            VaultProvider::Claude => "claude",
            VaultProvider::Github => "github",
            VaultProvider::AnthropicKey => "anthropic-key",
            VaultProvider::OpenaiKey => "openai-key",
            VaultProvider::OpenrouterKey => "openrouter-key",
            VaultProvider::GeminiKey => "gemini-key",
            VaultProvider::XaiKey => "xai-key",
            VaultProvider::DeepseekKey => "deepseek-key",
            VaultProvider::AiGatewayKey => "ai-gateway-key",
            VaultProvider::MetaKey => "meta-key",
            VaultProvider::CursorKey => "cursor-key",
            VaultProvider::Copilot => "copilot",
            VaultProvider::Devin => "devin",
            VaultProvider::Grok => "grok",
            VaultProvider::XaiOauth => "xai-oauth",
            VaultProvider::Nous => "nous",
            VaultProvider::Antigravity => "antigravity",
            VaultProvider::Muse => "muse",
        }
    }

    pub fn is_api_key(self) -> bool {
        self.as_str().ends_with("-key")
    }

    pub fn key_vendor(self) -> Option<&'static str> {
        Some(match self {
            VaultProvider::AnthropicKey => "Anthropic",
            VaultProvider::OpenaiKey => "OpenAI",
            VaultProvider::OpenrouterKey => "OpenRouter",
            VaultProvider::GeminiKey => "Google Gemini",
            VaultProvider::XaiKey => "xAI",
            VaultProvider::DeepseekKey => "DeepSeek",
            VaultProvider::AiGatewayKey => "Vercel AI Gateway",
            VaultProvider::MetaKey => "Meta",
            VaultProvider::CursorKey => "Cursor",
            _ => return None,
        })
    }

    pub fn login_it_replaces(self) -> Option<VaultProvider> {
        match self {
            VaultProvider::AnthropicKey => Some(VaultProvider::Claude),
            VaultProvider::OpenaiKey => Some(VaultProvider::Codex),
            VaultProvider::XaiKey => Some(VaultProvider::Grok),
            VaultProvider::GeminiKey => Some(VaultProvider::Antigravity),
            VaultProvider::MetaKey => Some(VaultProvider::Muse),
            _ => None,
        }
    }
}

pub const VAULT_PROVIDERS_HEADER: &str = "x-zeron-vault-providers";

pub fn vault_providers_understood() -> String {
    VaultProvider::ALL
        .iter()
        .map(|p| p.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

fn known_connections<'de, D>(deserializer: D) -> Result<Vec<VaultConnection>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(raw
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VaultConnectionStatus {
    #[default]
    Connected,
    NeedsReconnect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultConnection {
    pub provider: VaultProvider,
    pub status: VaultConnectionStatus,
    #[serde(default)]
    pub authorized_devices: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub updated_at: i64,
    #[serde(default)]
    pub accounts: u32,
    #[serde(default)]
    pub has_active: bool,
}

pub const CLOUD_ACCOUNTS_DEVICE: &str = "cloud";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultAccount {
    pub slot: String,
    pub status: VaultConnectionStatus,
    pub active: bool,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub authorized_devices: Vec<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultAccountProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultDevice {
    pub device_id: String,
    pub kind: String,
    pub enrolled_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    #[serde(default, deserialize_with = "known_connections")]
    pub connections: Vec<VaultConnection>,
    #[serde(default)]
    pub devices: Vec<VaultDevice>,
    #[serde(default)]
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_install_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubDeviceFlow {
    pub flow_id: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval_secs: u64,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GithubConnectState {
    Pending,
    Connected,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubConnectProgress {
    pub state: GithubConnectState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub already_connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubRepo {
    pub full_name: String,
    pub clone_url: String,
    pub default_branch: String,
    pub private: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub pushed_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_wire_names_match_the_vault() {
        for provider in VaultProvider::ALL {
            let wire = serde_json::to_value(provider).unwrap();
            assert_eq!(wire, serde_json::Value::String(provider.as_str().into()));
        }
    }

    #[test]
    fn a_provider_this_build_doesnt_know_never_fails_the_status() {
        let status: VaultStatus = serde_json::from_value(serde_json::json!({
            "available": true,
            "connections": [
                {"provider": "codex", "status": "connected", "updatedAt": 1},
                {"provider": "some-later-key", "status": "connected", "updatedAt": 2},
                {"provider": "grok", "status": "needsReconnect", "updatedAt": 3},
            ],
        }))
        .unwrap();
        let providers: Vec<_> = status.connections.iter().map(|c| c.provider).collect();
        assert_eq!(providers, vec![VaultProvider::Codex, VaultProvider::Grok]);
        assert!(
            vault_providers_understood()
                .split(',')
                .all(|p| VaultProvider::parse(p).is_some())
        );
    }

    #[test]
    fn keys_and_logins_say_what_they_are() {
        for provider in VaultProvider::ALL {
            assert_eq!(
                provider.is_api_key(),
                provider.key_vendor().is_some(),
                "{provider:?}"
            );
        }
        assert_eq!(
            VaultProvider::XaiKey.login_it_replaces(),
            Some(VaultProvider::Grok)
        );
        assert_eq!(VaultProvider::OpenrouterKey.login_it_replaces(), None);
    }

    #[test]
    fn status_defaults_tolerate_missing_fields() {
        let unknown: CloudState = serde_json::from_str(r#""hibernating""#).unwrap();
        assert_eq!(unknown, CloudState::Unknown);
        let expired: CloudState = serde_json::from_str(r#""data_expired""#).unwrap();
        assert_eq!(expired, CloudState::DataExpired);
        for state in CLOUD_STATES_UNDERSTOOD.split(',') {
            let parsed: CloudState = serde_json::from_value(state.trim().into()).unwrap();
            assert_ne!(parsed, CloudState::Unknown, "{state}");
        }
        let status: CloudStatus = serde_json::from_str(r#"{"state":"sleeping"}"#).unwrap();
        assert_eq!(status.state, CloudState::Sleeping);
        assert!(!status.available);
    }
}
