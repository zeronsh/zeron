pub mod attachments;
pub mod auth;
pub mod catalog;
mod client;
pub mod cloud;
mod cloud_stage;
pub mod config;
pub mod connectivity;
mod crash;
mod demo;
pub mod error;
pub mod events;
pub mod files;
mod host_stream;
mod live;
pub mod links;
pub mod preview;
mod preview_proxy;
pub mod provider_login;
pub mod providers;
pub mod rpc;
pub mod runtime;
pub mod session;
pub mod subagents;
pub mod terminal;
pub mod workspace;

pub use client::{Client, NewSession, PRELOAD_CAP, PushPrefs, SessionTarget, WARM_SESSION_CAP};
pub use cloud::CloudRepoRef;
pub use config::{
    AuthTokens, ClientConfig, Credentials, DemoFixture, DemoOptions, StreamSpeed, TranscriptScale,
};
pub use connectivity::{Connectivity, ConnectivityState, SendState};
pub use error::ClientError;
pub use events::{ClientEvent, ClientListener};
pub use files::{FileBytes, FileError, FileRead, PathKind, PathMeta, is_image_mime};
pub use preview::{PreviewError, PreviewTarget};
pub use provider_login::{LoginProvider, ProviderLoginStart};
pub use session::{
    AppendHint, BusyPolicy, ComposerState, Entry, HostCapabilities, HostInfo, InputRequest,
    LiveStatus, LocalEcho, OutgoingAttachment, PendingKind, PendingSend, QueueEditAction,
    QueueEditFinish, QueueEditLease, QueueEditStart, QueueGate, QueueItem, RoomState, SendOutcome,
    SendRequest, SessionHandle, SessionSnapshot, SnapshotDelta, SnapshotWatch, TranscriptLoad,
};
pub use subagents::{SubagentInfo, SubagentOrigin, SubagentSink, SubagentState, SubagentWatch};
pub use terminal::{TerminalInfo, TerminalLink, TerminalReplies, TerminalSink, TerminalUpdate};
pub use workspace::{
    DeviceView, FrontPage, ProjectRef, ProjectView, PullRequestGroups, SearchField, SearchHit,
    SectionView, SessionRow, WorkspaceSnapshot, project_color_index, relative_time_label,
};
pub use zeron_term_link::remote::TerminalPath;

pub use zeron_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
pub use zeron_proto::{
    ChangeRequestState, ChangeRequestSummary, ChatConfig, ChatIndicator, ContextUsage,
    UserInputAnswer, UserInputQuestion, WorktreeSpec,
};

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn read<T>(lock: &std::sync::RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn write<T>(lock: &std::sync::RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
