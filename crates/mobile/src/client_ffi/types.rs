use std::collections::HashMap;
use std::sync::Arc;

use zeron_client as zc;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum CoreError {
    #[error("not found: {message}")]
    NotFound { message: String },
    #[error("invalid argument: {message}")]
    InvalidArgument { message: String },
    #[error("host unavailable: {message}")]
    HostUnavailable { message: String },
    #[error("not supported by the host: {message}")]
    Unsupported { message: String },
    #[error("host error: {message}")]
    HostError { message: String },
    #[error("network: {message}")]
    Network { message: String },
    #[error("auth: {message}")]
    Auth { message: String },
    #[error("storage: {message}")]
    Storage { message: String },
    #[error("not implemented yet: {message}")]
    NotImplemented { message: String },
    #[error("client is shut down")]
    Closed,
    #[error("{message}")]
    Internal { message: String },
}

impl From<zc::ClientError> for CoreError {
    fn from(err: zc::ClientError) -> Self {
        use zc::ClientError as E;
        match err {
            E::NotFound(message) => CoreError::NotFound { message },
            E::InvalidArgument(message) => CoreError::InvalidArgument { message },
            E::HostUnavailable(message) => CoreError::HostUnavailable { message },
            E::Unsupported(message) => CoreError::Unsupported { message },
            E::Network(message) => CoreError::Network { message },
            E::HostError(message) => CoreError::HostError { message },
            E::Auth(message) => CoreError::Auth { message },
            E::Storage(message) => CoreError::Storage { message },
            E::NotImplemented(message) => CoreError::NotImplemented { message },
            E::Closed => CoreError::Closed,
            E::Internal(message) => CoreError::Internal { message },
        }
    }
}

pub type CoreResult<T> = Result<T, CoreError>;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PreviewTarget {
    pub proxy_port: u16,
    pub url: String,
    pub hostname: String,
}

