//! EngineRpc — the engine-side `RpcService`: sessions + docs + the workspace-doc
//! entity surface.
//!
//! Methods (feature-inventory §2):
//! - `ListHarnesses` → `[HarnessDescriptor]`
//! - `ListModels {harness}` → `[Model]`
//! - `QueueCommand {chatId, command}` → `{commandId}` (durable doc command)
//! - `WatchDocMessages {chatId}` → stream of joined `SessionMessageEntry[]`,
//!   re-emitted on every doc change
//! - `WatchChats` / `WatchDevices` → streams of the workspace doc's entity rows
//! - `WatchSessions` → stream of `Session[]`: this engine's live statuses merged with
//!   remote devices' workspace session rows
//! - `Mutate {op, …}` → `{ok}` — workspace entity mutations (createChat, renameChat,
//!   setChatArchived, deleteChat, renameDevice, removeDevice, markChatSeen)
//! - `EngineInfo` → `{deviceId, workspaceScope}` — this runtime's fixed identity
//!   and data boundary (never forwarded)
//! - `LocalDevice` → `{deviceId}` — legacy engine identity (never forwarded)
//! - AuthRpc (feature-inventory §2): `AuthStatus` (stream), `SignIn`/`SignInHeadless` →
//!   `{url}`, `CompleteSignIn {code}`, `SignOut`, `ListOrgs`, `CreateOrg {name}`,
//!   `SelectOrg {organizationId}`
//! - Repos (§3.5): `ListRepos`, `AddRepo {path}`, `CloneRepo {url}`,
//!   `CreateRepo {name}`, `ListBranches {repoPath}` (default branch first),
//!   `ListFolders {path?}`, `CreateWorktree {repoPath, branch}`, `DeleteWorktree
//!   {repoPath, worktreePath}`; `WatchCheckoutDiffs` → stream of `CheckoutDiff[]`
//! - Workspace files: lazy directory listing, recursive path search, bounded text
//!   reads, hash-guarded writes, and a checkout-scoped filesystem change stream.
//! - Terminals (§3.4): `OpenTerminal {chatId, cols, rows, cwd?}` → `TerminalSession`,
//!   `SubscribeTerminal {terminalId, afterSeq?}` → stream of `TerminalEvent`
//!   (replay then live tail), `WriteTerminal {terminalId, data}`, `ResizeTerminal`,
//!   `CloseTerminal`. M5 is single-user local: per-user owner checks land with
//!   real multi-account auth in M6.
//! - Agent accounts (§3.7): `ListAgentAccounts {forceUsage?}` →
//!   `AgentAccountsSnapshot`, `ActivateAgentAccount`/`ForgetAgentAccount`
//!   `{harness, accountId}` → snapshot, `StartAgentLogin {harness}` →
//!   `{loginId, url, mode}`, `CompleteAgentLogin {loginId, code}` → snapshot,
//!   `PollAgentLogin {loginId}`, `CancelAgentLogin {loginId}`.
//! - Uploads (§3.7): `UploadChunk {uploadId, data, seq?}`,
//!   `UploadCommit {uploadId, fileName}` → `{path}`,
//!   `ReadAttachmentChunk {path, offset}` → `{name, mimeType, data, nextOffset,
//!   done}` (path-jailed to the uploads dir + workspace-known chat cwds),
//!   `ReadChatImageChunk {chatId, path, offset}` → the same reply, for an image
//!   a reply names in Markdown (jailed to that one chat's working folder, no
//!   link followed).
//! - Tool outputs: `ReadToolOutput {chatId, toolId, offset}` → `ToolOutputChunk`
//!   (`{text, nextOffset, done, bytes, lines, trimmed, exitCode?}`): one command's
//!   whole output from this host's run journal, redacted as the doc's tail is
//!   ([`crate::tool_output`]). Answered only by the chat's host; a command it
//!   has no record of fails `tool_output.unavailable`, one still running
//!   `tool_output.not_finished` (capability error codes).
//!
//! ## Device-addressed routing (`targetDeviceId`, feature-inventory §2.1)
//!
//! ControlRpc methods are relay-forwardable: params may carry `targetDeviceId`. When it
//! names another device, the call is forwarded verbatim over that device's relay DO via
//! the [`LinkCache`] — the remote engine sees its own id and handles locally, so the
//! forward can never loop. Streaming methods are proxied by re-subscribing remotely and
//! piping items. To make another method device-addressable, nothing per-method is needed
//! beyond listing it in [`forwardable`] (and [`is_stream_method`] if it streams);
//! handlers stay transport-agnostic. This includes the workspace file surface,
//! whose checkout always lives on the routed target device.

mod agent_gate;
mod brain_model;
pub(crate) use agent_gate::run_as_chat_is_set;
mod crew_messages;
mod device_stats;
mod remote_plugins;
mod voice_chat;
mod voice_remote;
use async_trait::async_trait;
use base64::Engine as _;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde::Deserialize;
use std::collections::HashSet;
use std::time::Duration;
use tokio::sync::watch;

use zeron_doc::{MessagePart, SessionCommandPayload};
use zeron_proto::{
    AgentEvent, ChatConfig, CreateWorktreeOutcome, EngineInfo, HarnessId, HarnessUpdatePolicy,
    ProjectActionDraft, Space, ToolCall, WorkspaceScope,
};
use zeron_rpc::{
    LinkCache, RpcError, RpcReply, RpcService, capability_errors, methods, parse_params,
};

use crate::agent_accounts::AgentAccounts;
use crate::auth::Auth;
use crate::change_requests::CheckoutChangeRequests;
use crate::diff_sync::CheckoutDiffSync;
use crate::doc_host::DocHost;
use crate::project_actions::ProjectActionsStore;
use crate::registry::HarnessRegistry;
use crate::repos::{Repos, session_home_dir};
use crate::sessions::SessionsEngine;
use crate::source_control::{ChangeRequestError, GitHubCli};
use crate::terminals::Terminals;
use crate::uploads::Uploads;
use crate::workspace_host::WorkspaceHost;