impl From<zc::PreviewTarget> for PreviewTarget {
    fn from(target: zc::PreviewTarget) -> Self {
        Self {
            proxy_port: target.proxy_port,
            url: target.url,
            hostname: target.hostname,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum PreviewError {
    #[error("no service of the device listens on that port")]
    NoService,
    #[error("the device hosting the chat is offline")]
    DeviceOffline,
    #[error("the direct path or the local preview proxy is unavailable")]
    DirectUnavailable,
}

impl From<zc::PreviewError> for PreviewError {
    fn from(error: zc::PreviewError) -> Self {
        match error {
            zc::PreviewError::NoService => PreviewError::NoService,
            zc::PreviewError::DeviceOffline => PreviewError::DeviceOffline,
            zc::PreviewError::DirectUnavailable => PreviewError::DirectUnavailable,
        }
    }
}


#[derive(Debug, Clone, uniffi::Record)]
pub struct CoreConfig {
    pub edge_url: String,
    pub data_dir: String,
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
    #[uniffi(default = false)]
    pub relay_layer: bool,
}

impl From<CoreConfig> for zc::ClientConfig {
    fn from(c: CoreConfig) -> Self {
        zc::ClientConfig {
            edge_url: c.edge_url,
            data_dir: c.data_dir.into(),
            device_id: c.device_id,
            device_name: c.device_name,
            platform: c.platform,
            app_version: c.app_version,
            relay_layer: c.relay_layer,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AuthTokens {
    pub access_token: String,
    pub refresh_token: String,
}

impl From<zc::AuthTokens> for AuthTokens {
    fn from(t: zc::AuthTokens) -> Self {
        Self {
            access_token: t.access_token,
            refresh_token: t.refresh_token,
        }
    }
}

impl From<AuthTokens> for zc::AuthTokens {
    fn from(t: AuthTokens) -> Self {
        Self {
            access_token: t.access_token,
            refresh_token: t.refresh_token,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DemoFixture {
    Standard,
    NoProjects,
    IosOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TranscriptScale {
    Normal,
    Big,
    Huge,
    Turns {
        count: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum StreamSpeed {
    Realistic,
    Fast,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DemoOptions {
    pub fixture: DemoFixture,
    pub transcript_scale: TranscriptScale,
    pub stream_speed: StreamSpeed,
    pub long_reply: bool,
}

impl From<DemoOptions> for zc::DemoOptions {
    fn from(o: DemoOptions) -> Self {
        zc::DemoOptions {
            fixture: match o.fixture {
                DemoFixture::Standard => zc::DemoFixture::Standard,
                DemoFixture::NoProjects => zc::DemoFixture::NoProjects,
                DemoFixture::IosOnly => zc::DemoFixture::IosOnly,
            },
            transcript_scale: match o.transcript_scale {
                TranscriptScale::Normal => zc::TranscriptScale::Normal,
                TranscriptScale::Big => zc::TranscriptScale::Big,
                TranscriptScale::Huge => zc::TranscriptScale::Huge,
                TranscriptScale::Turns { count } => zc::TranscriptScale::Turns(count),
            },
            stream_speed: match o.stream_speed {
                StreamSpeed::Realistic => zc::StreamSpeed::Realistic,
                StreamSpeed::Fast => zc::StreamSpeed::Fast,
            },
            long_reply: o.long_reply,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Credentials {
    WorkOs {
        user_id: String,
        org_id: String,
        tokens: AuthTokens,
    },
    Dev { user_id: String, org_id: String },
    Demo { options: DemoOptions },
}

impl From<Credentials> for zc::Credentials {
    fn from(c: Credentials) -> Self {
        match c {
            Credentials::WorkOs {
                user_id,
                org_id,
                tokens,
            } => zc::Credentials::WorkOs {
                user_id,
                org_id,
                tokens: tokens.into(),
            },
            Credentials::Dev { user_id, org_id } => zc::Credentials::Dev { user_id, org_id },
            Credentials::Demo { options } => zc::Credentials::Demo(options.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AuthUser {
    pub id: String,
    pub email: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
}

impl From<zc::auth::AuthUser> for AuthUser {
    fn from(u: zc::auth::AuthUser) -> Self {
        Self {
            id: u.id,
            email: u.email,
            first_name: u.first_name,
            last_name: u.last_name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AuthOrg {
    pub id: String,
    pub organization_id: String,
    pub name: String,
}

impl From<zc::auth::AuthOrg> for AuthOrg {
    fn from(o: zc::auth::AuthOrg) -> Self {
        Self {
            id: o.id,
            organization_id: o.organization_id,
            name: o.name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AuthExchange {
    pub user: AuthUser,
    pub tokens: AuthTokens,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AuthCallback {
    Code {
        code: String,
        state: Option<String>,
    },
    Error {
        error: String,
        description: Option<String>,
    },
}

impl From<zc::auth::AuthCallback> for AuthCallback {
    fn from(c: zc::auth::AuthCallback) -> Self {
        match c {
            zc::auth::AuthCallback::Code { code, state } => AuthCallback::Code { code, state },
            zc::auth::AuthCallback::Error { error, description } => {
                AuthCallback::Error { error, description }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ConnectivityState {
    Disabled,
    Offline,
    Reconnecting,
    Connected,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Connectivity {
    pub state: ConnectivityState,
    pub retry_at_ms: Option<i64>,
    pub last_failure: Option<String>,
    pub degraded_chats: Vec<String>,
}

impl From<zc::Connectivity> for Connectivity {
    fn from(c: zc::Connectivity) -> Self {
        Self {
            state: match c.state {
                zc::ConnectivityState::Disabled => ConnectivityState::Disabled,
                zc::ConnectivityState::Offline => ConnectivityState::Offline,
                zc::ConnectivityState::Reconnecting => ConnectivityState::Reconnecting,
                zc::ConnectivityState::Connected => ConnectivityState::Connected,
            },
            retry_at_ms: c.retry_at_ms,
            last_failure: c.last_failure,
            degraded_chats: c.degraded_chats,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ClientEvent {
    WorkspaceChanged {
        revision: u64,
    },
    SessionChanged {
        chat_id: String,
        revision: u64,
    },
    ComposerChanged {
        chat_id: String,
        revision: u64,
    },
    ConnectivityChanged {
        connectivity: Connectivity,
    },
    AuthRefreshed {
        tokens: AuthTokens,
    },
    AuthExpired {
        reason: String,
    },
}

impl From<zc::ClientEvent> for ClientEvent {
    fn from(e: zc::ClientEvent) -> Self {
        match e {
            zc::ClientEvent::WorkspaceChanged { revision } => {
                ClientEvent::WorkspaceChanged { revision }
            }
            zc::ClientEvent::SessionChanged { chat_id, revision } => {
                ClientEvent::SessionChanged { chat_id, revision }
            }
            zc::ClientEvent::ComposerChanged { chat_id, revision } => {
                ClientEvent::ComposerChanged { chat_id, revision }
            }
            zc::ClientEvent::ConnectivityChanged(c) => ClientEvent::ConnectivityChanged {
                connectivity: c.into(),
            },
            zc::ClientEvent::AuthRefreshed(tokens) => ClientEvent::AuthRefreshed {
                tokens: tokens.into(),
            },
            zc::ClientEvent::AuthExpired { reason } => ClientEvent::AuthExpired { reason },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChatIndicator {
    Working,
    AwaitingInput,
    Waiting,
    Errored,
    Completed,
    Idle,
}

impl From<zc::ChatIndicator> for ChatIndicator {
    fn from(i: zc::ChatIndicator) -> Self {
        match i {
            zc::ChatIndicator::Working => ChatIndicator::Working,
            zc::ChatIndicator::Waiting => ChatIndicator::Waiting,
            zc::ChatIndicator::AwaitingInput => ChatIndicator::AwaitingInput,
            zc::ChatIndicator::Errored => ChatIndicator::Errored,
            zc::ChatIndicator::Completed => ChatIndicator::Completed,
            zc::ChatIndicator::Idle => ChatIndicator::Idle,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SendState {
    Sending,
    Queued,
    Failed,
}

impl From<zc::SendState> for SendState {
    fn from(s: zc::SendState) -> Self {
        match s {
            zc::SendState::Sending => SendState::Sending,
            zc::SendState::Queued => SendState::Queued,
            zc::SendState::Failed => SendState::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PullRequestState {
    Open,
    Merged,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PullRequest {
    pub provider: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: PullRequestState,
    pub base_ref: String,
    pub head_ref: String,
}

impl From<&zc::ChangeRequestSummary> for PullRequest {
    fn from(p: &zc::ChangeRequestSummary) -> Self {
        Self {
            provider: p.provider.clone(),
            number: p.number,
            title: p.title.clone(),
            url: p.url.clone(),
            state: match p.state {
                zc::ChangeRequestState::Open => PullRequestState::Open,
                zc::ChangeRequestState::Merged => PullRequestState::Merged,
                zc::ChangeRequestState::Closed => PullRequestState::Closed,
            },
            base_ref: p.base_ref.clone(),
            head_ref: p.head_ref.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProjectRef {
    pub id: String,
    pub name: String,
    pub color_index: u32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SessionRow {
    pub id: String,
    pub revision: u64,
    pub title: String,
    pub has_title: bool,
    pub preview: Option<String>,
    pub project: Option<ProjectRef>,
    pub device_id: String,
    pub device_name: Option<String>,
    pub device_online: bool,
    pub is_cloud: bool,
    pub harness: Option<String>,
    pub harness_label: Option<String>,
    pub model: Option<String>,
    pub model_label: Option<String>,
    pub reasoning: Option<String>,
    pub branch: Option<String>,
    pub cwd: Option<String>,
    pub indicator: ChatIndicator,
    pub host_indicator: ChatIndicator,
    pub working_since_ms: Option<i64>,
    pub last_activity_ms: i64,
    pub time_label: String,
    pub created_at_ms: i64,
    pub unseen: bool,
    pub archived: bool,
    pub pinned: bool,
    pub section_id: Option<String>,
    pub pull_request: Option<PullRequest>,
    pub send_state: Option<SendState>,
    pub parent_chat_id: Option<String>,
    pub delegated: bool,
    pub waiting_on: Vec<String>,
    pub waiting_since_ms: Option<i64>,
    pub child_asks: bool,
    pub room_gen: u32,
    pub sleep_until_ms: Option<i64>,
    pub woke_at_ms: Option<i64>,
    pub waits_on_process: bool,
}

impl From<&zc::SessionRow> for SessionRow {
    fn from(r: &zc::SessionRow) -> Self {
        Self {
            id: r.id.clone(),
            revision: r.revision,
            title: r.title.clone(),
            has_title: r.has_title,
            preview: r.preview.clone(),
            project: r.project.as_ref().map(|p| ProjectRef {
                id: p.id.clone(),
                name: p.name.clone(),
                color_index: p.color_index,
            }),
            device_id: r.device_id.clone(),
            device_name: r.device_name.clone(),
            device_online: r.device_online,
            is_cloud: r.is_cloud,
            harness: r.harness.clone(),
            harness_label: r.harness_label.clone(),
            model: r.model.clone(),
            model_label: r.model_label.clone(),
            reasoning: r.reasoning.clone(),
            branch: r.branch.clone(),
            cwd: r.cwd.clone(),
            indicator: r.indicator.into(),
            host_indicator: r.host_indicator.into(),
            working_since_ms: r.working_since_ms,
            last_activity_ms: r.last_activity_ms,
            time_label: r.time_label.clone(),
            created_at_ms: r.created_at_ms,
            unseen: r.unseen,
            archived: r.archived,
            pinned: r.pinned,
            section_id: r.section_id.clone(),
            pull_request: r.pull_request.as_ref().map(PullRequest::from),
            send_state: r.send_state.map(Into::into),
            parent_chat_id: r.parent_chat_id.clone(),
            delegated: r.delegated,
            waiting_on: r.waiting_on.clone(),
            waiting_since_ms: r.waiting_since_ms,
            child_asks: r.child_asks,
            room_gen: r.room_gen,
            sleep_until_ms: r.sleep_until_ms,
            woke_at_ms: r.woke_at_ms,
            waits_on_process: r.waits_on_process,
        }
    }
}

pub(crate) fn rows(rows: &[Arc<zc::SessionRow>]) -> Vec<SessionRow> {
    rows.iter().map(|r| SessionRow::from(&**r)).collect()
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SectionView {
    pub id: String,
    pub name: String,
    pub collapsed: bool,
    pub sessions: Vec<SessionRow>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FrontPage {
    pub pinned: Vec<SessionRow>,
    pub sections: Vec<SectionView>,
    pub recent: Vec<SessionRow>,
}

impl From<&zc::FrontPage> for FrontPage {
    fn from(f: &zc::FrontPage) -> Self {
        Self {
            pinned: rows(&f.pinned),
            sections: f
                .sections
                .iter()
                .map(|s| SectionView {
                    id: s.id.clone(),
                    name: s.name.clone(),
                    collapsed: s.collapsed,
                    sessions: rows(&s.sessions),
                })
                .collect(),
            recent: rows(&f.recent),
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ProjectView {
    pub id: String,
    pub name: String,
    pub path: String,
    pub color_index: u32,
    pub device_id: String,
    pub device_name: Option<String>,
    pub device_online: bool,
    pub is_cloud: bool,
    pub github_repo: Option<String>,
    pub git_detected: bool,
    pub created_at_ms: i64,
    pub group_key: String,
    pub group_name: String,
    pub indicator: ChatIndicator,
    pub unseen_count: u32,
    pub sessions: Vec<SessionRow>,
}

impl From<&zc::ProjectView> for ProjectView {
    fn from(p: &zc::ProjectView) -> Self {
        Self {
            id: p.id.clone(),
            name: p.name.clone(),
            path: p.path.clone(),
            color_index: p.color_index,
            device_id: p.device_id.clone(),
            device_name: p.device_name.clone(),
            device_online: p.device_online,
            is_cloud: p.is_cloud,
            github_repo: p.github_repo.clone(),
            git_detected: p.git_detected,
            created_at_ms: p.created_at_ms,
            group_key: p.group_key.clone(),
            group_name: p.group_name.clone(),
            indicator: p.indicator.into(),
            unseen_count: p.unseen_count,
            sessions: rows(&p.sessions),
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PullRequestGroups {
    pub open: Vec<SessionRow>,
    pub merged: Vec<SessionRow>,
    pub closed: Vec<SessionRow>,
}

impl From<&zc::PullRequestGroups> for PullRequestGroups {
    fn from(p: &zc::PullRequestGroups) -> Self {
        Self {
            open: rows(&p.open),
            merged: rows(&p.merged),
            closed: rows(&p.closed),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DeviceView {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub online: bool,
    pub last_seen_ms: Option<i64>,
    pub version: Option<String>,
    pub capabilities: Vec<String>,
    pub is_execution_host: bool,
    pub is_self: bool,
    pub session_count: u32,
}

impl From<&zc::DeviceView> for DeviceView {
    fn from(d: &zc::DeviceView) -> Self {
        Self {
            id: d.id.clone(),
            name: d.name.clone(),
            platform: d.platform.clone(),
            online: d.online,
            last_seen_ms: d.last_seen_ms,
            version: d.version.clone(),
            capabilities: d.capabilities.clone(),
            is_execution_host: d.is_execution_host,
            is_self: d.is_self,
            session_count: d.session_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct WorkspaceSnapshot {
    pub revision: u64,
    pub computed_at_ms: i64,
    pub pins_ready: bool,
    pub synced: bool,
    pub front: FrontPage,
    pub projects: Vec<ProjectView>,
    pub projectless: Vec<SessionRow>,
    pub pull_requests: PullRequestGroups,
    pub archived: Vec<SessionRow>,
    pub devices: Vec<DeviceView>,
}

impl From<&zc::WorkspaceSnapshot> for WorkspaceSnapshot {
    fn from(w: &zc::WorkspaceSnapshot) -> Self {
        Self {
            revision: w.revision,
            computed_at_ms: w.computed_at_ms,
            pins_ready: w.pins_ready,
            synced: w.synced,
            front: (&w.front).into(),
            projects: w.projects.iter().map(Into::into).collect(),
            projectless: rows(&w.projectless),
            pull_requests: (&w.pull_requests).into(),
            archived: rows(&w.archived),
            devices: w.devices.iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SearchField {
    Title,
    Project,
    Branch,
    Preview,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SearchHit {
    pub session: SessionRow,
    pub score: u32,
    pub field: SearchField,
}

impl From<&zc::SearchHit> for SearchHit {
    fn from(h: &zc::SearchHit) -> Self {
        Self {
            session: (&*h.session).into(),
            score: h.score,
            field: match h.field {
                zc::SearchField::Title => SearchField::Title,
                zc::SearchField::Project => SearchField::Project,
                zc::SearchField::Branch => SearchField::Branch,
                zc::SearchField::Preview => SearchField::Preview,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SandboxLevel {
    ReadOnly,
    WorkspaceWrite,
    DangerFullAccess,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ChatConfig {
    pub harness: String,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub model_options: HashMap<String, String>,
    pub sandbox: SandboxLevel,
}

fn wire<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn from_wire<T: serde::de::DeserializeOwned>(value: &str, what: &str) -> CoreResult<T> {
    serde_json::from_value(serde_json::Value::String(value.to_owned())).map_err(|_| {
        CoreError::InvalidArgument {
            message: format!("unknown {what} `{value}`"),
        }
    })
}

impl From<&zc::ChatConfig> for ChatConfig {
    fn from(c: &zc::ChatConfig) -> Self {
        Self {
            harness: wire(&c.harness),
            model: c.model.clone(),
            reasoning: c.reasoning_wire(),
            model_options: c
                .model_options
                .iter()
                .map(|(k, v)| {
                    let value = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                    (k.clone(), value)
                })
                .collect(),
            sandbox: match c.sandbox {
                zeron_proto::SandboxLevel::ReadOnly => SandboxLevel::ReadOnly,
                zeron_proto::SandboxLevel::WorkspaceWrite => SandboxLevel::WorkspaceWrite,
                zeron_proto::SandboxLevel::DangerFullAccess => SandboxLevel::DangerFullAccess,
            },
        }
    }
}

impl TryFrom<ChatConfig> for zc::ChatConfig {
    type Error = CoreError;

    fn try_from(c: ChatConfig) -> CoreResult<Self> {
        let raw = c.reasoning.filter(|r| !r.is_empty());
        let reasoning = raw
            .as_deref()
            .and_then(|r| from_wire::<zeron_proto::ReasoningLevel>(r, "reasoning level").ok());
        let harness = zeron_proto::HarnessId::from_peer_slug(&c.harness).ok_or_else(|| {
            CoreError::InvalidArgument {
                message: format!("unknown harness `{}`", c.harness),
            }
        })?;
        Ok(zc::ChatConfig {
            harness,
            model: c.model,
            unrecognized_reasoning: raw.filter(|_| reasoning.is_none()),
            reasoning,
            model_options: c
                .model_options
                .into_iter()
                .map(|(k, v)| (k, serde_json::Value::String(v)))
                .collect(),
            sandbox: match c.sandbox {
                SandboxLevel::ReadOnly => zeron_proto::SandboxLevel::ReadOnly,
                SandboxLevel::WorkspaceWrite => zeron_proto::SandboxLevel::WorkspaceWrite,
                SandboxLevel::DangerFullAccess => zeron_proto::SandboxLevel::DangerFullAccess,
            },
            unrecognized_sandbox: None,
            access: Default::default(),
            plan: false,
        })
    }
}

/// The phone's config record has no access mode, plan flag or raw sandbox value, so a save keeps
/// the chat's own.
pub(crate) fn keep_what_the_phone_cannot_edit(next: &mut zc::ChatConfig, current: &zc::ChatConfig) {
    next.access = current.access;
    next.plan = current.plan;
    if next.sandbox == current.sandbox && next.unrecognized_sandbox.is_none() {
        next.unrecognized_sandbox = current.unrecognized_sandbox.clone();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SessionTarget {
    Project { space_id: String },
    Projectless { device_id: String },
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NewSession {
    pub target: SessionTarget,
    pub config: Option<ChatConfig>,
    pub branch: Option<String>,
    pub cwd: Option<String>,
    pub title: Option<String>,
}

impl TryFrom<NewSession> for zc::NewSession {
    type Error = CoreError;

    fn try_from(n: NewSession) -> CoreResult<Self> {
        Ok(zc::NewSession {
            target: match n.target {
                SessionTarget::Project { space_id } => zc::SessionTarget::Project { space_id },
                SessionTarget::Projectless { device_id } => {
                    zc::SessionTarget::Projectless { device_id }
                }
            },
            config: n.config.map(TryInto::try_into).transpose()?,
            branch: n.branch,
            cwd: n.cwd,
            title: n.title,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HarnessInfo {
    pub id: String,
    pub label: String,
    pub supports_steering: Option<bool>,
    pub steering_mode: Option<String>,
    pub reasoning_levels: Vec<String>,
    pub installed: bool,
    pub enabled: Option<bool>,
    pub offered: bool,
    pub mid_turn_steering: Option<bool>,
}

impl From<zc::catalog::HarnessInfo> for HarnessInfo {
    fn from(h: zc::catalog::HarnessInfo) -> Self {
        Self {
            offered: h.offered(),
            mid_turn_steering: h.mid_turn_steering(),
            id: h.id,
            label: h.label,
            supports_steering: h.supports_steering,
            steering_mode: h.steering_mode,
            reasoning_levels: h.reasoning_levels,
            installed: h.installed,
            enabled: h.enabled,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ModelOptionChoice {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    pub choices: Vec<ModelOptionChoice>,
    pub default_choice: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub reasoning_levels: Vec<String>,
    pub options: Vec<ModelOption>,
    pub default_reasoning: Option<String>,
}

impl From<zc::catalog::ModelInfo> for ModelInfo {
    fn from(m: zc::catalog::ModelInfo) -> Self {
        Self {
            default_reasoning: zc::catalog::default_reasoning(&m),
            id: m.id,
            label: m.label,
            description: m.description,
            reasoning_levels: m.reasoning_levels,
            options: m
                .options
                .into_iter()
                .map(|o| ModelOption {
                    id: o.id,
                    label: o.label,
                    choices: o
                        .choices
                        .into_iter()
                        .map(|c| ModelOptionChoice {
                            id: c.id,
                            label: c.label,
                        })
                        .collect(),
                    default_choice: o.default_choice,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RepoRef {
    pub name: String,
    pub current: bool,
    pub worktree_path: Option<String>,
}

impl From<zc::rpc::RepoRef> for RepoRef {
    fn from(r: zc::rpc::RepoRef) -> Self {
        Self {
            name: r.name,
            current: r.current,
            worktree_path: r.worktree_path,
        }
    }
}

impl From<RepoRef> for zc::rpc::RepoRef {
    fn from(r: RepoRef) -> Self {
        Self {
            name: r.name,
            current: r.current,
            worktree_path: r.worktree_path,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FolderEntry {
    pub name: String,
    pub is_dir: bool,
    pub is_repo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FolderListing {
    pub path: String,
    pub entries: Vec<FolderEntry>,
    pub truncated: bool,
}

impl From<zc::rpc::FolderListing> for FolderListing {
    fn from(l: zc::rpc::FolderListing) -> Self {
        Self {
            path: l.path,
            entries: l
                .entries
                .into_iter()
                .map(|e| FolderEntry {
                    name: e.name,
                    is_dir: e.is_dir,
                    is_repo: e.is_repo,
                })
                .collect(),
            truncated: l.truncated,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AppshotLabel {
    pub app_name: String,
    pub window_title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UserImage {
    pub path: String,
    pub name: String,
    pub appshot: Option<AppshotLabel>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ParsedUserMessage {
    pub text: String,
    pub images: Vec<UserImage>,
}

impl From<zc::attachments::ParsedUserMessage> for ParsedUserMessage {
    fn from(p: zc::attachments::ParsedUserMessage) -> Self {
        Self {
            text: p.text,
            images: p
                .images
                .into_iter()
                .map(|i| UserImage {
                    path: i.path,
                    name: i.name,
                    appshot: i.appshot.map(|a| AppshotLabel {
                        app_name: a.app_name,
                        window_title: a.window_title,
                    }),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FileMatch {
    pub path: String,
    pub is_dir: bool,
}

#[uniffi::export]
pub fn file_mention_link(path: String, is_dir: bool) -> String {
    zeron_proto::file_mentions::local_file_link(&path, is_dir)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct PushPrefs {
    pub done: bool,
    pub input: bool,
    pub failed: bool,
}

#[cfg(test)]
mod chat_config_tests {
    use super::*;

    fn phone_config(reasoning: &str) -> ChatConfig {
        ChatConfig {
            harness: "codex".into(),
            model: Some("gpt-6.3-astra".into()),
            reasoning: Some(reasoning.into()),
            model_options: HashMap::new(),
            sandbox: SandboxLevel::WorkspaceWrite,
        }
    }

    #[test]
    fn persistent_reaches_the_phone_as_itself() {
        let core: zc::ChatConfig = serde_json::from_value(serde_json::json!({
            "harness": "codex",
            "model": "gpt-6.3-astra",
            "reasoning": "persistent",
            "sandbox": "workspace-write"
        }))
        .unwrap();
        let phone = ChatConfig::from(&core);
        assert_eq!(phone.harness, "codex");
        assert_eq!(phone.model.as_deref(), Some("gpt-6.3-astra"));
        assert_eq!(phone.reasoning.as_deref(), Some("persistent"));
        let back = zc::ChatConfig::try_from(phone).unwrap();
        assert_eq!(
            back.reasoning,
            Some(zeron_proto::ReasoningLevel::Persistent)
        );
    }

    #[test]
    fn a_level_this_build_does_not_know_shows_and_saves_as_itself() {
        let core: zc::ChatConfig = serde_json::from_value(serde_json::json!({
            "harness": "codex",
            "model": "gpt-6.3-astra",
            "reasoning": "hyperfocus",
            "sandbox": "workspace-write"
        }))
        .unwrap();
        let phone = ChatConfig::from(&core);
        assert_eq!(phone.model.as_deref(), Some("gpt-6.3-astra"));
        assert_eq!(phone.reasoning.as_deref(), Some("hyperfocus"));

        let saved = zc::ChatConfig::try_from(phone_config("hyperfocus")).unwrap();
        assert_eq!(saved.reasoning, None);
        assert_eq!(
            serde_json::to_value(&saved).unwrap()["reasoning"],
            serde_json::json!("hyperfocus")
        );
        let known = zc::ChatConfig::try_from(phone_config("xhigh")).unwrap();
        assert_eq!(known.reasoning, Some(zeron_proto::ReasoningLevel::XHigh));
        assert_eq!(known.unrecognized_reasoning, None);
        let empty = zc::ChatConfig::try_from(phone_config("")).unwrap();
        assert_eq!(
            (empty.reasoning, empty.unrecognized_reasoning),
            (None, None)
        );
    }

    #[test]
    fn a_provider_this_build_does_not_know_shows_and_saves_as_itself() {
        let core: zc::ChatConfig = serde_json::from_value(serde_json::json!({
            "harness": "nova-code",
            "model": "nova-2",
            "reasoning": "high",
            "sandbox": "network-jail"
        }))
        .unwrap();
        let phone = ChatConfig::from(&core);
        assert_eq!(phone.harness, "nova-code");
        assert_eq!(phone.model.as_deref(), Some("nova-2"));
        assert_eq!(phone.reasoning.as_deref(), Some("high"));
        let saved = zc::ChatConfig::try_from(phone).unwrap();
        assert_eq!(saved.harness, core.harness);
        let mut bad = phone_config("high");
        bad.harness = "Not A Slug".into();
        assert!(zc::ChatConfig::try_from(bad).is_err());
    }

    #[test]
    fn a_save_from_the_phone_keeps_access_plan_and_a_newer_sandbox() {
        let current: zc::ChatConfig = serde_json::from_value(serde_json::json!({
            "harness": "codex",
            "model": "gpt-6.3-astra",
            "reasoning": "persistent",
            "sandbox": "network-jail",
            "access": "supervised",
            "plan": true
        }))
        .unwrap();
        let mut phone = ChatConfig::from(&current);
        phone.model = Some("gpt-6.2-sol".into());
        phone.reasoning = Some("xhigh".into());
        let mut next = zc::ChatConfig::try_from(phone).unwrap();
        keep_what_the_phone_cannot_edit(&mut next, &current);
        assert_eq!(next.model.as_deref(), Some("gpt-6.2-sol"));
        assert_eq!(next.reasoning, Some(zeron_proto::ReasoningLevel::XHigh));
        assert_eq!(next.access, zeron_proto::AccessMode::Supervised);
        assert!(next.plan);
        assert_eq!(next.sandbox_wire(), "network-jail");

        let mut phone = ChatConfig::from(&current);
        phone.sandbox = SandboxLevel::WorkspaceWrite;
        let mut next = zc::ChatConfig::try_from(phone).unwrap();
        keep_what_the_phone_cannot_edit(&mut next, &current);
        assert_eq!(
            next.sandbox_wire(),
            "workspace-write",
            "a sandbox the phone picked stands"
        );
    }
}