const FILE_SEARCH_RPC_TIMEOUT: Duration = Duration::from_secs(6);
const FILE_SEARCH_FEATURED_PATHS: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatParams {
    chat_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListModelsParams {
    harness: HarnessId,
    #[serde(default)]
    force: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetHarnessEnabledParams {
    harness: HarnessId,
    enabled: bool,
}

async fn update_harness_enabled(
    registry: &HarnessRegistry,
    harness: HarnessId,
    enabled: bool,
) -> Result<(), RpcError> {
    registry
        .set_enabled(harness, enabled)
        .map_err(RpcError::Failed)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HarnessUpdateParams {
    #[serde(default)]
    harness: Option<HarnessId>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DismissHarnessUpdateParams {
    harness: HarnessId,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetHarnessUpdatePolicyParams {
    harness: HarnessId,
    policy: HarnessUpdatePolicy,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueCommandParams {
    chat_id: String,
    command: SessionCommandPayload,
    /// Queued attachments (bytes already committed locally as `pending://`
    /// refs) the engine delivers to a remote host AFTER the command is
    /// durably queued — never as a gate in front of it.
    #[serde(default)]
    transfers: Vec<crate::uploads::AttachmentTransfer>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayCommandParams {
    chat_id: String,
    /// The full command entry, client-minted id included — the exactly-once
    /// key the host claims in its processed ledger before executing.
    entry: zeron_doc::SessionCommandEntry,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TakeProjectActionSetupParams {
    chat_id: String,
    command_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueMessageParams {
    chat_id: String,
    text: String,
    #[serde(default)]
    attachments: Vec<String>,
    /// Keep this row visible during the current turn even when the harness
    /// supports mid-turn steering.
    #[serde(default)]
    hold_for_turn_end: bool,
    /// The row's `pending://` bytes, already committed locally. A Cloud-hosted
    /// chat's row waits until they're in the edge's store.
    #[serde(default)]
    transfers: Vec<crate::uploads::AttachmentTransfer>,
    /// Chat config picked when this message was queued (e.g. a provider or
    /// model switch made while the previous turn was still running).
    #[serde(default)]
    config: Option<ChatConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueuedMessageParams {
    chat_id: String,
    id: String,
    /// Present for UpdateQueuedMessage only; empty text deletes the row.
    #[serde(default)]
    text: String,
    /// Present for MoveQueuedMessage only.
    #[serde(default)]
    to_index: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BeginQueuedMessageEditParams {
    chat_id: String,
    id: String,
    editor_device_id: String,
    editor_instance_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenewQueuedMessageEditParams {
    chat_id: String,
    id: String,
    lease_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
enum FinishQueuedMessageEditAction {
    Commit,
    Cancel,
    Discard,
    ReleaseUnchanged,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FinishQueuedMessageEditParams {
    chat_id: String,
    id: String,
    lease_id: String,
    action: FinishQueuedMessageEditAction,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    expected_text_hash: Option<String>,
    #[serde(default)]
    attachments: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoPathParams {
    /// `repoPath` per §3.5 (the §2.1 shorthand `repo` is accepted as an alias).
    #[serde(alias = "repo")]
    repo_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckoutChangeRequestParams {
    cwd: String,
    #[serde(default)]
    branch: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwitchRefParams {
    /// The checkout to switch — a session's cwd (main folder or worktree).
    repo_path: String,
    ref_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateWorktreeParams {
    #[serde(alias = "repo")]
    repo_path: String,
    branch: String,
    #[serde(default)]
    space_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteWorktreeParams {
    #[serde(alias = "repo")]
    repo_path: String,
    #[serde(alias = "path")]
    worktree_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiscardWorkingTreeParams {
    chat_id: String,
    checkout_id: String,
    expected_checksum: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListProjectActionsParams {
    space_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpsertProjectActionParams {
    space_id: String,
    #[serde(default)]
    action_id: Option<String>,
    action: ProjectActionDraft,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteProjectActionParams {
    space_id: String,
    action_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackgroundTaskParams {
    chat_id: String,
    task_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AwaitBackgroundParams {
    chat_id: String,
    task_ids: Vec<String>,
    #[serde(default)]
    waiting: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StopWaitingParams {
    chat_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterDelegatedParams {
    chat_id: String,
    child_chat_id: String,
    message_id: String,
    mode: Option<zeron_proto::DelegationMode>,
    completion_wake: Option<zeron_proto::CompletionWake>,
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateDelegatedParams {
    chat_id: String,
    task_id: String,
    action: String,
    status: Option<zeron_proto::DelegatedStatus>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NoteHandedParams {
    chat_id: String,
    index: usize,
    handed_chat_id: String,
    title: Option<String>,
    #[serde(default)]
    message: bool,
}

#[derive(Debug, Deserialize)]
struct AsyncDelegationParams {
    enabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunProjectActionParams {
    space_id: String,
    chat_id: String,
    action_id: String,
    cols: u16,
    rows: u16,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListFoldersParams {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileSearchParams {
    query: String,
    #[serde(default)]
    chat_id: Option<String>,
    #[serde(default)]
    space_id: Option<String>,
    /// Existing linked worktree selected for a new chat. The engine accepts it
    /// only after verifying it against the space repository's worktree list.
    #[serde(default)]
    path: Option<String>,
}

fn tool_file_path(call: &ToolCall) -> Option<&str> {
    match call {
        ToolCall::ReadFile { path }
        | ToolCall::WriteFile { path, .. }
        | ToolCall::EditFile { path, .. } => Some(path),
        ToolCall::ApplyPatch { path } | ToolCall::Search { path, .. } => path.as_deref(),
        ToolCall::Exec { .. }
        | ToolCall::Glob { .. }
        | ToolCall::WebFetch { .. }
        | ToolCall::WebSearch { .. }
        | ToolCall::Todo { .. }
        | ToolCall::Mcp { .. }
        | ToolCall::Unknown { .. } => None,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenTerminalParams {
    chat_id: String,
    cols: u16,
    rows: u16,
    /// Explicit working directory (new-chat canvas: the selected project
    /// folder, or `~`). When omitted, the chat row's cwd is used, then the
    /// space named by a `space-canvas:{spaceId}` chat id.
    #[serde(default)]
    cwd: Option<String>,
}

/// Matches the UI canvas panel key (`AppState::panel_session_key`).
const CANVAS_TERMINAL_PREFIX: &str = "space-canvas:";

/// The folder a chat with this `cwd` may show reply images from (see
/// `chat_image_root`), as configured: the jail matches a reply's path against
/// it raw or canonical. Fails closed: no folder of its own (a legacy
/// projectless chat runs in home), a relative or missing folder, and any
/// folder that is `home` or above it, or holds one of `data` (Zeron's own
/// dirs), are refused, comparing canonical forms. A scratch folder is
/// resolved under `scratch_root`, never created: only a run creates it.
fn chat_image_folder(
    cwd: Option<&str>,
    scratch_root: &std::path::Path,
    home: &std::path::Path,
    data: &[std::path::PathBuf],
) -> Result<std::path::PathBuf, &'static str> {
    let cwd = cwd
        .filter(|cwd| !zeron_proto::projectless::is_home_cwd(cwd))
        .ok_or("the chat has no working folder of its own")?;
    let folder = if zeron_proto::projectless::is_scratch_cwd(cwd) {
        scratch_root.join(cwd.trim().rsplit('/').next().unwrap_or_default())
    } else {
        std::path::PathBuf::from(crate::repos::expand_home(cwd)?)
    };
    if !folder.is_absolute() {
        return Err("the chat's folder is not an absolute path");
    }
    let canonical =
        std::fs::canonicalize(&folder).map_err(|_| "the chat's folder doesn't exist")?;
    let home = std::fs::canonicalize(home).map_err(|_| "this host's home folder is unknown")?;
    if home.starts_with(&canonical)
        || canonical.parent().is_none()
        || data
            .iter()
            .filter_map(|dir| std::fs::canonicalize(dir).ok())
            .any(|dir| dir.starts_with(&canonical))
    {
        return Err("the chat works in the home folder, above it, or around Zeron's data");
    }
    Ok(folder)
}

/// A cwd the user (or a project-less chat) meant as "host home", not a folder.
fn meaningful_cwd(cwd: Option<String>) -> Option<String> {
    cwd.filter(|cwd| {
        let trimmed = cwd.trim();
        !trimmed.is_empty() && trimmed != "~"
    })
}

/// Space id encoded in a new-chat canvas terminal key, if any.
fn canvas_space_id(chat_id: &str) -> Option<&str> {
    chat_id
        .strip_prefix(CANVAS_TERMINAL_PREFIX)
        .filter(|id| !id.is_empty())
}

/// Resolve the PTY cwd: a real explicit path wins, then the chat row, then
/// the project folder named by `space-canvas:{spaceId}`, then `~`.
/// The portable `~` marker is a fallback, not an override — otherwise a
/// canvas OpenTerminal that still says `~` (spaces watch not landed in the
/// UI) would ignore the selected project encoded in `chatId`.
fn resolve_open_terminal_cwd(
    explicit: Option<String>,
    chat_cwd: Option<String>,
    space_cwd: Option<String>,
    scratch_root: &std::path::Path,
) -> Result<String, String> {
    let raw = meaningful_cwd(explicit)
        .or_else(|| meaningful_cwd(chat_cwd))
        .or_else(|| meaningful_cwd(space_cwd))
        .unwrap_or_else(|| "~".to_string());
    crate::repos::resolve_chat_cwd(&raw, scratch_root)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunCommandParams {
    command: String,
    #[serde(default)]
    cwd: Option<String>,
    /// The calling chat: its folder is the default, when it runs here.
    #[serde(default)]
    chat_id: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    /// Leave it running and reply at once (`CommandStatus`).
    #[serde(default)]
    background: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommandIdParams {
    id: String,
    /// The newest output, for a person looking: what its agent reads next
    /// stays as it was.
    #[serde(default)]
    tail: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalIdParams {
    terminal_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubscribeTerminalParams {
    terminal_id: String,
    #[serde(default)]
    after_seq: Option<u64>,
    /// The viewer leaves terminal queries to the host
    /// (`TerminalSession::host_replies`); older viewers answer them itself.
    #[serde(default)]
    host_replies: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteTerminalParams {
    terminal_id: String,
    /// Base64 input bytes (plain UTF-8 accepted leniently).
    data: String,
    /// Remote viewers number their input so a replay after a path change
    /// is applied once ([`Terminals::write_sequenced`]).
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    input_seq: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResizeTerminalParams {
    terminal_id: String,
    cols: u16,
    rows: u16,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListAgentAccountsParams {
    #[serde(default)]
    force_usage: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentAccountParams {
    harness: HarnessId,
    account_id: String,
    /// `ActivateAgentAccount` only: switch even to a login whose key the
    /// provider rejected (refused otherwise).
    #[serde(default)]
    force: bool,
}

/// `AddAgentApiKey`. The key is never logged: this type has no `Debug`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddAgentApiKeyParams {
    harness: HarnessId,
    provider: String,
    key: String,
    /// What to call it (no secret); none: "<Provider> ···<last4>".
    #[serde(default)]
    name: Option<String>,
    /// The device the app meant: only ever this one (refused otherwise —
    /// a key is never forwarded).
    #[serde(default)]
    target_device_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameAgentAccountParams {
    harness: HarnessId,
    account_id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConsumeCodexResetCreditParams {
    account_id: String,
    credit_id: String,
    idempotency_key: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartAgentLoginParams {
    harness: HarnessId,
    /// Stamped by the requesting engine when it forwards the start: the
    /// device whose browser finishes the sign-in. The login's callback port
    /// is served over P2P to that device alone.
    #[serde(default)]
    requester_device_id: Option<String>,
    /// For agents that keep a login per model provider (OpenCode, Pi,
    /// Hermes): which provider to sign in to; `None` = the agent's default.
    #[serde(default)]
    provider: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginIdParams {
    login_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompleteAgentLoginParams {
    login_id: String,
    code: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadChunkParams {
    upload_id: String,
    /// Base64 payload chunk.
    data: String,
    #[serde(default)]
    seq: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadCommitParams {
    upload_id: String,
    file_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadAttachmentChunkParams {
    path: String,
    #[serde(default)]
    offset: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadToolOutputParams {
    /// The doc the tool part is in: a chat, or a subagent's doc in it.
    chat_id: String,
    tool_id: String,
    /// Host-minted unique execution key disambiguating reused tool IDs across
    /// runs or within one segment. Optional for legacy clients (which fail
    /// closed with `tool_output.unavailable` if `tool_id` is ambiguous).
    #[serde(default)]
    execution_key: Option<String>,
    #[serde(default)]
    offset: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadChatImageChunkParams {
    chat_id: String,
    path: String,
    #[serde(default)]
    offset: u64,
}

const _: () = assert!(zeron_proto::VISUAL_MAX_BYTES == zeron_visual::MAX_SCRIPT_BYTES);
const _: () = assert!(zeron_proto::VISUAL_MAX_ASSETS == zeron_visual::assets::MAX_ASSETS);
const _: () = assert!(zeron_proto::VISUAL_MAX_ASSET_BYTES == zeron_visual::assets::MAX_ASSET_BYTES);
const _: () = assert!(
    zeron_proto::VISUAL_MAX_TOTAL_ASSET_BYTES == zeron_visual::assets::MAX_TOTAL_ASSET_BYTES
);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishVisualParams {
    chat_id: String,
    title: String,
    script: String,
    /// Files the script uses, base64 by name.
    #[serde(default)]
    assets: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishImageParams {
    chat_id: String,
    /// The file name shown with the image.
    name: String,
    /// The image file, base64.
    data: String,
}

fn no_turn_for_visual() -> RpcError {
    no_turn_for("show_visual")
}

fn no_turn_for(tool: &str) -> RpcError {
    RpcError::Failed(format!(
        "This chat has no running turn on this device; {tool} only works from inside a turn."
    ))
}

/// Decode and bound a visual's assets.
fn decode_visual_assets(
    assets: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<(String, Vec<u8>)>, RpcError> {
    use base64::Engine as _;
    use zeron_visual::assets::{MAX_ASSET_BYTES, MAX_ASSETS, MAX_TOTAL_ASSET_BYTES, valid_name};
    if assets.len() > MAX_ASSETS {
        return Err(RpcError::BadParams(format!(
            "a visual takes at most {MAX_ASSETS} assets"
        )));
    }
    let mut total = 0;
    let mut out = Vec::with_capacity(assets.len());
    let mut seen = std::collections::HashSet::new();
    for (name, data) in assets {
        if !valid_name(name) {
            return Err(RpcError::BadParams(format!(
                "asset name '{name}' must be a plain file name"
            )));
        }
        // Stored as files, and file systems often ignore case.
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(RpcError::BadParams(format!(
                "asset names must differ by more than case ('{name}')"
            )));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| RpcError::BadParams(format!("asset '{name}' is not base64: {e}")))?;
        total += bytes.len();
        if bytes.len() > MAX_ASSET_BYTES || total > MAX_TOTAL_ASSET_BYTES {
            return Err(RpcError::BadParams(format!(
                "asset '{name}' is too large ({} MB each, {} MB together)",
                MAX_ASSET_BYTES / (1024 * 1024),
                MAX_TOTAL_ASSET_BYTES / (1024 * 1024)
            )));
        }
        out.push((name.clone(), bytes));
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FetchToolBlobParams {
    /// Doc-resident sidecar ref (`{chatId}/{partId}` or `…​.diff`).
    blob_ref: String,
}

/// Where a Cloud chat runs: its session device and that machine's checkout.
struct CloudHost {
    device_id: String,
    cwd: Option<String>,
    /// The edge wrote the chat's row (a delegate started from a Cloud
    /// machine, which may only write rows it hosts).
    row_written: bool,
}

/// The Mutate surface (feature-inventory §2 DataRpc), tagged by `op`.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum MutateParams {
    #[serde(rename_all = "camelCase")]
    CreateChat {
        chat_id: String,
        /// The project the chat is created in — fixes host device + base cwd.
        /// `None` mints a project-less chat: `deviceId` picks the host and the
        /// cwd defaults to `~` (expanded on the host at run time).
        #[serde(default)]
        space_id: Option<String>,
        /// Host device for a project-less chat; ignored when `spaceId` is set.
        #[serde(default)]
        device_id: Option<String>,
        #[serde(default)]
        config: Option<ChatConfig>,
        /// The picked ref, named on the row from the first frame (the footer
        /// read "Select ref" until the diff reconciler stamped it).
        #[serde(default)]
        branch: Option<String>,
        /// Cwd override (isolated-worktree path); default = the space's folder.
        #[serde(default)]
        cwd: Option<String>,
        /// The chat whose agent is creating this one (Zeron MCP); recorded
        /// on the row as `parentChatId` for orchestration trees.
        #[serde(default)]
        parent_chat_id: Option<String>,
        /// What the child is to its parent (`childKind`: `side` | `subagent`,
        /// the Zeron MCP's `kind`): kept on the row only with a parent. An
        /// unknown kind reads as none (a side chat).
        #[serde(default, deserialize_with = "zeron_proto::lenient_child_kind")]
        child_kind: Option<zeron_proto::ChildKind>,
        /// Run on Cloud (the checkout picker's Cloud): the chat gets its own
        /// Cloud machine, cloning the project's GitHub repository.
        #[serde(default)]
        cloud: bool,
        /// Its title, on the row from the first write (the Zeron MCP's
        /// `create_chat` `title`): a crew thread is named from the moment
        /// it joins its crew, not once a later rename lands.
        #[serde(default)]
        title: Option<String>,
        /// With `cloud`: the size of machine it starts on (an id of
        /// `CloudStatus.machines`), kept as the chat's own; the account's
        /// default without one. Refused without `cloud`.
        #[serde(default)]
        machine: Option<String>,
        /// What that machine reaches (the composer's pick under Cloud); `None`
        /// = the account's default. The person's alone: from an agent, or
        /// another device, it is ignored.
        #[serde(default)]
        cloud_reach: Option<zeron_proto::CloudReach>,
    },
    /// Create a space (device + folder pair). Idempotent by id; a live
    /// duplicate `(deviceId, path)` no-ops. `gitDetected` is seeded from the
    /// picker's FolderEntry — the owning device's SpacesSync re-verifies.
    #[serde(rename_all = "camelCase")]
    CreateSpace {
        space_id: String,
        device_id: String,
        path: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        git_detected: bool,
        /// A Cloud project (`deviceId` the logical Cloud device): the GitHub
        /// repository (`owner/name`) its sessions clone. Ignored elsewhere —
        /// a device stamps its own folders.
        #[serde(default)]
        github_repo: Option<String>,
    },
    /// LWW display-name set; `name: None` clears back to basename(path).
    #[serde(rename_all = "camelCase")]
    RenameSpace {
        space_id: String,
        #[serde(default)]
        name: Option<String>,
    },
    /// LWW picture set, whole; `icon: None` (or an empty one) clears back to
    /// the default tile.
    #[serde(rename_all = "camelCase")]
    SetSpaceIcon {
        space_id: String,
        #[serde(default)]
        icon: Option<zeron_proto::SpaceIcon>,
    },
    /// Hard delete: cascades to every chat (and session row) in the space.
    /// Live runs hosted here are interrupted best-effort.
    #[serde(rename_all = "camelCase")]
    DeleteSpace { space_id: String },
    #[serde(rename_all = "camelCase")]
    RenameChat { chat_id: String, title: String },
    /// Set the chat's checkout branch label — the sidebar's
    /// "project · branch" sub-line.
    #[serde(rename_all = "camelCase")]
    SetChatBranch { chat_id: String, branch: String },
    /// Retarget a chat onto another folder — mid-session switch to an
    /// EXISTING worktree (the picked ref's checkout). Next run starts a
    /// fresh harness conversation there (resume is cwd-scoped).
    #[serde(rename_all = "camelCase")]
    SetChatCwd { chat_id: String, cwd: String },
    /// Backdate a chat's activity timestamps (epoch ms) — the sidebar's
    /// relative-time column. Used by tooling/seeds; the doc fold sets these on
    /// real message traffic.
    #[serde(rename_all = "camelCase")]
    SetChatActivity {
        chat_id: String,
        #[serde(default)]
        last_message_at: Option<i64>,
        #[serde(default)]
        created_at: Option<i64>,
    },
    /// Re-home a chat to another device (tooling/seeds; device migration later).
    #[serde(rename_all = "camelCase")]
    SetChatHost { chat_id: String, device_id: String },
    #[serde(rename_all = "camelCase")]
    SetChatArchived { chat_id: String, archived: bool },
    /// Change one pin without replacing another device's edits.
    #[serde(rename_all = "camelCase")]
    ChangeSidebarPin {
        change: zeron_proto::SidebarPinChange,
    },
    /// Full-config replace on the chat row (zeron `SetChatConfig`): the
    /// composer's mid-session model / reasoning / options changes, LWW-synced
    /// so they survive restarts and reach every device.
    #[serde(rename_all = "camelCase")]
    SetChatConfig { chat_id: String, config: ChatConfig },
    /// Tombstone: removes the chats-map row; the session doc remains.
    #[serde(rename_all = "camelCase")]
    DeleteChat { chat_id: String },
    #[serde(rename_all = "camelCase")]
    RenameDevice { device_id: String, name: String },
    /// Another of your devices removed from the account (Settings →
    /// Devices): its row tombstoned, so no device lists or dials it. Its chats
    /// and projects stay. Refused for this device (`this_device`: its own
    /// engine writes its row back at every boot) and for one online now
    /// (`device_online`: its engine is running, maybe with live chats, and
    /// would drop out from under them).
    #[serde(rename_all = "camelCase")]
    RemoveDevice { device_id: String },
    /// Synced seen marker (LWW + monotonic guard): clears the "completed"
    /// badge on every device. `at` is epoch ms; default = now.
    #[serde(rename_all = "camelCase")]
    MarkChatSeen {
        chat_id: String,
        #[serde(default)]
        at: Option<i64>,
    },
    /// The person puts a chat to sleep until `until` (epoch ms), or wakes it
    /// (`until` absent). Synced; its host wakes it early when it asks.
    #[serde(rename_all = "camelCase")]
    SetChatSleep {
        chat_id: String,
        #[serde(default)]
        until: Option<i64>,
    },
}

#[derive(Clone)]
pub struct EngineRpc {
    voice: crate::voice::VoiceManager,
    sessions: SessionsEngine,
    doc_host: DocHost,
    workspace: WorkspaceHost,
    registry: std::sync::Arc<HarnessRegistry>,
    repos: Repos,
    workspace_files: crate::WorkspaceFiles,
    terminals: Terminals,
    remote_terminals: crate::remote_terminals::RemoteTerminals,
    /// Agents' shell commands here ([`crate::commands`]).
    commands: crate::commands::Commands,
    project_actions: ProjectActionsStore,
    previews: Option<zeron_preview::PreviewService>,
    change_requests: CheckoutChangeRequests,
    github: GitHubCli,
    diff_sync: CheckoutDiffSync,
    uploads: Uploads,
    agent_accounts: AgentAccounts,
    auth: Option<Auth>,
    links: Option<std::sync::Arc<LinkCache>>,
    updater: Option<zeron_update::Updater>,
    harness_updates: Option<crate::harness_updates::HarnessUpdateCoordinator>,
    local_import: Option<crate::local_import::LocalImporter>,
    /// Cloud runner only: vault grants (ListGithubRepos, credentialed CloneRepo).
    credentials: Option<crate::credentials::CredentialBroker>,
    /// Viewports' window focus, for desktop banners.
    viewport_focus: crate::desktop_notify::ViewportFocus,
    /// The plugins service (absent in bare test assemblies).
    plugins: Option<crate::plugins::Plugins>,
    /// Orchestrators, crews, the board, asks and dumps (one per engine:
    /// `with_orchestration`; a bare assembly gets its own).
    orchestration: crate::orchestration::Orchestration,
    /// The engine's own resumes (usage limits, the start-up one): shared
    /// with the engine (`with_resumes`); a bare assembly gets its own.
    resumes: crate::resumes::Resumes,
    /// Managed external MCP servers (absent in bare test assemblies).
    mcp_servers: Option<std::sync::Arc<crate::mcp_servers::McpServers>>,
    engine_info: EngineInfo,
}

impl EngineRpc {
    /// The change requests the app has already resolved (cache only).
    pub(crate) fn known_change_requests(&self) -> Vec<zeron_proto::ChangeRequestSummary> {
        self.change_requests.known()
    }
}

impl EngineRpc {
    #[allow(clippy::too_many_arguments)] // engine assembly seam, not a public API
    pub fn new(
        sessions: SessionsEngine,
        doc_host: DocHost,
        workspace: WorkspaceHost,
        registry: std::sync::Arc<HarnessRegistry>,
        repos: Repos,
        workspace_files: crate::WorkspaceFiles,
        terminals: Terminals,
        project_actions: ProjectActionsStore,
        change_requests: CheckoutChangeRequests,
        diff_sync: CheckoutDiffSync,
        uploads: Uploads,
        agent_accounts: AgentAccounts,
        workspace_scope: WorkspaceScope,
    ) -> Self {
        sessions.track_terminal_activity(terminals.clone(), workspace.clone());
        let engine_info = EngineInfo {
            device_id: doc_host.device_id().to_string(),
            workspace_scope,
            cursor_sdk_version: Some(zeron_harness::CursorHarness::sdk_version().into()),
            capabilities: {
                let mut capabilities = zeron_proto::capabilities::current();
                if crate::desktop_notify::enabled() {
                    capabilities
                        .push(zeron_proto::capabilities::DESKTOP_NOTIFICATIONS_V1.to_string());
                }
                capabilities
            },
            build: Some(crate::build_id().to_owned()),
        };
        let github = GitHubCli::new().with_store(repos.data_dir());
        let orchestration = crate::orchestration::Orchestration::new(workspace.clone());
        Self {
            voice: sessions.voice_manager(),
            sessions,
            doc_host,
            workspace,
            registry,
            repos,
            workspace_files,
            terminals,
            remote_terminals: Default::default(),
            commands: Default::default(),
            project_actions,
            previews: None,
            change_requests,
            github,
            diff_sync,
            uploads,
            agent_accounts,
            auth: None,
            links: None,
            updater: None,
            harness_updates: None,
            local_import: None,
            credentials: None,
            viewport_focus: Default::default(),
            plugins: None,
            orchestration,
            resumes: Default::default(),
            mcp_servers: None,
            engine_info,
        }
    }

    /// Share the engine's orchestration (its comms feed, its wake timer).
    pub fn with_orchestration(mut self, orchestration: crate::orchestration::Orchestration) -> Self {
        self.orchestration = orchestration;
        self
    }

    pub(crate) fn orchestration(&self) -> &crate::orchestration::Orchestration {
        &self.orchestration
    }

    /// Share the engine's resumes (its before-stop rows, who it resumed).
    pub fn with_resumes(mut self, resumes: crate::resumes::Resumes) -> Self {
        self.resumes = resumes;
        self
    }

    pub(crate) fn resumes(&self) -> &crate::resumes::Resumes {
        &self.resumes
    }

    /// Orchestration, for the general features that read what a chat is to
    /// it (usage limits, the start-up resume): `None` while Orchestrators
    /// is off, when every chat is a plain one.
    pub(crate) fn active_orchestration(&self) -> Option<&crate::orchestration::Orchestration> {
        self.orchestration.is_on().then_some(&self.orchestration)
    }

    /// Whether Orchestrators is on (`orchestration/switch.rs`).
    pub(crate) fn orchestration_on(&self) -> bool {
        self.orchestration.is_on()
    }


    /// The orchestration rows as the general features read them: empty while
    /// Orchestrators is off.
    pub(crate) fn orchestration_view(&self) -> zeron_proto::orchestration::OrchestrationState {
        self.active_orchestration().map(|o| o.state()).unwrap_or_default()
    }

    pub(crate) fn workspace_host(&self) -> &WorkspaceHost {
        &self.workspace
    }

    pub(crate) fn doc_host_ref(&self) -> &DocHost {
        &self.doc_host
    }

    pub(crate) fn registry_ref(&self) -> &std::sync::Arc<HarnessRegistry> {
        &self.registry
    }

    pub(crate) fn sessions_ref(&self) -> &SessionsEngine {
        &self.sessions
    }

    pub(crate) fn uploads_ref(&self) -> &Uploads {
        &self.uploads
    }

    pub(crate) fn agent_accounts_ref(&self) -> &AgentAccounts {
        &self.agent_accounts
    }

    /// This engine's data folder.
    pub(crate) fn data_dir(&self) -> &std::path::Path {
        self.repos.data_dir()
    }

    /// `createChat` as an RPC caller sends it: the agent gate first (an
    /// agent's new chat is capped at its own access), then the mutation.
    pub(crate) fn create_chat_gated(&self, params: serde_json::Value) -> Result<(), RpcError> {
        let params = self.agent_gate(methods::MUTATE, params)?;
        let params: MutateParams = parse_params(params)?;
        self.mutate(params)
    }

    /// A banner for the person, as the engine's own are (their Settings
    /// decide), opening `session` when clicked.
    pub(crate) fn notify_person(&self, title: &str, body: &str, session: Option<&str>) -> &'static str {
        crate::desktop_notify::post_asked(self.repos.data_dir(), &self.viewport_focus, title, body, session)
    }

    /// Attach the plugins service (the Plugin* methods).
    pub fn with_plugins(mut self, plugins: crate::plugins::Plugins) -> Self {
        self.plugins = Some(plugins);
        self
    }

    /// Attach the managed external MCP servers service.
    pub fn with_mcp_servers(
        mut self,
        mcp_servers: std::sync::Arc<crate::mcp_servers::McpServers>,
    ) -> Self {
        self.mcp_servers = Some(mcp_servers);
        self
    }

    pub fn with_previews(mut self, previews: zeron_preview::PreviewService) -> Self {
        self.previews = Some(previews);
        self
    }

    /// Share the engine-wide routing state for terminals on other devices.
    /// The engine's agents' commands (one service per engine).
    pub fn with_commands(mut self, commands: crate::commands::Commands) -> Self {
        self.commands = commands;
        self
    }

    pub fn with_remote_terminals(
        mut self,
        remote_terminals: crate::remote_terminals::RemoteTerminals,
    ) -> Self {
        self.remote_terminals = remote_terminals;
        self
    }

    /// Attach the auth service (AuthStatus + AuthRpc mutations).
    pub fn with_auth(mut self, auth: Auth) -> Self {
        self.auth = Some(auth);
        self
    }

    /// Attach the peer link cache — enables `targetDeviceId` relay forwarding.
    pub fn with_links(mut self, links: std::sync::Arc<LinkCache>) -> Self {
        self.links = Some(links);
        self
    }

    /// Attach the release checker (UpdateStatus stream + ApplyUpdate).
    pub fn with_updater(mut self, updater: zeron_update::Updater) -> Self {
        self.updater = Some(updater);
        self
    }

    /// Share the core's viewport focus (`SetViewportFocus` writes it).
    pub fn with_viewport_focus(mut self, focus: crate::desktop_notify::ViewportFocus) -> Self {
        self.viewport_focus = focus;
        self
    }

    pub fn with_harness_updates(
        mut self,
        coordinator: crate::harness_updates::HarnessUpdateCoordinator,
    ) -> Self {
        self.harness_updates = Some(coordinator);
        self
    }

    /// Attach the local→synced profile importer (synced runtimes only).
    pub fn with_local_import(mut self, importer: crate::local_import::LocalImporter) -> Self {
        self.local_import = Some(importer);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_github(mut self, github: GitHubCli) -> Self {
        self.github = github;
        self
    }

    /// Attach the Cloud runner's credential broker.
    pub fn with_credentials(mut self, broker: crate::credentials::CredentialBroker) -> Self {
        self.credentials = Some(broker);
        self
    }

    fn auth(&self) -> Result<&Auth, RpcError> {
        self.auth
            .as_ref()
            .ok_or_else(|| RpcError::Failed("auth unavailable".into()))
    }

    /// The edge client the IPC-only Cloud / vault methods act through, as the
    /// signed-in user of this runtime's organization — or the unavailable
    /// stand-in (local profile, development without an edge, signed out, no
    /// organization), which answers without any network call.
    fn cloud(&self) -> crate::cloud_client::CloudClient {
        use crate::cloud_client::CloudClient;
        if self.engine_info.workspace_scope == WorkspaceScope::Local {
            return CloudClient::unavailable();
        }
        let Some(edge) = self.workspace.edge() else {
            return CloudClient::unavailable();
        };
        let org_id = match &self.auth {
            Some(auth) if auth.workos_enabled() => match auth.state() {
                crate::auth::AuthState::SignedIn {
                    org_id: Some(org_id),
                    ..
                } => org_id,
                _ => return CloudClient::unavailable(),
            },
            // Development bearer: the profile's org scopes every room.
            _ => self.workspace.org_id().to_string(),
        };
        CloudClient::new(edge.url.clone(), org_id, edge.token.clone())
    }

    /// Whether the engine hosting `chat_id` can switch its provider: this one
    /// can; a peer (a Cloud machine included) says so on its device row.
    fn host_switches_providers(&self, chat_id: &str) -> bool {
        let Some(device_id) = self
            .workspace
            .chat(chat_id)
            .ok()
            .flatten()
            .map(|chat| chat.device_id)
        else {
            return true;
        };
        device_id == self.workspace.device_id()
            || self.workspace.read_devices().is_ok_and(|devices| {
                devices.iter().any(|device| {
                    device.id == device_id
                        && device.supports(zeron_proto::capabilities::PROVIDER_SWITCH_V1)
                })
            })
    }

    /// A deleted Cloud chat takes its machine with it (and whatever is
    /// uncommitted there): otherwise the sandbox outlives every way to reach
    /// it. Best-effort and in the background — the chat is already gone. A
    /// chat with no machine of its own (a side chat in its parent's) has no
    /// session to delete, and the edge says so.
    fn delete_cloud_machines(&self, chat_ids: Vec<String>) {
        if chat_ids.is_empty() {
            return;
        }
        let cloud = self.cloud();
        tokio::spawn(async move {
            for chat_id in chat_ids {
                match cloud.delete_session(&chat_id).await {
                    Ok(_) => tracing::info!(chat = %chat_id, "deleted chat's Cloud machine"),
                    Err(err) => {
                        tracing::warn!(chat = %chat_id, error = %err, "Cloud machine not deleted")
                    }
                }
            }
        });
    }

    /// The logical Cloud device (no engine; the edge writes its row with the
    /// `cloud-account` capability), as opposed to a session's device.
    fn is_cloud_account_device(&self, device_id: &str) -> bool {
        if crate::cloud_accounts::is_cloud_accounts_target(device_id) {
            return true;
        }
        self.workspace.read_devices().is_ok_and(|devices| {
            devices.iter().any(|d| {
                d.id == device_id
                    && d.capabilities
                        .iter()
                        .any(|c| c == zeron_proto::CLOUD_ACCOUNT_CAPABILITY)
            })
        })
    }

    /// Requests aimed at a Cloud device that this engine answers itself:
    /// harness and model catalogs come from this engine's own catalog
    /// restricted to Cloud's harnesses (every session machine has both CLIs),
    /// so opening a composer never dials — let alone wakes — a sandbox. The
    /// logical Cloud device has no engine: its skill/command catalogs are the
    /// global ones, and anything else fails fast. `None` = forward as usual.
    async fn answer_for_cloud(
        &self,
        target: &str,
        method: &str,
        params: &serde_json::Value,
    ) -> Option<Result<RpcReply, RpcError>> {
        let account = self.is_cloud_account_device(target);
        let local = |drop: &[&str]| {
            let mut params = params.clone();
            if let Some(map) = params.as_object_mut() {
                for key in ["targetDeviceId"].iter().chain(drop) {
                    map.remove(*key);
                }
            }
            params
        };
        match method {
            methods::LIST_HARNESSES => {
                // Enabled = Cloud has an account to run it with (unknown
                // while the vault can't be read: then every one is).
                let ready = crate::cloud_accounts::ready_harnesses(&self.cloud()).await;
                let descriptors: Vec<_> = self
                    .registry
                    .descriptors()
                    .into_iter()
                    .filter(|d| crate::registry::CLOUD_HARNESS_IDS.contains(&d.id))
                    .map(|mut d| {
                        d.installed = true;
                        d.enabled = Some(ready.as_ref().is_none_or(|ready| ready.contains(&d.id)));
                        d
                    })
                    .collect();
                Some(RpcReply::value(&descriptors))
            }
            methods::LIST_MODELS => {
                let p: ListModelsParams = match parse_params(local(&[])) {
                    Ok(p) => p,
                    Err(e) => return Some(Err(e)),
                };
                if !crate::registry::CLOUD_HARNESS_IDS.contains(&p.harness) {
                    return Some(Err(RpcError::Failed(format!(
                        "{} doesn't run on Cloud",
                        zeron_proto::providers::provider_name(p.harness)
                    ))));
                }
                // What Cloud's machines run: the edge's list for the accounts
                // Cloud runs the agent on (the last one read, when it's out of
                // reach), as a phone reads it.
                if let Some(models) = self.cloud_models(p.harness).await {
                    return Some(RpcReply::value(&models));
                }
                // Nothing discovered for Cloud yet (signed in before Cloud
                // kept a list at sign-in, and no machine has run it): the
                // agent's own fallback models, so it can be picked for its
                // first Cloud run, which publishes the real ones. This
                // computer's own catalog only for an agent with none: it's
                // whatever account this computer is signed in to (Antigravity
                // signed in here to an account offered only Flash listed that
                // for Cloud's), and fails where the agent isn't here at all.
                let fallback = self
                    .registry
                    .resolve(p.harness)
                    .map(|harness| harness.fallback_models())
                    .unwrap_or_default();
                if !fallback.is_empty() {
                    tracing::info!(harness = p.harness.as_str(),
                        "Cloud models: fallback list until Cloud discovers one");
                    return Some(RpcReply::value(&fallback));
                }
                Some(self.handle(method, local(&[])).await)
            }
            methods::LIST_SKILLS | methods::LIST_COMMANDS if account => Some(
                self.handle(method, local(&["chatId", "spaceId", "path"]))
                    .await,
            ),
            // How the person runs each agent on Cloud: the account's, held by
            // its registry for every Cloud machine (never one machine's, made
            // for one chat), so answered here for Cloud and any of its
            // machines. (A Cloud machine itself only reads them.)
            methods::GET_NATIVE_SUBAGENTS
            | methods::SET_NATIVE_SUBAGENTS
            | methods::GET_CODE_MODE
            | methods::SET_CODE_MODE
            | methods::GET_ZERON_MCP_ONLY
            | methods::SET_ZERON_MCP_ONLY
                if !crate::runner::is_cloud_platform() =>
            {
                Some(self.cloud_agent_settings(method, local(&[])))
            }
            _ if account => Some(Err(RpcError::Failed(
                crate::cloud_client::ACCOUNT_DEVICE_HAS_NO_ENGINE.into(),
            ))),
            _ => None,
        }
    }

    /// Settings → Providers' agent settings for Cloud, read and made on the
    /// account's registry rows (`cloudAgents`): the same answers this
    /// device's own give, over the agents Cloud runs.
    fn cloud_agent_settings(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        use crate::registry::{CLOUD_HARNESS_IDS, CodeModeSettings, NativeSubagentSettings, ZeronMcpOnlySettings};
        use zeron_doc::CloudAgentChoice;
        let ws = &self.workspace;
        let can = |supports: fn(HarnessId) -> bool| -> Vec<HarnessId> {
            CLOUD_HARNESS_IDS.iter().copied().filter(|id| supports(*id)).collect()
        };
        let chosen = |of: &[HarnessId], choice: CloudAgentChoice, on: bool| -> Vec<HarnessId> {
            of.iter().copied().filter(|id| ws.cloud_agent_choices(*id).get(choice) == Some(on)).collect()
        };
        let choice = match method {
            methods::GET_NATIVE_SUBAGENTS | methods::SET_NATIVE_SUBAGENTS => CloudAgentChoice::NativeSubagents,
            methods::GET_CODE_MODE | methods::SET_CODE_MODE => CloudAgentChoice::CodeMode,
            _ => CloudAgentChoice::ZeronMcpOnly,
        };
        let supports: fn(HarnessId) -> bool = match choice {
            CloudAgentChoice::NativeSubagents => zeron_harness::switches_native_subagents,
            CloudAgentChoice::CodeMode => zeron_harness::supports_code_mode,
            CloudAgentChoice::ZeronMcpOnly => zeron_harness::supports_zeron_mcp_only,
        };
        let agents = can(supports);
        if matches!(method, methods::SET_NATIVE_SUBAGENTS | methods::SET_CODE_MODE | methods::SET_ZERON_MCP_ONLY) {
            // This device's own app or CLI alone: the room takes these rows
            // from no Cloud machine, so one mustn't have them written by
            // asking a computer it can reach.
            if !zeron_rpc::caller().is_local() {
                return Err(RpcError::Failed(format!(
                    "{method}: how agents run on Cloud is changed in Zeron's own window"
                )));
            }
            let p: SetHarnessEnabledParams = parse_params(params)?;
            if !agents.contains(&p.harness) {
                return Err(RpcError::Failed(format!(
                    "{} can't change that on Cloud",
                    zeron_proto::providers::provider_name(p.harness)
                )));
            }
            ws.set_cloud_agent_choice(p.harness, choice, p.enabled);
        }
        match choice {
            CloudAgentChoice::NativeSubagents => RpcReply::value(&NativeSubagentSettings {
                off: chosen(&agents, choice, false),
                switchable: agents,
            }),
            CloudAgentChoice::CodeMode => RpcReply::value(&CodeModeSettings {
                enabled: chosen(&agents, choice, true),
                supported: agents,
            }),
            CloudAgentChoice::ZeronMcpOnly => RpcReply::value(&ZeronMcpOnlySettings {
                on: chosen(&agents, choice, true),
                supported: agents,
            }),
        }
    }

    /// Cloud's models for `harness`: the edge's lists, kept on disk as they're
    /// read, else the last ones kept; of them, the catalog discovered with the
    /// accounts Cloud runs it on now, else its newest
    /// ([`crate::cloud_client::CloudModelLists::for_harness`]). `None` before
    /// the edge was ever read, or with nothing listed for it.
    async fn cloud_models(&self, harness: HarnessId) -> Option<Vec<zeron_proto::Model>> {
        let key = serde_json::to_value(harness).ok()?.as_str()?.to_owned();
        let path = self.repos.data_dir().join("cloud-models.json");
        let cloud = self.cloud();
        let (listed, accounts) = tokio::join!(
            cloud.models(),
            crate::cloud_accounts::active_accounts(&cloud, harness)
        );
        let listed = match listed {
            Ok(listed) => {
                if let Ok(bytes) = serde_json::to_vec(&listed) {
                    if let Err(error) = std::fs::write(&path, bytes) {
                        tracing::warn!(%error, "Could not keep Cloud's models");
                    }
                }
                listed
            }
            Err(error) => {
                tracing::debug!(%error, "Cloud's models: the last list kept");
                let bytes = std::fs::read(&path).ok()?;
                serde_json::from_slice::<crate::cloud_client::CloudModelLists>(&bytes).ok()?
            }
        };
        let models = crate::cloud_client::cloud_models(listed.for_harness(&key, accounts.as_deref())?);
        (!models.is_empty()).then_some(models)
    }

    /// `ListCloudBranches {repo, defaultBranch?}`: the branches a Cloud
    /// session of `repo` can start from — GitHub's, through the user's
    /// connection — the default first and marked current.
    async fn cloud_branches(&self, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct P {
            repo: String,
            #[serde(default)]
            default_branch: Option<String>,
        }
        let p: P = parse_params(params)?;
        let mut names = self
            .cloud()
            .github_branches(&p.repo)
            .await
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        if let Some(default) = &p.default_branch {
            names.sort_by_key(|name| name != default);
            if !names.contains(default) {
                names.insert(0, default.clone());
            }
        }
        let refs: Vec<zeron_proto::RepoRef> = names
            .into_iter()
            .map(|name| zeron_proto::RepoRef {
                current: p.default_branch.as_deref() == Some(name.as_str()),
                name,
                worktree_path: None,
            })
            .collect();
        RpcReply::value(&refs)
    }

    /// Where a chat runs when it runs on Cloud: its own new session machine
    /// (minted by the edge, idempotent per chat) cloning the project's GitHub
    /// repository — or, for a side chat whose parent runs on a session
    /// machine, that same machine (they share files), unless an agent names
    /// another device for it (a Cloud chat's agent starting a chat on the
    /// person's computer). `None` = not Cloud; create normally. `reach`: what
    /// a new session reaches (`None`: the account's default); a delegate
    /// always reaches what its parent does (the edge decides).
    async fn cloud_chat_host(
        &self,
        chat_id: &str,
        space_id: Option<&str>,
        device_id: Option<&str>,
        parent_chat_id: Option<&str>,
        child_kind: Option<zeron_proto::ChildKind>,
        branch: Option<&str>,
        cloud: bool,
        reach: Option<zeron_proto::CloudReach>,
        config: Option<&ChatConfig>,
        machine: Option<&str>,
    ) -> Result<Option<CloudHost>, RpcError> {
        let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
        let on_cloud = |device_id: &str| device_id.starts_with(zeron_proto::CLOUD_DEVICE_PREFIX);
        if machine.is_some() && !cloud {
            return Err(RpcError::BadParams(
                "machine picks a Cloud machine's size: only with cloud".into(),
            ));
        }
        // An agent's chat on another of the person's devices runs there.
        let elsewhere = |parent: &str| {
            matches!(zeron_rpc::caller(), zeron_rpc::Caller::Agent { .. })
                && device_id.is_some_and(|device| !device.is_empty() && device != parent)
        };
        // A side chat of a Cloud chat shares its machine (and files), unless
        // it asks for a Cloud session of its own or an agent puts it elsewhere.
        if !cloud
            && let Some(parent) = parent_chat_id
            && let Some(parent) = self.workspace.chat(parent).map_err(failed)?
            && on_cloud(&parent.device_id)
            && !elsewhere(&parent.device_id)
        {
            return Ok(Some(CloudHost {
                device_id: parent.device_id,
                cwd: parent.cwd,
                row_written: false,
            }));
        }
        if !cloud {
            return Ok(None);
        }
        if let Some(existing) = self.workspace.chat(chat_id).map_err(failed)?
            && on_cloud(&existing.device_id)
        {
            return Ok(Some(CloudHost {
                device_id: existing.device_id,
                cwd: existing.cwd,
                // A Cloud machine may not write a delegate's row (the edge did).
                row_written: crate::runner::session().is_some(),
            }));
        }
        // On a Cloud machine: a delegate of the chat this machine runs, on a
        // machine of its own (the edge clones the parent's repository and
        // writes the delegate's row — a machine writes only rows it hosts).
        if let Some(session) = crate::runner::session() {
            let parent = parent_chat_id.ok_or_else(|| {
                RpcError::Failed(
                    "A Cloud machine starts Cloud chats only as children of its chat.".into(),
                )
            })?;
            if parent != session.chat_id {
                return Err(RpcError::Failed(
                    "A Cloud machine starts Cloud chats only as children of the chat it runs."
                        .into(),
                ));
            }
            let started = self
                .cloud()
                .create_child_session(chat_id, parent, branch, config, machine, child_kind)
                .await
                .map_err(|e| RpcError::Failed(format!("Couldn't start a Cloud session: {e}")))?;
            self.await_chat_row(chat_id).await?;
            return Ok(Some(CloudHost {
                device_id: started.device_id,
                cwd: started.path,
                row_written: true,
            }));
        }
        let space_id =
            space_id.ok_or_else(|| RpcError::Failed("Cloud sessions run in a project.".into()))?;
        let space = self
            .workspace
            .space(space_id)
            .map_err(failed)?
            .ok_or_else(|| RpcError::Failed("That project no longer exists.".into()))?;
        let full_name = space.github_repo.ok_or_else(|| {
            RpcError::Failed("This project has no GitHub repository for Cloud to clone.".into())
        })?;
        let cloud_client = self.cloud();
        let repo = cloud_client
            .github_repos(Some(&full_name))
            .await
            .map_err(failed)?
            .into_iter()
            .find(|repo| repo.full_name.eq_ignore_ascii_case(&full_name))
            .ok_or_else(|| {
                RpcError::Failed(format!(
                    "Cloud can't reach {full_name} — install the Zeron GitHub App on it in Settings → Cloud."
                ))
            })?;
        let session = cloud_client
            .create_session(chat_id, space_id, &repo, branch, machine, reach)
            .await
            .map_err(|e| RpcError::Failed(format!("Couldn't start a Cloud session: {e}")))?;
        Ok(Some(CloudHost {
            device_id: session.device_id,
            cwd: session.path,
            row_written: false,
        }))
    }

    /// Wait for a chat row written elsewhere (the edge, for a delegate) to
    /// reach this engine's registry, so what follows — a first prompt, a
    /// title — finds it.
    async fn await_chat_row(&self, chat_id: &str) -> Result<(), RpcError> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            if self.workspace.chat(chat_id).ok().flatten().is_some() {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(RpcError::Failed(
                    "The Cloud session started, but its chat hasn't synced here yet; try again shortly.".into(),
                ));
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    fn updater(&self) -> Result<&zeron_update::Updater, RpcError> {
        self.updater
            .as_ref()
            .ok_or_else(|| RpcError::Failed("updates unavailable".into()))
    }

    fn harness_updates(
        &self,
    ) -> Result<&crate::harness_updates::HarnessUpdateCoordinator, RpcError> {
        self.harness_updates
            .as_ref()
            .ok_or_else(|| RpcError::Failed("agent updates unavailable".into()))
    }

    fn local_importer(&self) -> Result<&crate::local_import::LocalImporter, RpcError> {
        self.local_import
            .as_ref()
            .ok_or_else(|| RpcError::Failed("local import requires a synced workspace".into()))
    }

    fn local_project_action_space(&self, space_id: &str) -> Result<Space, RpcError> {
        let space = self
            .workspace
            .space(space_id)
            .map_err(|err| RpcError::Failed(err.to_string()))?
            .ok_or_else(|| RpcError::Failed("Project space not found".into()))?;
        if space.device_id != self.doc_host.device_id() {
            return Err(RpcError::Failed(
                "Project space belongs to another device".into(),
            ));
        }
        Ok(space)
    }

    /// Resolve a mention-search root from synced workspace rows. A client may
    /// name an existing linked worktree for a new chat, but it is verified
    /// against the space repository before any filesystem walk begins.
    async fn file_search_root(&self, p: &FileSearchParams) -> Result<std::path::PathBuf, RpcError> {
        let target = zeron_proto::WorkspaceTarget {
            chat_id: p.chat_id.clone(),
            space_id: p.space_id.clone(),
            checkout_path: p.path.clone(),
        };
        self.workspace_files
            .resolve_target(&target)
            .await
            .map(|workspace| workspace.root)
            .map_err(Into::into)
    }

    /// Catalogs also serve projectless sessions, which have no workspace space.
    /// Keep workspace validation for project targets and use only a known local
    /// chat's persisted cwd (or home) for a projectless conversation.
    async fn catalog_root(&self, p: &FileSearchParams) -> Result<std::path::PathBuf, RpcError> {
        if p.space_id.is_none() && p.path.is_none() {
            let Some(chat_id) = &p.chat_id else {
                return session_home_dir().map_err(|error| RpcError::Failed(error.to_string()));
            };
            let chat = self
                .workspace
                .chat(chat_id)
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .ok_or_else(|| RpcError::BadParams("chat not found".into()))?;
            if chat.device_id != self.doc_host.device_id() {
                return Err(RpcError::BadParams("chat belongs to another device".into()));
            }
            if chat.space_id.is_none() {
                let cwd = chat.cwd.as_deref().unwrap_or("~");
                return crate::repos::resolve_chat_cwd(cwd, &self.repos.scratch_root())
                    .map(std::path::PathBuf::from)
                    .map_err(RpcError::Failed);
            }
        }
        self.file_search_root(p).await
    }

    /// The one folder a chat's reply images (`![alt](path)`) may come from:
    /// its working folder on this host. Refused, failing closed, when the chat
    /// runs elsewhere, has no folder of its own, or works in the home folder,
    /// above it, or around Zeron's own data — so a reply can never show an
    /// image from all of home, or another chat's attachments.
    fn chat_image_root(&self, chat_id: &str) -> Result<std::path::PathBuf, RpcError> {
        let refused = |why: &str| RpcError::BadParams(why.into());
        let chat = self
            .workspace
            .chat(chat_id)
            .map_err(|e| RpcError::Failed(e.to_string()))?
            .ok_or_else(|| refused("chat not found"))?;
        if chat.device_id != self.doc_host.device_id() {
            return Err(refused("chat belongs to another device"));
        }
        let home = session_home_dir().map_err(refused)?;
        // The data dir always exists; uploads and scratch may live elsewhere.
        let data = [
            self.repos.data_dir().to_path_buf(),
            self.uploads.dir().to_path_buf(),
            self.repos.scratch_root(),
        ];
        chat_image_folder(
            chat.cwd.as_deref(),
            &self.repos.scratch_root(),
            &home,
            &data,
        )
        .map_err(refused)
    }

    /// Accept only a checkout already named by a local chat or contained in a
    /// local space. Remote clients must not turn this RPC into an arbitrary path probe.
    ///
    /// Clients watch a chat's `sourceContext.repoRoot`, which the engine
    /// captured from that chat's own checkout, so it is accepted like the
    /// chat's cwd without asking git. That root is canonical (`\\?\C:\…` on
    /// Windows) and never equals the cwd there, so before this every watch
    /// ran `git worktree list` once per local space, and a chat outside every
    /// space failed and was retried that way for as long as it stayed open.
    async fn change_request_root(&self, cwd: &str) -> Result<std::path::PathBuf, RpcError> {
        let requested = std::path::PathBuf::from(cwd);
        let unknown = || RpcError::BadParams("cwd is not a known checkout on this device".into());
        let local_device = self.doc_host.device_id();
        let mut chats_rx = self.workspace.watch_chats();
        let mut spaces_rx = self.workspace.watch_spaces();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(250);
        loop {
            let chats = chats_rx.borrow_and_update().clone();
            if chats.iter().any(|chat| {
                chat.device_id == local_device
                    && (chat.cwd.as_deref().map(std::path::Path::new) == Some(requested.as_path())
                        || chat.source_context.as_ref().is_some_and(|source| {
                            std::path::Path::new(&source.repo_root) == requested.as_path()
                        }))
            }) {
                // A removed worktree is still named by its chats; it has no
                // checkout to resolve and no PR to watch. Checked only once a
                // chat names the path, so an unknown path's answer never
                // depends on whether it exists.
                return if crate::repos::Repos::path_exists(&requested).await {
                    Ok(requested)
                } else {
                    Err(unknown())
                };
            }

            let spaces = spaces_rx.borrow_and_update().clone();
            for space in spaces
                .iter()
                .filter(|space| space.device_id == local_device)
            {
                let space_path = std::path::Path::new(&space.path);
                // `git worktree list` in a plain folder walks every parent
                // directory looking for a repository first.
                if !space.git_detected {
                    if let Some(folder) = self.repos.same_folder(space_path, &requested).await {
                        return Ok(folder);
                    }
                    continue;
                }
                if let Some(checkout) = self.repos.workspace_checkout(space_path, &requested).await
                {
                    return Ok(checkout);
                }
            }

            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::select! {
                _ = chats_rx.changed() => {}
                _ = spaces_rx.changed() => {}
                _ = tokio::time::sleep_until(deadline) => break,
            }
        }
        Err(unknown())
    }

    /// Most-recent-first paths the current chat actually touched, followed by
    /// files still changed in its checkout. The search worker validates and
    /// normalizes them against the resolved root before using them as ranking
    /// hints, so stale or out-of-workspace tool paths simply disappear.
    fn featured_file_paths(&self, chat_id: &str) -> Vec<String> {
        let mut paths = Vec::new();
        let mut seen = HashSet::new();
        if let Ok(handle) = self.doc_host.open(chat_id)
            && let Ok(entries) = handle.doc().read_entries()
        {
            for entry in entries.into_iter().rev() {
                for part in entry.parts.into_iter().rev() {
                    if let MessagePart::Tool { call, .. } = part
                        && let Some(path) = tool_file_path(&call)
                        && !path.trim().is_empty()
                        && seen.insert(path.to_string())
                    {
                        paths.push(path.to_string());
                        if paths.len() == FILE_SEARCH_FEATURED_PATHS {
                            break;
                        }
                    }
                }
                if paths.len() == FILE_SEARCH_FEATURED_PATHS {
                    break;
                }
            }
        }

        if let Ok(Some(chat)) = self.workspace.chat(chat_id) {
            let diffs = self.diff_sync.watch_diffs().borrow().clone();
            let diff = chat
                .checkout_id
                .as_deref()
                .and_then(|id| diffs.iter().find(|diff| diff.checkout_id == id))
                .or_else(|| {
                    chat.cwd
                        .as_deref()
                        .and_then(|cwd| diffs.iter().find(|diff| diff.cwd == cwd))
                });
            if let Some(diff) = diff {
                for file in &diff.files {
                    if paths.len() == FILE_SEARCH_FEATURED_PATHS {
                        break;
                    }
                    if seen.insert(file.path.clone()) {
                        paths.push(file.path.clone());
                    }
                }
            }
        }
        paths
    }

    /// An agent login runs on `target`, but the browser that finishes it runs
    /// HERE: while the login waits on a loopback callback, this device's same
    /// port forwards to it over P2P ([`zeron_preview::login`]). The forwarder
    /// opens when a reply first names the port and closes when the login
    /// finishes, fails, is cancelled or its time runs out; a port taken here
    /// fails the login with that reason instead of stranding the browser.
    async fn forward_agent_login(
        &self,
        target: &str,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        use zeron_proto::{AgentLoginPoll, AgentLoginStart, AgentLoginStatus};
        let login_id = params
            .get("loginId")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        if method == methods::START_AGENT_LOGIN
            && let Some(object) = params.as_object_mut()
        {
            object.insert(
                "requesterDeviceId".into(),
                serde_json::json!(self.doc_host.device_id()),
            );
        }
        let reply = self.forward(target, method, params).await;
        let Some(previews) = &self.previews else {
            return reply;
        };
        let value = match &reply {
            Ok(RpcReply::Value(value)) => Some(value.clone()),
            _ => None,
        };
        match method {
            methods::START_AGENT_LOGIN => {
                let Some(start) =
                    value.and_then(|v| serde_json::from_value::<AgentLoginStart>(v).ok())
                else {
                    return reply;
                };
                if let Some(port) = start.callback_port
                    && let Err(error) = if crate::agent_accounts::tunnel_port_allowed(
                        port,
                        Some(start.url.as_str()),
                    ) {
                        previews
                            .open_login_tunnel(&start.login_id, target, port, LOGIN_TUNNEL_TTL)
                            .await
                    } else {
                        Err(anyhow::anyhow!(
                            "The other device reported an unexpected sign-in port."
                        ))
                    }
                {
                    self.cancel_remote_login(target, &start.login_id).await;
                    return Err(RpcError::Failed(error.to_string()));
                }
                reply
            }
            methods::POLL_AGENT_LOGIN => {
                let Some(login_id) = login_id else {
                    return reply;
                };
                let poll = value.and_then(|v| serde_json::from_value::<AgentLoginPoll>(v).ok());
                match poll {
                    Some(poll) if poll.status == AgentLoginStatus::Pending => {
                        if let Some(port) = poll.callback_port
                            && let Err(error) = if crate::agent_accounts::tunnel_port_allowed(
                                port,
                                poll.url.as_deref(),
                            ) {
                                previews
                                    .open_login_tunnel(&login_id, target, port, LOGIN_TUNNEL_TTL)
                                    .await
                            } else {
                                Err(anyhow::anyhow!(
                                    "The other device reported an unexpected sign-in port."
                                ))
                            }
                        {
                            self.cancel_remote_login(target, &login_id).await;
                            return RpcReply::value(&AgentLoginPoll {
            code: None,
                                status: AgentLoginStatus::Error,
                                message: Some(error.to_string()),
                                url: None,
                                callback_port: None,
                            });
                        }
                        reply
                    }
                    // Done, failed, expired, or unreachable: the login is over.
                    _ => {
                        previews.close_login_tunnel(&login_id);
                        reply
                    }
                }
            }
            _ => {
                if let Some(login_id) = login_id {
                    previews.close_login_tunnel(&login_id);
                }
                reply
            }
        }
    }

    async fn cancel_remote_login(&self, target: &str, login_id: &str) {
        let params = serde_json::json!({ "loginId": login_id, "targetDeviceId": target });
        if let Err(error) = self
            .forward(target, methods::CANCEL_AGENT_LOGIN, params)
            .await
        {
            tracing::debug!(%error, "cancelling the remote login failed (best-effort)");
        }
    }

    /// Forward a device-addressed call over the target device's relay. On transport
    /// failure the cached link is invalidated so the next call re-dials.
    /// Another device's `UpdateStatus`, followed through its restarts: whoever
    /// asked is there to see how an update ends, and updating is what takes that
    /// device away for a moment. A device that can't be reached when first asked
    /// says so; after that this keeps trying until the subscriber goes. Asking again
    /// when nothing has come for a while covers a device that died without a word,
    /// which leaves the old subscription quiet rather than ended. A device answers
    /// a new subscription with its current report, so only a change is passed on.
    async fn follow_update_status(
        &self,
        target: String,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        const RETRY: std::time::Duration = std::time::Duration::from_millis(500);
        const ASK_AGAIN: std::time::Duration = std::time::Duration::from_secs(30);
        let first = match self.forward(&target, methods::UPDATE_STATUS, params.clone()).await? {
            RpcReply::Stream(stream) => stream,
            value @ RpcReply::Value(_) => return Ok(value),
        };
        let rpc = self.clone();
        let followed = (Some(first), None::<serde_json::Value>);
        let stream = futures::stream::unfold(followed, move |(mut current, mut last)| {
            let (rpc, target, params) = (rpc.clone(), target.clone(), params.clone());
            async move {
                loop {
                    if let Some(stream) = current.as_mut() {
                        match tokio::time::timeout(ASK_AGAIN, stream.next()).await {
                            Ok(Some(item)) => {
                                if last.as_ref() == Some(&item) {
                                    continue;
                                }
                                last = Some(item.clone());
                                return Some((item, (current, last)));
                            }
                            Ok(None) => {
                                current = None;
                                tokio::time::sleep(RETRY).await;
                            }
                            Err(_) => {}
                        }
                    } else {
                        tokio::time::sleep(RETRY).await;
                    }
                    if let Ok(RpcReply::Stream(stream)) =
                        rpc.forward(&target, methods::UPDATE_STATUS, params.clone()).await
                    {
                        current = Some(stream);
                    }
                }
            }
        });
        Ok(RpcReply::Stream(stream.boxed()))
    }

    /// `ApplyUpdate` for another device. Not reaching it means the update never
    /// started, and that's worth saying plainly.
    async fn forward_apply_update(
        &self,
        target: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if let Some(links) = &self.links
            && let Err(err) = links.client(target).await
        {
            tracing::info!(%target, error = %err, "update asked of a device that can't be reached");
            return Err(RpcError::Failed(
                "That device can't be reached right now, so the update didn't start.".into(),
            ));
        }
        self.forward(target, methods::APPLY_UPDATE, params).await
    }

    async fn forward(
        &self,
        target: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let Some(links) = &self.links else {
            return Err(RpcError::Failed(format!(
                "cannot reach device {target}: remote routing unavailable (offline)"
            )));
        };
        let client = links.client(target).await?;
        if is_stream_method(method) {
            // Streams are unbounded by design (a quiet WATCH_* is healthy);
            // only unary calls below get the reply deadline.
            if matches!(
                method,
                methods::OWN_VOICE_V2
                    | methods::WATCH_CHECKOUT_CHANGE_REQUEST
                    | methods::WATCH_WORKSPACE_GIT_STATUS
                    | methods::WATCH_HARNESS_UPDATES
            ) {
                let rx = match client.subscribe_checked(method, params).await {
                    Ok(rx) => rx,
                    Err(err) => {
                        if should_invalidate_link(&err) {
                            links.invalidate(target);
                        }
                        return Err(err);
                    }
                };
                let stream = futures::stream::unfold((rx, client), |(mut rx, client)| async move {
                    rx.recv().await.map(|item| (item, (rx, client)))
                });
                return Ok(RpcReply::Stream(stream.boxed()));
            }
            let rx = match client.subscribe_scoped(method, params).await {
                Ok(rx) => rx,
                Err(err) => {
                    if should_invalidate_link(&err) {
                        links.invalidate(target);
                    }
                    return Err(err);
                }
            };
            // Pipe remote items; the held client keeps the link's RpcClient alive for
            // the stream's lifetime. A remote error just ends the stream (the relay
            // link-down path fails pending calls; stream receivers close).
            let stream = futures::stream::unfold((rx, client), |(mut rx, client)| async move {
                rx.recv().await.map(|item| (item, (rx, client)))
            });
            return Ok(RpcReply::Stream(stream.boxed()));
        }
        let deadline = forward_deadline(method);
        match tokio::time::timeout(deadline, client.call(method, params)).await {
            Ok(Ok(value)) => Ok(RpcReply::Value(value)),
            Ok(Err(err)) => {
                if should_invalidate_link(&err) {
                    links.invalidate(target);
                }
                Err(err)
            }
            Err(_) if method == methods::APPLY_HARNESS_UPDATE => {
                // Still going there (an update waits for that device's chats
                // to finish before it starts): the link is fine, and the
                // update's row follows how it ends.
                Err(RpcError::Failed(
                    "The update is still running on that device. Its row shows how it ends.".into(),
                ))
            }
            Err(_) => {
                // No reply inside the deadline. The link may be a zombie — the
                // relay's auto-pong keeps a dead host socket looking alive
                // (ws3 auto-pong incident) — so drop it; the next call re-dials.
                // NOTE: the remote may still complete the forwarded work; the
                // caller sees a retryable failure instead of hanging forever
                // (the "Sending…" wedge, 2026-08-18).
                links.invalidate(target);
                Err(RpcError::Transport(format!(
                    "no reply from device {target} for {method} within {}s",
                    deadline.as_secs()
                )))
            }
        }
    }

    /// A background command the calling agent just started (`device`: where,
    /// `None` here): its chat shows it with its runtime's background
    /// processes until it ends ([`Self::follow_commands`]). Only an agent's
    /// own call: a peer forwarding one here runs it for a chat hosted there.
    fn show_command(&self, device: Option<&str>, started: &serde_json::Value) {
        let zeron_rpc::Caller::Agent { chat: Some(chat) } = zeron_rpc::caller() else {
            return;
        };
        let Some(id) = started["id"].as_str() else {
            return;
        };
        let name = device.and_then(|device| {
            self.workspace
                .read_devices()
                .ok()?
                .into_iter()
                .find(|d| d.id == device)
                .map(|d| d.name)
        });
        let task = crate::commands::CommandTask {
            device: device.map(str::to_owned),
            id: id.to_owned(),
            task: zeron_proto::BackgroundTask {
                id: match device {
                    Some(device) => format!("{id}@{device}"),
                    None => id.to_owned(),
                },
                command: started["command"].as_str().unwrap_or_default().to_owned(),
                description: name.map(|name| format!("on {name}")),
                started_at: chrono::Utc::now(),
            },
        };
        let follower = self.clone();
        let (chat_id, device) = (chat.clone(), task.device.clone());
        self.commands.show(&self.sessions, &chat, task, move || {
            tokio::spawn(follower.follow_commands(chat_id, device))
        });
    }

    /// Follow the commands `chat` shows on `device` (`None`: here) through
    /// that device's `WatchBackgroundCommands`: each one that ends leaves the
    /// row as it ends, and the row stays fresh (the live heartbeat's
    /// cadence) while any run. A device out of reach keeps its commands
    /// shown for [`COMMANDS_UNREACHABLE`] while it's dialled again, then they
    /// go. Ends when the chat shows none there.
    async fn follow_commands(self, chat: String, device: Option<String>) {
        const COMMANDS_UNREACHABLE: Duration = Duration::from_secs(120);
        const REDIAL: Duration = Duration::from_secs(3);
        let heartbeat_every =
            Duration::from_millis(zeron_proto::view::SESSION_HEARTBEAT_MS as u64 / 2);
        let mut heartbeat = tokio::time::interval(heartbeat_every);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut lost_since: Option<tokio::time::Instant> = None;
        loop {
            let watched = match &device {
                None => Ok(self.commands.watch(chat.clone())),
                Some(target) => match self
                    .forward(
                        target,
                        methods::WATCH_BACKGROUND_COMMANDS,
                        serde_json::json!({ "chatId": chat }),
                    )
                    .await
                {
                    Ok(RpcReply::Stream(stream)) => Ok(stream),
                    Ok(RpcReply::Value(_)) => Err(()),
                    Err(error) => {
                        tracing::debug!(%chat, %target, %error, "commands' device not followed yet");
                        Err(())
                    }
                },
            };
            if let Ok(mut listed) = watched {
                lost_since = None;
                loop {
                    tokio::select! {
                        item = listed.next() => {
                            let Some(item) = item else { break };
                            let running: HashSet<String> = item
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter(|c| c["status"] == "running")
                                .filter_map(|c| c["id"].as_str().map(str::to_owned))
                                .collect();
                            self.sessions.retain_commands(&chat, &device, |id| running.contains(id));
                            if !self.commands.followed(&self.sessions, &chat, &device) {
                                return;
                            }
                        }
                        _ = heartbeat.tick() => self.sessions.heartbeat(&chat),
                    }
                }
            }
            // Its stream ended or never opened: dial again, a while.
            let since = *lost_since.get_or_insert_with(tokio::time::Instant::now);
            if since.elapsed() >= COMMANDS_UNREACHABLE {
                tracing::info!(%chat, ?device, "commands' device out of reach: no longer shown");
                self.sessions.retain_commands(&chat, &device, |_| false);
            }
            if !self.commands.followed(&self.sessions, &chat, &device) {
                return;
            }
            self.sessions.heartbeat(&chat);
            tokio::time::sleep(REDIAL).await;
        }
    }

    /// Terminal I/O for a terminal on `target`: a direct link when the two
    /// devices can reach each other, the relay otherwise
    /// ([`crate::remote_terminals`]). Writes never wait on the network.
    async fn remote_terminal(
        &self,
        target: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        use crate::remote_terminals::Write;
        let relay: std::sync::Arc<dyn crate::remote_terminals::Relay> =
            std::sync::Arc::new(self.clone());
        let ok = || RpcReply::value(&serde_json::json!({ "ok": true }));
        match method {
            methods::SUBSCRIBE_TERMINAL => {
                let p: SubscribeTerminalParams = parse_params(params)?;
                let direct = self.previews.clone().map(|previews| {
                    std::sync::Arc::new(previews)
                        as std::sync::Arc<dyn crate::remote_terminals::Direct>
                });
                let stream = self
                    .remote_terminals
                    .subscribe(
                        relay,
                        direct,
                        target,
                        &p.terminal_id,
                        p.after_seq.unwrap_or(0),
                        p.host_replies,
                    )
                    .await?;
                Ok(RpcReply::Stream(stream))
            }
            methods::WRITE_TERMINAL => {
                let p: WriteTerminalParams = parse_params(params)?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&p.data)
                    .unwrap_or_else(|_| p.data.into_bytes());
                self.remote_terminals
                    .send(&relay, target, &p.terminal_id, Write::Input(bytes))?;
                ok()
            }
            methods::RESIZE_TERMINAL => {
                let p: ResizeTerminalParams = parse_params(params)?;
                self.remote_terminals.send(
                    &relay,
                    target,
                    &p.terminal_id,
                    Write::Resize {
                        cols: p.cols,
                        rows: p.rows,
                    },
                )?;
                ok()
            }
            _ => {
                let p: TerminalIdParams = parse_params(params.clone())?;
                let reply = self.forward(target, method, params).await;
                if reply.is_ok() {
                    self.remote_terminals.ended(target, &p.terminal_id);
                }
                reply
            }
        }
    }

    async fn prepare_voice_bridge(
        &self,
        chat: &str,
    ) -> Result<
        (
            zeron_harness::codex::realtime::RealtimeHandle,
            tokio::sync::broadcast::Receiver<zeron_proto::voice::VoiceEvent>,
            std::sync::Arc<crate::sessions::VoiceActivity>,
        ),
        zeron_proto::voice::VoiceRejection,
    > {
        use zeron_proto::voice::VoiceRejection;
        // Without Codex here a retry can never connect: ask for an install.
        if !self
            .registry
            .resolve(HarnessId::Codex)
            .is_ok_and(|codex| codex.installed())
        {
            return Err(VoiceRejection::NativeRuntimeUnavailable);
        }
        let mut request = self
            .doc_host
            .request_from_chat_row(chat, "")
            .ok_or(VoiceRejection::Unsupported)?;
        if request.cwd.is_empty() {
            request.cwd = "~".into();
        }
        self.sessions
            .start_idle(chat, request)
            .await
            .map_err(|_| VoiceRejection::Unsupported)?;
        self.sessions
            .take_voice_bridge(chat)
            .ok_or(VoiceRejection::Unsupported)
    }

    fn mutate(&self, params: MutateParams) -> Result<(), RpcError> {
        let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
        match params {
            MutateParams::CreateChat {
                chat_id,
                space_id,
                device_id,
                config,
                branch,
                cwd,
                parent_chat_id,
                child_kind,
                cloud: _,
                title,
                machine: _,
                cloud_reach: _,
            } => {
                tracing::debug!(target: "first_word", chat = %chat_id, "create chat");
                // A voice orchestrator and the Brain dump are hidden, so the
                // chats they create are the user's top-level sessions rather
                // than their side chats.
                // (While Orchestrators is off every chat is plain: a crew
                // chat asked for is made a plain one.)
                let role_of = |chat: &str| {
                    self.active_orchestration()
                        .map_or(crate::orchestration::ChatRole::Plain, |o| o.role_of(chat))
                };
                let parent_chat_id = parent_chat_id.filter(|parent| {
                    !zeron_proto::voice::is_orchestrator_chat(parent)
                        && !matches!(role_of(parent), crate::orchestration::ChatRole::BrainDump { .. })
                });
                // A crew thread's parent is its orchestrator.
                let child_kind = child_kind.filter(|kind| {
                    *kind != zeron_proto::ChildKind::Crew
                        || parent_chat_id.as_deref().is_some_and(|parent| {
                            matches!(role_of(parent), crate::orchestration::ChatRole::Orchestrator { .. })
                        })
                });
                let crew_of = parent_chat_id
                    .clone()
                    .filter(|_| child_kind == Some(zeron_proto::ChildKind::Crew));
                // Joining the crew is an `addToCrew`, held to its rules (an
                // agent: a new thread of its own, in its own crew), before
                // anything is written. An agent's create of a chat that
                // exists (idempotent for retries) is no way to add one.
                if let Some(orchestrator) = &crew_of {
                    let who = self.current_who()?;
                    if matches!(who, crate::orchestration::ops::Who::Agent { .. })
                        && self.workspace.chat(&chat_id).map_err(failed)?.is_some()
                    {
                        return Err(RpcError::Failed(
                            "That chat already exists: an orchestrator's crew is threads it starts".into(),
                        ));
                    }
                    crate::orchestration::ops::crew_join_permitted(&who, orchestrator, &chat_id, None, true, self)?;
                }
                self.workspace
                    .create_chat_titled(
                        &chat_id,
                        space_id.as_deref(),
                        device_id.as_deref(),
                        None,
                        config,
                        cwd,
                        parent_chat_id,
                        child_kind,
                        title.as_deref(),
                    )
                    .map_err(failed)?;
                if let Some(branch) = branch.as_deref().filter(|b| !b.is_empty()) {
                    self.workspace
                        .set_chat_branch(&chat_id, branch)
                        .map_err(failed)?;
                }
                if let Some(orchestrator) = crew_of {
                    self.add_to_crew(&orchestrator, &chat_id, "", None)?;
                    // Started by its orchestrator (besides being its child).
                    self.mark_started_by(&chat_id, &orchestrator, None, None);
                }
                Ok(())
            }
            MutateParams::CreateSpace {
                space_id,
                device_id,
                path,
                name,
                git_detected,
                github_repo,
            } => match github_repo {
                Some(repo) if device_id.starts_with(zeron_proto::CLOUD_DEVICE_PREFIX) => self
                    .workspace
                    .create_cloud_space(&space_id, &device_id, &path, name, &repo)
                    .map_err(failed),
                _ => self
                    .workspace
                    .create_space(&space_id, &device_id, &path, name, git_detected)
                    .map_err(failed),
            },
            MutateParams::RenameSpace { space_id, name } => self
                .workspace
                .rename_space(&space_id, name.as_deref())
                .map_err(failed)
                .map(drop),
            MutateParams::SetSpaceIcon { space_id, icon } => {
                let icon = match icon.map(zeron_proto::SpaceIcon::normalized).transpose() {
                    Ok(icon) => icon.flatten(),
                    Err(part) => return Err(RpcError::BadParams(format!("invalid icon: {part}"))),
                };
                match self.workspace.set_space_icon(&space_id, icon.as_ref()) {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(RpcError::Failed(format!("no such project: {space_id}"))),
                    Err(e) => Err(failed(e)),
                }
            }
            MutateParams::DeleteSpace { space_id } => {
                let chats = self.workspace.read_chats().unwrap_or_default();
                let mut cloud_chats: Vec<String> = chats
                    .iter()
                    .filter(|chat| {
                        chat.space_id.as_deref() == Some(space_id.as_str())
                            && zeron_proto::is_cloud_device(&chat.device_id, "")
                    })
                    .map(|chat| chat.id.clone())
                    .collect();
                // Their children on Cloud with no project of their own (side
                // chats on a deleted machine, delegates) go with them.
                let orphans: Vec<String> = chats
                    .iter()
                    .filter(|chat| {
                        chat.space_id.is_none()
                            && zeron_proto::is_cloud_device(&chat.device_id, "")
                            && chat
                                .parent_chat_id
                                .as_ref()
                                .is_some_and(|parent| cloud_chats.contains(parent))
                    })
                    .map(|chat| chat.id.clone())
                    .collect();
                let deleted = self.workspace.delete_space(&space_id).map_err(failed)?;
                for orphan in &orphans {
                    if let Err(err) = self.workspace.delete_chat(orphan) {
                        tracing::warn!(chat = %orphan, error = %err, "deleting a Cloud chat's child failed");
                    }
                    self.doc_host.purge_chat(orphan);
                }
                cloud_chats.extend(orphans);
                self.delete_cloud_machines(cloud_chats);
                // Best-effort teardown of live runs we host for the deleted chats
                // (the doc rows are already tombstoned; a straggler run would only
                // write into an orphaned session doc).
                let sessions = self.sessions.clone();
                let doc_host = self.doc_host.clone();
                let chat_ids = deleted.chat_ids;
                tokio::spawn(async move {
                    for chat_id in chat_ids {
                        if let Err(err) = sessions.terminate(&chat_id).await {
                            tracing::debug!(chat = %chat_id, error = %err, "deleteSpace teardown skipped");
                        }
                        doc_host.purge_chat(&chat_id);
                    }
                });
                Ok(())
            }
            MutateParams::RenameChat { chat_id, title } => self
                .workspace
                .rename_chat(&chat_id, &title)
                .map_err(failed)
                .map(drop),
            MutateParams::SetChatBranch { chat_id, branch } => self
                .workspace
                .set_chat_branch(&chat_id, &branch)
                .map_err(failed)
                .map(drop),
            MutateParams::SetChatCwd { chat_id, cwd } => {
                self.voice.retire_chat(&chat_id);
                self.workspace
                    .set_chat_cwd(&chat_id, &cwd)
                    .map_err(failed)
                    .map(drop)
            }
            MutateParams::SetChatActivity {
                chat_id,
                last_message_at,
                created_at,
            } => self
                .workspace
                .set_chat_activity(&chat_id, last_message_at, created_at)
                .map_err(failed)
                .map(drop),
            MutateParams::SetChatHost { chat_id, device_id } => {
                self.voice.retire_chat(&chat_id);
                self.workspace
                    .set_chat_host(&chat_id, &device_id)
                    .map_err(failed)
                    .map(drop)
            }
            MutateParams::SetChatArchived { chat_id, archived } => self
                .workspace
                .set_chat_archived(&chat_id, archived)
                .map_err(failed)
                .map(drop),
            MutateParams::ChangeSidebarPin { change } => {
                self.workspace.change_sidebar_pin(&change).map_err(failed)
            }
            MutateParams::SetChatConfig { chat_id, config } => {
                tracing::debug!(target: "first_word", chat = %chat_id, "set chat config");
                // A chat may change provider between turns, never during one:
                // the live run belongs to the old harness and would keep
                // writing into the transcript the new one is about to read.
                // (Only a hosting engine knows about the turn; on any other
                // device the row simply syncs to the host, which turns the
                // stale session away at dispatch.)
                let switching = self
                    .workspace
                    .chat(&chat_id)
                    .map_err(failed)?
                    .and_then(|chat| chat.config)
                    .is_some_and(|current| current.harness != config.harness);
                if switching && self.sessions.turn_in_flight(&chat_id) {
                    return Err(RpcError::Failed(
                        "Wait for the current turn to finish before switching provider".into(),
                    ));
                }
                if switching && !self.host_switches_providers(&chat_id) {
                    return Err(RpcError::Failed(
                        "This chat's computer needs a newer Zeron to switch provider".into(),
                    ));
                }
                self.voice.retire_chat(&chat_id);
                self.workspace
                    .set_chat_config(&chat_id, &config)
                    .map_err(failed)
                    .map(drop)
            }
            MutateParams::DeleteChat { chat_id } => {
                let on_cloud = self
                    .workspace
                    .chat(&chat_id)
                    .ok()
                    .flatten()
                    .is_some_and(|chat| zeron_proto::is_cloud_device(&chat.device_id, ""));
                // A Cloud chat's children on Cloud go with it: its delegates
                // (each on a machine of its own, which would otherwise outlive
                // the parent) and its side chats (on its machine, now gone).
                // Its children on computers go too, and theirs in turn: the
                // apps place a child under its parent, so one left behind
                // can't be reached, yet keeps its doc and maybe a live run.
                // (Their runs end with their rows: see
                // `SessionsEngine::follow_chat_deletions`.)
                let children = chat_descendants(
                    &self.workspace.read_chats().unwrap_or_default(),
                    &chat_id,
                    on_cloud,
                );
                let cloud_children: Vec<String> = children
                    .iter()
                    .filter(|(_, cloud)| *cloud)
                    .map(|(id, _)| id.clone())
                    .collect();
                let children: Vec<String> = children.into_iter().map(|(id, _)| id).collect();
                self.voice.retire_chat(&chat_id);
                self.workspace.delete_chat(&chat_id).map_err(failed)?;
                self.doc_host.purge_chat(&chat_id);
                for child in &children {
                    self.voice.retire_chat(child);
                    if let Err(err) = self.workspace.delete_chat(child) {
                        tracing::warn!(chat = %child, error = %err, "deleting a deleted chat's child failed");
                    }
                    self.doc_host.purge_chat(child);
                }
                if on_cloud {
                    self.delete_cloud_machines(std::iter::once(chat_id).chain(cloud_children).collect());
                }
                Ok(())
            }
            MutateParams::RenameDevice { device_id, name } => self
                .workspace
                .rename_device(&device_id, &name)
                .map_err(failed)
                .map(drop),
            MutateParams::RemoveDevice { device_id } => {
                if device_id == self.workspace.device_id() {
                    return Err(RpcError::BadParams("this_device".into()));
                }
                // (Cloud's machines are the edge's to retire, with their sessions.)
                let row = self
                    .workspace
                    .read_devices()
                    .unwrap_or_default()
                    .into_iter()
                    .find(|d| d.id == device_id);
                let cloud = zeron_proto::is_cloud_device(&device_id, "")
                    || row.as_ref().is_some_and(|d| {
                        zeron_proto::is_cloud_device(&d.id, &d.platform)
                            || d.capabilities.iter().any(|c| {
                                c == zeron_proto::CLOUD_SESSION_CAPABILITY || c == zeron_proto::CLOUD_ACCOUNT_CAPABILITY
                            })
                    });
                if cloud {
                    return Err(RpcError::BadParams("cloud_device".into()));
                }
                if self.workspace.peer_liveness(&device_id) == zeron_rpc::PeerLiveness::Live {
                    return Err(RpcError::Failed("device_online".into()));
                }
                self.workspace
                    .delete_device(&device_id)
                    .map_err(failed)
                    .map(drop)
            }
            MutateParams::SetChatSleep { chat_id, until } => {
                let until = match until {
                    Some(ms) => Some(
                        chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
                            .ok_or_else(|| RpcError::BadParams("until is no time".into()))?,
                    ),
                    None => None,
                };
                self.workspace
                    .set_chat_sleep(&chat_id, until)
                    .map_err(failed)
                    .map(drop)
            }
            MutateParams::MarkChatSeen { chat_id, at } => {
                let at = at
                    .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
                    .unwrap_or_else(chrono::Utc::now);
                self.workspace
                    .mark_chat_seen(&chat_id, at)
                    .map_err(failed)
                    .map(drop)
            }
        }
    }
}

/// The chats that go when `root` is deleted, each with whether it is on
/// Cloud: its children on computers (subagents, side chats) and theirs in
/// turn, plus — when the parent is itself on Cloud — its children on Cloud.
/// (A computer's chat keeps its Cloud delegates, as before.)
fn chat_descendants(
    chats: &[zeron_proto::Chat],
    root: &str,
    root_on_cloud: bool,
) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::from([root]);
    let mut frontier: Vec<(&str, bool)> = vec![(root, root_on_cloud)];
    while let Some((parent, parent_on_cloud)) = frontier.pop() {
        for chat in chats {
            if chat.parent_chat_id.as_deref() != Some(parent) {
                continue;
            }
            let on_cloud = zeron_proto::is_cloud_device(&chat.device_id, "");
            if (on_cloud && !parent_on_cloud) || !seen.insert(chat.id.as_str()) {
                continue;
            }
            out.push((chat.id.clone(), on_cloud));
            frontier.push((chat.id.as_str(), on_cloud));
        }
    }
    out
}

/// An RPC rejection is scoped to the requested capability. Only a broken
/// transport means the shared device link itself cannot carry other calls.
fn should_invalidate_link(error: &RpcError) -> bool {
    matches!(error, RpcError::Closed | RpcError::Transport(_))
}

fn change_request_rpc_error(error: ChangeRequestError) -> RpcError {
    let code = match error {
        ChangeRequestError::CliUnavailable => capability_errors::PULL_REQUESTS_CLI_UNAVAILABLE,
        ChangeRequestError::Authentication => capability_errors::PULL_REQUESTS_AUTHENTICATION,
        ChangeRequestError::RateLimited => capability_errors::PULL_REQUESTS_RATE_LIMITED,
        ChangeRequestError::Timeout => capability_errors::PULL_REQUESTS_TIMEOUT,
        ChangeRequestError::Decode => capability_errors::PULL_REQUESTS_DECODE,
        ChangeRequestError::RepositoryUnavailable
        | ChangeRequestError::UnsupportedRepository
        | ChangeRequestError::CommandFailed => capability_errors::PULL_REQUESTS_COMMAND_FAILED,
    };
    RpcError::Capability(code.into())
}

/// Reply deadline for a relay-forwarded unary call. The relay is WebSocket
/// frames through a DO: a dropped frame (host socket replaced mid-call, DO
/// restart) loses the reply SILENTLY — the DO's auto-pong keeps the client
/// socket looking healthy — and an unbounded await wedged callers forever
/// (the composer's permanent "Sending…", 2026-08-18). Network-bound git and
/// update methods get a long leash; worktree creation checks out a full tree;
/// everything else is interactive and must fail fast.
#[derive(Default)]
pub(crate) struct Installations(
    std::sync::Mutex<std::collections::HashMap<HarnessId, zeron_harness::CancellationToken>>,
);

struct Installing<'a> {
    installs: &'a Installations,
    harness: HarnessId,
    cancel: zeron_harness::CancellationToken,
}
impl Drop for Installing<'_> {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.installs
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.harness);
    }
}
impl Installations {
    fn begin(&self, harness: HarnessId) -> Result<Installing<'_>, RpcError> {
        let mut installs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if installs.contains_key(&harness) {
            return Err(RpcError::Failed("already installing".into()));
        }
        let cancel = zeron_harness::CancellationToken::new();
        installs.insert(harness, cancel.clone());
        Ok(Installing {
            installs: self,
            harness,
            cancel,
        })
    }
    fn cancel(&self, harness: HarnessId) {
        if let Some(cancel) = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&harness)
        {
            cancel.cancel();
        }
    }
}

async fn run_requested_install(
    harness: HarnessId,
    cancel: zeron_harness::CancellationToken,
) -> Result<(), zeron_harness::HarnessError> {
    #[cfg(test)]
    if let Ok(script) = std::env::var(format!("ZERON_INSTALLER_COMMAND_{harness:?}").to_uppercase())
    {
        return zeron_harness::install::install_with_command(harness, &script, cancel).await;
    }
    zeron_harness::install::install_harness(harness, cancel).await
}

async fn install_harness_with<F, Fut>(
    registry: &HarnessRegistry,
    harness: HarnessId,
    install: F,
) -> Result<Vec<crate::registry::HarnessDescriptor>, RpcError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(), zeron_harness::HarnessError>>,
{
    // A Cloud device registers only Codex + Claude Code; installing anything
    // else would put a CLI on it that nothing may run (or probe).
    if !registry.is_registered(harness) {
        return Err(RpcError::Failed(format!(
            "{harness:?} is not available on this device"
        )));
    }
    if !zeron_harness::install::can_install(harness) {
        return Err(RpcError::Failed(
            "No supported installer or required tools available on this device".into(),
        ));
    }
    install()
        .await
        .map_err(|error| RpcError::Failed(error.to_string()))?;
    Ok(registry.descriptors())
}

/// Whether a client asked for the agents added from the ACP registry in a
/// harness catalog (`includeRegistry`): older clients read harness ids
/// strictly and would refuse a whole list over one they don't know.
fn include_registry(params: &serde_json::Value) -> bool {
    params
        .get("includeRegistry")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

fn forward_deadline(method: &str) -> std::time::Duration {
    if method == methods::PREPARE_VOICE_V2 {
        return Duration::from_secs(65);
    }
    if method == methods::NEGOTIATE_VOICE_V2 {
        return Duration::from_secs(95);
    }
    use std::time::Duration;
    match method {
        methods::CLONE_REPO | methods::FETCH_ALL | methods::APPLY_UPDATE => {
            Duration::from_secs(15 * 60)
        }
        methods::INSTALL_HARNESS | methods::ADD_ACP_AGENT => Duration::from_secs(15 * 60),
        methods::LIST_ACP_REGISTRY => Duration::from_secs(60),
        // An agent started, then asked for a session (its own timeouts).
        methods::GET_ACP_AGENT_SIGN_IN | methods::SIGN_OUT_ACP_AGENT => Duration::from_secs(90),
        // A full fleet of enabled providers is checked two at a time; each
        // provider may need both a CLI probe and a network request.
        methods::CHECK_HARNESS_UPDATES => Duration::from_secs(4 * 60),
        // The updater's own limit, plus headroom for queueing behind another
        // update, verification, and the relayed response itself.
        methods::APPLY_HARNESS_UPDATE => crate::harness_updates::APPLY_REPLY_DEADLINE,
        methods::CREATE_WORKTREE => Duration::from_secs(120),
        // The longest a command may run there, and the reply's way back.
        methods::RUN_COMMAND => crate::commands::MAX_TIMEOUT + Duration::from_secs(30),
        // Allow the adapter discovery budget plus relay and shutdown overhead.
        methods::LIST_MODELS | methods::LIST_COMMANDS => Duration::from_secs(100),
        _ => Duration::from_secs(30),
    }
}

/// How long this device forwards a remote login's callback at most — the
/// running engine reaps an abandoned login after the same 15 minutes.
const LOGIN_TUNNEL_TTL: Duration = Duration::from_secs(15 * 60);

/// ControlRpc methods that honor `targetDeviceId` (feature-inventory §2.1). Extend this
/// list (plus [`is_stream_method`] for streams) to make more of the surface
/// device-addressable — the handlers themselves need no changes.
/// Whether `harness` is known to be signed out, so a new chat's agent isn't
/// started early (`WarmStart`): the agents' last listing (`snapshot`) has no
/// live login for it and the engine's environment (`set`) holds none of the
/// variables its CLI signs in with. Unknown (never listed, or an agent whose
/// logins aren't tracked) is not signed out.
fn warm_signed_out(
    snapshot: Option<&zeron_proto::AgentAccountsSnapshot>,
    harness: zeron_proto::HarnessId,
    set: impl Fn(&str) -> bool,
) -> bool {
    use zeron_proto::HarnessId;
    let env: &[&str] = match harness {
        HarnessId::ClaudeCode => &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
        ],
        HarnessId::Codex => &["OPENAI_API_KEY", "CODEX_API_KEY"],
        _ => return false,
    };
    let Some(snapshot) = snapshot else {
        return false;
    };
    !env.iter().any(|name| set(name))
        && !snapshot
            .accounts
            .iter()
            .any(|account| account.harness == harness && account.active)
}

fn forwardable(method: &str) -> bool {
    if voice_remote::handles(method) {
        return true;
    }
    matches!(
        method,
        methods::FORK_SIDE_CHAT
            | methods::LIST_HARNESSES
            | methods::LIST_ACP_REGISTRY
            | methods::ADD_ACP_AGENT
            | methods::REMOVE_ACP_AGENT
            | methods::GET_ACP_AGENT_ENV
            | methods::SET_ACP_AGENT_ENV
            | methods::GET_ACP_AGENT_SIGN_IN
            | methods::SIGN_OUT_ACP_AGENT
            | methods::SET_ACP_AGENT_KEY
            | methods::ADD_OWN_AGENT
            | methods::INSTALL_HARNESS
            | methods::CANCEL_INSTALL
            | methods::GET_TITLE_SETTINGS
            | methods::SET_TITLE_SETTINGS
            | methods::GET_COMMIT_CREDIT
            | methods::SET_COMMIT_CREDIT
            | methods::GET_ASYNC_DELEGATION
            | methods::SET_ASYNC_DELEGATION
            | methods::GET_NATIVE_SUBAGENTS
            | methods::SET_NATIVE_SUBAGENTS
            | methods::GET_CODE_MODE
            | methods::SET_CODE_MODE
            | methods::GET_ZERON_MCP_ONLY
            | methods::SET_ZERON_MCP_ONLY
            | methods::SET_HARNESS_ENABLED
            | methods::LIST_MODELS
            | methods::LIST_SKILLS
            | methods::LIST_COMMANDS
            | methods::QUEUE_COMMAND
            | methods::TAKE_PROJECT_ACTION_SETUP
            | methods::WATCH_DOC_MESSAGES
            // The queue lives on the chat doc, and only its host may send from
            // it — same addressing as the command ledger next door.
            | methods::WATCH_QUEUE
            | methods::QUEUE_MESSAGE
            | methods::UPDATE_QUEUED_MESSAGE
            | methods::BEGIN_QUEUED_MESSAGE_EDIT
            | methods::RENEW_QUEUED_MESSAGE_EDIT
            | methods::FINISH_QUEUED_MESSAGE_EDIT
            | methods::MOVE_QUEUED_MESSAGE
            | methods::REMOVE_QUEUED_MESSAGE
            | methods::SEND_QUEUED_MESSAGE_NOW
            | methods::STEER_QUEUED_MESSAGE_NOW
            // Repos/worktrees/folders are device-local filesystem state.
            | methods::LIST_REPOS
            | methods::ADD_REPO
            | methods::CLONE_REPO
            // Answered by the Cloud device, which holds the GitHub grant.
            | methods::LIST_GITHUB_REPOS
            | methods::CREATE_REPO
            | methods::LIST_BRANCHES
            | methods::LIST_REFS
            | methods::LIST_GIT_HISTORY
            | methods::SEARCH_GIT_HISTORY
            | methods::RESOLVE_GIT_AVATARS
            | methods::FETCH_ALL
            | methods::SWITCH_REF
            | methods::LIST_FOLDERS
            | methods::GET_WORKTREE_SETTINGS
            | methods::SET_WORKTREE_SETTINGS
            | methods::LIST_DRIVES
            | methods::SEARCH_HOME_FOLDERS
            | methods::RELEASE_HOME_FOLDER_SEARCH
            | methods::SEARCH_FILES
            | methods::LIST_WORKSPACE_DIRECTORY
            | methods::SEARCH_WORKSPACE_FILES
            | methods::WARM_WORKSPACE_SEARCH
            | methods::SEARCH_WORKSPACE_CONTENT
            | methods::READ_WORKSPACE_IMAGE
            | methods::READ_WORKSPACE_FILE
            | methods::DELETE_WORKSPACE_ENTRY
            | methods::MOVE_WORKSPACE_ENTRY
            | methods::CREATE_WORKSPACE_ENTRY
            | methods::WRITE_WORKSPACE_FILE
            | methods::WATCH_WORKSPACE_FILES
            | methods::CREATE_WORKTREE
            | methods::DELETE_WORKTREE
            // Project Actions live in the owning engine's private profile store.
            | methods::LIST_PROJECT_ACTIONS
            | methods::UPSERT_PROJECT_ACTION
            | methods::DELETE_PROJECT_ACTION
            | methods::RUN_PROJECT_ACTION
            // Background processes run in the chat host's runtime.
            | methods::STOP_BACKGROUND_TASK
            | methods::READ_BACKGROUND_TASK_OUTPUT
            | methods::STOP_WAITING
            | methods::LIST_DELEGATED_TASKS
            // Checkout diffs are produced on the device holding the checkout.
            | methods::WATCH_CHECKOUT_DIFFS
            | methods::WATCH_WORKSPACE_GIT_STATUS
            | methods::WATCH_CHECKOUT_CHANGE_REQUEST
            | methods::LIST_CHANGE_REQUEST_PAGE
            | methods::GET_CHANGE_REQUEST_REPOSITORY
            | methods::GET_CHANGE_REQUEST
            | methods::GET_CHANGE_REQUEST_DIFF
            | methods::POST_CHANGE_REQUEST_COMMENT
            | methods::POST_CHANGE_REQUEST_REVIEW_COMMENT
            | methods::REPLY_CHANGE_REQUEST_THREAD
            | methods::RESOLVE_CHANGE_REQUEST_THREAD
            | methods::GET_CHECKOUT_DIFF
            | methods::DISCARD_WORKING_TREE
            | methods::GET_CHECKOUT_FILE_DIFF_TEXT
            // Terminals live on the chat's host device.
            | methods::OPEN_TERMINAL
            | methods::SUBSCRIBE_TERMINAL
            | methods::WRITE_TERMINAL
            | methods::RESIZE_TERMINAL
            | methods::CLOSE_TERMINAL
            | methods::TERMINAL_STATUS
            // A command runs on the device it names.
            | methods::RUN_COMMAND
            | methods::READ_COMMAND_OUTPUT
            | methods::STOP_COMMAND
            | methods::LIST_BACKGROUND_COMMANDS
            | methods::WATCH_BACKGROUND_COMMANDS
            // Agent accounts are per-device CLI logins (the device switcher
            // retargets which device's logins are shown).
            | methods::LIST_AGENT_ACCOUNTS
            | methods::ACTIVATE_AGENT_ACCOUNT
            | methods::FORGET_AGENT_ACCOUNT
            | methods::RENAME_AGENT_ACCOUNT
            | methods::START_AGENT_LOGIN
            | methods::COMPLETE_AGENT_LOGIN
            | methods::POLL_AGENT_LOGIN
            | methods::CANCEL_AGENT_LOGIN
            | methods::RELAY_AGENT_LOGIN_CALLBACK
            | methods::CONSUME_CODEX_RESET_CREDIT
            // Uploads/attachments target the chat's host device (the agent reads
            // the committed file from that device's disk).
            | methods::UPLOAD_CHUNK
            | methods::UPLOAD_COMMIT
            | methods::READ_ATTACHMENT_CHUNK
            | methods::READ_CHAT_IMAGE_CHUNK
            // A command's whole output lives in its host's run journal.
            | methods::READ_TOOL_OUTPUT
            // Updates report/apply on the device whose binary they concern.
            | methods::UPDATE_STATUS
            | methods::APPLY_UPDATE
            | methods::WATCH_HARNESS_UPDATES
            | methods::CHECK_HARNESS_UPDATES
            | methods::APPLY_HARNESS_UPDATE
            | methods::CANCEL_HARNESS_UPDATE
            | methods::DISMISS_HARNESS_UPDATE
            | methods::SET_HARNESS_UPDATE_POLICY
            // Plugins are per device (what it runs, what it allowed): Settings
            // → Plugins' device switcher lists, reviews, allows, declines,
            // turns off, installs (from a link, or a file it sends there)
            // and removes them on another of your devices from this one.
            // What the consent window sends goes only for this device's app
            // (`zeron_rpc::app_forward_only`), and there it's held to a
            // review minted for this device (plugins/reviews.rs).
            | methods::LIST_PLUGINS
            | methods::WATCH_PLUGINS
            | methods::REVIEW_PLUGIN
            | methods::DECIDE_PLUGIN
            | methods::SET_PLUGIN_OFF
            | methods::REMOVE_PLUGIN
            | methods::INSTALL_PLUGIN
            | methods::STAGE_PLUGIN_PACKAGE
            | methods::CHECK_PLUGIN_UPDATES
            | methods::UPDATE_PLUGIN
            | methods::PLUGIN_STATUS
            // Managed MCP servers: read-only views/refresh are forwardable;
            // mutations and OAuth flows stay local-only (`zeron_rpc::local_only`).
            | methods::LIST_MCP_SERVERS
            | methods::WATCH_MCP_SERVERS
            | methods::REFRESH_MCP_SERVERS
    )
}

/// Forwardable methods whose reply is a stream (proxied item-by-item).
fn is_stream_method(method: &str) -> bool {
    if method == methods::OWN_VOICE_V2 {
        return true;
    }
    matches!(
        method,
        methods::WATCH_DOC_MESSAGES
            | methods::WATCH_QUEUE
            | methods::SUBSCRIBE_TERMINAL
            | methods::WATCH_BACKGROUND_COMMANDS
            | methods::WATCH_CHECKOUT_DIFFS
            | methods::WATCH_WORKSPACE_GIT_STATUS
            | methods::WATCH_CHECKOUT_CHANGE_REQUEST
            | methods::WATCH_WORKSPACE_FILES
            | methods::UPDATE_STATUS
            | methods::WATCH_HARNESS_UPDATES
            | methods::WATCH_PLUGINS
            | methods::WATCH_MCP_SERVERS
    )
}

/// A watch receiver as a stream: current value first, then every change.
fn watch_stream<T>(rx: watch::Receiver<T>) -> BoxStream<'static, serde_json::Value>
where
    T: serde::Serialize + Clone + Send + Sync + 'static,
{
    futures::stream::unfold((rx, false), |(mut rx, emitted)| async move {
        if emitted {
            rx.changed().await.ok()?;
        }
        let value = {
            let borrowed = rx.borrow_and_update();
            serde_json::to_value(&*borrowed).ok()?
        };
        Some((value, (rx, true)))
    })
    .boxed()
}

/// Whether a watch asked for changes only (`{"changes": true}`): opt-in,
/// so older viewports keep the whole list on every change.
fn wants_changes(params: &serde_json::Value) -> bool {
    params.get("changes").and_then(|v| v.as_bool()).unwrap_or(false)
}

/// What a keyed list stream last sent: its keys in order, and each row.
pub(crate) type SentRows = (Vec<String>, std::collections::HashMap<String, serde_json::Value>);

/// A list of rows keyed by `key` (`id`, or a session's `chatId`) as change
/// frames: the whole list first, as [`watch_stream`] sends it; then, per
/// change, only what moved: `{"changed": [row…], "removed": [key…]}`, plus
/// `"order": [key…]` when the keys' order isn't what it was. A change that
/// leaves every row as it was sends nothing. Applying a frame (replace or
/// add each changed row, drop the removed, then order by `order` if sent)
/// gives exactly the list the whole-list stream would have sent.
///
/// The whole chat list is ~0.4 MB with a few hundred chats, and one field
/// of one row (a seen mark, a heartbeat) changing sent and parsed it all,
/// in every window on every device.
///
/// Changes are coalesced as orchestration's are: each waits
/// `orchestration::COLLECT` for those right behind it (a turn starting
/// writes its status, activity and todo apart), and frames go at least
/// `orchestration::FRAME_SPACING` apart.
fn keyed_changes_stream<T>(rx: watch::Receiver<Vec<T>>, key: &'static str) -> BoxStream<'static, serde_json::Value>
where
    T: serde::Serialize + Send + Sync + 'static,
{
    keyed_changes_stream_paced(rx, key, crate::orchestration::COLLECT, crate::orchestration::FRAME_SPACING)
}

/// [`keyed_changes_stream`], each change waiting `collect` and frames at
/// least `spacing` apart.
fn keyed_changes_stream_paced<T>(
    rx: watch::Receiver<Vec<T>>,
    key: &'static str,
    collect: std::time::Duration,
    spacing: std::time::Duration,
) -> BoxStream<'static, serde_json::Value>
where
    T: serde::Serialize + Send + Sync + 'static,
{
    let start = (rx, None::<SentRows>, None::<tokio::time::Instant>);
    futures::stream::unfold(start, move |(mut rx, mut last, mut sent_at)| async move {
        loop {
            if last.is_some() {
                rx.changed().await.ok()?;
                tokio::time::sleep(collect).await;
                if let Some(at) = sent_at {
                    tokio::time::sleep_until(at + spacing).await;
                }
            }
            let rows: Vec<serde_json::Value> = {
                let borrowed = rx.borrow_and_update();
                borrowed.iter().filter_map(|row| serde_json::to_value(row).ok()).collect()
            };
            let perf_n = rows.len();
            let (frame, sent) = keyed_frame(rows, key, last.take());
            last = Some(sent);
            if let Some(frame) = frame {
                tracing::debug!(target: "perf", what = "keyed_push", key, rows = perf_n as u64, bytes = frame.to_string().len() as u64);
                sent_at = Some(tokio::time::Instant::now());
                return Some((frame, (rx, last, sent_at)));
            }
        }
    })
    .boxed()
}

/// `rows` as the frame that follows `last` (`None`: nothing changed), and
/// what's been sent once it is. No `last`: the whole list.
pub(crate) fn keyed_frame(rows: Vec<serde_json::Value>, key: &str, last: Option<SentRows>) -> (Option<serde_json::Value>, SentRows) {
    let keys: Vec<String> = rows
        .iter()
        .map(|row| row.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_owned())
        .collect();
    let Some((last_keys, mut last_rows)) = last else {
        let by_key = keys.iter().cloned().zip(rows.iter().cloned()).collect();
        return (Some(serde_json::Value::Array(rows)), (keys, by_key));
    };
    let mut changed = Vec::new();
    let mut now_rows = std::collections::HashMap::with_capacity(rows.len());
    for (k, row) in keys.iter().zip(rows) {
        if last_rows.remove(k).as_ref() != Some(&row) {
            changed.push(row.clone());
        }
        now_rows.insert(k.clone(), row);
    }
    let removed: Vec<&String> = last_keys.iter().filter(|k| !now_rows.contains_key(*k)).collect();
    // (The order applying the rest gives: the rows kept where they were,
    // new ones after. Sent only when the list's isn't that.)
    let kept = last_keys.iter().filter(|k| now_rows.contains_key(*k));
    let was: std::collections::HashSet<&String> = last_keys.iter().collect();
    let added = keys.iter().filter(|k| !was.contains(k));
    let reordered = !kept.chain(added).eq(keys.iter());
    if changed.is_empty() && removed.is_empty() && !reordered {
        return (None, (keys, now_rows));
    }
    let mut frame = serde_json::json!({ "changed": changed, "removed": removed });
    if reordered {
        frame["order"] = serde_json::json!(keys);
    }
    (Some(frame), (keys, now_rows))
}

/// The transcript watch as delta frames (`zeron_doc::transcript_delta`): a
/// full `reset` first, then only changed entries per commit — the whole-Vec
/// serialization here was the per-tick cost that scaled with transcript size.
/// (`options`: what the watcher asked for beyond the original frames: a long
/// reply's changed parts alone, `partPatches`.)
fn doc_messages_stream(
    rx: watch::Receiver<crate::doc_host::TranscriptSnapshot>,
    doc: std::sync::Arc<zeron_doc::SessionDoc>,
    options: zeron_doc::DiffOptions,
) -> BoxStream<'static, serde_json::Value> {
    doc_messages_stream_from(rx, doc, options, None)
}

/// [`doc_messages_stream`], from `start` (a transcript the reader already
/// has, and its opening cutoff) when given: deltas from it, no reset.
fn doc_messages_stream_from(
    rx: watch::Receiver<crate::doc_host::TranscriptSnapshot>,
    doc: std::sync::Arc<zeron_doc::SessionDoc>,
    options: zeron_doc::DiffOptions,
    start: Option<(crate::doc_host::TranscriptSnapshot, zeron_doc::TranscriptBaseline)>,
) -> BoxStream<'static, serde_json::Value> {
    use zeron_doc::transcript_delta::{TranscriptFrame, diff_transcript_with};
    let (prev, baseline) = match start {
        Some((snapshot, baseline)) => (Some(snapshot), baseline),
        None => (None, zeron_doc::TranscriptBaseline::default()),
    };
    let usage = prev.as_ref().map(|_| doc.context_usage());
    futures::stream::unfold(
        (rx, prev, doc, usage.flatten(), baseline),
        move |(mut rx, mut prev, doc, mut previous_usage, mut opening_baseline)| async move {
            loop {
                if prev.is_some() {
                    rx.changed().await.ok()?;
                }
                // Watchers retain the immutable published snapshot. Each
                // connection used to deep-copy the entire transcript here.
                let current = rx.borrow_and_update().clone();
                let frame = match prev.as_ref() {
                    None => TranscriptFrame::reset(&current.entries),
                    Some(prev) => diff_transcript_with(&prev.entries, &current.entries, options),
                };
                let replay_baseline = match prev.as_ref() {
                    None => {
                        opening_baseline = zeron_doc::TranscriptBaseline::capture(&current.entries);
                        Some(opening_baseline.clone())
                    }
                    Some(prev)
                        if !std::sync::Arc::ptr_eq(
                            &prev.replay_baseline,
                            &current.replay_baseline,
                        ) =>
                    {
                        // The tracker only observes changes after attach; its
                        // baseline omits unchanged cached parts. Preserve this
                        // subscription's opening cutoff without capturing live
                        // appends or sharing another viewer's later cutoff.
                        // Ordinary live updates never rebuild this metadata.
                        let mut baseline = (*current.replay_baseline).clone();
                        for (entry, parts) in &opening_baseline.entries {
                            let merged = baseline.entries.entry(entry.clone()).or_default();
                            for (part, &len) in parts {
                                let cutoff = merged.entry(part.clone()).or_default();
                                *cutoff = (*cutoff).max(len);
                            }
                        }
                        Some(baseline)
                    }
                    _ => None,
                };
                prev = Some(current);
                // No-op commits (a second watcher attaching, command-only
                // changes) produce empty deltas — skip the frame entirely.
                let usage = doc.context_usage();
                if frame.is_empty_delta() && usage == previous_usage && replay_baseline.is_none() {
                    continue;
                }
                previous_usage = usage;
                let value = serde_json::to_value(zeron_doc::TranscriptUpdate {
                    frame,
                    context_usage: usage,
                    replay_baseline,
                })
                .ok()?;
                return Some((value, (rx, prev, doc, previous_usage, opening_baseline)));
            }
        },
    )
    .boxed()
}

/// A slice of the transcript as frames, for a reader that isn't showing the
/// chat (an agent reading or waiting on it): a `reset` of the slice, then
/// deltas of the slice, each with its `window` facts.
async fn windowed_doc_messages_stream(
    host: crate::doc_host::DocHost,
    chat_id: String,
    window: zeron_doc::TranscriptWindow,
) -> Result<BoxStream<'static, serde_json::Value>, RpcError> {
    use zeron_doc::transcript_delta::{TranscriptFrame, diff_transcript};
    // Opening a whale and building its mirror mustn't stall the RPC task.
    let (rx, doc) = tokio::task::spawn_blocking(move || {
        let handle = host.open(&chat_id)?;
        Ok::<_, crate::EngineError>((handle.watch_messages(), handle.doc_arc()))
    })
    .await
    .map_err(|e| RpcError::Failed(e.to_string()))?
    .map_err(|e| RpcError::Failed(e.to_string()))?;
    Ok(futures::stream::unfold(
        (rx, doc, window, None, None, None),
        |(mut rx, doc, window, mut prev, mut prev_info, mut prev_usage)| async move {
            loop {
                let prev_slice: Option<&Vec<std::sync::Arc<zeron_doc::SessionMessageEntry>>> =
                    prev.as_ref();
                if prev_slice.is_some() {
                    rx.changed().await.ok()?;
                }
                let current = rx.borrow_and_update().clone();
                let (slice, info) = window.apply(&current.entries);
                let frame = match prev.as_ref() {
                    None => TranscriptFrame::reset(slice),
                    Some(prev) => diff_transcript(prev, slice),
                };
                let usage = doc.context_usage();
                let unchanged = frame.is_empty_delta()
                    && prev_info.as_ref() == Some(&info)
                    && prev_usage == Some(usage);
                prev = Some(slice.to_vec());
                if unchanged {
                    continue;
                }
                let mut value = serde_json::to_value(zeron_doc::TranscriptUpdate {
                    frame,
                    context_usage: usage,
                    replay_baseline: None,
                })
                .ok()?;
                value["window"] = serde_json::to_value(&info).ok()?;
                prev_info = Some(info);
                prev_usage = Some(usage);
                return Some((value, (rx, doc, window, prev, prev_info, prev_usage)));
            }
        },
    )
    .boxed())
}

/// Entries an opening for a reader holding rows reads before the whole
/// transcript (`since_doc_messages_stream`), and the parts they may hold.
const SINCE_TAIL_ENTRIES: usize = 48;
const SINCE_TAIL_PARTS: usize = 2_048;

/// For a reader that holds the transcript as `known`: one `since` frame of
/// what changed from it (a reset only when that's most of it), then deltas
/// as the doc changes. A long chat opened again costs what's new.
///
/// That frame costs the whole transcript: every entry summed, and on a cold
/// doc (just opened, or out of its read cache) every entry read from the doc
/// first, which in a long chat takes from tens of milliseconds to a second.
/// For a long chat, then, before it: what changed among its newest entries,
/// read alone, as an opening tail (`historyPending`, which a reader holding
/// rows takes into them in place, the new after them); none when nothing
/// there changed. The `since` frame then counts from the rows as the reader
/// holds them after that. Every app that sends `known` takes the two frames
/// so: it applied an opening tail to held rows before it sent `known`.
async fn since_doc_messages_stream(
    host: crate::doc_host::DocHost,
    chat_id: String,
    options: zeron_doc::DiffOptions,
    known: Vec<(String, u64)>,
) -> Result<BoxStream<'static, serde_json::Value>, RpcError> {
    let (preview, handle, known) = match tokio::task::spawn_blocking(move || {
        let handle = host.open(&chat_id)?;
        let tail = match handle.transcript_is_long() {
            true => handle.doc().read_newest_entries(SINCE_TAIL_ENTRIES, SINCE_TAIL_PARTS)?,
            false => Vec::new(),
        };
        let (changed, holds) = zeron_doc::tail_since_known(&known, &tail);
        // (A short chat, or nothing changed among its newest: the `since`
        // frame at once.)
        if changed.is_empty() {
            return since_stream(&handle, options, &known).map(Err);
        }
        let mut preview = serde_json::to_value(zeron_doc::TranscriptUpdate {
            frame: zeron_doc::TranscriptFrame::reset(&changed),
            context_usage: handle.doc().context_usage(),
            replay_baseline: Some(zeron_doc::TranscriptBaseline::capture(&changed)),
        })
        .map_err(|e| crate::EngineError::Other(e.to_string()))?;
        preview["historyPending"] = serde_json::Value::Bool(true);
        Ok::<_, crate::EngineError>(Ok((preview, handle, holds)))
    })
    .await
    .map_err(|e| RpcError::Failed(e.to_string()))?
    .map_err(|e| RpcError::Failed(e.to_string()))?
    {
        Ok(first) => first,
        Err(stream) => return Ok(stream),
    };
    // The whole read on the next poll, as the opening tail's is.
    let rest = futures::stream::once(async move {
        match tokio::task::spawn_blocking(move || since_stream(&handle, options, &known)).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => {
                tracing::warn!(%error, "transcript since failed");
                futures::stream::empty().boxed()
            }
            Err(error) => {
                tracing::warn!(%error, "transcript since failed");
                futures::stream::empty().boxed()
            }
        }
    })
    .flatten();
    Ok(futures::stream::once(async move { preview }).chain(rest).boxed())
}

/// [`since_doc_messages_stream`]'s `since` frame, from the whole transcript,
/// then its deltas.
fn since_stream(
    handle: &crate::doc_host::ChatDocHandle,
    options: zeron_doc::DiffOptions,
    known: &[(String, u64)],
) -> Result<BoxStream<'static, serde_json::Value>, crate::EngineError> {
    let (rx, doc, first, start) = {
        let rx = handle.watch_messages();
        // As the doc is now, not as last published (a commit's publish may
        // be on its way): what's changed is measured from this. Cheap: the
        // doc reads only the entries changed since its last read.
        handle.publish_messages();
        let current = rx.borrow().clone();
        let baseline = zeron_doc::TranscriptBaseline::capture(&current.entries);
        let frame = zeron_doc::delta_from_known(known, &current.entries);
        // What the frame carries is history, not a reply arriving: its
        // cutoff, only for what it carries (the reader's rows have theirs).
        let sent = match &frame {
            zeron_doc::TranscriptFrame::Delta { upsert, .. } => {
                let entries: Vec<_> = upsert.iter().map(|u| u.entry.clone()).collect();
                zeron_doc::TranscriptBaseline::capture(&entries)
            }
            _ => baseline.clone(),
        };
        let mut first = serde_json::to_value(zeron_doc::TranscriptUpdate {
            frame,
            context_usage: handle.doc().context_usage(),
            replay_baseline: Some(sent),
        })
        .map_err(|e| crate::EngineError::Other(e.to_string()))?;
        first["since"] = serde_json::Value::Bool(true);
        // The order the reader must now hold its rows in (it checks).
        first["orderSum"] = serde_json::json!(zeron_doc::order_sum(
            current.entries.iter().map(|e| e.id.as_str())
        ));
        (rx, handle.doc_arc(), first, (current, baseline))
    };
    Ok(futures::stream::once(async move { first })
        .chain(doc_messages_stream_from(rx, doc, options, Some(start)))
        .boxed())
}

/// First paint reads only the local tail; full history is deferred until the
/// next stream poll. No network dependency or persisted truncation.
async fn opening_doc_messages_stream(
    host: crate::doc_host::DocHost,
    chat_id: String,
    options: zeron_doc::DiffOptions,
) -> Result<BoxStream<'static, serde_json::Value>, RpcError> {
    let (handle, preview) = tokio::task::spawn_blocking(move || {
        let handle = host.open(&chat_id)?;
        let entries = handle.doc().read_opening_tail(128)?;
        let mut preview = serde_json::to_value(zeron_doc::TranscriptUpdate {
            frame: zeron_doc::TranscriptFrame::reset(&entries),
            context_usage: handle.doc().context_usage(),
            replay_baseline: Some(zeron_doc::TranscriptBaseline::capture(&entries)),
        })
        .map_err(|e| crate::EngineError::Other(e.to_string()))?;
        preview["historyPending"] = serde_json::Value::Bool(true);
        Ok::<_, crate::EngineError>((handle, preview))
    })
    .await
    .map_err(|e| RpcError::Failed(e.to_string()))?
    .map_err(|e| RpcError::Failed(e.to_string()))?;
    // Do not build the full mirror before yielding the preview.
    // The next poll attaches normally and begins with a complete
    // authoritative reset; subsequent frames use normal deltas.
    let full = futures::stream::once(async move {
        match tokio::task::spawn_blocking(move || (handle.watch_messages(), handle.doc_arc())).await
        {
            Ok((rx, doc)) => doc_messages_stream(rx, doc, options),
            Err(error) => {
                tracing::warn!(%error, "transcript opening failed");
                futures::stream::empty().boxed()
            }
        }
    })
    .flatten();
    Ok(futures::stream::once(async move { preview })
        .chain(full)
        .boxed())
}

/// Authentication-only RPC surface used while the headed app is waiting for a
/// production WorkOS session. Keeping this independent from [`EngineRpc`] lets
/// the UI show its sign-in and organization gates before identity-scoped Loro
/// stores are opened.
#[derive(Clone)]
pub struct AuthRpc {
    auth: Auth,
}

impl AuthRpc {
    pub fn new(auth: Auth) -> Self {
        Self { auth }
    }

    pub fn handles(method: &str) -> bool {
        matches!(
            method,
            methods::AUTH_STATUS
                | methods::SIGN_IN
                | methods::SIGN_IN_HEADLESS
                | methods::COMPLETE_SIGN_IN
                | methods::SIGN_OUT
                | methods::ACCESS_TOKEN
                | methods::STEP_UP
                | methods::DELETE_ACCOUNT
                | methods::LIST_ORGS
                | methods::CREATE_ORG
                | methods::SELECT_ORG
        )
    }
}

#[async_trait]
impl RpcService for AuthRpc {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        match method {
            methods::AUTH_STATUS => Ok(RpcReply::Stream(watch_stream(self.auth.watch_state()))),
            methods::SIGN_IN => {
                // `{screenHint?, fresh?}`; absent (the desktop app's `{}`),
                // the hosted page opens as it always has.
                let options: crate::auth::SignInOptions = if params.is_null() {
                    Default::default()
                } else {
                    parse_params(params)?
                };
                let url = self
                    .auth
                    .start_sign_in_with(options)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "url": url }))
            }
            methods::ACCESS_TOKEN => {
                // Local IPC only: the relay refuses it (`zeron_rpc::local_only`).
                let (token, expires_at) = self
                    .auth
                    .access_token_with_expiry()
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "token": token, "expiresAt": expires_at }))
            }
            // Local IPC, the app's token only (agents and the relay are
            // refused before here): a fresh interactive sign-in whose ticket
            // stays in the engine, then the deletion it allows (R16).
            methods::STEP_UP => {
                let url = self
                    .auth
                    .start_step_up()
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "url": url }))
            }
            methods::DELETE_ACCOUNT => {
                #[derive(Deserialize)]
                struct P {
                    confirm: String,
                }
                let p: P = parse_params(params)?;
                // Answered, not failed: `{ok: true}`, or `{ok: false, error:
                // <code>, message, organization?}` with a stable code
                // ([`crate::auth::DeleteAccountError::code`]).
                match self.auth.delete_account(&p.confirm).await {
                    Ok(()) => RpcReply::value(&serde_json::json!({ "ok": true })),
                    Err(error) => {
                        let mut reply = serde_json::json!({
                            "ok": false,
                            "error": error.code(),
                            "message": error.to_string(),
                        });
                        if let crate::auth::DeleteAccountError::Refused { organization: Some(org), .. } = &error {
                            reply["organization"] = serde_json::json!(org);
                        }
                        RpcReply::value(&reply)
                    }
                }
            }
            methods::SIGN_IN_HEADLESS => {
                let url = self.auth.start_headless_sign_in();
                RpcReply::value(&serde_json::json!({ "url": url }))
            }
            methods::COMPLETE_SIGN_IN => {
                #[derive(Deserialize)]
                struct P {
                    code: String,
                }
                let p: P = parse_params(params)?;
                self.auth
                    .complete_sign_in(&p.code)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::SIGN_OUT => {
                self.auth.sign_out();
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::LIST_ORGS => {
                let orgs = self
                    .auth
                    .list_orgs()
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "orgs": orgs }))
            }
            methods::CREATE_ORG => {
                #[derive(Deserialize)]
                struct P {
                    name: String,
                }
                let p: P = parse_params(params)?;
                self.auth
                    .create_org(&p.name)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::SELECT_ORG => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    organization_id: String,
                }
                let p: P = parse_params(params)?;
                self.auth
                    .select_org(&p.organization_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            _ => Err(RpcError::UnknownMethod(method.to_string())),
        }
    }
}

#[async_trait]
impl crate::remote_terminals::Relay for EngineRpc {
    async fn call(
        &self,
        target: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, RpcError> {
        match self.forward(target, method, params).await? {
            RpcReply::Value(value) => Ok(value),
            RpcReply::Stream(_) => Err(RpcError::Failed(format!("{method} replied with a stream"))),
        }
    }
    async fn subscribe(
        &self,
        target: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Result<BoxStream<'static, serde_json::Value>, RpcError> {
        match self.forward(target, method, params).await? {
            RpcReply::Stream(stream) => Ok(stream),
            RpcReply::Value(_) => Err(RpcError::Failed(format!("{method} replied with a value"))),
        }
    }
}

impl EngineRpc {
    /// Delegated work and whether it's on ([`crate::delegation`]). Not async,
    /// and out of `handle`'s match: every arm's locals are that future's, and
    /// a debug build's threads run near their end in it.
    fn delegation(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        match method {
            methods::REGISTER_DELEGATED_TASK => {
                let p: RegisterDelegatedParams = parse_params(params)?;
                let child = self
                    .workspace
                    .chat(&p.child_chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .filter(|child| child.parent_chat_id.as_deref() == Some(p.chat_id.as_str()))
                    .ok_or_else(|| RpcError::Failed("That chat isn't a child of this one".into()))?;
                let sessions = self.workspace.merged_sessions(&self.sessions.watch_sessions());
                let title = [p.title.as_deref(), child.title.as_deref()]
                    .into_iter()
                    .flatten()
                    .map(zeron_proto::view::single_line)
                    .find(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| "Subagent".into());
                let task = self
                    .sessions
                    .delegations()
                    .register(crate::delegation::NewTask {
                        parent_turn_id: crate::delegation::current_turn(&self.doc_host, &p.chat_id),
                        parent_chat_id: p.chat_id,
                        target_device_id: child.device_id.clone(),
                        message_id: p.message_id,
                        harness: child
                            .config
                            .as_ref()
                            .map_or_else(|| self.doc_host.harness_for(&child.id), |c| c.harness),
                        model: child.config.as_ref().and_then(|c| c.model.clone()),
                        title: title.chars().take(120).collect(),
                        mode: p.mode.unwrap_or_default(),
                        completion_wake: p.completion_wake.unwrap_or_default(),
                        baseline: crate::delegation::baseline_of(&sessions, &child),
                        child_chat_id: child.id,
                    })
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&task)
            }
            methods::UPDATE_DELEGATED_TASK => {
                let p: UpdateDelegatedParams = parse_params(params)?;
                let tasks = self.sessions.delegations();
                let ok = match p.action.as_str() {
                    "cancel" => match tasks.cancel(&p.chat_id, &p.task_id) {
                        Some(task) => {
                            if task.is_open() {
                                crate::delegation::interrupt(&self.doc_host, &task.child_chat_id);
                            }
                            true
                        }
                        None => false,
                    },
                    "acknowledge" => tasks.acknowledge(&p.chat_id, &p.task_id, p.status),
                    "async" => tasks.make_async(&p.chat_id, &p.task_id),
                    "discard" => tasks.discard(&p.chat_id, &p.task_id),
                    other => return Err(RpcError::BadParams(format!("unknown action {other:?}"))),
                };
                RpcReply::value(&serde_json::json!({ "ok": ok }))
            }
            methods::NOTE_HANDED => {
                let p: NoteHandedParams = parse_params(params)?;
                let ok = self.sessions.note_handed(
                    &p.chat_id,
                    zeron_proto::AgentEvent::Handed {
                        index: p.index,
                        chat_id: p.handed_chat_id,
                        title: p.title,
                        message: p.message,
                    },
                );
                RpcReply::value(&serde_json::json!({ "ok": ok }))
            }
            methods::LIST_DELEGATED_TASKS => {
                let p: StopWaitingParams = parse_params(params)?;
                let sessions = self.workspace.merged_sessions(&self.sessions.watch_sessions());
                RpcReply::value(&self.sessions.delegations().views(&p.chat_id, &sessions))
            }
            methods::GET_ASYNC_DELEGATION => RpcReply::value(&self.sessions.async_delegation().status()),
            methods::SET_ASYNC_DELEGATION => {
                let p: AsyncDelegationParams = parse_params(params)?;
                let setting = self.sessions.async_delegation();
                setting.set(p.enabled);
                RpcReply::value(&setting.status())
            }
            _ => Err(RpcError::UnknownMethod(method.to_owned())),
        }
    }
}

#[async_trait]
impl RpcService for EngineRpc {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        // An agent's chats: capped at its own access, runs as the chat is
        // set, attributed by Zeron (rpc/agent_gate.rs). Before forwarding.
        // A crew thread's message to its own orchestrator is a report
        // (rpc/crew_messages.rs), read before the gate attributes it.
        // All of that, and orchestration's own methods, only while
        // Orchestrators is on (orchestration/switch.rs).
        let orchestrating = self.orchestration_on();
        if !orchestrating && crate::orchestration::switch::METHODS.contains(&method) {
            return Err(crate::orchestration::switch::off_error());
        }
        if orchestrating && let Some(reply) = self.crew_message_as_report(method, &params).await? {
            return Ok(reply);
        }
        let mut params = params;
        if orchestrating {
            self.with_crew_rules(method, &mut params);
        }
        let params = self.agent_gate(method, params)?;
        if orchestrating {
            self.note_agent_message(method, &params);
            // An agent's send to a paused card's thread waits in its held queue.
            if let Some(reply) = self.held_for_paused_card(method, &params)? {
                return Ok(reply);
            }
        }
        // Machine stats: answered here, or asked of another of the
        // account's devices with its own deadline and error words.
        if method == methods::DEVICE_STATS {
            return self.device_stats(params).await;
        }
        // Device-addressed routing: forward calls that target another device over its
        // relay. The target compares the id to its own, so forwards cannot loop.
        if forwardable(method)
            && let Some(target) = params.get("targetDeviceId").and_then(|v| v.as_str())
            && target != self.doc_host.device_id()
        {
            let target = target.to_string();
            // A file on this device can't be read there: another device
            // installs from a link.
            if method == methods::INSTALL_PLUGIN && params.get("path").is_some_and(|p| !p.is_null()) {
                return Err(RpcError::BadParams(
                    "Another device installs a plugin from a link (url), not a file on this one".into(),
                ));
            }
            // What only that device may answer for itself (credentials,
            // signing, templates' consent), refused there too.
            if zeron_rpc::peer_refused(method, &params) {
                return Err(RpcError::Failed(format!(
                    "{method}: only that device's own window can do that. It's waiting for you there."
                )));
            }
            // A review, an allow and a file sent there are Zeron's consent
            // window's and Settings → Plugins': this device's app, never an
            // agent's token (which can't call them here either).
            if zeron_rpc::app_forward_only(method, &params) {
                if !zeron_rpc::caller().is_local() {
                    return Err(crate::plugins::reviews::needed("Allowing a plugin on another device"));
                }
                let reply = self.forward(&target, method, params).await;
                return reply.map_err(|error| remote_plugins::older_engine(&target, method, error));
            }
            // Settings → Providers' Cloud, and a Cloud chat's composer (its
            // session machine): Cloud's logins live in the vault, the same
            // for every machine, so they're read there — never by dialing a
            // machine, which may be asleep. (A Cloud machine itself has no
            // user bearer for the vault: it forwards as before.)
            if crate::cloud_accounts::handles(method)
                && (crate::cloud_accounts::is_cloud_accounts_target(&target)
                    || (target.starts_with(zeron_proto::CLOUD_DEVICE_PREFIX)
                        && !crate::runner::is_cloud_platform()))
            {
                return Box::pin(crate::cloud_accounts::dispatch(
                    self.cloud(),
                    self.agent_accounts.clone(),
                    method,
                    params,
                ))
                .await;
            }
            if (target.starts_with(zeron_proto::CLOUD_DEVICE_PREFIX)
                || crate::cloud_accounts::is_cloud_accounts_target(&target))
                && let Some(reply) = self.answer_for_cloud(&target, method, &params).await
            {
                return reply;
            }
            if matches!(
                method,
                methods::START_AGENT_LOGIN
                    | methods::POLL_AGENT_LOGIN
                    | methods::COMPLETE_AGENT_LOGIN
                    | methods::CANCEL_AGENT_LOGIN
            ) {
                return self.forward_agent_login(&target, method, params).await;
            }
            // Pair while the open crosses the relay, so the terminal's
            // stream usually starts on the direct link.
            if method == methods::OPEN_TERMINAL
                && let Some(previews) = &self.previews
            {
                previews.warm_peer(&target);
            }
            if matches!(
                method,
                methods::SUBSCRIBE_TERMINAL
                    | methods::WRITE_TERMINAL
                    | methods::RESIZE_TERMINAL
                    | methods::CLOSE_TERMINAL
            ) {
                return self.remote_terminal(&target, method, params).await;
            }
            if method == methods::UPDATE_STATUS {
                return self.follow_update_status(target, params).await;
            }
            if method == methods::APPLY_UPDATE {
                return self.forward_apply_update(&target, params).await;
            }
            if method == methods::RUN_COMMAND && params["background"] == true {
                let started = self.forward(&target, method, params).await?;
                if let RpcReply::Value(started) = &started {
                    self.show_command(Some(&target), started);
                }
                return Ok(started);
            }
            return self.forward(&target, method, params).await;
        }
        if matches!(
            method,
            methods::SIGN_OUT
                | methods::SELECT_ORG
                | methods::COMPLETE_AGENT_LOGIN
                | methods::ACTIVATE_AGENT_ACCOUNT
                | methods::FORGET_AGENT_ACCOUNT
        ) {
            self.voice.retire();
        }
        if voice_remote::handles(method) {
            return self.voice_remote(method, params).await;
        }
        // Signing out retires this device's plugin signing key first, while
        // the session can still revoke it on the edge.
        if method == methods::SIGN_OUT
            && self.auth().is_ok_and(|auth| !auth.is_runner())
            && let Some(plugins) = self.plugins.clone()
        {
            Box::pin(plugins.retire_signing_key()).await;
        }
        if AuthRpc::handles(method) {
            return AuthRpc::new(self.auth()?.clone())
                .handle(method, params)
                .await;
        }
        // Cloud device + credential vault: IPC-only (never in `forwardable`),
        // acting for this runtime's signed-in user against the edge. Boxed so
        // its state stays out of this dispatcher's already-large frame.
        if crate::plugins::handles(method) {
            let Some(plugins) = self.plugins.clone() else {
                return Err(RpcError::Failed("Plugins aren't available here".into()));
            };
            return Box::pin(async move { plugins.dispatch(method, params).await }).await;
        }
        if crate::mcp_servers::handles(method) {
            let Some(mcp_servers) = self.mcp_servers.clone() else {
                return Err(RpcError::Failed("MCP servers aren't available here".into()));
            };
            return Box::pin(async move { mcp_servers.handle_rpc(method, params).await }).await;
        }
        if crate::acp_registry::handles(method) {
            return Box::pin(crate::acp_registry::dispatch(
                &self.registry,
                self.harness_updates.as_ref(),
                method,
                params,
            ))
            .await;
        }
        if crate::cloud_client::handles(method) {
            // The person wakes a chat's machine (a size picked, a fresh one):
            // what waited for it goes with its clock started now, however
            // long it waited. First, so the machine finds it as it boots.
            if matches!(
                method,
                methods::CLOUD_SESSION_WAKE | methods::CLOUD_SESSION_RETRY
            ) && let Ok(p) = serde_json::from_value::<ChatParams>(params.clone())
                && let Err(err) = self.doc_host.restart_waiting_clocks(&p.chat_id)
            {
                tracing::warn!(chat = %p.chat_id, %err, "waiting messages not restarted for a wake");
            }
            return Box::pin(crate::cloud_client::dispatch(
                self.cloud(),
                &self.agent_accounts,
                method,
                params,
            ))
            .await;
        }
        match method {
            methods::ENGINE_INFO => {
                let mut info = self.engine_info.clone();
                info.capabilities = crate::orchestration::switch::capabilities(info.capabilities, self.orchestration_on());
                RpcReply::value(&info)
            }
            methods::LIST_CLOUD_BRANCHES => Box::pin(self.cloud_branches(params)).await,
            methods::ENGINE_READY => RpcReply::value(&serde_json::json!({ "ready": true })),
            methods::LIST_HARNESSES => {
                RpcReply::value(&self.registry.descriptors_for(include_registry(&params)))
            }
            methods::INSTALL_HARNESS => {
                let p: ListModelsParams = parse_params(params)?;
                let installing = self.registry.installs.begin(p.harness)?;
                let descriptors = install_harness_with(&self.registry, p.harness, || {
                    run_requested_install(p.harness, installing.cancel.clone())
                })
                .await?;
                RpcReply::value(&descriptors)
            }
            methods::CANCEL_INSTALL => {
                let p: ListModelsParams = parse_params(params)?;
                self.registry.installs.cancel(p.harness);
                RpcReply::value(&serde_json::json!({}))
            }
            methods::GET_TITLE_SETTINGS => RpcReply::value(&self.registry.title_settings()),
            methods::GET_COMMIT_CREDIT => match self.registry.commit_credit() {
                Some(credit) => RpcReply::value(&credit.status()),
                None => Err(RpcError::Failed(
                    "Commit credit isn't available on this engine.".into(),
                )),
            },
            methods::SET_COMMIT_CREDIT => {
                #[derive(serde::Deserialize)]
                struct Params {
                    enabled: bool,
                }
                let p: Params = parse_params(params)?;
                let credit = self.registry.commit_credit().ok_or_else(|| {
                    RpcError::Failed("Commit credit isn't available on this engine.".into())
                })?;
                let status = credit
                    .set(p.enabled)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&status)
            }
            methods::SET_TITLE_SETTINGS => {
                let p: crate::registry::TitleSettings = parse_params(params)?;
                self.registry
                    .set_title_settings(p)
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&self.registry.title_settings())
            }
            methods::GET_NATIVE_SUBAGENTS => {
                RpcReply::value(&self.registry.native_subagent_settings())
            }
            methods::SET_NATIVE_SUBAGENTS => {
                let p: SetHarnessEnabledParams = parse_params(params)?;
                self.registry
                    .set_native_subagents(p.harness, p.enabled)
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&self.registry.native_subagent_settings())
            }
            methods::GET_CODE_MODE => RpcReply::value(&self.registry.code_mode_settings()),
            methods::GET_ZERON_MCP_ONLY => RpcReply::value(&self.registry.zeron_mcp_only_settings()),
            methods::SET_ZERON_MCP_ONLY => {
                let p: SetHarnessEnabledParams = parse_params(params)?;
                self.registry
                    .set_zeron_mcp_only(p.harness, p.enabled)
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&self.registry.zeron_mcp_only_settings())
            }
            methods::SET_CODE_MODE => {
                let p: SetHarnessEnabledParams = parse_params(params)?;
                self.registry
                    .set_code_mode(p.harness, p.enabled)
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&self.registry.code_mode_settings())
            }
            methods::SET_HARNESS_ENABLED => {
                let include = include_registry(&params);
                let p: SetHarnessEnabledParams = parse_params(params)?;
                update_harness_enabled(&self.registry, p.harness, p.enabled).await?;
                if let Some(coordinator) = &self.harness_updates {
                    coordinator.refresh_enabled();
                }
                // Fresh catalog in the reply: the page repaints from it in one
                // round trip, and a refused/raced toggle self-corrects.
                RpcReply::value(&self.registry.descriptors_for(include))
            }
            methods::LIST_MODELS => {
                let p: ListModelsParams = parse_params(params)?;
                let lease = std::sync::Arc::new(self.registry.execution_lease(p.harness).await);
                let harness = self
                    .registry
                    .resolve(p.harness)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let models = crate::model_catalogs::list_with_lease(
                    self.repos.data_dir(),
                    harness,
                    p.force,
                    Some(lease),
                )
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                // A catalog that changed is told to plugins (models.updated).
                if let Some(plugins) = &self.plugins {
                    plugins.agents().observe_models(p.harness, &models);
                }
                RpcReply::value(&models)
            }
            methods::LIST_SKILLS => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    harness: HarnessId,
                    #[serde(default)]
                    chat_id: Option<String>,
                    #[serde(default)]
                    space_id: Option<String>,
                    #[serde(default)]
                    path: Option<String>,
                }
                let p: Params = parse_params(params)?;
                let root = self
                    .catalog_root(&FileSearchParams {
                        query: String::new(),
                        chat_id: p.chat_id,
                        space_id: p.space_id,
                        path: p.path,
                    })
                    .await?;
                let skills = self
                    .registry
                    .discover_skills(p.harness, &root)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&skills)
            }
            methods::LIST_COMMANDS => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    harness: HarnessId,
                    #[serde(default)]
                    chat_id: Option<String>,
                    #[serde(default)]
                    space_id: Option<String>,
                    #[serde(default)]
                    path: Option<String>,
                }
                let p: Params = parse_params(params)?;
                let root = self
                    .catalog_root(&FileSearchParams {
                        query: String::new(),
                        chat_id: p.chat_id,
                        space_id: p.space_id,
                        path: p.path,
                    })
                    .await?;
                let commands = self
                    .registry
                    .discover_commands(p.harness, &root)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&commands)
            }
            methods::QUEUE_COMMAND => {
                let p: QueueCommandParams = parse_params(params)?;
                // Reports are Zeron's to file (`report` op), never a caller's.
                if matches!(p.command, zeron_doc::SessionCommandPayload::CrewReport { .. })
                    && !zeron_rpc::caller().is_local()
                {
                    return Err(RpcError::BadParams("Only Zeron files crew reports".into()));
                }
                // What the engine's own deliveries say they are (`injected`)
                // is never a caller's to claim, the local UI's included.
                let command_id = self
                    .doc_host
                    .queue_command_with_transfers(&p.chat_id, p.command.without_injected(), p.transfers)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "commandId": command_id }))
            }
            methods::WARM_START => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct WarmStartParams {
                    chat_id: String,
                    request: zeron_proto::RunRequest,
                    #[serde(default)]
                    typed: bool,
                }
                let p: WarmStartParams = parse_params(params.clone())?;
                let Some(harness) = p.request.harness else {
                    return Err(RpcError::BadParams("a warm start names its harness".into()));
                };
                // An agent known to be signed out: its CLI would only wait for a
                // sign-in, so nothing starts early (its send says what's wrong).
                if warm_signed_out(
                    self.agent_accounts.watch_snapshots().borrow().as_ref(),
                    harness,
                    |name| std::env::var_os(name).is_some_and(|v| !v.is_empty()),
                ) {
                    self.sessions.warm_stop(&p.chat_id).await;
                    return RpcReply::value(
                        &serde_json::json!({ "outcome": crate::sessions::WarmOutcome::Unsupported }),
                    );
                }
                // Only for a chat on this device: one elsewhere would outlive
                // this app's quit (only this engine hears it), so nothing
                // starts early there.
                if params
                    .get("targetDeviceId")
                    .and_then(|v| v.as_str())
                    .is_some_and(|target| target != self.doc_host.device_id())
                {
                    return RpcReply::value(&serde_json::json!({ "outcome": crate::sessions::WarmOutcome::Unsupported }));
                }
                let outcome = self
                    .sessions
                    .warm_start(&p.chat_id, harness, p.request, p.typed)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "outcome": outcome }))
            }
            methods::WARM_STOP => {
                let p: ChatParams = parse_params(params)?;
                self.sessions.warm_stop(&p.chat_id).await;
                RpcReply::value(&serde_json::json!({}))
            }
            methods::TAKE_PROJECT_ACTION_SETUP => {
                let p: TakeProjectActionSetupParams = parse_params(params)?;
                let outcome = self
                    .project_actions
                    .take_setup_handoff(&p.command_id, &p.chat_id);
                match outcome {
                    Some(outcome) => RpcReply::value(&serde_json::json!({
                        "ready": true,
                        "setupAction": outcome.setup_action,
                        "setupError": outcome.setup_error,
                    })),
                    None => RpcReply::value(&serde_json::json!({ "ready": false })),
                }
            }
            methods::RETRY_DELIVERY => {
                let p: ChatParams = parse_params(params)?;
                self.doc_host
                    .retry_delivery(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({}))
            }
            methods::RELAY_COMMAND => {
                let p: RelayCommandParams = parse_params(params)?;
                let outcome = self
                    .doc_host
                    .ingest_relayed_command(&p.chat_id, {
                        // (A relayed entry's sender can't be checked here:
                        // it runs as its words, its doc row still trusted.)
                        let mut entry = p.entry;
                        entry.payload = entry.payload.without_injected();
                        entry
                    })
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "outcome": outcome }))
            }
            methods::FORK_SIDE_CHAT => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct ForkParams {
                    chat_id: String,
                    source_chat_id: String,
                    /// Where the fork hangs in the tree. Defaults to the
                    /// source; a side chat's own fork button passes the
                    /// side chat's parent so the copy lists as a sibling.
                    #[serde(default)]
                    parent_chat_id: Option<String>,
                }
                let p: ForkParams = parse_params(params)?;
                let parent_chat_id = p
                    .parent_chat_id
                    .clone()
                    .filter(|id| !id.trim().is_empty())
                    .unwrap_or_else(|| p.source_chat_id.clone());
                let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
                let source = self
                    .workspace
                    .chat(&p.source_chat_id)
                    .map_err(failed)?
                    .ok_or_else(|| RpcError::Failed("Source chat no longer exists".into()))?;
                if source.device_id != self.doc_host.device_id() {
                    return Err(RpcError::Failed(
                        "Fork must be created on the source device".into(),
                    ));
                }
                if let Some(existing) = self
                    .workspace
                    .chat(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                {
                    if existing.parent_chat_id.as_deref() == Some(parent_chat_id.as_str()) {
                        return RpcReply::value(&existing);
                    }
                    return Err(RpcError::Failed("Chat id already exists".into()));
                }
                let source_doc = self.doc_host.open(&p.source_chat_id).map_err(failed)?;
                let entries = source_doc
                    .doc()
                    .read_entries()
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let boundary = entries
                    .iter()
                    .rposition(|entry| {
                        entry.role == zeron_doc::MessageRole::Assistant
                            && entry.status == Some(zeron_doc::MessageStatus::Complete)
                    })
                    .ok_or_else(|| {
                        RpcError::Failed(
                            "Wait for a completed response before starting a side chat".into(),
                        )
                    })?;
                let mut chat = source.clone();
                chat.id = p.chat_id;
                chat.parent_chat_id = Some(parent_chat_id);
                chat.title = None; // First side-chat turn receives its own generated title.
                chat.archived = false;
                chat.created_at = chrono::Utc::now();
                chat.last_message_at = None;
                chat.last_message_preview = None;
                chat.last_seen_at = None;
                chat.harness_session_id = None;
                chat.harness_session_cwd = None;
                chat.room_gen = Some(2);
                // Missing rows open on chat2. Persist history before publishing
                // the registry row so a crash cannot leave a discoverable empty fork.
                let target = self.doc_host.open(&chat.id).map_err(failed)?;
                let existing = target
                    .doc()
                    .read_entries()
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                for entry in entries[..=boundary]
                    .iter()
                    .filter(|entry| !existing.iter().any(|e| e.id == entry.id))
                {
                    let mut entry = entry.clone();
                    // Historical approvals belong to the source runtime; they
                    // must never block or send answers from the new composer.
                    // So does a subagent still running there: nothing in the
                    // fork would ever settle its copied chip, so the copy
                    // settles the chip `failed`, like run end and the restart
                    // sweep; the subagent's doc stays the source's.
                    for part in &mut entry.parts {
                        match part {
                            zeron_doc::MessagePart::Input {
                                resolved, answers, ..
                            } => {
                                if !*resolved {
                                    // Never answered in the source; closed here.
                                    *answers = Some(Vec::new());
                                }
                                *resolved = true;
                            }
                            zeron_doc::MessagePart::Tool {
                                subagent_status, ..
                            } if *subagent_status == Some(zeron_doc::SubagentStatus::Running) => {
                                *subagent_status = Some(zeron_doc::SubagentStatus::Failed);
                            }
                            _ => {}
                        }
                    }
                    target
                        .doc()
                        .push_message(&entry)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                }
                // The seam: everything above came from the source. Its own
                // entry (system role, complete) so the copied history and the
                // fork's first turn never share a row.
                let marker_id = format!("fork:{}", chat.id);
                if !existing.iter().any(|e| e.id == marker_id) {
                    let source_title = source
                        .title
                        .clone()
                        .or_else(|| source.last_message_preview.clone())
                        .unwrap_or_else(|| "New session".into());
                    target
                        .doc()
                        .push_message(&zeron_doc::SessionMessageEntry {
                            duration_ms: None,
                            id: marker_id.clone(),
                            role: zeron_doc::MessageRole::System,
                            parts: vec![zeron_doc::MessagePart::Fork {
                                id: marker_id,
                                source_chat_id: source.id.clone(),
                                source_title,
                            }],
                            created_at: chrono::Utc::now().timestamp_millis(),
                            device_id: self.doc_host.device_id().to_owned(),
                            status: Some(zeron_doc::MessageStatus::Complete),
                            continuation_of: None,
                        })
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                }
                self.doc_host.persist_fork(&target).map_err(failed)?;
                self.workspace.import_chat_row(&chat).map_err(failed)?;
                RpcReply::value(&chat)
            }
            methods::POST_NOTIFICATION => {
                #[derive(serde::Deserialize)]
                struct Params {
                    source: String,
                    title: String,
                    #[serde(default)]
                    body: String,
                    #[serde(default)]
                    session: Option<String>,
                }
                let p: Params = parse_params(params)?;
                let title: String = p.title.lines().next().unwrap_or_default().trim().chars().take(120).collect();
                if title.is_empty() || p.source.is_empty() {
                    return Err(RpcError::BadParams("A notification needs a title and who asked".into()));
                }
                let outcome = crate::desktop_notify::post_for(
                    self.repos.data_dir(),
                    &self.viewport_focus,
                    &p.source,
                    &title,
                    &p.body,
                    p.session.as_deref(),
                );
                RpcReply::value(&serde_json::json!({ "outcome": outcome }))
            }
            methods::SET_VIEWPORT_FOCUS => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    viewport_id: String,
                    focused: bool,
                }
                let p: Params = parse_params(params)?;
                self.viewport_focus.set(&p.viewport_id, p.focused);
                RpcReply::value(&serde_json::json!({}))
            }
            methods::FOCUS_CHAT => {
                let p: ChatParams = parse_params(params)?;
                self.doc_host
                    .focus_chat(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({}))
            }
            methods::WATCH_DOC_MESSAGES => {
                // Opt-in: older viewports retain the full-reset contract.
                let opening_tail = params
                    .get("openingTail")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                // Opt-in too: a reply's changed parts alone (`parts` frames),
                // for a viewport that applies them.
                let options = zeron_doc::DiffOptions {
                    part_patches: params
                        .get("partPatches")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                };
                let window = params
                    .get("window")
                    .filter(|v| !v.is_null())
                    .map(|v| serde_json::from_value::<zeron_doc::TranscriptWindow>(v.clone()))
                    .transpose()
                    .map_err(|e| RpcError::BadParams(e.to_string()))?;
                // What the reader holds (each entry's id and `entry_sum`):
                // it's sent what changed since, not the transcript.
                let known = params
                    .get("known")
                    .filter(|v| !v.is_null())
                    .map(|v| serde_json::from_value::<Vec<(String, u64)>>(v.clone()))
                    .transpose()
                    .map_err(|e| RpcError::BadParams(e.to_string()))?;
                let p: ChatParams = parse_params(params)?;
                // Someone reading the chat (this device's app, or another
                // device) keeps its parked agent for the longer idle window:
                // its person is likely to write next. Not an agent reading
                // it through its tools.
                let viewer = (!matches!(zeron_rpc::caller(), zeron_rpc::Caller::Agent { .. }))
                    .then(|| self.sessions.retain_viewer(&p.chat_id));
                if let Some(window) = window {
                    return windowed_doc_messages_stream(self.doc_host.clone(), p.chat_id, window)
                        .await
                        .map(|stream| {
                            RpcReply::Stream(
                                stream
                                    .map(move |frame| {
                                        let _held = &viewer;
                                        frame
                                    })
                                    .boxed(),
                            )
                        });
                }
                // An open transcript keeps its chat's checkout diff live (and
                // discardable) even when the chat is archived; the guard lives
                // exactly as long as the stream.
                let interest = self.diff_sync.retain_chat(&p.chat_id);
                let stream = if let Some(known) = known {
                    since_doc_messages_stream(self.doc_host.clone(), p.chat_id, options, known).await?
                } else if opening_tail {
                    opening_doc_messages_stream(self.doc_host.clone(), p.chat_id, options).await?
                } else {
                    let handle = self
                        .doc_host
                        .open(&p.chat_id)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    doc_messages_stream(handle.watch_messages(), handle.doc_arc(), options)
                };
                Ok(RpcReply::Stream(
                    stream
                        .map(move |frame| {
                            let _held = (&interest, &viewer);
                            frame
                        })
                        .boxed(),
                ))
            }
            methods::WATCH_QUEUE => {
                let p: ChatParams = parse_params(params)?;
                let handle = self
                    .doc_host
                    .open(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let rx = handle.watch_queue();
                Ok(RpcReply::Stream(
                    futures::stream::unfold((rx, true), |(mut rx, first)| async move {
                        if !first {
                            rx.changed().await.ok()?;
                        }
                        let items = rx.borrow_and_update().clone();
                        let value = serde_json::json!({ "items": items });
                        Some((value, (rx, false)))
                    })
                    .boxed(),
                ))
            }
            methods::QUEUE_MESSAGE => {
                let p: QueueMessageParams = parse_params(params)?;
                if let Some(cfg) = &p.config {
                    let switching = self
                        .workspace
                        .chat(&p.chat_id)
                        .map_err(|e| RpcError::Failed(e.to_string()))?
                        .and_then(|chat| chat.config)
                        .is_some_and(|current| current.harness != cfg.harness);
                    if switching && !self.host_switches_providers(&p.chat_id) {
                        return Err(RpcError::Failed(
                            "This chat's computer needs a newer Zeron to switch provider".into(),
                        ));
                    }
                }
                let id = self
                    .doc_host
                    .queue_message_with_config(
                        &p.chat_id,
                        &p.text,
                        p.attachments,
                        p.hold_for_turn_end,
                        p.transfers,
                        p.config,
                    )
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "id": id }))
            }
            methods::UPDATE_QUEUED_MESSAGE => {
                let p: QueuedMessageParams = parse_params(params)?;
                let changed = self
                    .doc_host
                    .update_queued_message(&p.chat_id, &p.id, &p.text)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "changed": changed }))
            }
            methods::BEGIN_QUEUED_MESSAGE_EDIT => {
                let p: BeginQueuedMessageEditParams = parse_params(params)?;
                let outcome = self
                    .doc_host
                    .begin_queued_message_edit(
                        &p.chat_id,
                        &p.id,
                        &p.editor_device_id,
                        &p.editor_instance_id,
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(
                    &serde_json::to_value(outcome).map_err(|e| RpcError::Failed(e.to_string()))?,
                )
            }
            methods::RENEW_QUEUED_MESSAGE_EDIT => {
                let p: RenewQueuedMessageEditParams = parse_params(params)?;
                let outcome = self
                    .doc_host
                    .renew_queued_message_edit(&p.chat_id, &p.id, &p.lease_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(
                    &serde_json::to_value(outcome).map_err(|e| RpcError::Failed(e.to_string()))?,
                )
            }
            methods::FINISH_QUEUED_MESSAGE_EDIT => {
                let p: FinishQueuedMessageEditParams = parse_params(params)?;
                let action = match p.action {
                    FinishQueuedMessageEditAction::Commit => {
                        crate::doc_host::FinishQueueEditAction::Commit
                    }
                    FinishQueuedMessageEditAction::Cancel => {
                        crate::doc_host::FinishQueueEditAction::Cancel
                    }
                    FinishQueuedMessageEditAction::Discard => {
                        crate::doc_host::FinishQueueEditAction::Discard
                    }
                    FinishQueuedMessageEditAction::ReleaseUnchanged => {
                        crate::doc_host::FinishQueueEditAction::ReleaseUnchanged
                    }
                };
                let outcome = self
                    .doc_host
                    .finish_queued_message_edit_with_attachments(
                        &p.chat_id,
                        &p.id,
                        &p.lease_id,
                        action,
                        p.text.as_deref(),
                        p.expected_text_hash.as_deref(),
                        p.attachments.as_deref(),
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(
                    &serde_json::to_value(outcome).map_err(|e| RpcError::Failed(e.to_string()))?,
                )
            }
            methods::MOVE_QUEUED_MESSAGE => {
                let p: QueuedMessageParams = parse_params(params)?;
                let changed = self
                    .doc_host
                    .move_queued_message(&p.chat_id, &p.id, p.to_index)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "changed": changed }))
            }
            methods::REMOVE_QUEUED_MESSAGE => {
                let p: QueuedMessageParams = parse_params(params)?;
                let removed = self
                    .doc_host
                    .remove_queued_message(&p.chat_id, &p.id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "removed": removed }))
            }
            methods::STOP_BACKGROUND_TASK => {
                let p: BackgroundTaskParams = parse_params(params)?;
                // A command its agent left running with run_command, wherever.
                if let Some((id, device)) = crate::commands::CommandTask::parse(&p.task_id) {
                    match device.filter(|d| d != self.doc_host.device_id()) {
                        Some(device) => {
                            self.forward(
                                &device,
                                methods::STOP_COMMAND,
                                serde_json::json!({ "id": id }),
                            )
                            .await?;
                        }
                        None => {
                            self.commands.stop(&id).await.map_err(RpcError::Failed)?;
                        }
                    }
                    self.sessions.hide_command(&p.chat_id, &p.task_id);
                    return RpcReply::value(&serde_json::json!({ "stopping": true }));
                }
                let stopping = self.sessions.stop_background_task(&p.chat_id, &p.task_id);
                RpcReply::value(&serde_json::json!({ "stopping": stopping }))
            }
            methods::AWAIT_BACKGROUND => {
                let p: AwaitBackgroundParams = parse_params(params)?;
                if p.task_ids.is_empty() || p.task_ids.len() > 20 {
                    return Err(RpcError::BadParams("name 1 to 20 task ids".into()));
                }
                match self
                    .sessions
                    .await_background(&p.chat_id, &p.task_ids, p.waiting.unwrap_or(true))
                {
                    Ok(outcome) => RpcReply::value(&serde_json::json!({
                        "matched": outcome.matched,
                        "unmatched": outcome.unmatched,
                    })),
                    Err(crate::sessions::AwaitRefused::NoRun) => Err(RpcError::Failed(
                        "This chat has no running agent here".into(),
                    )),
                    Err(crate::sessions::AwaitRefused::NoWake) => Err(RpcError::Failed(
                        "This agent's runtime doesn't wake it when background work ends, so it \
                         can't wait on it after its turn. Wait for the work inside your turn \
                         (poll or read its output) before you finish."
                            .into(),
                    )),
                }
            }
            methods::REGISTER_DELEGATED_TASK
            | methods::UPDATE_DELEGATED_TASK
            | methods::NOTE_HANDED
            | methods::LIST_DELEGATED_TASKS
            | methods::GET_ASYNC_DELEGATION
            | methods::SET_ASYNC_DELEGATION => self.delegation(method, params),
            methods::STOP_WAITING => {
                let p: StopWaitingParams = parse_params(params)?;
                let stopped = self.sessions.stop_waiting(&p.chat_id);
                RpcReply::value(&serde_json::json!({ "stopped": stopped }))
            }
            methods::READ_BACKGROUND_TASK_OUTPUT => {
                let p: BackgroundTaskParams = parse_params(params)?;
                if let Some((id, device)) = crate::commands::CommandTask::parse(&p.task_id) {
                    let output = match device.filter(|d| d != self.doc_host.device_id()) {
                        Some(device) => match self
                            .forward(
                                &device,
                                methods::READ_COMMAND_OUTPUT,
                                serde_json::json!({ "id": id, "tail": true }),
                            )
                            .await
                        {
                            Ok(RpcReply::Value(value)) => serde_json::from_value(value).ok(),
                            _ => None,
                        },
                        None => self.commands.tail(&id).ok(),
                    };
                    let output: Option<zeron_proto::BackgroundTaskOutput> = output;
                    return RpcReply::value(&output);
                }
                let output = self
                    .sessions
                    .background_task_output(&p.chat_id, &p.task_id)
                    .await;
                RpcReply::value(&output)
            }
            methods::SEND_QUEUED_MESSAGE_NOW => {
                let p: QueuedMessageParams = parse_params(params)?;
                let sent = self
                    .doc_host
                    .send_queued_now(&p.chat_id, &p.id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "sent": sent }))
            }
            methods::STEER_QUEUED_MESSAGE_NOW => {
                let p: QueuedMessageParams = parse_params(params)?;
                let sent = self
                    .doc_host
                    .steer_queued_now(&p.chat_id, &p.id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "sent": sent }))
            }
            methods::PROBE_SYNC => {
                // Focus probes remain cheap. An explicit Retry may also allow
                // one fresh, shared auth attempt before its cooldown expires.
                if params.get("retry").and_then(serde_json::Value::as_bool) == Some(true)
                    && let Some(auth) = &self.auth
                {
                    auth.retry_refresh();
                }
                self.workspace.probe();
                self.doc_host.probe_open_chats();
                self.doc_host.probe_edge_reachability();
                RpcReply::value(&serde_json::json!({}))
            }
            methods::SYNC_STATUS => {
                fn room_json(s: &zeron_sync::RoomStatsSnapshot) -> serde_json::Value {
                    serde_json::json!({
                        "connected": s.connected,
                        "synced": s.synced,
                        "lastPushedMs": s.last_pushed_ms,
                        "lastAckMs": s.last_ack_ms,
                        "rejoins": s.rejoins,
                        "probes": s.probes,
                        "fullResyncs": s.full_resyncs,
                        "disconnects": s.disconnects,
                        "rejected": s.rejected,
                    })
                }
                fn chat2_json(s: &zeron_sync::ChatStatsSnapshot) -> serde_json::Value {
                    serde_json::json!({
                        "connected": s.connected,
                        "cursor": s.cursor,
                        "headSeq": s.head_seq,
                        "seqFloor": s.seq_floor,
                        "checkpointSeq": s.checkpoint_seq,
                        "checkpointSize": s.checkpoint_size,
                        "rowCount": s.row_count,
                        "rowBytes": s.row_bytes,
                        "pendingPushes": s.pending_pushes,
                        "rejoins": s.rejoins,
                        "disconnects": s.disconnects,
                        "rejected": s.rejected,
                        "serverResets": s.server_resets,
                    })
                }
                let workspace = self.workspace.sync_status();
                let chats: Vec<serde_json::Value> = self
                    .doc_host
                    .sync_statuses()
                    .iter()
                    .map(|(chat_id, room)| {
                        serde_json::json!({
                            "chatId": chat_id,
                            "room": room.as_ref().map(chat2_json),
                            "state": self.doc_host.chat_sync_state(chat_id),
                        })
                    })
                    .collect();
                RpcReply::value(&serde_json::json!({
                    "deviceId": self.doc_host.device_id(),
                    "nowMs": crate::now_ms(),
                    "workspace": workspace.as_ref().map(room_json),
                    "chats": chats,
                    "resources": self.doc_host.sync_resources(),
                }))
            }
            methods::WATCH_CONNECTIVITY => Ok(RpcReply::Stream(watch_stream(
                self.doc_host.watch_connectivity(),
            ))),
            methods::WATCH_TRANSFERS => Ok(RpcReply::Stream(watch_stream(
                self.doc_host.watch_transfers(),
            ))),
            methods::WATCH_HELD_SENDS => Ok(RpcReply::Stream(watch_stream(
                self.doc_host.watch_held_sends(),
            ))),
            methods::REMOVE_HELD_SEND => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct RemoveHeldSendParams {
                    chat_id: String,
                    id: String,
                }
                let p: RemoveHeldSendParams = parse_params(params)?;
                let removed = self
                    .doc_host
                    .remove_held_send(&p.chat_id, &p.id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "removed": removed }))
            }
            methods::WATCH_WAITING_MESSAGES => {
                let p: ChatParams = parse_params(params)?;
                let (changes, held) = self
                    .doc_host
                    .watch_waiting_messages(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let host = self.doc_host.clone();
                let chat = p.chat_id;
                Ok(RpcReply::Stream(
                    futures::stream::unfold(
                        (changes, held, true),
                        move |(mut changes, mut held, first)| {
                            let host = host.clone();
                            let chat = chat.clone();
                            async move {
                                if !first {
                                    tokio::select! {
                                        changed = changes.changed() => changed.ok()?,
                                        changed = held.changed() => changed.ok()?,
                                    }
                                }
                                changes.borrow_and_update();
                                held.borrow_and_update();
                                // (Off the runtime's workers: a chat opened
                                // cold reads its whole doc here.)
                                let items = tokio::task::spawn_blocking(move || {
                                    host.waiting_messages(&chat).unwrap_or_default()
                                })
                                .await
                                .unwrap_or_default();
                                let value = serde_json::json!({ "items": items });
                                Some((value, (changes, held, false)))
                            }
                        },
                    )
                    .boxed(),
                ))
            }
            methods::WATCH_PREVIEWS => {
                let p: zeron_proto::WatchPreviewsParams = parse_params(params)?;
                if self
                    .workspace
                    .chat(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .is_none()
                {
                    return Err(RpcError::Failed("Project session not found".into()));
                }
                let previews = self
                    .previews
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Preview discovery unavailable".into()))?;
                let catalog = previews.catalog().clone();
                let changes = catalog.subscribe();
                let chats = self.workspace.watch_chats();
                let workspace = self.workspace.clone();
                // This subscription stays on the viewing device. A remote chat
                // selects advertised services, but its URL uses our local proxy.
                let stream = futures::stream::unfold(
                    (changes, chats, true, workspace, catalog, p.chat_id),
                    |(mut changes, mut chats, first, workspace, catalog, chat_id)| async move {
                        if !first {
                            tokio::select! {
                                result = changes.changed() => { if result.is_err() { return None; } }
                                result = chats.changed() => { if result.is_err() { return None; } }
                            }
                        }
                        let mut snapshot = changes.borrow_and_update().clone();
                        chats.borrow_and_update();
                        let chat = workspace.chat(&chat_id).ok().flatten();
                        let device = chat
                            .as_ref()
                            .map(|c| c.device_id.clone())
                            .unwrap_or_default();
                        snapshot.remote = device != catalog.device_id();
                        let cwd = chat.and_then(|c| c.cwd);
                        let cwd = cwd.map(|cwd| {
                            if snapshot.remote {
                                std::path::PathBuf::from(cwd)
                            } else {
                                std::path::PathBuf::from(&cwd)
                                    .canonicalize()
                                    .unwrap_or_else(|_| cwd.into())
                            }
                        });
                        snapshot.project_name = cwd
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map(|s| s.to_string_lossy().into_owned());
                        // Servers in this checkout, and any this chat's agent
                        // or terminals started elsewhere. Only Zeron-started
                        // ones: an older peer advertises every listener.
                        snapshot.services.retain(|service| {
                            service.device_id == device
                                && service.zeron_owned
                                && (service.chat_id.as_deref() == Some(chat_id.as_str())
                                    || cwd.as_ref().is_some_and(|cwd| {
                                        cwd == std::path::Path::new(&service.project_cwd)
                                    }))
                        });
                        let value = serde_json::to_value(snapshot).ok()?;
                        Some((value, (changes, chats, false, workspace, catalog, chat_id)))
                    },
                );
                Ok(RpcReply::Stream(Box::pin(stream)))
            }
            methods::WATCH_CHATS if wants_changes(&params) => Ok(RpcReply::Stream(
                keyed_changes_stream(self.workspace.watch_chats(), "id"),
            )),
            methods::WATCH_CHATS => {
                Ok(RpcReply::Stream(watch_stream(self.workspace.watch_chats())))
            }
            methods::WATCH_SIDEBAR_PREFERENCES => Ok(RpcReply::Stream(watch_stream(
                self.workspace.watch_sidebar_preferences(),
            ))),
            methods::WATCH_DEVICES if wants_changes(&params) => Ok(RpcReply::Stream(
                keyed_changes_stream(self.workspace.watch_devices(), "id"),
            )),
            methods::WATCH_DEVICES => Ok(RpcReply::Stream(watch_stream(
                self.workspace.watch_devices(),
            ))),
            methods::WATCH_SPACES => Ok(RpcReply::Stream(watch_stream(
                self.workspace.watch_spaces(),
            ))),
            // An agent sees its own part (orchestration/scope.rs).
            // A window asks for changes (`{"changes": true}`): frames of
            // what moved, not the whole state each time.
            // (Orchestration's streams end when it goes off.)
            // This device's app watching: its Brain dump made first, so
            // the state it's sent has one (brain.rs).
            methods::WATCH_ORCHESTRATION => Ok(RpcReply::Stream(self.orchestration.until_off(match zeron_rpc::caller() {
                zeron_rpc::Caller::Agent { chat } => self.orchestration.scoped_stream(chat),
                caller => {
                    if caller.is_local() {
                        self.brain_dump_for_window();
                    }
                    if wants_changes(&params) { self.orchestration.changes_stream() } else { self.orchestration.stream() }
                }
            }))),
            methods::ORCHESTRATE => Box::pin(self.orchestrate(params)).await.map(RpcReply::Value),
            // The Scratchpad: never routes, never makes work
            // (orchestration/scratchpad.rs).
            methods::SCRATCHPAD => self.scratchpad(params).await.map(RpcReply::Value),
            methods::WATCH_SCRATCHPAD => match zeron_rpc::caller() {
                zeron_rpc::Caller::Agent { .. } => Err(RpcError::Failed(
                    "Agents read the Scratchpad with Scratchpad{op: read}".into(),
                )),
                _ => Ok(RpcReply::Stream(self.orchestration.until_off(watch_stream(self.workspace.watch_scratchpad())))),
            },
            methods::WATCH_DEVICE_LOADS => Ok(RpcReply::Stream(self.orchestration.until_off(
                crate::orchestration::loads::stream(std::sync::Arc::new(self.clone())),
            ))),
            // An agent sees the chats it may check (orchestration/progress.rs).
            methods::WATCH_PROGRESS => {
                let viewer = match zeron_rpc::caller() {
                    zeron_rpc::Caller::Agent { .. } => Some(self.current_who()?),
                    _ => None,
                };
                let changes = wants_changes(&params);
                Ok(RpcReply::Stream(
                    self.orchestration.until_off(crate::orchestration::progress::stream(self.clone(), viewer, changes)),
                ))
            }
            methods::WATCH_COMMS => Ok(RpcReply::Stream(self.orchestration.until_off(match zeron_rpc::caller() {
                zeron_rpc::Caller::Agent { chat } => self.orchestration.scoped_comms(chat),
                _ => crate::orchestration::comms::stream(self.orchestration.comms()),
            }))),
            methods::WATCH_SESSIONS => {
                // Local live statuses merged with remote devices' workspace rows.
                let merged = self
                    .workspace
                    .merged_sessions_watch(self.sessions.watch_sessions());
                if wants_changes(&params) {
                    return Ok(RpcReply::Stream(keyed_changes_stream(merged, "chatId")));
                }
                Ok(RpcReply::Stream(watch_stream(merged)))
            }
            methods::LOCAL_DEVICE => {
                RpcReply::value(&serde_json::json!({ "deviceId": self.doc_host.device_id() }))
            }
            methods::LOCAL_IMPORT_STATUS => {
                let importer = self.local_importer()?.clone();
                let status = tokio::task::spawn_blocking(move || importer.status())
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&status)
            }
            methods::IMPORT_LOCAL_WORKSPACE => {
                let importer = self.local_importer()?.clone();
                // Progress rides an unbounded channel: the importer is
                // blocking (sqlite + fs) and must never wedge on a slow
                // viewer; items are tiny and bounded by the chat count.
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();
                tokio::task::spawn_blocking(move || {
                    let emit = |event: crate::local_import::ImportEvent| {
                        if let Ok(item) = serde_json::to_value(&event) {
                            let _ = tx.send(item);
                        }
                    };
                    if let Err(err) = importer.run(emit) {
                        tracing::error!(error = %err, "local import failed");
                        let _ = tx.send(serde_json::json!({
                            "kind": "summary",
                            "importedChats": 0, "importedSpaces": 0,
                            "skippedChats": 0, "skippedSpaces": 0,
                            "journalsCopied": 0, "ledgerRowsMerged": 0,
                            "errors": [format!("{err}")],
                        }));
                    }
                    // tx drops here — the stream ends after the summary item.
                });
                Ok(RpcReply::Stream(Box::pin(futures::stream::poll_fn(
                    move |cx| rx.poll_recv(cx),
                ))))
            }
            methods::UPDATE_STATUS => Ok(RpcReply::Stream(watch_stream(self.updater()?.watch()))),
            methods::APPLY_UPDATE => {
                let applied = self
                    .updater()?
                    .apply()
                    .await
                    .map_err(|e| RpcError::Failed(format!("{e:#}")))?;
                RpcReply::value(&serde_json::json!({
                    "ok": true,
                    "version": applied.version,
                    "updateId": applied.update_id,
                }))
            }
            methods::WATCH_HARNESS_UPDATES => {
                let coordinator = self.harness_updates()?;
                // A view of the rows just opened: re-check any CLI that
                // changed on disk since its last check (stat-only otherwise).
                coordinator.recheck_changed_binaries_soon();
                Ok(RpcReply::Stream(watch_stream(coordinator.watch())))
            }
            methods::CHECK_HARNESS_UPDATES => {
                let p: HarnessUpdateParams = parse_params(params)?;
                let coordinator = self.harness_updates()?.clone();
                // Provider checks are engine-owned once accepted. If a
                // Settings view closes or a relay drops, the request future
                // may disappear; detaching the work prevents a permanent
                // `Checking` status and still publishes the result by watch.
                let statuses = tokio::spawn(async move {
                    if let Some(harness) = p.harness {
                        coordinator.check_one(harness).await?;
                    } else {
                        coordinator.check_all().await;
                    }
                    Ok::<_, String>(coordinator.snapshot())
                })
                .await
                .map_err(|error| {
                    RpcError::Failed(format!("agent update check task failed: {error}"))
                })?
                .map_err(RpcError::Failed)?;
                RpcReply::value(&statuses)
            }
            methods::APPLY_HARNESS_UPDATE => {
                let p: HarnessUpdateParams = parse_params(params)?;
                let harness = p
                    .harness
                    .ok_or_else(|| RpcError::BadParams("harness is required".into()))?;
                let version = self
                    .harness_updates()?
                    .apply(harness)
                    .await
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&serde_json::json!({ "ok": true, "version": version }))
            }
            methods::CANCEL_HARNESS_UPDATE => {
                let p: HarnessUpdateParams = parse_params(params)?;
                let harness = p
                    .harness
                    .ok_or_else(|| RpcError::BadParams("harness is required".into()))?;
                RpcReply::value(&serde_json::json!({
                    "cancelled": self.harness_updates()?.cancel(harness),
                }))
            }
            methods::DISMISS_HARNESS_UPDATE => {
                let p: DismissHarnessUpdateParams = parse_params(params)?;
                RpcReply::value(&self.harness_updates()?.dismiss(p.harness, p.version))
            }
            methods::SET_HARNESS_UPDATE_POLICY => {
                let p: SetHarnessUpdatePolicyParams = parse_params(params)?;
                RpcReply::value(&self.harness_updates()?.set_policy(p.harness, p.policy))
            }
            methods::MUTATE => {
                let p: MutateParams = parse_params(params)?;
                if let MutateParams::CreateChat {
                    chat_id,
                    space_id,
                    device_id,
                    config,
                    branch,
                    cwd,
                    parent_chat_id,
                    child_kind,
                    cloud,
                    title,
                    machine,
                    cloud_reach,
                } = &p
                    && let Some(host) = Box::pin(self.cloud_chat_host(
                        chat_id,
                        space_id.as_deref(),
                        device_id.as_deref(),
                        parent_chat_id.as_deref(),
                        *child_kind,
                        branch.as_deref().filter(|b| !b.is_empty()),
                        *cloud,
                        cloud_reach.filter(|_| zeron_rpc::caller().is_local()),
                        config.as_ref(),
                        machine.as_deref().map(str::trim).filter(|m| !m.is_empty()),
                    ))
                    .await?
                {
                    if host.row_written {
                        return RpcReply::value(&serde_json::json!({
                            "ok": true, "deviceId": host.device_id, "cwd": host.cwd,
                        }));
                    }
                    let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
                    // The machine's checkout, not the project's folder on the
                    // computer it lives on.
                    let cwd = host.cwd.clone().or_else(|| cwd.clone());
                    self.workspace
                        .create_chat_titled(
                            chat_id,
                            space_id.as_deref(),
                            device_id.as_deref(),
                            Some(&host.device_id),
                            config.clone(),
                            cwd.clone(),
                            parent_chat_id.clone(),
                            *child_kind,
                            title.as_deref(),
                        )
                        .map_err(failed)?;
                    if let Some(branch) = branch.as_deref().filter(|b| !b.is_empty()) {
                        self.workspace
                            .set_chat_branch(chat_id, branch)
                            .map_err(failed)?;
                    }
                    return RpcReply::value(&serde_json::json!({
                        "ok": true, "deviceId": host.device_id, "cwd": cwd,
                    }));
                }
                let sidebar_pins = matches!(&p, MutateParams::ChangeSidebarPin { .. });
                self.mutate(p)?;
                if sidebar_pins {
                    return RpcReply::value(&serde_json::json!({
                        "ok": true, "sidebarPreferences": self.workspace.sidebar_preferences_snapshot(),
                    }));
                }
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::WATCH_CHECKOUT_DIFFS => {
                // A chat seen from another device: its transcript stream runs on
                // the viewer's engine, so naming it here is what keeps its
                // checkout scanned on this host.
                let interest = params
                    .get("chatId")
                    .and_then(|chat_id| chat_id.as_str())
                    .map(|chat_id| self.diff_sync.retain_chat(chat_id));
                Ok(RpcReply::Stream(
                    watch_stream(self.diff_sync.watch_diffs())
                        .map(move |frame| {
                            let _held = &interest;
                            frame
                        })
                        .boxed(),
                ))
            }
            methods::WATCH_WORKSPACE_GIT_STATUS => {
                let request: zeron_proto::WatchWorkspaceFilesRequest = parse_params(params)?;
                let workspace = self.workspace_files.resolve_target(&request.target).await?;
                // A file browser can outlive its chat's transcript stream, or
                // have none (a project's).
                let interest = match request.target.chat_id.as_deref() {
                    Some(chat_id) => vec![self.diff_sync.retain_chat(chat_id)],
                    None => self.diff_sync.retain_checkout(&workspace.root),
                };
                let rx = self.diff_sync.watch_git_statuses();
                // Only this authorized checkout crosses the connection. None means
                // unavailable, including plain folders and initial/restarting engines.
                let stream = futures::stream::unfold(
                    (rx, workspace.checkout_id, None, false),
                    |(mut rx, checkout_id, mut previous, mut emitted)| async move {
                        loop {
                            if emitted {
                                rx.changed().await.ok()?;
                            }
                            let next = rx
                                .borrow_and_update()
                                .iter()
                                .find(|s| s.checkout_id == checkout_id)
                                .cloned();
                            if !emitted || previous != next {
                                emitted = true;
                                previous = next.clone();
                                let value =
                                    serde_json::to_value(zeron_proto::WorkspaceGitStatusFrame {
                                        status: next,
                                    })
                                    .ok()?;
                                return Some((value, (rx, checkout_id, previous, emitted)));
                            }
                        }
                    },
                );
                Ok(RpcReply::Stream(
                    stream
                        .map(move |frame| {
                            let _held = &interest;
                            frame
                        })
                        .boxed(),
                ))
            }
            methods::WATCH_CHECKOUT_CHANGE_REQUEST => {
                let p: CheckoutChangeRequestParams = parse_params(params)?;
                let cwd = self.change_request_root(&p.cwd).await?;
                let stream = self
                    .change_requests
                    .watch_for_branch(&cwd, p.branch.as_deref())
                    .await
                    .map_err(|error| RpcError::Failed(error.to_string()))?
                    .filter_map(|status| async move { serde_json::to_value(status).ok() });
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::GET_CHANGE_REQUEST_REPOSITORY => {
                #[derive(Deserialize)]
                struct P {
                    cwd: String,
                    #[serde(default)]
                    repository: Option<String>,
                }
                let p: P = parse_params(params)?;
                // Only a chat or project checkout on this device: a caller
                // never probes arbitrary directories for their remotes.
                let cwd = self.change_request_root(&p.cwd).await?;
                let cwd = cwd.as_path();
                let resolver = crate::source_control::ChangeRequestResolver::new();
                let repository = match p.repository {
                    Some(repository) => {
                        resolver
                            .matching_repository_for_checkout(cwd, &repository, &self.github)
                            .await
                    }
                    None => resolver.repository_for_checkout(cwd).await,
                };
                RpcReply::value(&repository)
            }
            methods::LIST_CHANGE_REQUEST_PAGE => {
                #[derive(Deserialize)]
                struct P {
                    repository: String,
                    #[serde(default)]
                    filter: zeron_proto::ChangeRequestFilter,
                    #[serde(default)]
                    after: Option<String>,
                    #[serde(default)]
                    refresh: bool,
                    /// Serve the first page's on-disk copy when there is one.
                    #[serde(default)]
                    cached: bool,
                }
                let p: P = parse_params(params)?;
                if !crate::source_control::valid_pr_repository(&p.repository) {
                    return Err(RpcError::BadParams("repository must be owner/repo".into()));
                }
                if p.after
                    .as_deref()
                    .is_some_and(|cursor| !crate::source_control::valid_page_cursor(cursor))
                {
                    return Err(RpcError::BadParams("invalid page cursor".into()));
                }
                let page = self
                    .github
                    .list_page(
                        &p.repository,
                        p.filter,
                        p.after.as_deref(),
                        p.refresh,
                        p.cached,
                    )
                    .await
                    .map_err(change_request_rpc_error)?;
                RpcReply::value(&page)
            }
            methods::POST_CHANGE_REQUEST_REVIEW_COMMENT => {
                #[derive(Deserialize)]
                struct P {
                    url: String,
                    #[serde(flatten)]
                    line: crate::source_control::ReviewLine,
                    body: String,
                }
                let p: P = parse_params(params)?;
                if !p.line.valid() {
                    return Err(RpcError::BadParams(
                        "A line comment needs a file, a line from 1, LEFT or RIGHT, and a 40-character commit".into(),
                    ));
                }
                if !crate::source_control::valid_comment_body(&p.body) {
                    return Err(RpcError::BadParams("Comment must contain 1–60000 bytes".into()));
                }
                let comment = self
                    .github
                    .post_review_comment(&p.url, &p.line, &p.body)
                    .await
                    .map_err(change_request_rpc_error)?;
                RpcReply::value(&comment)
            }
            methods::REPLY_CHANGE_REQUEST_THREAD | methods::RESOLVE_CHANGE_REQUEST_THREAD => {
                #[derive(Deserialize)]
                struct P {
                    url: String,
                    thread: String,
                    #[serde(default)]
                    body: String,
                    #[serde(default)]
                    resolved: Option<bool>,
                }
                let p: P = parse_params(params)?;
                if !crate::source_control::valid_node_id(&p.thread) {
                    return Err(RpcError::BadParams("Which review thread: its id".into()));
                }
                if method == methods::REPLY_CHANGE_REQUEST_THREAD {
                    if !crate::source_control::valid_comment_body(&p.body) {
                        return Err(RpcError::BadParams("Comment must contain 1–60000 bytes".into()));
                    }
                    let comment = self
                        .github
                        .reply_to_thread(&p.url, &p.thread, &p.body)
                        .await
                        .map_err(change_request_rpc_error)?;
                    return RpcReply::value(&comment);
                }
                let resolved = p.resolved.ok_or_else(|| RpcError::BadParams("resolved: true or false".into()))?;
                let now = self
                    .github
                    .set_thread_resolved(&p.url, &p.thread, resolved)
                    .await
                    .map_err(change_request_rpc_error)?;
                RpcReply::value(&serde_json::json!({ "resolved": now }))
            }
            methods::POST_CHANGE_REQUEST_COMMENT => {
                #[derive(Deserialize)]
                struct P {
                    url: String,
                    body: String,
                }
                let p: P = parse_params(params)?;
                if p.body.trim().is_empty() || p.body.len() > 60_000 {
                    return Err(RpcError::BadParams(
                        "Comment must contain 1–60000 bytes".into(),
                    ));
                }
                let comment = self
                    .github
                    .post_comment(&p.url, &p.body)
                    .await
                    .map_err(change_request_rpc_error)?;
                RpcReply::value(&comment)
            }
            methods::GET_CHANGE_REQUEST | methods::GET_CHANGE_REQUEST_DIFF => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    url: String,
                    #[serde(default)]
                    refresh: bool,
                    #[serde(default)]
                    head_ref_oid: Option<String>,
                    #[serde(default)]
                    base_ref_oid: Option<String>,
                }
                let p: P = parse_params(params)?;
                let value = self
                    .github
                    .detail_request(
                        &p.url,
                        method == methods::GET_CHANGE_REQUEST_DIFF,
                        p.refresh,
                        p.head_ref_oid.as_deref(),
                        p.base_ref_oid.as_deref(),
                    )
                    .await
                    .map_err(change_request_rpc_error)?;
                RpcReply::value(&value)
            }
            // One-shot scoped capture for the Changes pane: `branch` diffs the
            // working tree against merge-base(baseRef, HEAD); `turn` diffs the
            // turn-start tree snapshot against the current tree; anything else
            // is the plain working-tree capture.
            methods::GET_CHECKOUT_DIFF => {
                // Keep the scoped-diff future off the dispatcher's stack. The
                // per-commit path adds another nested git-capture future.
                Box::pin(async move {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct P {
                        cwd: String,
                        #[serde(default)]
                        mode: String,
                        base_ref: Option<String>,
                        chat_id: Option<String>,
                        commit_sha: Option<String>,
                    }
                    let p: P = parse_params(params)?;
                    let identity = self
                        .repos
                        .checkout_identity(std::path::Path::new(&p.cwd))
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    let root = identity.root.as_path();
                    let snapshot = match p.mode.as_str() {
                        "branch" => {
                            let base_ref = p
                                .base_ref
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("baseRef required".into()))?;
                            let base = crate::diff_sync::merge_base(root, base_ref)
                                .await
                                .map_err(|e| RpcError::Failed(e.to_string()))?;
                            crate::diff_sync::capture_diff_against(&self.repos, root, Some(&base))
                                .await
                        }
                        // One commit's own changes (History → per-commit tab):
                        // parent (or the empty tree) vs the commit itself.
                        "commit" => {
                            let sha = p
                                .commit_sha
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("commitSha required".into()))?;
                            crate::diff_sync::capture_commit_diff(&self.repos, root, sha).await
                        }
                        "turn" => {
                            let chat_id = p
                                .chat_id
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("chatId required".into()))?;
                            let snapshot = self
                                .diff_sync
                                .turn_snapshot(chat_id)
                                .filter(|s| s.root == identity.root)
                                .ok_or_else(|| RpcError::Failed("no turn recorded".into()))?;
                            crate::diff_sync::capture_turn_diff(&self.repos, root, &snapshot.tree)
                                .await
                        }
                        _ => crate::diff_sync::capture_diff(&self.repos, root).await,
                    }
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                    RpcReply::value(&zeron_proto::CheckoutDiff {
                        checkout_id: identity.id,
                        device_id: self.doc_host.device_id().to_string(),
                        cwd: identity.root.to_string_lossy().to_string(),
                        patch: snapshot.patch,
                        files: snapshot.files,
                        additions: snapshot.additions,
                        deletions: snapshot.deletions,
                        truncated: snapshot.truncated,
                        checksum: snapshot.checksum,
                        updated_at: chrono::Utc::now(),
                    })
                })
                .await
            }
            methods::DISCARD_WORKING_TREE => {
                // This destructive branch performs several nested filesystem
                // futures. Box it so unrelated RPC calls do not inherit that
                // state in the already-large dispatcher stack frame.
                Box::pin(async move {
                    let p: DiscardWorkingTreeParams = parse_params(params)?;
                    let chat = self
                        .workspace
                        .chat(&p.chat_id)
                        .map_err(|e| RpcError::Failed(e.to_string()))?
                        .ok_or_else(|| RpcError::Failed("chat not found".into()))?;
                    if chat.device_id != self.doc_host.device_id() {
                        return Err(RpcError::Failed("chat is not hosted by this device".into()));
                    }
                    let cwd = chat
                        .cwd
                        .as_deref()
                        .ok_or_else(|| RpcError::Failed("chat has no checkout".into()))?;
                    let identity = self
                        .repos
                        .checkout_identity(std::path::Path::new(cwd))
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    if identity.id != p.checkout_id {
                        return Err(RpcError::Failed(
                            "chat checkout changed since the confirmation was opened".into(),
                        ));
                    }

                    // Refuse the mutation when any local chat on this exact
                    // checkout has a live run. We never interrupt an agent as a
                    // side effect of discarding files.
                    let chats = self.workspace.watch_chats().borrow().clone();
                    for candidate in chats {
                        if candidate.device_id != self.doc_host.device_id() {
                            continue;
                        }
                        let same_checkout =
                            if candidate.checkout_id.as_deref() == Some(identity.id.as_str()) {
                                true
                            } else if let Some(candidate_cwd) = candidate.cwd.as_deref() {
                                self.repos
                                    .checkout_identity(std::path::Path::new(candidate_cwd))
                                    .await
                                    .is_ok_and(|candidate_identity| {
                                        candidate_identity.id == identity.id
                                    })
                            } else {
                                false
                            };
                        if same_checkout
                            && self
                                .sessions
                                .session_status(&candidate.id)
                                .is_some_and(|session| {
                                    matches!(
                                        session.status,
                                        zeron_proto::SessionStatus::Working
                                            | zeron_proto::SessionStatus::AwaitingInput
                                    )
                                })
                        {
                            return Err(RpcError::Failed(
                                "an agent is active in this working tree".into(),
                            ));
                        }
                    }

                    let snapshot = self
                        .diff_sync
                        .discard_working_tree(&identity, &p.expected_checksum)
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    RpcReply::value(&serde_json::json!({
                        "ok": true,
                        "checksum": snapshot.checksum,
                    }))
                })
                .await
            }
            methods::GET_CHECKOUT_FILE_DIFF_TEXT => {
                // This branch contains several large nested async futures. Keep it
                // behind an allocation so every unrelated RPC does not carry that
                // state in `EngineRpc::handle`'s stack frame.
                Box::pin(async move {
                    let p: zeron_proto::GetCheckoutFileDiffTextRequest = parse_params(params)?;
                    let identity =
                        Box::pin(self.repos.checkout_identity(std::path::Path::new(&p.cwd)))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?;
                    if identity.id != p.checkout_id {
                        return Err(RpcError::Failed("checkoutId does not match cwd".into()));
                    }
                    let root = identity.root.as_path();
                    // A turn's base tree lives in the snapshot's own object
                    // store, so the snapshot rides along with its sha.
                    let mut turn_snapshot = None;
                    let (snapshot, base, target) = match p.mode.as_str() {
                        "branch" => {
                            let base_ref = p
                                .base_ref
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("baseRef required".into()))?;
                            let base = Box::pin(crate::diff_sync::merge_base(root, base_ref))
                                .await
                                .map_err(|error| RpcError::Failed(error.to_string()))?;
                            let snapshot = Box::pin(crate::diff_sync::capture_diff_against(
                                &self.repos,
                                root,
                                Some(&base),
                            ))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?;
                            (snapshot, base, None)
                        }
                        "commit" => {
                            let sha = p
                                .commit_sha
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("commitSha required".into()))?;
                            let base =
                                Box::pin(crate::diff_sync::commit_diff_base(root, sha)).await;
                            let snapshot = Box::pin(crate::diff_sync::capture_commit_diff(
                                &self.repos,
                                root,
                                sha,
                            ))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?;
                            (snapshot, base, Some(sha.to_string()))
                        }
                        "turn" => {
                            let chat_id = p
                                .chat_id
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("chatId required".into()))?;
                            let turn = self
                                .diff_sync
                                .turn_snapshot(chat_id)
                                .filter(|snapshot| snapshot.root == identity.root)
                                .ok_or_else(|| RpcError::Failed("no turn recorded".into()))?;
                            let snapshot = Box::pin(crate::diff_sync::capture_turn_diff(
                                &self.repos,
                                root,
                                &turn.tree,
                            ))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?;
                            let base = turn.tree.tree().to_string();
                            turn_snapshot = Some(turn.tree);
                            (snapshot, base, None)
                        }
                        _ => {
                            let base = Box::pin(crate::diff_sync::working_diff_base(root))
                                .await
                                .map_err(|error| RpcError::Failed(error.to_string()))?;
                            let snapshot =
                                Box::pin(crate::diff_sync::capture_diff(&self.repos, root))
                                    .await
                                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                            (snapshot, base, None)
                        }
                    };
                    let stale = || zeron_proto::CheckoutFileDiffText {
                        diff_checksum: p.diff_checksum.clone(),
                        old_text: None,
                        new_text: None,
                        old_content_hash: None,
                        new_content_hash: None,
                        binary: false,
                        truncated: false,
                        stale: true,
                    };
                    if snapshot.checksum != p.diff_checksum {
                        return RpcReply::value(&stale());
                    }
                    let file = snapshot
                        .files
                        .iter()
                        .find(|file| file.path == p.path)
                        .ok_or_else(|| {
                            RpcError::Failed("path is not part of diff snapshot".into())
                        })?;
                    let pair = Box::pin(crate::diff_sync::read_diff_file_text_at(
                        root,
                        &base,
                        turn_snapshot.as_ref(),
                        target.as_deref(),
                        file,
                    ))
                    .await
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                    let current = match p.mode.as_str() {
                        "branch" => {
                            Box::pin(crate::diff_sync::capture_diff_against(
                                &self.repos,
                                root,
                                Some(&base),
                            ))
                            .await
                        }
                        "turn" => match turn_snapshot.as_ref() {
                            Some(turn) => {
                                Box::pin(crate::diff_sync::capture_turn_diff(
                                    &self.repos,
                                    root,
                                    turn,
                                ))
                                .await
                            }
                            None => Err(crate::EngineError::Other("no turn recorded".into())),
                        },
                        "commit" => {
                            let sha = p
                                .commit_sha
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("commitSha required".into()))?;
                            Box::pin(crate::diff_sync::capture_commit_diff(
                                &self.repos,
                                root,
                                sha,
                            ))
                            .await
                        }
                        _ => Box::pin(crate::diff_sync::capture_diff(&self.repos, root)).await,
                    }
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                    if current.checksum != p.diff_checksum {
                        return RpcReply::value(&stale());
                    }
                    RpcReply::value(&zeron_proto::CheckoutFileDiffText {
                        diff_checksum: p.diff_checksum,
                        old_text: pair.old_text,
                        new_text: pair.new_text,
                        old_content_hash: pair.old_content_hash,
                        new_content_hash: pair.new_content_hash,
                        binary: pair.binary,
                        truncated: pair.truncated,
                        stale: false,
                    })
                })
                .await
            }
            methods::LIST_REPOS => RpcReply::value(&self.repos.list().await),
            methods::ADD_REPO => {
                #[derive(Deserialize)]
                struct P {
                    path: String,
                }
                let p: P = parse_params(params)?;
                let repo = self
                    .repos
                    .add(&p.path)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&repo)
            }
            methods::LIST_GITHUB_REPOS => {
                #[derive(Deserialize, Default)]
                #[serde(default)]
                struct P {
                    query: Option<String>,
                }
                let p: P = if params.is_null() {
                    P::default()
                } else {
                    parse_params(params)?
                };
                // A session machine lists with its own grant; any other device
                // asks the edge, whose vault calls GitHub without the token
                // ever leaving it.
                let repos = match &self.credentials {
                    Some(broker) => broker
                        .list_github_repos(p.query.as_deref())
                        .await
                        .map_err(RpcError::Failed)?,
                    None => Box::pin(self.cloud().github_repos(p.query.as_deref()))
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?,
                };
                RpcReply::value(&serde_json::json!({ "repos": repos }))
            }
            methods::CLONE_REPO => {
                #[derive(Deserialize)]
                struct P {
                    url: String,
                    /// Clone into `<parent>/<name>`; default `{data_dir}/repos`.
                    #[serde(default)]
                    parent: Option<String>,
                }
                let p: P = parse_params(params)?;
                // Cloud: wire the GitHub grant into git's credential helper
                // first, so private repositories clone.
                let no_credentials = match &self.credentials {
                    Some(broker) => broker.ensure_git_credentials().await.err(),
                    None => None,
                };
                let cloned = match p
                    .parent
                    .as_deref()
                    .filter(|parent| !parent.trim().is_empty())
                {
                    Some(parent) => self.repos.clone_repo_in(&p.url, parent).await,
                    None => self.repos.clone_repo(&p.url).await,
                };
                let repo = cloned.map_err(|e| {
                    let github = no_credentials
                        .map(|reason| format!(" (no GitHub access: {reason})"))
                        .unwrap_or_default();
                    RpcError::Failed(format!("{e}{github}"))
                })?;
                RpcReply::value(&repo)
            }
            methods::CREATE_REPO => {
                #[derive(Deserialize)]
                struct P {
                    name: String,
                }
                let p: P = parse_params(params)?;
                let repo = self
                    .repos
                    .create(&p.name)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&repo)
            }
            methods::LIST_BRANCHES => {
                let p: RepoPathParams = parse_params(params)?;
                let branches = self
                    .repos
                    .branches(std::path::Path::new(&p.repo_path))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&branches)
            }
            methods::LIST_REFS => {
                let p: RepoPathParams = parse_params(params)?;
                let refs = self
                    .repos
                    .refs(std::path::Path::new(&p.repo_path))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&refs)
            }
            methods::LIST_GIT_HISTORY => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    cwd: String,
                    #[serde(default)]
                    cursor: usize,
                    #[serde(default = "default_git_history_limit")]
                    limit: usize,
                }
                fn default_git_history_limit() -> usize {
                    crate::repos::GIT_HISTORY_DEFAULT_LIMIT
                }
                let p: P = parse_params(params)?;
                let history = self
                    .repos
                    .history(std::path::Path::new(&p.cwd), p.cursor, p.limit)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&history)
            }
            methods::SEARCH_GIT_HISTORY => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    cwd: String,
                    query: String,
                    #[serde(default)]
                    cursor: usize,
                    #[serde(default = "default_git_history_search_limit")]
                    limit: usize,
                }
                fn default_git_history_search_limit() -> usize {
                    crate::repos::GIT_HISTORY_DEFAULT_LIMIT
                }
                let p: P = parse_params(params)?;
                let history = self
                    .repos
                    .search_history(std::path::Path::new(&p.cwd), &p.query, p.cursor, p.limit)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&history)
            }
            methods::RESOLVE_GIT_AVATARS => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    cwd: String,
                    authors: Vec<GitAvatarAuthor>,
                    #[serde(default)]
                    cursor: usize,
                    #[serde(default = "default_git_avatar_limit")]
                    limit: usize,
                }
                #[derive(Deserialize)]
                struct GitAvatarAuthor {
                    sha: String,
                    email: String,
                }
                fn default_git_avatar_limit() -> usize {
                    crate::repos::GIT_HISTORY_DEFAULT_LIMIT
                }
                let p: P = parse_params(params)?;
                let authors: Vec<_> = p
                    .authors
                    .into_iter()
                    .take(crate::repos::GIT_HISTORY_MAX_LIMIT)
                    .filter(|author| author.sha.len() <= 64 && author.email.len() <= 512)
                    .map(|author| (author.sha, author.email))
                    .collect();
                let avatar_paths = self
                    .repos
                    .history_avatar_urls(std::path::Path::new(&p.cwd), &authors, p.cursor, p.limit)
                    .await;
                let mut avatars = std::collections::HashMap::new();
                for (email, path) in avatar_paths {
                    if let Ok(bytes) = tokio::fs::read(path).await {
                        avatars.insert(
                            email,
                            base64::engine::general_purpose::STANDARD.encode(bytes),
                        );
                    }
                }
                RpcReply::value(&avatars)
            }
            methods::FETCH_ALL => {
                let p: RepoPathParams = parse_params(params)?;
                self.repos
                    .fetch_all(std::path::Path::new(&p.repo_path))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                // Remote refs are repository state too. Force the checkout
                // watchers to publish a fresh snapshot instead of waiting for
                // the repair tick (some platforms do not report packed-refs).
                self.diff_sync.sync_all();
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::SWITCH_REF => {
                let p: SwitchRefParams = parse_params(params)?;
                let branch = self
                    .repos
                    .switch_ref(std::path::Path::new(&p.repo_path), &p.ref_name)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "branch": branch }))
            }
            methods::GET_WORKTREE_SETTINGS => RpcReply::value(&self.repos.worktree_settings()),
            methods::SET_WORKTREE_SETTINGS => {
                let settings: zeron_proto::WorktreeSettings = parse_params(params)?;
                let status = self
                    .repos
                    .set_worktree_settings(settings)
                    .await
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                RpcReply::value(&status)
            }
            methods::LIST_FOLDERS => {
                let p: ListFoldersParams = parse_params(params)?;
                let listing = self
                    .repos
                    .list_folders(p.path)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&listing)
            }
            methods::SEARCH_HOME_FOLDERS => {
                let request: zeron_proto::SearchHomeFoldersRequest = parse_params(params)?;
                if request.query.chars().count() > 256 {
                    return Err(RpcError::BadParams(
                        "SearchHomeFolders query must not exceed 256 characters".into(),
                    ));
                }
                let limit = request
                    .limit
                    .map_or(crate::repos::HOME_FOLDER_RESULTS, usize::from)
                    .min(crate::repos::HOME_FOLDER_MAX_RESULTS);
                let result = self
                    .repos
                    .search_home_folders(request.query, limit)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&result)
            }
            methods::RELEASE_HOME_FOLDER_SEARCH => {
                self.repos.release_home_folder_search();
                RpcReply::value(&serde_json::json!({}))
            }
            methods::LIST_DRIVES => {
                let drives = self
                    .repos
                    .list_drives()
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&zeron_proto::DriveListing { drives })
            }
            methods::SEARCH_FILES => {
                let p: FileSearchParams = parse_params(params)?;
                if p.query.chars().count() > 256 {
                    return Err(RpcError::BadParams(
                        "SearchFiles query must not exceed 256 characters".into(),
                    ));
                }
                let matches = tokio::time::timeout(FILE_SEARCH_RPC_TIMEOUT, async {
                    let root = self.file_search_root(&p).await?;
                    let featured_paths = p
                        .chat_id
                        .as_deref()
                        .filter(|_| p.query.is_empty())
                        .map(|chat_id| self.featured_file_paths(chat_id))
                        .unwrap_or_default();
                    self.repos
                        .search_files(root, p.query, featured_paths)
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))
                })
                .await
                .map_err(|_| RpcError::Failed("file search timed out".into()))??;
                RpcReply::value(&matches)
            }
            methods::LIST_WORKSPACE_DIRECTORY => {
                let request: zeron_proto::ListWorkspaceDirectoryRequest = parse_params(params)?;
                let page = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.list_directory(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace directory listing timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&page)
            }
            methods::SEARCH_WORKSPACE_FILES => {
                let request: zeron_proto::SearchWorkspaceFilesRequest = parse_params(params)?;
                let matches = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.search(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace file search timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&matches)
            }
            methods::SEARCH_WORKSPACE_CONTENT => {
                let request: zeron_proto::SearchWorkspaceContentRequest = parse_params(params)?;
                let result = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.search_content(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace content search timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&result)
            }
            methods::WARM_WORKSPACE_SEARCH => {
                let request: zeron_proto::WarmWorkspaceSearchRequest = parse_params(params)?;
                let result = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.warm_search(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace search warm-up timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&result)
            }
            methods::READ_WORKSPACE_IMAGE => {
                let request: zeron_proto::ReadWorkspaceImageRequest = parse_params(params)?;
                let chunk = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.read_image(request),
                )
                .await
                .map_err(|_| RpcError::Failed("Workspace image read timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&chunk)
            }
            methods::READ_WORKSPACE_FILE => {
                let request: zeron_proto::ReadWorkspaceFileRequest = parse_params(params)?;
                let file = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.read_file(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace file read timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&file)
            }
            methods::DELETE_WORKSPACE_ENTRY => {
                let request: zeron_proto::DeleteWorkspaceEntryRequest = parse_params(params)?;
                let outcome = self
                    .workspace_files
                    .delete_entry(request)
                    .await
                    .map_err(RpcError::from)?;
                RpcReply::value(&outcome)
            }
            methods::MOVE_WORKSPACE_ENTRY => {
                let request: zeron_proto::MoveWorkspaceEntryRequest = parse_params(params)?;
                let outcome = self
                    .workspace_files
                    .move_entry(request)
                    .await
                    .map_err(RpcError::from)?;
                RpcReply::value(&outcome)
            }
            methods::CREATE_WORKSPACE_ENTRY => {
                let request: zeron_proto::CreateWorkspaceEntryRequest = parse_params(params)?;
                let outcome = self
                    .workspace_files
                    .create_entry(request)
                    .await
                    .map_err(RpcError::from)?;
                RpcReply::value(&outcome)
            }
            methods::WRITE_WORKSPACE_FILE => {
                let request: zeron_proto::WriteWorkspaceFileRequest = parse_params(params)?;
                let outcome = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.write_file(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace file write timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&outcome)
            }
            methods::WATCH_WORKSPACE_FILES => {
                let request: zeron_proto::WatchWorkspaceFilesRequest = parse_params(params)?;
                let subscription = self
                    .workspace_files
                    .watch_files(request)
                    .await
                    .map_err(RpcError::from)?;
                let stream = futures::stream::unfold(subscription, |mut subscription| async move {
                    let changes = subscription.recv().await?;
                    let value = serde_json::to_value(changes).ok()?;
                    Some((value, subscription))
                });
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::CREATE_WORKTREE => {
                let p: CreateWorktreeParams = parse_params(params)?;
                let setup_space = match p.space_id.as_deref() {
                    Some(space_id) => {
                        let space = self.local_project_action_space(space_id)?;
                        let space_root = std::fs::canonicalize(&space.path)
                            .map_err(|_| RpcError::Failed("Project root is unavailable".into()))?;
                        let repo_root = std::fs::canonicalize(&p.repo_path).map_err(|_| {
                            RpcError::Failed("Worktree repository is unavailable".into())
                        })?;
                        if space_root != repo_root {
                            return Err(RpcError::Failed(
                                "Worktree repository does not match project space".into(),
                            ));
                        }
                        Some((space, space_root))
                    }
                    None => None,
                };
                let worktree = self
                    .repos
                    .create_worktree(std::path::Path::new(&p.repo_path), &p.branch)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let mut outcome = CreateWorktreeOutcome {
                    worktree,
                    setup_action: None,
                    setup_error: None,
                };
                if let Some((space, project_root)) = setup_space {
                    match self
                        .project_actions
                        .setup_action(&space.id, std::path::Path::new(&space.path))
                    {
                        Ok(Some(action)) => {
                            let worktree_root = std::fs::canonicalize(&outcome.worktree.path)
                                .unwrap_or_else(|_| outcome.worktree.path.clone().into());
                            match crate::project_actions::launch_project_setup_action(
                                &self.terminals,
                                &action,
                                &project_root,
                                &worktree_root,
                                80,
                                24,
                            ) {
                                Ok(run) => outcome.setup_action = Some(run),
                                Err(err) => {
                                    tracing::warn!(
                                        space_id = %space.id,
                                        worktree = %outcome.worktree.path,
                                        error = %err,
                                        "failed to start project setup Action"
                                    );
                                    outcome.setup_error = Some(err.to_string());
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(err) => {
                            tracing::warn!(
                                space_id = %space.id,
                                error = %err,
                                "failed to resolve project setup Action"
                            );
                            outcome.setup_error = Some(err.to_string());
                        }
                    }
                }
                RpcReply::value(&outcome)
            }
            methods::DELETE_WORKTREE => {
                let p: DeleteWorktreeParams = parse_params(params)?;
                self.repos
                    .delete_worktree(
                        std::path::Path::new(&p.repo_path),
                        std::path::Path::new(&p.worktree_path),
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::LIST_PROJECT_ACTIONS => {
                let p: ListProjectActionsParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let actions = self.project_actions.clone();
                // Snapshots discover repository files; keep all filesystem work
                // (including mutation persistence below) off the async worker.
                let snapshot = tokio::task::spawn_blocking(move || {
                    actions.snapshot(&space.id, std::path::Path::new(&space.path))
                })
                .await
                .map_err(|err| RpcError::Failed(err.to_string()))?
                .map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::UPSERT_PROJECT_ACTION => {
                let p: UpsertProjectActionParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let actions = self.project_actions.clone();
                let snapshot = tokio::task::spawn_blocking(move || {
                    actions.upsert(
                        &space.id,
                        std::path::Path::new(&space.path),
                        p.action_id.as_deref(),
                        p.action,
                    )
                })
                .await
                .map_err(|err| RpcError::Failed(err.to_string()))?
                .map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::DELETE_PROJECT_ACTION => {
                let p: DeleteProjectActionParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let actions = self.project_actions.clone();
                let snapshot = tokio::task::spawn_blocking(move || {
                    actions.delete(&space.id, std::path::Path::new(&space.path), &p.action_id)
                })
                .await
                .map_err(|err| RpcError::Failed(err.to_string()))?
                .map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::RUN_PROJECT_ACTION => {
                let p: RunProjectActionParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let chat = self
                    .workspace
                    .chat(&p.chat_id)
                    .map_err(|err| RpcError::Failed(err.to_string()))?
                    .ok_or_else(|| RpcError::Failed("Project chat not found".into()))?;
                if chat.device_id != self.doc_host.device_id() {
                    return Err(RpcError::Failed(
                        "Project chat belongs to another device".into(),
                    ));
                }
                if chat.space_id.as_deref() != Some(space.id.as_str()) {
                    return Err(RpcError::Failed(
                        "Project chat belongs to another space".into(),
                    ));
                }
                let cwd = chat
                    .cwd
                    .map(std::path::PathBuf::from)
                    .ok_or_else(|| RpcError::Failed("Project chat has no checkout".into()))?;
                let checkout = self
                    .repos
                    .workspace_checkout(std::path::Path::new(&space.path), &cwd)
                    .await
                    .ok_or_else(|| {
                        RpcError::Failed("Project chat checkout is unavailable".into())
                    })?;
                let project_root = std::fs::canonicalize(&space.path)
                    .map_err(|_| RpcError::Failed("Project root is unavailable".into()))?;
                let action = self
                    .project_actions
                    .action(&space.id, std::path::Path::new(&space.path), &p.action_id)
                    .map_err(|err| RpcError::Failed(err.to_string()))?
                    .ok_or_else(|| RpcError::Failed("Project action not found".into()))?;
                let run = crate::project_actions::launch_project_action(
                    &self.terminals,
                    &action,
                    &project_root,
                    &checkout,
                    p.cols,
                    p.rows,
                )
                .map_err(|err| RpcError::Failed(err.to_string()))?;
                self.terminals
                    .associate_chat(&run.terminal.id, &p.chat_id)
                    .map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&run)
            }
            methods::OPEN_TERMINAL => {
                let p: OpenTerminalParams = parse_params(params)?;
                // Prefer an explicit real path (new-chat canvas has no row
                // yet). `space-canvas:{spaceId}` names the selected project
                // so a missing/tilde cwd still lands in that folder. Only a
                // chat this device runs lends its folder and takes the
                // terminal (its activity rides that chat's session row,
                // which only its host writes), as for a project action.
                let hosted = self
                    .workspace
                    .chat(&p.chat_id)
                    .ok()
                    .flatten()
                    .filter(|chat| chat.device_id == self.doc_host.device_id());
                let chat_cwd = hosted.as_ref().and_then(|chat| chat.cwd.clone());
                // Likewise only a project made on this device: another's
                // folder is a path there.
                let space_cwd = canvas_space_id(&p.chat_id).and_then(|space_id| {
                    self.workspace
                        .space(space_id)
                        .ok()
                        .flatten()
                        .filter(|space| space.device_id == self.doc_host.device_id())
                        .map(|space| space.path)
                });
                let cwd = resolve_open_terminal_cwd(
                    p.cwd,
                    chat_cwd,
                    space_cwd,
                    &self.repos.scratch_root(),
                )
                .map_err(|error| RpcError::Failed(error.to_string()))?;
                let session = self
                    .terminals
                    .open(&cwd, p.cols, p.rows)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                if hosted.is_some() {
                    self.terminals
                        .associate_chat(&session.id, &p.chat_id)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                }
                RpcReply::value(&session)
            }
            methods::SUBSCRIBE_TERMINAL => {
                let p: SubscribeTerminalParams = parse_params(params)?;
                let rx = self
                    .terminals
                    .subscribe_viewer(&p.terminal_id, p.after_seq, !p.host_replies)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let stream = futures::stream::unfold(rx, |mut rx| async move {
                    let event = rx.recv().await?;
                    let value = serde_json::to_value(&event).ok()?;
                    Some((value, rx))
                });
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::WRITE_TERMINAL => {
                let p: WriteTerminalParams = parse_params(params)?;
                match (p.client_id, p.input_seq) {
                    (Some(client), Some(seq)) => {
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(&p.data)
                            .unwrap_or_else(|_| p.data.into_bytes());
                        self.terminals
                            .write_sequenced(&p.terminal_id, &client, seq, &bytes)
                            .map(|_| ())
                    }
                    _ => self.terminals.write(&p.terminal_id, &p.data),
                }
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::RESIZE_TERMINAL => {
                let p: ResizeTerminalParams = parse_params(params)?;
                self.terminals
                    .resize(&p.terminal_id, p.cols, p.rows)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::CLOSE_TERMINAL => {
                let p: TerminalIdParams = parse_params(params)?;
                self.terminals
                    .close(&p.terminal_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::RUN_COMMAND => {
                let p: RunCommandParams = parse_params(params)?;
                // Its chat's folder by default, when the chat runs here.
                let chat_cwd = p
                    .chat_id
                    .as_deref()
                    .and_then(|chat| self.workspace.chat(chat).ok().flatten())
                    .filter(|chat| chat.device_id == self.doc_host.device_id())
                    .and_then(|chat| chat.cwd);
                let cwd =
                    resolve_open_terminal_cwd(p.cwd, chat_cwd, None, &self.repos.scratch_root())
                        .map_err(RpcError::Failed)?;
                if p.background {
                    let started = self
                        .commands
                        .start(&cwd, &p.command, p.chat_id.as_deref())
                        .map_err(RpcError::Failed)?;
                    if let Ok(value) = serde_json::to_value(&started) {
                        self.show_command(None, &value);
                    }
                    return RpcReply::value(&started);
                }
                let timeout = p
                    .timeout_ms
                    .map(Duration::from_millis)
                    .unwrap_or(crate::commands::DEFAULT_TIMEOUT);
                let outcome = self
                    .commands
                    .run(&cwd, &p.command, timeout)
                    .await
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&outcome)
            }
            methods::READ_COMMAND_OUTPUT => {
                let p: CommandIdParams = parse_params(params)?;
                if p.tail {
                    return RpcReply::value(&self.commands.tail(&p.id).map_err(RpcError::Failed)?);
                }
                RpcReply::value(&self.commands.read(&p.id).map_err(RpcError::Failed)?)
            }
            methods::STOP_COMMAND => {
                let p: CommandIdParams = parse_params(params)?;
                RpcReply::value(&self.commands.stop(&p.id).await.map_err(RpcError::Failed)?)
            }
            methods::LIST_BACKGROUND_COMMANDS => {
                let chat = params.get("chatId").and_then(|c| c.as_str());
                RpcReply::value(&self.commands.list(chat))
            }
            methods::WATCH_BACKGROUND_COMMANDS => {
                let chat = params
                    .get("chatId")
                    .and_then(|c| c.as_str())
                    .unwrap_or_default();
                Ok(RpcReply::Stream(self.commands.watch(chat.to_owned())))
            }
            methods::TERMINAL_STATUS => {
                let p: TerminalIdParams = parse_params(params)?;
                let status = self
                    .terminals
                    .status(&p.terminal_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&status)
            }
            methods::LIST_AGENT_ACCOUNTS => {
                let p: ListAgentAccountsParams = parse_params(params)?;
                let snapshot = self
                    .agent_accounts
                    .list(p.force_usage.unwrap_or(false))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::ACTIVATE_AGENT_ACCOUNT => {
                self.voice.retire();
                let p: AgentAccountParams = parse_params(params)?;
                let snapshot = self
                    .agent_accounts
                    .activate_with(p.harness, &p.account_id, p.force)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::FORGET_AGENT_ACCOUNT => {
                self.voice.retire();
                let p: AgentAccountParams = parse_params(params)?;
                let snapshot = self
                    .agent_accounts
                    .forget(p.harness, &p.account_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::ADD_AGENT_API_KEY => {
                // (Never `parse_params`'s error: it can quote the input.)
                let p: AddAgentApiKeyParams = serde_json::from_value(params)
                    .map_err(|_| RpcError::BadParams("expected {harness, provider, key}".into()))?;
                if p
                    .target_device_id
                    .as_deref()
                    .is_some_and(|target| !target.is_empty() && target != self.doc_host.device_id())
                {
                    return Err(RpcError::Failed(
                        "API keys are added on the device that runs the agent — open Zeron there."
                            .into(),
                    ));
                }
                let snapshot = self
                    .agent_accounts
                    .add_api_key(p.harness, &p.provider, &p.key, p.name.as_deref())
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::RENAME_AGENT_ACCOUNT => {
                let p: RenameAgentAccountParams = parse_params(params)?;
                let snapshot = self
                    .agent_accounts
                    .rename_account(p.harness, &p.account_id, &p.name)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::CONSUME_CODEX_RESET_CREDIT => {
                let p: ConsumeCodexResetCreditParams = parse_params(params)?;
                let outcome = self
                    .agent_accounts
                    .consume_codex_reset_credit(&p.account_id, &p.credit_id, &p.idempotency_key)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&outcome)
            }
            methods::START_AGENT_LOGIN => {
                let p: StartAgentLoginParams = parse_params(params)?;
                // A requester naming this device is no remote login at all:
                // publishing a callback route for ourselves would be a no-op
                // at best, so never register one.
                let own_id = self.doc_host.device_id();
                let requester = p
                    .requester_device_id
                    .as_deref()
                    .filter(|requester| !requester.is_empty() && *requester != own_id);
                let start = self
                    .agent_accounts
                    .start_login_with(p.harness, p.provider.as_deref(), requester)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&start)
            }
            methods::RELAY_AGENT_LOGIN_CALLBACK => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    login_id: String,
                    requester_device_id: String,
                    path: String,
                }
                let p: Params = parse_params(params)?;
                let relayed = self
                    .agent_accounts
                    .relay_callback(&p.login_id, &p.requester_device_id, &p.path)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&relayed)
            }
            methods::COMPLETE_AGENT_LOGIN => {
                let p: CompleteAgentLoginParams = parse_params(params)?;
                let snapshot = self
                    .agent_accounts
                    .complete_login(&p.login_id, &p.code)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::POLL_AGENT_LOGIN => {
                let p: LoginIdParams = parse_params(params)?;
                let poll = self
                    .agent_accounts
                    .poll_login(&p.login_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&poll)
            }
            methods::CANCEL_AGENT_LOGIN => {
                let p: LoginIdParams = parse_params(params)?;
                self.agent_accounts.cancel_login(&p.login_id);
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::UPLOAD_CHUNK => {
                let p: UploadChunkParams = parse_params(params)?;
                self.uploads
                    .append(&p.upload_id, &p.data, p.seq)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::UPLOAD_COMMIT => {
                let p: UploadCommitParams = parse_params(params)?;
                let path = self
                    .uploads
                    .commit(&p.upload_id, &p.file_name)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                // Bytes just landed on this device: any command deferred on
                // them (queued-attachment refs) is executable NOW.
                self.doc_host.kick_drains();
                RpcReply::value(&serde_json::json!({ "path": path }))
            }
            methods::READ_ATTACHMENT_CHUNK => {
                let p: ReadAttachmentChunkParams = parse_params(params)?;
                // Path jail: the uploads dir plus every workspace-known chat cwd.
                let roots: Vec<std::path::PathBuf> = self
                    .workspace
                    .read_chats()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|chat| chat.cwd)
                    .map(std::path::PathBuf::from)
                    .collect();
                let uploads = self.uploads.clone();
                let chunk = tokio::task::spawn_blocking(move || {
                    uploads.read_chunk(&p.path, p.offset, &roots)
                })
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&chunk)
            }
            methods::READ_CHAT_IMAGE_CHUNK => {
                let p: ReadChatImageChunkParams = parse_params(params)?;
                let root = self.chat_image_root(&p.chat_id)?;
                let chunk = tokio::task::spawn_blocking(move || {
                    crate::uploads::read_chat_image_chunk(&p.path, p.offset, &root)
                })
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .map_err(|e| RpcError::BadParams(e.to_string()))?;
                RpcReply::value(&chunk)
            }
            methods::READ_TOOL_OUTPUT => {
                let p: ReadToolOutputParams = parse_params(params)?;
                // Only the host has the journal; the same chat check as a
                // reply's pictures (`chat_image_root`). A subagent's doc is
                // its root chat's.
                let chat_id = crate::tool_output::journal_chat(&p.chat_id);
                let chat = self
                    .workspace
                    .chat(chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .ok_or_else(|| RpcError::BadParams("chat not found".into()))?;
                if chat.device_id != self.doc_host.device_id() {
                    return Err(RpcError::BadParams("chat belongs to another device".into()));
                }
                use crate::tool_output::ToolOutputError as E;
                let chunk = self
                    .sessions
                    .read_tool_output(&p.chat_id, &p.tool_id, p.execution_key.as_deref(), p.offset)
                    .await
                    .map_err(|e| match e {
                        E::NotACommand | E::BadOffset => RpcError::BadParams(e.to_string()),
                        // Stable codes: a client words these for its reader.
                        E::NotAvailable => RpcError::Capability(
                            capability_errors::TOOL_OUTPUT_UNAVAILABLE.into(),
                        ),
                        E::NotFinished => RpcError::Capability(
                            capability_errors::TOOL_OUTPUT_NOT_FINISHED.into(),
                        ),
                        E::Journal(err) => RpcError::Failed(err.to_string()),
                    })?;
                RpcReply::value(&chunk)
            }
            methods::PUBLISH_VISUAL => {
                let p: PublishVisualParams = parse_params(params)?;
                let title: String = p
                    .title
                    .trim()
                    .chars()
                    .take(zeron_proto::VISUAL_MAX_TITLE_CHARS)
                    .collect();
                if title.is_empty() {
                    return Err(RpcError::BadParams("title is empty".into()));
                }
                if p.script.trim().is_empty() || p.script.len() > zeron_proto::VISUAL_MAX_BYTES {
                    return Err(RpcError::BadParams(format!(
                        "script must be 1 to {} bytes",
                        zeron_proto::VISUAL_MAX_BYTES
                    )));
                }
                // Before decoding and storing anything (checked again below).
                if !self.sessions.has_run(&p.chat_id) {
                    return Err(no_turn_for_visual());
                }
                let id = format!("v:{}", crate::new_id());
                let assets = decode_visual_assets(&p.assets)?;
                // Run the script the way the desktop will (setup, render,
                // every draw, every control) before anyone sees it, so the
                // agent gets its errors with line numbers and can fix them.
                let uploads = self.uploads.clone();
                let (stored_id, script) = (id.clone(), p.script);
                let (path, report) = tokio::task::spawn_blocking(move || {
                    let files = zeron_visual::Assets::new(
                        assets
                            .iter()
                            .map(|(name, bytes)| (name.clone(), bytes.as_slice().into()))
                            .collect(),
                    );
                    let checked = zeron_visual::check_with_assets(
                        &script,
                        zeron_visual::seed_for(&stored_id),
                        files,
                    );
                    let report = checked
                        .map_err(|e| RpcError::BadParams(format!("visual script failed: {e}")))?;
                    // Assets first: a script is only ever found with its files.
                    uploads
                        .store_visual_assets(&stored_id, &assets)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    let path = uploads.store_visual(&stored_id, &script).map_err(|e| {
                        uploads.remove_visual(&stored_id);
                        RpcError::Failed(e.to_string())
                    })?;
                    Ok::<_, RpcError>((path, report))
                })
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))??;
                let event = AgentEvent::Visual {
                    id: id.clone(),
                    path: path.clone(),
                    title: title.clone(),
                };
                if !self.sessions.inject_event(&p.chat_id, event) {
                    self.uploads.remove_visual(&id);
                    return Err(no_turn_for_visual());
                }
                RpcReply::value(&serde_json::json!({
                    "id": id,
                    "title": title,
                    "checkedInteractions": report.interactions,
                    "printed": report.logs,
                }))
            }
            methods::PUBLISH_IMAGE => {
                use base64::Engine as _;
                let p: PublishImageParams = parse_params(params)?;
                if !self.sessions.has_run(&p.chat_id) {
                    return Err(no_turn_for("show_image"));
                }
                // Bounded before decoding: base64 is 4 bytes per 3.
                if p.data.len() > zeron_proto::IMAGE_MAX_BYTES.div_ceil(3) * 4 {
                    return Err(RpcError::BadParams(format!(
                        "an image is at most {} MB",
                        zeron_proto::IMAGE_MAX_BYTES / (1024 * 1024)
                    )));
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&p.data)
                    .map_err(|e| RpcError::BadParams(format!("image data is not base64: {e}")))?;
                let id = format!("img:{}", crate::new_id());
                let uploads = self.uploads.clone();
                let (stored_id, name) = (id.clone(), p.name);
                let image = tokio::task::spawn_blocking(move || {
                    uploads.store_shown_image(&stored_id, &name, &bytes)
                })
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .map_err(|e| RpcError::BadParams(e.to_string()))?;
                let event = AgentEvent::GeneratedImage {
                    id: id.clone(),
                    path: image.path.clone(),
                    name: image.name.clone(),
                    mime_type: image.mime_type.clone(),
                };
                if !self.sessions.inject_event(&p.chat_id, event) {
                    let _ = std::fs::remove_file(&image.path);
                    return Err(no_turn_for("show_image"));
                }
                RpcReply::value(&serde_json::json!({
                    "id": id,
                    "name": image.name,
                    "mimeType": image.mime_type,
                    "bytes": image.size,
                }))
            }
            methods::FETCH_TOOL_BLOB => {
                let p: FetchToolBlobParams = parse_params(params)?;
                let text = self
                    .doc_host
                    .fetch_tool_blob(&p.blob_ref)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "text": text }))
            }
            other => Err(RpcError::UnknownMethod(other.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No warm start for an agent known to be signed out; one whose logins
    /// aren't known yet, or that signs in from the environment, still gets it.
    #[test]
    fn a_new_chat_starts_early_only_for_an_agent_not_known_signed_out() {
        use zeron_proto::HarnessId;
        let snapshot = |accounts: serde_json::Value| -> zeron_proto::AgentAccountsSnapshot {
            serde_json::from_value(serde_json::json!({ "accounts": accounts, "warnings": [] }))
                .unwrap()
        };
        let none = |_: &str| false;
        let signed_out = snapshot(serde_json::json!([]));
        let claude_in =
            snapshot(serde_json::json!([{ "id": "a", "harness": "claude-code", "active": true }]));
        let claude_saved =
            snapshot(serde_json::json!([{ "id": "a", "harness": "claude-code", "active": false }]));
        // No login listed, none in the environment: signed out.
        assert!(warm_signed_out(Some(&signed_out), HarnessId::ClaudeCode, none));
        assert!(warm_signed_out(Some(&signed_out), HarnessId::Codex, none));
        // A saved login that isn't the live one doesn't sign the CLI in.
        assert!(warm_signed_out(Some(&claude_saved), HarnessId::ClaudeCode, none));
        // A live login, or a key the CLI reads from the environment.
        assert!(!warm_signed_out(Some(&claude_in), HarnessId::ClaudeCode, none));
        assert!(!warm_signed_out(Some(&signed_out), HarnessId::ClaudeCode, |n| n
            == "ANTHROPIC_API_KEY"));
        assert!(!warm_signed_out(Some(&signed_out), HarnessId::Codex, |n| n == "OPENAI_API_KEY"));
        // Never listed yet: unknown, not signed out.
        assert!(!warm_signed_out(None, HarnessId::ClaudeCode, none));
        // An agent whose logins aren't tracked here.
        assert!(!warm_signed_out(Some(&signed_out), HarnessId::Opencode, none));
    }

    /// What a viewport does with a keyed list frame: the list it shows after.
    fn apply_frame(list: &[serde_json::Value], frame: &serde_json::Value, key: &str) -> Vec<serde_json::Value> {
        if let Some(whole) = frame.as_array() {
            return whole.clone();
        }
        let id = |row: &serde_json::Value| row[key].as_str().unwrap_or_default().to_owned();
        let removed: Vec<&str> = frame["removed"].as_array().unwrap().iter().filter_map(|k| k.as_str()).collect();
        let mut rows: Vec<serde_json::Value> = list.iter().filter(|row| !removed.contains(&id(row).as_str())).cloned().collect();
        for row in frame["changed"].as_array().unwrap() {
            match rows.iter_mut().find(|r| id(r) == id(row)) {
                Some(slot) => *slot = row.clone(),
                None => rows.push(row.clone()),
            }
        }
        if let Some(order) = frame["order"].as_array() {
            rows = order.iter().filter_map(|k| rows.iter().find(|r| id(r) == k.as_str().unwrap()).cloned()).collect();
        }
        rows
    }

    /// `{"changes": true}`: the whole list once, then only the rows that
    /// changed (a seen mark on one chat sends that chat, not all of them),
    /// nothing for a change that changed no row, and, applied in order,
    /// always the very list the whole-list stream sends.
    #[test]
    fn a_keyed_watch_sends_only_the_rows_that_changed() {
        use serde_json::json;
        let lists = [
            json!([{ "id": "a", "seen": 1 }, { "id": "b", "seen": 1 }, { "id": "c", "seen": 1 }]),
            json!([{ "id": "a", "seen": 1 }, { "id": "b", "seen": 2 }, { "id": "c", "seen": 1 }]),
            json!([{ "id": "a", "seen": 1 }, { "id": "b", "seen": 2 }, { "id": "c", "seen": 1 }]),
            json!([{ "id": "c", "seen": 1 }, { "id": "a", "seen": 1 }, { "id": "d", "seen": 0 }]),
            json!([]),
        ];
        let mut sent = None;
        let mut shown: Vec<serde_json::Value> = Vec::new();
        let mut frames = Vec::new();
        for list in &lists {
            let rows = list.as_array().unwrap().clone();
            let (frame, now) = keyed_frame(rows, "id", sent.take());
            sent = Some(now);
            if let Some(frame) = &frame {
                shown = apply_frame(&shown, frame, "id");
            }
            assert_eq!(&serde_json::Value::Array(shown.clone()), list);
            frames.push(frame);
        }
        assert!(frames[0].as_ref().unwrap().is_array(), "the whole list first");
        assert_eq!(frames[1], Some(json!({ "changed": [{ "id": "b", "seen": 2 }], "removed": [] })));
        assert_eq!(frames[2], None, "nothing changed: nothing sent");
        assert_eq!(
            frames[3],
            Some(json!({ "changed": [{ "id": "d", "seen": 0 }], "removed": ["b"], "order": ["c", "a", "d"] }))
        );
        assert_eq!(frames[4], Some(json!({ "changed": [], "removed": ["c", "a", "d"] })));
    }

    /// A burst of row changes goes as one frame, soon after the first.
    #[tokio::test(start_paused = true)]
    async fn a_burst_of_row_changes_is_one_frame() {
        use futures::StreamExt;
        use serde_json::json;
        let (collect, spacing) = (std::time::Duration::from_millis(50), std::time::Duration::from_millis(100));
        let rows = |seen: &[(&str, i64)]| -> Vec<serde_json::Value> {
            seen.iter().map(|(id, s)| json!({ "id": id, "seen": s })).collect()
        };
        let (tx, rx) = watch::channel(rows(&[("a", 0), ("b", 0)]));
        let mut frames = keyed_changes_stream_paced(rx, "id", collect, spacing);
        assert!(frames.next().await.unwrap().is_array());
        let started = tokio::time::Instant::now();
        tx.send_replace(rows(&[("a", 1), ("b", 0)]));
        tx.send_replace(rows(&[("a", 1), ("b", 1)]));
        tx.send_replace(rows(&[("a", 2), ("b", 1)]));
        let frame = frames.next().await.unwrap();
        assert!(started.elapsed() <= collect + spacing);
        assert_eq!(frame, json!({ "changed": [{ "id": "a", "seen": 2 }, { "id": "b", "seen": 1 }], "removed": [] }));
        // Nothing more: the burst was one frame.
        assert!(tokio::time::timeout(std::time::Duration::from_secs(5), frames.next()).await.is_err());
    }

    /// Without asking, a watch is the whole list, as older viewports read it.
    #[test]
    fn changes_are_opt_in() {
        assert!(!wants_changes(&serde_json::json!({})));
        assert!(!wants_changes(&serde_json::Value::Null));
        assert!(wants_changes(&serde_json::json!({ "changes": true })));
    }

    #[tokio::test]
    async fn voice_owner_is_shared_across_services_and_shutdown_retires_it() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let first = core.rpc_service();
        let second = core.rpc_service();
        let lease = first.voice.reserve("chat").unwrap();
        assert!(second.voice.owns_chat("chat"));
        assert_eq!(
            second.voice.reserve("other").unwrap_err(),
            zeron_proto::voice::VoiceRejection::Busy
        );
        let owner = second.voice.own(lease).unwrap();
        core.sessions.shutdown().await;
        assert!(!first.voice.owns_chat("chat"));
        drop(owner);
    }

    #[tokio::test]
    async fn chats_created_by_a_voice_orchestrator_are_top_level() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        let orchestrator = format!("{}1", zeron_proto::voice::ORCHESTRATOR_CHAT_PREFIX);
        for (chat, parent, expected) in [
            ("worker", orchestrator.as_str(), None),
            ("side", "ordinary", Some("ordinary")),
        ] {
            rpc.handle(
                methods::MUTATE,
                serde_json::json!({"op":"createChat", "chatId":chat,
                    "parentChatId":parent, "deviceId":core.device_id,
                    "config":{"harness":"codex","sandbox":"workspace-write"}}),
            )
            .await
            .unwrap();
            let row = core.workspace.chat(chat).unwrap().unwrap();
            assert_eq!(row.parent_chat_id.as_deref(), expected);
        }
        core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn a_child_s_kind_is_recorded_only_with_a_parent() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        use zeron_proto::ChildKind;
        for (chat, parent, kind, expected) in [
            ("sub", Some("main"), Some("subagent"), Some(ChildKind::Subagent)),
            ("side", Some("main"), Some("side"), Some(ChildKind::Side)),
            // A person's side chat names none; a newer peer's kind reads as none.
            ("plain-side", Some("main"), None, None),
            ("future", Some("main"), Some("orbit"), None),
            // Without a parent, no kind.
            ("top", None, Some("subagent"), None),
        ] {
            let mut params = serde_json::json!({"op":"createChat", "chatId":chat,
                "deviceId":core.device_id,
                "config":{"harness":"codex","sandbox":"workspace-write"}});
            if let Some(parent) = parent {
                params["parentChatId"] = parent.into();
            }
            if let Some(kind) = kind {
                params["childKind"] = kind.into();
            }
            rpc.handle(methods::MUTATE, params).await.unwrap();
            let row = core.workspace.chat(chat).unwrap().unwrap();
            assert_eq!(row.child_kind, expected, "{chat}");
        }
        core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn voice_origin_uses_normal_remote_routing() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        let lease = rpc.voice.reserve("voice-origin").unwrap();
        let owner = rpc.voice.own(lease).unwrap();
        for method in [methods::QUEUE_COMMAND, methods::QUEUE_MESSAGE] {
            let error = match rpc.handle(method, serde_json::json!({"originChatId":"voice-origin","targetDeviceId":"remote","chatId":"other"})).await {
                Err(error) => error,
                Ok(_) => panic!("offline remote routing unexpectedly succeeded"),
            };
            assert!(
                matches!(error, RpcError::Failed(ref message) if message == "cannot reach device remote: remote routing unavailable (offline)")
            );
        }
        // Voice origin follows the same forwarding boundary as ordinary MCP
        // calls; this fixture has no relay configured.
        rpc.handle(
            methods::MUTATE,
            serde_json::json!({"op":"createChat", "chatId":"remote-grok",
                "originChatId":"voice-origin", "deviceId":"remote",
                "config":{"harness":"grok","sandbox":"workspace-write"}}),
        )
        .await
        .unwrap();
        let chat = core.workspace.chat("remote-grok").unwrap().unwrap();
        assert_eq!(chat.device_id, "remote");
        assert_eq!(chat.config.unwrap().harness, HarnessId::Grok);
        drop(owner);
        core.sessions.shutdown().await;
    }

    // Each subprocess has private HOME/PATH/overrides, avoiding process-global test races.
    #[cfg(unix)]
    async fn installer_rpc_fixture(mode: &str) {
        use std::{os::unix::fs::PermissionsExt, sync::Arc};
        if std::env::var_os("ZERON_INSTALL_FIXTURE_CHILD").is_none() {
            let root = tempfile::tempdir().unwrap();
            let bin = root.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let script = match mode {
                "success" => {
                    "test -z \"$ZERON_INSTALL_FIXTURE_CHILD\" && test -z \"$CLAUDECODE\" && printf '#!/bin/sh\\necho 99.0.0\\n' > \"$CODEX_EXECUTABLE\" && /bin/chmod +x \"$CODEX_EXECUTABLE\""
                }
                "failure" => "echo 'fixture failure api_key=private' >&2; exit 7",
                "missing" => "exit 0",
                "cancel" => "echo ready > \"$READY_FILE\"; sleep 60",
                "npm" => "npm install -g @openai/codex",
                _ => unreachable!(),
            };
            let test = format!("rpc::tests::installer_rpc_{mode}");
            let output = tokio::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &test, "--nocapture", "--include-ignored"])
                .env("ZERON_INSTALL_FIXTURE_CHILD", root.path())
                .env("ZERON_INSTALLER_COMMAND_CODEX", script)
                .env("ZERON_NO_LOGIN_SHELL", "1")
                .env("HOME", root.path())
                .env("XDG_CONFIG_HOME", root.path().join("config"))
                .env("CODEX_EXECUTABLE", bin.join("codex"))
                .env("CLAUDECODE", "nested-test")
                .env("READY_FILE", root.path().join("ready"))
                .env("npm_config_prefix", root.path())
                .env("npm_config_cache", root.path().join("npm-cache"))
                .env(
                    "PATH",
                    std::env::join_paths(
                        std::iter::once(bin)
                            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
                    )
                    .unwrap(),
                )
                .output()
                .await
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            println!("{}", String::from_utf8_lossy(&output.stdout));
            return;
        }
        let root =
            std::path::PathBuf::from(std::env::var_os("ZERON_INSTALL_FIXTURE_CHILD").unwrap());
        let registry = Arc::new(HarnessRegistry::new());
        registry.register(Arc::new(zeron_harness::CodexHarness::new()));
        let core = crate::EngineCore::assemble(
            &root.join("engine"),
            registry.clone(),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        let params = serde_json::json!({"harness": "codex"});
        assert!(!registry.descriptors()[0].installed);
        assert_eq!(registry.descriptors()[0].enabled, Some(false));
        let result = if mode == "cancel" {
            let rpc = rpc.clone();
            let task = tokio::spawn(async move {
                rpc.handle(
                    methods::INSTALL_HARNESS,
                    serde_json::json!({"harness": "codex"}),
                )
                .await
            });
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while !root.join("ready").exists() {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            // A second service for the same device must share the in-flight guard.
            let other = core.rpc_service();
            assert!(
                matches!(other.handle(methods::INSTALL_HARNESS, params.clone()).await, Err(RpcError::Failed(e)) if e == "already installing")
            );
            other.handle(methods::CANCEL_INSTALL, params).await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(5), task)
                .await
                .unwrap()
                .unwrap()
        } else {
            rpc.handle(methods::INSTALL_HARNESS, params).await
        };
        match mode {
            "success" | "npm" => {
                let RpcReply::Value(value) = result.unwrap() else {
                    panic!("expected descriptors");
                };
                let list: Vec<crate::registry::HarnessDescriptor> =
                    serde_json::from_value(value).unwrap();
                assert!(list[0].installed);
                assert_eq!(list[0].enabled, Some(true));
                assert!(list[0].can_install);
                let path = root.join("bin/codex");
                assert!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o111 != 0);
                println!(
                    "InstallHarness ({mode}): installed=false/enabled=false -> installed=true/enabled=true; {}",
                    path.display()
                );
            }
            "failure" => assert!(
                matches!(result, Err(RpcError::Failed(e)) if e.contains("fixture failure") && e.contains("[REDACTED]") && !e.contains("private"))
            ),
            "missing" => assert!(
                matches!(result, Err(RpcError::Failed(e)) if e.contains("installer finished but `codex` was not found on PATH"))
            ),
            "cancel" => {
                assert!(matches!(result, Err(RpcError::Failed(e)) if e.contains("cancelled")));
                assert!(registry.installs.begin(HarnessId::Codex).is_ok());
            }
            _ => unreachable!(),
        }
        assert!(forwardable(methods::CANCEL_INSTALL));
        core.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn installer_rpc_success() {
        installer_rpc_fixture("success").await;
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn installer_rpc_failure() {
        installer_rpc_fixture("failure").await;
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn installer_rpc_missing() {
        installer_rpc_fixture("missing").await;
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn installer_rpc_cancel() {
        installer_rpc_fixture("cancel").await;
    }
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "downloads the official npm package into an isolated temporary prefix"]
    async fn installer_rpc_npm() {
        installer_rpc_fixture("npm").await;
    }

    #[tokio::test]
    async fn explicit_install_rpc_verifies_archive_and_refreshes_descriptors() {
        use sha2::{Digest, Sha512};
        use std::io::Write;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use zeron_harness::archive_install::{ArchivePin, ensure_installed, installed_entry};
        if std::env::var_os("ZERON_INSTALL_RPC_TEST").is_none() {
            let root = tempfile::tempdir().unwrap();
            let output = tokio::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "rpc::tests::explicit_install_rpc_verifies_archive_and_refreshes_descriptors",
                    "--nocapture",
                ])
                .env("ZERON_INSTALL_RPC_TEST", "1")
                .env("ZERON_ADAPTERS_DIR", root.path())
                .output()
                .await
                .unwrap();
            assert!(
                output.status.success(),
                "{} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        if !zeron_harness::acp::can_install(HarnessId::Antigravity) {
            return;
        }
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("server", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"#!/bin/sh\nexit 0\n").unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        let digest = Box::leak(format!("{:x}", Sha512::digest(&bytes)).into_boxed_str());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Box::leak(
            format!("http://{}/archive.zip", listener.local_addr().unwrap()).into_boxed_str(),
        );
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut headers = Vec::new();
            let mut buf = [0; 4096];
            while !headers.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = socket.read(&mut buf).await.unwrap();
                assert!(count > 0, "archive request closed before its headers");
                headers.extend_from_slice(&buf[..count]);
            }
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            socket.write_all(&bytes).await.unwrap();
        });
        let pin = ArchivePin {
            name: "explicit-install-test",
            version: "1",
            url,
            entry: "server",
            sha512: digest,
        };
        let registry = HarnessRegistry::new();
        let descriptor = serde_json::from_value(serde_json::json!({
            "id": "antigravity", "name": "Antigravity", "supportsSteering": true,
            "steeringMode": "turn-boundary", "reasoningLevels": [], "installed": false
        }))
        .unwrap();
        registry.register_lazy(
            descriptor,
            Box::new(move || installed_entry(&pin).is_some()),
            Box::new(|| panic!("installation must not spawn the harness")),
        );
        assert!(!registry.descriptors()[0].installed);
        let result = install_harness_with(&registry, HarnessId::Antigravity, || async {
            ensure_installed(pin, "Test adapter").await.map(|_| ())
        })
        .await
        .unwrap();
        assert!(result[0].installed);
        assert_eq!(result[0].enabled, Some(true));
        assert!(result[0].can_install);
        assert!(installed_entry(&pin).unwrap().is_file());
        server.await.unwrap();
        // The verified marker makes another explicit install idempotent, even
        // after the archive server has stopped.
        install_harness_with(&registry, HarnessId::Antigravity, || async {
            ensure_installed(pin, "Test adapter").await.map(|_| ())
        })
        .await
        .unwrap();
        assert!(
            install_harness_with(&registry, HarnessId::Mock, || async {
                panic!("unsupported harness must not invoke an installer")
            })
            .await
            .is_err()
        );
        assert!(forwardable(methods::INSTALL_HARNESS));
        assert_eq!(
            forward_deadline(methods::INSTALL_HARNESS),
            std::time::Duration::from_secs(15 * 60)
        );
    }

    /// A reader that kept the transcript (opened before, or reconnecting)
    /// says what it holds and gets only what changed since: no tail, no
    /// whole copy. Then deltas as ever.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_reader_holding_the_transcript_gets_what_changed_since() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store,
            DocHostConfig { device_id: "viewer".into(), default_harness: zeron_proto::HarnessId::Mock, edge: None },
        );
        let handle = host.open("kept").unwrap();
        for i in 0..300 {
            handle.write_user_message(&format!("m{i}"), &format!("words {i}"), i).unwrap();
        }
        // What the reader holds: the whole copy as sent, summed as it holds it.
        let mut whole = doc_messages_stream(handle.watch_messages(), handle.doc_arc(), Default::default());
        let sent = whole.next().await.unwrap();
        drop(whole);
        let held: Vec<serde_json::Value> = sent["reset"].as_array().unwrap().clone();
        let known: Vec<(String, u64)> = held
            .iter()
            .map(|e| (e["id"].as_str().unwrap().to_owned(), zeron_doc::entry_sum(e)))
            .collect();
        // While it was away: one more message.
        handle.write_user_message("away", "while away", 400).unwrap();
        let mut stream = since_doc_messages_stream(host.clone(), "kept".into(), Default::default(), known)
            .await
            .unwrap();
        let first = stream.next().await.unwrap();
        assert_eq!(first["since"], true);
        assert!(first.get("reset").is_none(), "a delta, not the whole copy");
        let upserts = first["upsert"].as_array().unwrap();
        assert_eq!(upserts.len(), 1);
        assert_eq!(upserts[0]["entry"]["id"], "away");
        assert_eq!(first["count"], 301);
        let ids: Vec<String> = handle.doc().read_entries().unwrap().into_iter().map(|e| e.id).collect();
        assert_eq!(
            first["orderSum"].as_u64(),
            Some(zeron_doc::order_sum(ids.iter().map(String::as_str))),
            "the order the reader must hold its rows in"
        );
        assert!(serde_json::to_string(&first).unwrap().len() < 4_000);
        // Then live changes, as deltas.
        handle.write_user_message("next", "after", 500).unwrap();
        let next = tokio::time::timeout(Duration::from_secs(5), stream.next()).await.unwrap().unwrap();
        assert_eq!(next["upsert"][0]["entry"]["id"], "next");
        assert_eq!(next["count"], 302);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn local_opening_tail_arrives_before_full_mirror_and_keeps_all_history() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store,
            DocHostConfig {
                device_id: "viewer".into(),
                default_harness: zeron_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("whale").unwrap();
        handle
            .doc()
            .push_message(&zeron_doc::SessionMessageEntry {
                id: "turn".into(),
                role: zeron_doc::MessageRole::Assistant,
                parts: (0..500)
                    .map(|i| zeron_doc::MessagePart::Text {
                        id: format!("part-{i}"),
                        text: "local text".into(),
                    })
                    .collect(),
                created_at: 0,
                device_id: "host".into(),
                status: None,
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
        // Hold publication blocked: the opening must not await the full mirror.
        let held = handle.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let blocker = std::thread::spawn(move || {
            held.import_transcript(|| {
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
        });
        locked_rx.recv().unwrap();
        let opening = tokio::time::timeout(
            Duration::from_secs(2),
            opening_doc_messages_stream(host.clone(), "whale".into(), Default::default()),
        )
        .await;
        release_tx.send(()).unwrap();
        blocker.join().unwrap();
        let mut stream = opening
            .expect("first paint must not wait for publication")
            .unwrap();
        let preview = stream.next().await.unwrap();
        assert_eq!(preview["historyPending"], true);
        assert_eq!(preview["reset"][0]["parts"].as_array().unwrap().len(), 128);
        assert_eq!(preview["reset"][0]["parts"][0]["id"], "part-372");
        // Changes between preview and subscribe must appear in the full reset.
        handle
            .write_user_message("arrived", "new local message", 1)
            .unwrap();
        let full = stream.next().await.unwrap();
        assert!(full.get("historyPending").is_none());
        assert_eq!(full["reset"][0]["parts"].as_array().unwrap().len(), 500);
        assert_eq!(full["reset"][1]["id"], "arrived");
        handle
            .write_user_message("live", "after attach", 2)
            .unwrap();
        let live = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap();
        let mut entries = Vec::new();
        for value in [full, live] {
            let update: zeron_doc::TranscriptUpdate = serde_json::from_value(value).unwrap();
            zeron_doc::apply_transcript_frame(&mut entries, update.frame).unwrap();
        }
        assert_eq!(entries.len(), 3);
        assert_eq!(entries.last().unwrap().id, "live");
        host.shutdown_workers().await;
    }

    #[tokio::test]
    async fn antigravity_disable_does_not_launch_the_server() {
        let registry = HarnessRegistry::new();
        let executable = std::env::current_exe().unwrap();
        registry.register(std::sync::Arc::new(
            zeron_harness::AcpHarness::grok().with_executable(executable.clone()),
        ));
        registry.register(std::sync::Arc::new(
            zeron_harness::AcpHarness::antigravity().with_executable(executable),
        ));
        registry.set_enabled(HarnessId::Antigravity, true).unwrap();

        update_harness_enabled(&registry, HarnessId::Antigravity, false)
            .await
            .unwrap();
        assert!(!registry.enabled_set().contains(&HarnessId::Antigravity));
    }

    /// The UI's Switch/Forget calls send `{id, accountId, harness}` (+ optional
    /// `targetDeviceId`); the extra fields must be tolerated, `accountId` wins.
    #[test]
    fn list_models_force_is_optional_and_backward_compatible() {
        let old: ListModelsParams =
            serde_json::from_value(serde_json::json!({"harness":"codex"})).unwrap();
        assert!(!old.force);
        let forced: ListModelsParams =
            serde_json::from_value(serde_json::json!({"harness":"codex","force":true})).unwrap();
        assert!(forced.force);
    }

    #[test]
    fn agent_account_params_accept_ui_shape() {
        let p: AgentAccountParams = parse_params(serde_json::json!({
            "id": "acct-1",
            "accountId": "acct-1",
            "harness": "claude-code",
            "targetDeviceId": "dev-2",
        }))
        .expect("ui param shape");
        assert_eq!(p.account_id, "acct-1");
        assert_eq!(p.harness, HarnessId::ClaudeCode);
    }

    #[test]
    fn sidebar_preferences_mutation_accepts_desktop_wire_shape() {
        let p: MutateParams = parse_params(serde_json::json!({
            "op": "changeSidebarPin",
            "change": {"action":"move","sessionId":"chat-b","before":"chat-a","after":null},
        }))
        .expect("sidebar preferences params");
        assert!(matches!(
            p,
            MutateParams::ChangeSidebarPin { change: zeron_proto::SidebarPinChange::Move { session_id, before, .. } }
                if session_id == "chat-b" && before.as_deref() == Some("chat-a")
        ));
    }

    #[test]
    fn local_device_is_not_forwardable() {
        assert!(!forwardable(methods::LOCAL_DEVICE));
        assert!(!forwardable(methods::FOCUS_CHAT));
        assert!(!forwardable(methods::ENGINE_INFO));
        assert!(!forwardable(methods::ENGINE_READY));
        // The bearer is for local clients only, never a remote device's ask.
        assert!(!forwardable(methods::ACCESS_TOKEN));
        // An API key never leaves the device it was typed on: not forwarded,
        // not served to a peer through the relay, not an agent's to call.
        assert!(!forwardable(methods::ADD_AGENT_API_KEY));
        assert!(zeron_rpc::local_only(methods::ADD_AGENT_API_KEY));
        assert!(zeron_rpc::peer_refused(methods::ADD_AGENT_API_KEY, &serde_json::json!({})));
        assert!(!zeron_rpc::agent_allowed(methods::ADD_AGENT_API_KEY));
        // Per-provider account actions do travel, provider and all.
        assert!(forwardable(methods::START_AGENT_LOGIN));
        assert!(forwardable(methods::ACTIVATE_AGENT_ACCOUNT));
        // A key's name is no secret: renamed wherever the key lives.
        assert!(forwardable(methods::RENAME_AGENT_ACCOUNT));
        assert!(!zeron_rpc::local_only(methods::RENAME_AGENT_ACCOUNT));
        assert!(forwardable(methods::QUEUE_COMMAND));
        assert!(forwardable(methods::SEARCH_FILES));
        assert!(forwardable(methods::SEARCH_GIT_HISTORY));
        assert!(forwardable(methods::FETCH_ALL));
        assert!(forwardable(methods::RESOLVE_GIT_AVATARS));
        assert!(forwardable(methods::WATCH_CHECKOUT_CHANGE_REQUEST));
        assert!(is_stream_method(methods::WATCH_CHECKOUT_CHANGE_REQUEST));
        assert!(forwardable(methods::DISCARD_WORKING_TREE));
        assert!(forwardable(methods::LIST_WORKSPACE_DIRECTORY));
        assert!(forwardable(methods::SEARCH_WORKSPACE_FILES));
        assert!(forwardable(methods::READ_WORKSPACE_FILE));
        assert!(forwardable(methods::READ_WORKSPACE_IMAGE));
        assert!(forwardable(methods::DELETE_WORKSPACE_ENTRY));
        assert!(forwardable(methods::MOVE_WORKSPACE_ENTRY));
        assert!(forwardable(methods::CREATE_WORKSPACE_ENTRY));
        assert!(forwardable(methods::TERMINAL_STATUS));
        assert!(forwardable(methods::WRITE_WORKSPACE_FILE));
        assert!(forwardable(methods::WATCH_WORKSPACE_FILES));
        assert!(forwardable(methods::WATCH_WORKSPACE_GIT_STATUS));
        assert!(!is_stream_method(methods::LIST_WORKSPACE_DIRECTORY));
        assert!(!is_stream_method(methods::SEARCH_WORKSPACE_FILES));
        assert!(forwardable(methods::WARM_WORKSPACE_SEARCH));
        assert!(!is_stream_method(methods::WARM_WORKSPACE_SEARCH));
        assert!(forwardable(methods::SEARCH_WORKSPACE_CONTENT));
        assert!(!is_stream_method(methods::SEARCH_WORKSPACE_CONTENT));
        assert!(forwardable(methods::SEARCH_HOME_FOLDERS));
        assert!(forwardable(methods::RELEASE_HOME_FOLDER_SEARCH));
        assert!(!is_stream_method(methods::READ_WORKSPACE_FILE));
        assert!(!is_stream_method(methods::WRITE_WORKSPACE_FILE));
        assert!(is_stream_method(methods::WATCH_WORKSPACE_FILES));
        assert!(is_stream_method(methods::WATCH_WORKSPACE_GIT_STATUS));
        assert!(forwardable(methods::WATCH_HARNESS_UPDATES));
        assert!(is_stream_method(methods::WATCH_HARNESS_UPDATES));
        assert!(forwardable(methods::CHECK_HARNESS_UPDATES));
        assert!(forwardable(methods::APPLY_HARNESS_UPDATE));
        assert!(forwardable(methods::LIST_CHANGE_REQUEST_PAGE));
        assert!(!is_stream_method(methods::LIST_CHANGE_REQUEST_PAGE));
        assert!(forwardable(methods::GET_CHANGE_REQUEST_REPOSITORY));
        assert!(forwardable(methods::GET_CHANGE_REQUEST));
        assert!(forwardable(methods::GET_CHANGE_REQUEST_DIFF));
        assert!(forwardable(methods::POST_CHANGE_REQUEST_COMMENT));
        for method in [
            methods::POST_CHANGE_REQUEST_REVIEW_COMMENT,
            methods::REPLY_CHANGE_REQUEST_THREAD,
            methods::RESOLVE_CHANGE_REQUEST_THREAD,
        ] {
            assert!(forwardable(method) && !is_stream_method(method), "{method}");
        }
        assert!(!is_stream_method(methods::POST_CHANGE_REQUEST_COMMENT));
        assert!(!is_stream_method(methods::GET_CHANGE_REQUEST));
        assert!(!is_stream_method(methods::GET_CHANGE_REQUEST_DIFF));
    }

    /// Every forwardable unary method gets a bounded reply deadline —
    /// interactive calls fail fast, network-bound git/update calls get the
    /// long leash, and nothing awaits forever (the "Sending…" wedge).
    #[test]
    fn forward_deadlines_are_tiered_and_bounded() {
        for method in [methods::LIST_MODELS, methods::LIST_COMMANDS] {
            assert_eq!(
                forward_deadline(method),
                std::time::Duration::from_secs(100)
            );
        }
        use std::time::Duration;
        assert_eq!(
            forward_deadline(methods::CREATE_WORKTREE),
            Duration::from_secs(120)
        );
        assert_eq!(
            forward_deadline(methods::CLONE_REPO),
            Duration::from_secs(15 * 60)
        );
        // Never shorter than the updater it waits on.
        assert!(
            forward_deadline(methods::APPLY_HARNESS_UPDATE)
                > crate::harness_updates::UPDATE_TIMEOUT
        );
        assert_eq!(
            forward_deadline(methods::CHECK_HARNESS_UPDATES),
            Duration::from_secs(4 * 60)
        );
        assert_eq!(
            forward_deadline(methods::LIST_BRANCHES),
            Duration::from_secs(30)
        );
        assert_eq!(
            forward_deadline(methods::QUEUE_COMMAND),
            Duration::from_secs(30)
        );
        assert_eq!(
            forward_deadline(methods::LIST_CHANGE_REQUEST_PAGE),
            Duration::from_secs(30)
        );
    }

    #[test]
    fn pull_request_errors_are_stable_and_sanitized() {
        for (error, expected) in [
            (
                ChangeRequestError::CliUnavailable,
                capability_errors::PULL_REQUESTS_CLI_UNAVAILABLE,
            ),
            (
                ChangeRequestError::Authentication,
                capability_errors::PULL_REQUESTS_AUTHENTICATION,
            ),
            (
                ChangeRequestError::RateLimited,
                capability_errors::PULL_REQUESTS_RATE_LIMITED,
            ),
            (
                ChangeRequestError::Timeout,
                capability_errors::PULL_REQUESTS_TIMEOUT,
            ),
            (
                ChangeRequestError::Decode,
                capability_errors::PULL_REQUESTS_DECODE,
            ),
            (
                ChangeRequestError::CommandFailed,
                capability_errors::PULL_REQUESTS_COMMAND_FAILED,
            ),
        ] {
            assert!(matches!(
                change_request_rpc_error(error),
                RpcError::Capability(code) if code == expected
            ));
        }
    }

    #[test]
    fn chat_image_folders_fail_closed() {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("code").join("app");
        let data = home.path().join(".zeron");
        let scratch_root = data.join("scratch");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(scratch_root.join("2026-10-25-a1b2c3d4")).unwrap();
        let data_dirs = [
            data.clone(),
            data.join("orgs").join("o").join("u").join("uploads"),
            scratch_root.clone(),
        ];
        let folder =
            |cwd: Option<&str>| chat_image_folder(cwd, &scratch_root, home.path(), &data_dirs);
        assert_eq!(
            folder(Some(&project.to_string_lossy())),
            Ok(project.clone())
        );
        assert_eq!(
            folder(Some("~/.zeron/scratch/2026-10-25-a1b2c3d4")),
            Ok(scratch_root.join("2026-10-25-a1b2c3d4"))
        );
        let text = |path: &std::path::Path| path.to_string_lossy().into_owned();
        let missing = text(&home.path().join("gone"));
        let home_text = text(home.path());
        let above_home = text(home.path().parent().unwrap());
        // `/`, or the drive (`C:\`) on Windows, where `/` isn't absolute.
        let root = text(home.path().ancestors().last().unwrap());
        let data_text = text(&data);
        let scratch_text = text(&scratch_root);
        for (cwd, why) in [
            (None, "no working folder of its own"),
            (Some("~"), "no working folder of its own"),
            (Some(""), "no working folder of its own"),
            (Some("relative/app"), "not an absolute path"),
            (Some(missing.as_str()), "doesn't exist"),
            (
                Some("~/.zeron/scratch/2026-10-25-zzzz9999"),
                "doesn't exist",
            ),
            (Some(home_text.as_str()), "home folder, above it"),
            (Some(above_home.as_str()), "home folder, above it"),
            (Some(root.as_str()), "home folder, above it"),
            (Some(data_text.as_str()), "around Zeron's data"),
            (Some(scratch_text.as_str()), "around Zeron's data"),
            (Some("~/.zeron/scratch/."), "around Zeron's data"),
            (Some("~/.zeron/scratch/.."), "around Zeron's data"),
        ] {
            let error = folder(cwd).expect_err(&format!("{cwd:?}"));
            assert!(error.contains(why), "{cwd:?}: {error}");
        }
        assert!(!scratch_root.join("2026-10-25-zzzz9999").exists());
    }

    #[test]
    fn open_terminal_cwd_prefers_explicit_then_chat_then_space_then_home() {
        let home = crate::repos::session_home_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            resolve_open_terminal_cwd(
                Some("/proj".into()),
                Some("/chat".into()),
                Some("/space".into()),
                std::path::Path::new("/scratch")
            )
            .unwrap(),
            "/proj"
        );
        assert_eq!(
            resolve_open_terminal_cwd(
                None,
                Some("/chat".into()),
                Some("/space".into()),
                std::path::Path::new("/scratch")
            )
            .unwrap(),
            "/chat"
        );
        assert_eq!(
            resolve_open_terminal_cwd(
                Some("~".into()),
                None,
                Some("/space".into()),
                std::path::Path::new("/scratch")
            )
            .unwrap(),
            "/space",
            "tilde is a fallback, not an override of the selected project"
        );
        assert_eq!(
            resolve_open_terminal_cwd(
                None,
                None,
                Some("/space".into()),
                std::path::Path::new("/scratch")
            )
            .unwrap(),
            "/space"
        );
        assert_eq!(
            resolve_open_terminal_cwd(None, None, None, std::path::Path::new("/scratch")).unwrap(),
            home
        );
        assert_eq!(
            resolve_open_terminal_cwd(
                Some("~".into()),
                Some("/chat".into()),
                None,
                std::path::Path::new("/scratch")
            )
            .unwrap(),
            "/chat"
        );
        assert_eq!(
            resolve_open_terminal_cwd(
                Some("  ".into()),
                Some("/chat".into()),
                None,
                std::path::Path::new("/scratch")
            )
            .unwrap(),
            "/chat"
        );
        assert_eq!(canvas_space_id("space-canvas:s1"), Some("s1"));
        assert_eq!(canvas_space_id("space-canvas:"), None);
        assert_eq!(canvas_space_id("chat-1"), None);
    }

    #[test]
    fn tool_file_paths_keep_workspace_activity_only() {
        assert_eq!(
            tool_file_path(&ToolCall::EditFile {
                path: "src/main.rs".into(),
                old_string: None,
                new_string: None,
            }),
            Some("src/main.rs")
        );
        assert_eq!(
            tool_file_path(&ToolCall::Exec {
                command: "cargo test".into(),
            }),
            None
        );
    }
}

#[cfg(test)]
mod context_usage_tests {
    use super::*;
    use futures::StreamExt;
    use std::sync::Arc;

    #[tokio::test]
    async fn replay_cutoff_travels_with_coalesced_backfill_and_live_content() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use zeron_sync::chat_client::ChatDocSink;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store.clone(),
            DocHostConfig {
                device_id: "viewer".into(),
                default_harness: zeron_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("replay-chat").unwrap();
        let sink = crate::chat2_host::EngineChatSink::new(&handle.doc_arc(), store, "replay-chat")
            .with_handle(Arc::downgrade(&handle));
        let mut stream = doc_messages_stream(handle.watch_messages(), handle.doc_arc(), Default::default());
        let first: zeron_doc::TranscriptUpdate =
            serde_json::from_value(stream.next().await.unwrap()).unwrap();
        assert!(first.replay_baseline.unwrap().entries.is_empty());

        let source = zeron_doc::SessionDoc::init("replay-chat").unwrap();
        let append = |id: &str| {
            source
                .push_message(&zeron_doc::SessionMessageEntry {
                    id: id.into(),
                    role: zeron_doc::MessageRole::Assistant,
                    parts: vec![zeron_doc::MessagePart::Text {
                        id: "text".into(),
                        text: id.into(),
                    }],
                    created_at: 0,
                    device_id: "writer".into(),
                    status: Some(zeron_doc::MessageStatus::Streaming),
                    continuation_of: None,
                    duration_ms: None,
                })
                .unwrap()
        };
        append("cached");
        sink.apply_checkpoint(&source.export_snapshot().unwrap(), 0)
            .unwrap();
        let checkpoint: zeron_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(
            checkpoint
                .replay_baseline
                .unwrap()
                .entries
                .contains_key("cached")
        );

        let version = source.doc().oplog_vv();
        append("away");
        sink.apply_replay_row(
            &source
                .doc()
                .export(loro::ExportMode::updates(&version))
                .unwrap(),
            1,
        );
        let version = source.doc().oplog_vv();
        append("live");
        sink.apply_row(
            &source
                .doc()
                .export(loro::ExportMode::updates(&version))
                .unwrap(),
            2,
        );
        // Neither the doc worker nor the RPC consumer ran between these
        // imports. They must not flatten their different presentation origins.
        let update: zeron_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        let cutoff = update.replay_baseline.unwrap();
        assert!(cutoff.entries.contains_key("away"));
        assert!(!cutoff.entries.contains_key("live"));
        let mut entries = vec![];
        zeron_doc::apply_transcript_frame(&mut entries, checkpoint.frame).unwrap();
        zeron_doc::apply_transcript_frame(&mut entries, update.frame).unwrap();
        assert_eq!(entries.len(), 3);

        let version = source.doc().oplog_vv();
        append("next-live");
        sink.apply_row(
            &source
                .doc()
                .export(loro::ExportMode::updates(&version))
                .unwrap(),
            3,
        );
        let update: zeron_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(
            update.replay_baseline.is_none(),
            "live updates must not resend the history watermark"
        );
        let mut reopened = doc_messages_stream(handle.watch_messages(), handle.doc_arc(), Default::default());
        let opening: zeron_doc::TranscriptUpdate =
            serde_json::from_value(reopened.next().await.unwrap()).unwrap();
        assert_eq!(
            opening.replay_baseline.unwrap().entries.len(),
            4,
            "reopening includes all existing content as history"
        );
        host.shutdown_workers().await;
    }

    #[tokio::test]
    async fn replay_metadata_and_backfill_leave_interleaved_local_content_live() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use zeron_sync::chat_client::ChatDocSink;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store.clone(),
            DocHostConfig {
                device_id: "host".into(),
                default_harness: zeron_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("interleaved").unwrap();
        let sink = crate::chat2_host::EngineChatSink::new(&handle.doc_arc(), store, "interleaved")
            .with_handle(Arc::downgrade(&handle));
        let mut stream = doc_messages_stream(handle.watch_messages(), handle.doc_arc(), Default::default());
        stream.next().await.unwrap();
        let source = zeron_doc::SessionDoc::init("interleaved").unwrap();
        sink.apply_checkpoint(&source.export_snapshot().unwrap(), 0)
            .unwrap();
        let entry = |id: &str| zeron_doc::SessionMessageEntry {
            id: id.into(),
            role: zeron_doc::MessageRole::Assistant,
            parts: vec![zeron_doc::MessagePart::Text {
                id: "text".into(),
                text: id.into(),
            }],
            created_at: 0,
            device_id: "host".into(),
            status: Some(zeron_doc::MessageStatus::Streaming),
            continuation_of: None,
            duration_ms: None,
        };
        handle.doc().push_message(&entry("local-before")).unwrap();
        source.update_context_usage(Some(10), Some(100)).unwrap();
        sink.apply_replay_row(&source.export_snapshot().unwrap(), 1);
        let update: zeron_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(
            update.replay_baseline.is_none(),
            "metadata must not reset ongoing live animations"
        );
        let mut entries = vec![];
        zeron_doc::apply_transcript_frame(&mut entries, update.frame).unwrap();
        assert_eq!(entries[0].id, "local-before");
        let version = source.doc().oplog_vv();
        source.push_message(&entry("historical")).unwrap();
        handle.doc().push_message(&entry("local-between")).unwrap();
        sink.apply_replay_row(
            &source
                .doc()
                .export(loro::ExportMode::updates(&version))
                .unwrap(),
            2,
        );
        handle.doc().push_message(&entry("local-after")).unwrap();
        let update: zeron_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        let baseline = update.replay_baseline.unwrap();
        assert_eq!(baseline.entries.len(), 1);
        assert!(baseline.entries.contains_key("historical"));
        zeron_doc::apply_transcript_frame(&mut entries, update.frame).unwrap();
        assert_eq!(entries.len(), 4);
        host.shutdown_workers().await;
    }

    #[tokio::test]
    async fn replay_preserves_each_watchers_opening_cutoff_without_consuming_live_text() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use zeron_sync::chat_client::ChatDocSink;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store.clone(),
            DocHostConfig {
                device_id: "viewer".into(),
                default_harness: zeron_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("cached-replay").unwrap();
        let sink =
            crate::chat2_host::EngineChatSink::new(&handle.doc_arc(), store, "cached-replay")
                .with_handle(Arc::downgrade(&handle));
        let source = zeron_doc::SessionDoc::init("cached-replay").unwrap();
        let mut writer = zeron_doc::SegmentWriter::begin(&source, "reply", "host", 0).unwrap();
        let text = |id: &str, value: &str| zeron_doc::MessagePart::Text {
            id: id.into(),
            text: value.into(),
        };
        let cached = text("body", "café histórico");
        writer.sync(&[cached.clone()]).unwrap();
        sink.apply_checkpoint(&source.export_snapshot().unwrap(), 0)
            .unwrap();
        // Cached content exists before the first watcher and never enters
        // the changed-parts tracker. It may not have been painted yet.
        let mut first = doc_messages_stream(handle.watch_messages(), handle.doc_arc(), Default::default());
        let opening: zeron_doc::TranscriptUpdate =
            serde_json::from_value(first.next().await.unwrap()).unwrap();
        assert_eq!(
            opening.replay_baseline.unwrap().entries["reply"]["body"],
            "café histórico".len()
        );

        let live = text("body", "café histórico y nuevo");
        writer.sync(&[live.clone()]).unwrap();
        sink.apply_row(&source.export_snapshot().unwrap(), 1);
        let update: zeron_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), first.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(update.replay_baseline.is_none());
        // A later subscriber sees a longer historical prefix, but must not
        // change the first subscriber's ongoing live animation.
        let mut second = doc_messages_stream(handle.watch_messages(), handle.doc_arc(), Default::default());
        let opening: zeron_doc::TranscriptUpdate =
            serde_json::from_value(second.next().await.unwrap()).unwrap();
        assert_eq!(
            opening.replay_baseline.unwrap().entries["reply"]["body"],
            "café histórico y nuevo".len()
        );

        let mut parts = vec![live];
        for ix in 0..2 {
            let id = format!("recovered-{ix}");
            parts.push(text(&id, "otro bloque histórico"));
            writer.sync(&parts).unwrap();
            sink.apply_replay_row(&source.export_snapshot().unwrap(), 2 + ix);
            for (stream, expected) in [
                (&mut first, "café histórico".len()),
                (&mut second, "café histórico y nuevo".len()),
            ] {
                let update: zeron_doc::TranscriptUpdate = serde_json::from_value(
                    tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                        .await
                        .unwrap()
                        .unwrap(),
                )
                .unwrap();
                let baseline = update.replay_baseline.unwrap();
                assert_eq!(
                    baseline.entries["reply"].get("body"),
                    Some(&expected),
                    "replay must retain this watcher's opening cutoff, excluding later live bytes"
                );
                assert_eq!(
                    baseline.entries["reply"][&id],
                    "otro bloque histórico".len()
                );
                assert_eq!(baseline.entries["reply"].len(), 2 + ix as usize);
            }
        }
        host.shutdown_workers().await;
    }

    #[tokio::test]
    async fn reopening_rearms_history_for_previously_live_text() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use zeron_sync::chat_client::ChatDocSink;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store.clone(),
            DocHostConfig {
                device_id: "viewer".into(),
                default_harness: zeron_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("reopen").unwrap();
        let sink = crate::chat2_host::EngineChatSink::new(&handle.doc_arc(), store, "reopen")
            .with_handle(Arc::downgrade(&handle));
        let source = zeron_doc::SessionDoc::init("reopen").unwrap();
        let mut writer = zeron_doc::SegmentWriter::begin(&source, "reply", "host", 0).unwrap();
        let part = |text: &str| zeron_doc::MessagePart::Text {
            id: "body".into(),
            text: text.into(),
        };
        let mut stream = doc_messages_stream(handle.watch_messages(), handle.doc_arc(), Default::default());
        stream.next().await.unwrap();
        writer.sync(&[part("live")]).unwrap();
        sink.apply_row(&source.export_snapshot().unwrap(), 1);
        let _: serde_json::Value =
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap();
        drop(stream);
        // No unwatched commit clears provenance before the new attach.
        let mut stream = doc_messages_stream(handle.watch_messages(), handle.doc_arc(), Default::default());
        stream.next().await.unwrap();
        writer.sync(&[part("live plus recovered")]).unwrap();
        sink.apply_replay_row(&source.export_snapshot().unwrap(), 2);
        let update: zeron_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            update.replay_baseline.unwrap().entries["reply"]["body"],
            "live plus recovered".len()
        );
        host.shutdown_workers().await;
    }

    /// A long reply's calls arriving and finishing: a watcher that asked for
    /// part patches gets the changed calls alone; one that didn't, the reply
    /// whole as ever. Both end with the same transcript.
    #[tokio::test]
    async fn part_patches_carry_a_reply_s_changed_calls_alone_when_asked_for() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use zeron_sync::chat_client::ChatDocSink;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store.clone(),
            DocHostConfig {
                device_id: "viewer".into(),
                default_harness: zeron_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("parts").unwrap();
        let sink = crate::chat2_host::EngineChatSink::new(&handle.doc_arc(), store, "parts")
            .with_handle(Arc::downgrade(&handle));
        let source = zeron_doc::SessionDoc::init("parts").unwrap();
        let mut writer = zeron_doc::SegmentWriter::begin(&source, "reply", "host", 0).unwrap();
        let call = |i: usize, output: Option<&str>| -> zeron_doc::MessagePart {
            serde_json::from_value(serde_json::json!({
                "kind": "tool", "id": format!("t{i}"),
                "call": { "kind": "exec", "command": format!("echo {i}") },
                "resolved": output.is_some(), "output": output,
            }))
            .unwrap()
        };
        let mut calls: Vec<_> = (0..40).map(|i| call(i, Some("ok"))).collect();
        calls.push(call(40, None));
        writer.sync(&calls).unwrap();
        sink.apply_row(&source.export_snapshot().unwrap(), 1);
        let options = zeron_doc::DiffOptions { part_patches: true };
        let mut patched = doc_messages_stream(handle.watch_messages(), handle.doc_arc(), options);
        let mut whole = doc_messages_stream(handle.watch_messages(), handle.doc_arc(), Default::default());
        async fn next(stream: &mut BoxStream<'static, serde_json::Value>) -> serde_json::Value {
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap()
        }
        let read = |value: serde_json::Value| serde_json::from_value::<zeron_doc::TranscriptUpdate>(value).unwrap();
        let (mut a, mut b) = (vec![], vec![]);
        zeron_doc::apply_transcript_frame(&mut a, read(next(&mut patched).await).frame).unwrap();
        zeron_doc::apply_transcript_frame(&mut b, read(next(&mut whole).await).frame).unwrap();
        // The call in flight finishes, and the next arrives.
        calls[40] = call(40, Some("done"));
        calls.push(call(41, None));
        writer.sync(&calls).unwrap();
        sink.apply_row(&source.export_snapshot().unwrap(), 2);
        let value = next(&mut patched).await;
        assert!(value.get("upsert").is_none_or(|u| u.as_array().is_some_and(Vec::is_empty)), "{value}");
        let ids: Vec<_> = value["parts"].as_array().unwrap().iter().map(|p| p["part"]["id"].as_str().unwrap().to_owned()).collect();
        assert_eq!(ids, ["t40", "t41"]);
        zeron_doc::apply_transcript_frame(&mut a, read(value).frame).unwrap();
        let value = next(&mut whole).await;
        assert!(value.get("parts").is_none(), "{value}");
        assert_eq!(value["upsert"].as_array().map(Vec::len), Some(1));
        zeron_doc::apply_transcript_frame(&mut b, read(value).frame).unwrap();
        assert_eq!(a, b);
        assert_eq!(a[0].parts.len(), 42);
        host.shutdown_workers().await;
    }

    #[tokio::test]
    async fn context_only_commits_reach_remote_watch_and_reconnect() {
        let host = zeron_doc::SessionDoc::init("context-chat").unwrap();
        host.update_context_usage(Some(42000), Some(200000))
            .unwrap();
        // The viewing engine reads a replicated document, with no harness process.
        let remote = Arc::new(zeron_doc::SessionDoc::from_doc(loro::LoroDoc::new()));
        remote
            .doc()
            .import(&host.export_snapshot().unwrap())
            .unwrap();
        let (tx, rx) = watch::channel(crate::doc_host::TranscriptSnapshot::default());
        let mut stream = doc_messages_stream(rx, remote.clone(), Default::default());
        let first = stream.next().await.unwrap();
        assert_eq!(first["contextUsage"]["tokens"], 42000);
        assert!(first.get("reset").is_some());
        let version = host.doc().oplog_vv();
        host.update_context_usage(Some(0), None).unwrap();
        remote
            .doc()
            .import(
                &host
                    .doc()
                    .export(loro::ExportMode::updates(&version))
                    .unwrap(),
            )
            .unwrap();
        tx.send_replace(crate::doc_host::TranscriptSnapshot::default());
        let update = tokio::time::timeout(std::time::Duration::from_secs(1), stream.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(update["contextUsage"]["tokens"], 0);
        assert_eq!(update["contextUsage"]["window"], 200000);
        let mut reconnect = doc_messages_stream(tx.subscribe(), remote.clone(), Default::default());
        assert_eq!(
            reconnect.next().await.unwrap()["contextUsage"],
            update["contextUsage"]
        );
        remote.clear_context_usage().unwrap();
        tx.send_replace(crate::doc_host::TranscriptSnapshot::default());
        assert!(stream.next().await.unwrap()["contextUsage"].is_null());
    }
}

/// A chat opened while its doc is cold (not in the warm set, or its read
/// cache let go): the first `WatchDocMessages` frame comes from the doc's
/// newest entries, not from reading all of them.
#[cfg(test)]
mod cold_open_tests {
    use super::*;
    use crate::doc_host::{DocHost, DocHostConfig};
    use futures::StreamExt;
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use zeron_doc::{MessagePart, MessageRole, MessageStatus, SessionDoc, SessionMessageEntry};

    /// Words for a synthetic chat: varied enough not to compress away.
    struct Words(u64);
    impl Words {
        const VOCAB: &'static [&'static str] = &[
            "the", "engine", "reads", "a", "chat", "document", "snapshot", "loro", "entry", "part",
            "tool", "output", "transcript", "frame", "tail", "known", "since", "cold", "warm",
            "cache", "import", "list", "container", "deep", "value", "json", "serialize", "hash",
            "order", "count", "delta", "upsert", "remove", "append", "reply", "assistant", "user",
            "prompt", "reasoning", "command", "cargo", "test", "build", "release", "window",
            "viewport", "skeleton", "latency", "milliseconds", "budget", "thread", "blocking",
        ];
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn text(&mut self, bytes: usize) -> String {
            let mut out = String::with_capacity(bytes + 16);
            while out.len() < bytes {
                let word = Self::VOCAB[(self.next() % Self::VOCAB.len() as u64) as usize];
                out.push_str(word);
                // A number now and then: real text doesn't repeat this much.
                if self.next().is_multiple_of(5) {
                    out.push_str(&format!("{}", self.next() % 100_000));
                }
                out.push(if self.next().is_multiple_of(11) { '\n' } else { ' ' });
            }
            out
        }
    }

    /// One turn's worth: a prompt, or a reply with thinking, words and calls
    /// (~7 KB), as real chats hold them.
    fn synthetic_entry(i: usize, words: &mut Words) -> SessionMessageEntry {
        let id = format!("e{i:06}");
        if i.is_multiple_of(2) {
            return SessionMessageEntry {
                id: id.clone(),
                role: MessageRole::User,
                parts: vec![MessagePart::Text { id: format!("{id}-t"), text: words.text(300) }],
                created_at: i as i64,
                device_id: "host".into(),
                status: Some(MessageStatus::Complete),
                continuation_of: None,
                duration_ms: None,
            };
        }
        let mut parts = vec![MessagePart::Reasoning { id: format!("{id}-r"), text: words.text(900) }];
        parts.push(MessagePart::Text { id: format!("{id}-t0"), text: words.text(1200) });
        for call in 0..6 {
            parts.push(
                serde_json::from_value(serde_json::json!({
                    "kind": "tool",
                    "id": format!("{id}-c{call}"),
                    "call": { "kind": "exec", "command": words.text(60) },
                    "resolved": true,
                    "output": words.text(600),
                }))
                .unwrap(),
            );
        }
        parts.push(MessagePart::Text { id: format!("{id}-t1"), text: words.text(800) });
        SessionMessageEntry {
            id,
            role: MessageRole::Assistant,
            parts,
            created_at: i as i64,
            device_id: "host".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: Some(1_000),
        }
    }

    /// A chat of `entries` entries, stored as the engine stores one (a
    /// chat2 snapshot), so a host opens it cold.
    fn store_synthetic_chat(store: &zeron_sync::DocsStore, chat_id: &str, entries: usize) -> usize {
        let doc = SessionDoc::init(chat_id).unwrap();
        let mut words = Words(0x9e37_79b9_7f4a_7c15);
        for i in 0..entries {
            doc.push_message(&synthetic_entry(i, &mut words)).unwrap();
        }
        let bytes = doc.export_snapshot().unwrap();
        store
            .save_snapshot_with_cursor(chat_id, &bytes, 0, crate::chat2_host::CHAT2_DOC_EPOCH)
            .unwrap();
        bytes.len()
    }

    fn new_host(store: &Arc<zeron_sync::DocsStore>) -> DocHost {
        DocHost::new(
            store.clone(),
            DocHostConfig {
                device_id: "viewer".into(),
                default_harness: zeron_proto::HarnessId::Mock,
                edge: None,
            },
        )
    }

    /// What a reader holding these entries says it holds.
    fn known_of(entries: &[serde_json::Value]) -> Vec<(String, u64)> {
        entries
            .iter()
            .map(|e| (e["id"].as_str().unwrap().to_owned(), zeron_doc::entry_sum(e)))
            .collect()
    }

    /// The transcript as a reader of the whole of it gets it.
    async fn whole_transcript(store: &Arc<zeron_sync::DocsStore>, chat: &str) -> Vec<serde_json::Value> {
        let host = new_host(store);
        let handle = host.open(chat).unwrap();
        let rx = handle.watch_messages();
        let entries = rx.borrow().entries.clone();
        drop(rx);
        drop(handle);
        host.shutdown_workers().await;
        entries.iter().map(|e| serde_json::to_value(&**e).unwrap()).collect()
    }

    /// A reader holding a long chat's rows opens it cold: what changed among
    /// its newest entries comes first, without waiting on the whole read;
    /// then `since` from the rows as it then holds them, then live deltas.
    /// Its rows end as the transcript.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_reader_holding_rows_gets_a_cold_chats_newest_changes_first() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path()).unwrap());
        let chat = "long";
        assert!(store_synthetic_chat(&store, chat, 400) > 1 << 20);
        let whole: Vec<SessionMessageEntry> = whole_transcript(&store, chat)
            .await
            .into_iter()
            .map(|e| serde_json::from_value(e).unwrap())
            .collect();
        let n = whole.len();
        // What the reader holds: all but the newest three, two of them as
        // they were before a change (an old reply, one among the newest).
        let mut held = whole[..n - 3].to_vec();
        for at in [11, n - 5] {
            assert!(held[at].parts.len() > 1, "a reply");
            held[at].parts.truncate(1);
        }
        let known: Vec<(String, u64)> =
            held.iter().map(|e| (e.id.clone(), zeron_doc::entry_sum_of(e))).collect();

        let host = new_host(&store);
        let handle = host.open(chat).unwrap();
        // The whole read held up: the first frame mustn't wait on it.
        let blocked = handle.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let blocker = std::thread::spawn(move || {
            blocked.import_transcript(|| {
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
        });
        locked_rx.recv().unwrap();
        let options = zeron_doc::DiffOptions { part_patches: true };
        let mut stream = tokio::time::timeout(
            Duration::from_secs(5),
            since_doc_messages_stream(host.clone(), chat.into(), options, known.clone()),
        )
        .await
        .expect("the first frame mustn't wait on the whole read")
        .unwrap();
        let preview = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("the first frame mustn't wait on the whole read")
            .unwrap();
        release_tx.send(()).unwrap();
        blocker.join().unwrap();
        assert_eq!(preview["historyPending"], true);
        assert!(preview.get("since").is_none());
        let ids: Vec<&str> =
            preview["reset"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap()).collect();
        let newest: Vec<&str> = [n - 5, n - 3, n - 2, n - 1].iter().map(|&i| whole[i].id.as_str()).collect();
        assert_eq!(ids, newest, "of the newest entries, only what changed");
        // As the app takes an opening tail into rows it holds.
        let mut rows = held.clone();
        for entry in preview["reset"].as_array().unwrap() {
            let entry: SessionMessageEntry = serde_json::from_value(entry.clone()).unwrap();
            match rows.iter_mut().find(|e| e.id == entry.id) {
                Some(row) => *row = entry,
                None => rows.push(entry),
            }
        }
        // Then what changed since, from those rows.
        let since = stream.next().await.unwrap();
        assert_eq!(since["since"], true);
        let upserts: Vec<&str> =
            since["upsert"].as_array().unwrap().iter().map(|u| u["entry"]["id"].as_str().unwrap()).collect();
        assert_eq!(upserts, [whole[11].id.as_str()], "the older change, nothing of the tail again");
        let order = since["orderSum"].as_u64();
        let update: zeron_doc::TranscriptUpdate = serde_json::from_value(since).unwrap();
        zeron_doc::apply_transcript_frame(&mut rows, update.frame).unwrap();
        assert_eq!(rows, whole);
        assert_eq!(order, Some(zeron_doc::order_sum(rows.iter().map(|e| e.id.as_str()))));
        // Then live changes, as deltas.
        handle.write_user_message("live", "after", 1).unwrap();
        let live = tokio::time::timeout(Duration::from_secs(5), stream.next()).await.unwrap().unwrap();
        let update: zeron_doc::TranscriptUpdate = serde_json::from_value(live).unwrap();
        zeron_doc::apply_transcript_frame(&mut rows, update.frame).unwrap();
        assert_eq!(rows.len(), n + 1);
        assert_eq!(rows.last().unwrap().id, "live");
        drop(stream);

        // Nothing among the newest entries changed: the `since` frame alone.
        let mut known: Vec<(String, u64)> =
            rows.iter().map(|e| (e.id.clone(), zeron_doc::entry_sum_of(e))).collect();
        known[11].1 = 0;
        let mut again = since_doc_messages_stream(host.clone(), chat.into(), options, known).await.unwrap();
        let first = again.next().await.unwrap();
        assert_eq!(first["since"], true);
        assert!(first.get("historyPending").is_none());
        assert_eq!(first["upsert"][0]["entry"]["id"], whole[11].id.as_str());
        drop(again);
        drop(handle);
        host.shutdown_workers().await;
    }

    fn median(mut v: Vec<Duration>) -> Duration {
        v.sort();
        v[v.len() / 2]
    }

    /// Time from a `WatchDocMessages` request to its first frame (and to
    /// the whole history) for a cold doc: (a) the opening tail, no `known`;
    /// (b) `known` all but the newest few entries; and (b) again on the doc
    /// warm. Each frame is serialized as the RPC layer would. Run with:
    /// `cargo test --release -p zeron-engine --lib cold_open_first_frame -- --ignored --nocapture`
    /// (`ZERON_COLD_OPEN_ENTRIES=4000,20000` for other sizes).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "benchmark: builds tens of MB of chat"]
    async fn cold_open_first_frame_bench() {
        const RUNS: usize = 7;
        let sizes: Vec<usize> = std::env::var("ZERON_COLD_OPEN_ENTRIES")
            .ok()
            .map(|v| v.split(',').map(|n| n.parse().unwrap()).collect())
            .unwrap_or_else(|| vec![4_000, 20_000]);
        for entries in sizes {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(zeron_sync::DocsStore::open(dir.path()).unwrap());
            let chat = "bench";
            let built = Instant::now();
            let snapshot = store_synthetic_chat(&store, chat, entries);
            // The reader's rows: all but the newest three entries.
            let whole = whole_transcript(&store, chat).await;
            let json_bytes: usize = whole.iter().map(|e| e.to_string().len()).sum();
            let known = known_of(&whole[..whole.len() - 3]);
            eprintln!(
                "\n{entries} entries: snapshot {:.1} MB, transcript JSON {:.1} MB (built in {:.1?})",
                snapshot as f64 / 1e6,
                json_bytes as f64 / 1e6,
                built.elapsed()
            );
            // What any first frame waits on: the doc's snapshot loaded and imported.
            let mut opens = Vec::new();
            for _ in 0..RUNS {
                let host = new_host(&store);
                let start = Instant::now();
                let handle = tokio::task::spawn_blocking({
                    let host = host.clone();
                    move || host.open(chat).unwrap()
                })
                .await
                .unwrap();
                opens.push(start.elapsed());
                drop(handle);
                host.shutdown_workers().await;
            }
            eprintln!("  open alone (load + import)  {:>8.1?}", median(opens));
            let mut results = Vec::new();
            for scenario in ["(a) opening tail, cold", "(b) known, cold", "(b) known, warm"] {
                let (mut first, mut rest, mut bytes) = (Vec::new(), Vec::new(), (0, 0));
                for _ in 0..RUNS {
                    let host = new_host(&store);
                    let options = zeron_doc::DiffOptions { part_patches: true };
                    if scenario.ends_with("warm") {
                        // Viewed a moment ago: open, its reader gone, its
                        // read cache kept.
                        let mut viewed =
                            since_doc_messages_stream(host.clone(), chat.into(), options, known.clone())
                                .await
                                .unwrap();
                        while let Some(frame) = viewed.next().await {
                            if frame.get("historyPending").is_none() {
                                break;
                            }
                        }
                    }
                    let start = Instant::now();
                    let mut stream = if scenario.starts_with("(a)") {
                        opening_doc_messages_stream(host.clone(), chat.into(), options).await.unwrap()
                    } else {
                        since_doc_messages_stream(host.clone(), chat.into(), options, known.clone())
                            .await
                            .unwrap()
                    };
                    let frame = stream.next().await.unwrap();
                    bytes.0 = serde_json::to_vec(&frame).unwrap().len();
                    first.push(start.elapsed());
                    // The whole history: (a)'s full reset, (b)'s `since`.
                    if frame.get("historyPending").is_some() {
                        let frame = stream.next().await.unwrap();
                        bytes.1 = serde_json::to_vec(&frame).unwrap().len();
                    }
                    rest.push(start.elapsed());
                    drop(stream);
                    host.shutdown_workers().await;
                }
                results.push((scenario, median(first), median(rest), bytes));
            }
            for (scenario, first, rest, (first_bytes, rest_bytes)) in results {
                eprintln!(
                    "  {scenario:<24} first frame {first:>8.1?} ({first_bytes} B)   whole history {rest:>8.1?} ({rest_bytes} B)"
                );
            }
        }
    }
}
