mod cloud;
pub(crate) mod companions;
mod files;
pub use files::*;
mod links;
pub use links::*;
mod providers;
pub use providers::UsageWindowInfo;
mod session;
mod voice;
pub use voice::*;
mod types;

use std::sync::Arc;

use zeron_client as zc;

pub use cloud::*;
pub use session::*;
pub use types::*;

#[uniffi::export(with_foreign)]
pub trait ClientListener: Send + Sync {
    fn on_event(&self, event: ClientEvent);
}

struct ListenerBridge(Arc<dyn ClientListener>);

impl zc::ClientListener for ListenerBridge {
    fn on_event(&self, event: zc::ClientEvent) {
        self.0.on_event(event.into());
    }
}

#[uniffi::export(with_foreign)]
pub trait UploadProgress: Send + Sync {
    fn on_progress(&self, fraction: f64);
}

async fn on_runtime<T, F>(fut: F) -> CoreResult<T>
where
    F: std::future::Future<Output = Result<T, zc::ClientError>> + Send + 'static,
    T: Send + 'static,
{
    zc::runtime::run(fut).await.map_err(Into::into)
}

#[derive(uniffi::Object)]
pub struct CoreClient {
    pub(crate) client: zc::Client,
}

#[allow(dead_code)]
impl CoreClient {
    pub fn client(&self) -> &zc::Client {
        &self.client
    }

    pub fn session_handle(&self, chat_id: &str) -> Option<zc::SessionHandle> {
        self.client.open_session(chat_id).ok()
    }
}

#[uniffi::export]
impl CoreClient {
    #[uniffi::constructor]
    pub fn new(
        config: CoreConfig,
        credentials: Credentials,
        listener: Arc<dyn ClientListener>,
    ) -> CoreResult<Arc<Self>> {
        let client = zc::Client::new(
            config.into(),
            credentials.into(),
            Arc::new(ListenerBridge(listener)),
        )?;
        Ok(Arc::new(Self { client }))
    }

    pub fn is_demo(&self) -> bool {
        self.client.is_demo()
    }

    pub fn device_id(&self) -> String {
        self.client.device_id().to_owned()
    }

    pub fn user_id(&self) -> String {
        self.client.user_id().to_owned()
    }

    pub fn org_id(&self) -> String {
        self.client.org_id().to_owned()
    }

    pub fn shutdown(&self) {
        self.client.shutdown();
    }

    pub fn update_tokens(&self, tokens: AuthTokens) {
        self.client.update_tokens(tokens.into());
    }

    pub fn workspace_revision(&self) -> u64 {
        self.client.workspace().revision
    }

    pub fn workspace(&self) -> WorkspaceSnapshot {
        (&*self.client.workspace()).into()
    }

    pub fn front_page(&self) -> FrontPage {
        (&self.client.workspace().front).into()
    }

    pub fn projects(&self) -> Vec<ProjectView> {
        self.client
            .workspace()
            .projects
            .iter()
            .map(Into::into)
            .collect()
    }

    pub fn project(&self, space_id: String) -> Option<ProjectView> {
        self.client.workspace().project(&space_id).map(Into::into)
    }

    pub fn projectless_sessions(&self) -> Vec<SessionRow> {
        rows(&self.client.workspace().projectless)
    }

    pub fn pull_requests(&self) -> PullRequestGroups {
        (&self.client.workspace().pull_requests).into()
    }

    pub fn archived_sessions(&self) -> Vec<SessionRow> {
        rows(&self.client.workspace().archived)
    }

    pub fn devices(&self) -> Vec<DeviceView> {
        self.client
            .workspace()
            .devices
            .iter()
            .map(Into::into)
            .collect()
    }

    pub fn execution_devices(&self) -> Vec<DeviceView> {
        self.client
            .workspace()
            .execution_devices()
            .iter()
            .map(Into::into)
            .collect()
    }

    pub fn session_row(&self, chat_id: String) -> Option<SessionRow> {
        self.client
            .workspace()
            .session(&chat_id)
            .map(|r| (&**r).into())
    }

    pub fn child_sessions(&self, parent_id: String) -> Vec<SessionRow> {
        rows(self.client.workspace().children(&parent_id))
    }

    pub fn session_config(&self, chat_id: String) -> Option<ChatConfig> {
        self.client
            .session_config(&chat_id)
            .as_ref()
            .map(Into::into)
    }

    pub fn search(&self, query: String, limit: u32) -> Vec<SearchHit> {
        self.client
            .search(&query, limit as usize)
            .iter()
            .map(Into::into)
            .collect()
    }

    pub fn connectivity(&self) -> Connectivity {
        self.client.connectivity().into()
    }

    pub fn create_session(&self, new_session: NewSession) -> CoreResult<String> {
        Ok(self.client.create_session(new_session.try_into()?)?)
    }

    pub fn archive_session(&self, chat_id: String) -> CoreResult<()> {
        Ok(self.client.archive_session(&chat_id)?)
    }

    pub fn unarchive_session(&self, chat_id: String) -> CoreResult<()> {
        Ok(self.client.unarchive_session(&chat_id)?)
    }

    pub fn sleep_session(&self, chat_id: String, until_ms: Option<i64>) -> CoreResult<()> {
        Ok(self.client.sleep_session(&chat_id, until_ms)?)
    }

    pub async fn stop_waiting(&self, chat_id: String) -> CoreResult<bool> {
        let client = self.client.clone();
        on_runtime(async move { client.stop_waiting(&chat_id).await }).await
    }

    pub fn rename_session(&self, chat_id: String, title: String) -> CoreResult<()> {
        Ok(self.client.rename_session(&chat_id, &title)?)
    }

    pub fn mark_seen(&self, chat_id: String) {
        self.client.mark_seen(&chat_id);
    }

    pub fn set_session_config(&self, chat_id: String, config: ChatConfig) -> CoreResult<()> {
        let mut config: zc::ChatConfig = config.try_into()?;
        if let Some(current) = self.client.session_config(&chat_id) {
            config.access = current.access;
            config.plan = current.plan;
        }
        Ok(self.client.set_session_config(&chat_id, &config)?)
    }

    pub fn delete_session(&self, chat_id: String) -> CoreResult<()> {
        Ok(self.client.delete_session(&chat_id)?)
    }

    pub fn pin_session(&self, chat_id: String) -> CoreResult<()> {
        Ok(self.client.pin_session(&chat_id)?)
    }

    pub fn pin_session_at(
        &self,
        chat_id: String,
        after: Option<String>,
        before: Option<String>,
    ) -> CoreResult<()> {
        Ok(self.client.pin_session_at(&chat_id, after, before)?)
    }

    pub fn unpin_session(&self, chat_id: String) -> CoreResult<()> {
        Ok(self.client.unpin_session(&chat_id)?)
    }

    pub fn move_pin(
        &self,
        chat_id: String,
        after: Option<String>,
        before: Option<String>,
    ) -> CoreResult<()> {
        Ok(self.client.move_pin(&chat_id, after, before)?)
    }

    pub fn create_section(&self, name: String) -> CoreResult<String> {
        Ok(self.client.create_section(&name)?)
    }

    pub fn rename_section(&self, section_id: String, name: String) -> CoreResult<()> {
        Ok(self.client.rename_section(&section_id, &name)?)
    }

    pub fn delete_section(&self, section_id: String) -> CoreResult<()> {
        Ok(self.client.delete_section(&section_id)?)
    }

    pub fn set_section_collapsed(&self, section_id: String, collapsed: bool) -> CoreResult<()> {
        Ok(self.client.set_section_collapsed(&section_id, collapsed)?)
    }

    pub fn assign_section(&self, chat_id: String, section_id: Option<String>) -> CoreResult<()> {
        Ok(self.client.assign_section(&chat_id, section_id)?)
    }

    pub fn place_session(
        &self,
        chat_id: String,
        section_id: Option<String>,
        after: Option<String>,
        before: Option<String>,
    ) -> CoreResult<()> {
        Ok(self
            .client
            .place_session(&chat_id, section_id, after, before)?)
    }

    pub async fn create_project(
        &self,
        device_id: String,
        path: String,
        git_detected: bool,
    ) -> CoreResult<String> {
        let client = self.client.clone();
        on_runtime(async move { client.create_project(&device_id, &path, git_detected).await })
            .await
    }

    pub fn rename_project(&self, space_id: String, name: Option<String>) -> CoreResult<()> {
        Ok(self.client.rename_project(&space_id, name.as_deref())?)
    }

    pub fn delete_project(&self, space_id: String) -> CoreResult<()> {
        Ok(self.client.delete_project(&space_id)?)
    }

    pub async fn switch_session_ref(&self, chat_id: String, reference: RepoRef) -> CoreResult<()> {
        let client = self.client.clone();
        on_runtime(async move { client.switch_session_ref(&chat_id, reference.into()).await }).await
    }

    pub fn open_session(&self, chat_id: String) -> CoreResult<Arc<SessionHandle>> {
        Ok(SessionHandle::new(self.client.open_session(&chat_id)?))
    }

    pub fn session(&self, chat_id: String) -> Option<Arc<SessionHandle>> {
        self.client.session(&chat_id).map(SessionHandle::new)
    }

    pub fn close_session(&self, chat_id: String) {
        self.client.close_session(&chat_id);
    }

    pub fn preload_sessions(&self) {
        self.client.preload_sessions();
    }

    pub async fn list_harnesses(&self, device_id: String) -> Vec<HarnessInfo> {
        let client = self.client.clone();
        on_runtime(async move { Ok(client.list_harnesses(&device_id).await) })
            .await
            .unwrap_or_else(|_| zc::catalog::fallback_harnesses())
            .into_iter()
            .map(Into::into)
            .collect()
    }

    pub async fn list_models(&self, device_id: String, harness: String) -> Vec<ModelInfo> {
        let client = self.client.clone();
        let fallback = harness.clone();
        on_runtime(async move { Ok(client.list_models(&device_id, &harness).await) })
            .await
            .unwrap_or_else(|_| zc::catalog::fallback_models(&fallback))
            .into_iter()
            .map(Into::into)
            .collect()
    }

    pub async fn cloud_models(&self, harness: String) -> Vec<ModelInfo> {
        let client = self.client.clone();
        let fallback = harness.clone();
        on_runtime(async move { Ok(client.cloud_models(&harness).await) })
            .await
            .unwrap_or_else(|_| zc::catalog::fallback_models(&fallback))
            .into_iter()
            .map(Into::into)
            .collect()
    }

    pub async fn register_push_target(
        &self,
        token: String,
        environment: String,
        prefs: PushPrefs,
    ) -> CoreResult<()> {
        let client = self.client.clone();
        on_runtime(async move {
            client
                .register_push_target(
                    &token,
                    &environment,
                    zc::PushPrefs { done: prefs.done, input: prefs.input, failed: prefs.failed },
                )
                .await
        })
        .await
    }

    pub async fn unregister_push_target(&self) -> CoreResult<()> {
        let client = self.client.clone();
        on_runtime(async move { client.unregister_push_target().await }).await
    }

    pub async fn list_refs(
        &self,
        device_id: String,
        repo_path: String,
    ) -> CoreResult<Vec<RepoRef>> {
        let client = self.client.clone();
        let refs =
            on_runtime(async move { client.list_refs(&device_id, &repo_path).await }).await?;
        Ok(refs.into_iter().map(Into::into).collect())
    }

    pub async fn search_files(
        &self,
        device_id: String,
        chat_id: Option<String>,
        space_id: Option<String>,
        query: String,
    ) -> CoreResult<Vec<FileMatch>> {
        let client = self.client.clone();
        let files = on_runtime(async move { client.search_files(&device_id, chat_id, space_id, &query).await }).await?;
        Ok(files
            .into_iter()
            .map(|f| FileMatch {
                path: f.path,
                is_dir: f.is_dir,
            })
            .collect())
    }

    pub async fn list_folders(
        &self,
        device_id: String,
        path: Option<String>,
    ) -> CoreResult<FolderListing> {
        let client = self.client.clone();
        Ok(
            on_runtime(async move { client.list_folders(&device_id, path).await })
                .await?
                .into(),
        )
    }

    pub async fn switch_ref(
        &self,
        device_id: String,
        repo_path: String,
        ref_name: String,
    ) -> CoreResult<()> {
        let client = self.client.clone();
        on_runtime(async move { client.switch_ref(&device_id, &repo_path, &ref_name).await }).await
    }

    pub async fn create_worktree(
        &self,
        device_id: String,
        space_id: String,
        repo_path: String,
        base: String,
    ) -> CoreResult<String> {
        let client = self.client.clone();
        on_runtime(async move {
            client
                .create_worktree(&device_id, &space_id, &repo_path, &base)
                .await
        })
        .await
    }

    pub async fn upload_attachment(
        &self,
        device_id: String,
        name: String,
        data: Vec<u8>,
        progress: Option<Arc<dyn UploadProgress>>,
    ) -> CoreResult<String> {
        let client = self.client.clone();
        let progress: Option<zc::rpc::ProgressFn> = progress
            .map(|p| Arc::new(move |fraction: f64| p.on_progress(fraction)) as zc::rpc::ProgressFn);
        on_runtime(async move {
            client
                .upload_attachment(&device_id, &name, data, progress)
                .await
        })
        .await
    }

    pub async fn read_attachment(&self, device_id: String, path: String) -> CoreResult<Vec<u8>> {
        let client = self.client.clone();
        let bytes =
            on_runtime(async move { client.read_attachment(&device_id, &path).await }).await?;
        Ok(bytes.as_ref().clone())
    }

    pub fn set_network_online(&self, online: bool) {
        self.client.set_network_online(online);
    }

    pub fn network_path_changed(&self) {
        self.client.network_path_changed();
    }

    pub fn warm_direct(&self, chat_id: String) {
        self.client.warm_direct(&chat_id);
    }

    /// Rewrite a reply's `localhost:<port>` link (plan §16.7) to the preview
    /// service of the device hosting `chat_id`: the target the in-app preview
    /// webview loads, proxied by this phone's CONNECT listener. The error
    /// says why it cannot open (no such service / device offline / no direct
    /// path or proxy).
    pub fn preview_target(
        &self,
        chat_id: String,
        url: String,
    ) -> Result<PreviewTarget, PreviewError> {
        self.client
            .preview_target(&chat_id, &url)
            .map(Into::into)
            .map_err(Into::into)
    }

    /// Direct-path preview failures counted on this phone: a P2P connection
    /// that could not be made, or a link that died under open streams or
    /// tunnels (counted once per dead link, not once per stream) — input to the relay/TURN decision
    /// (plan §11). On-device only; nothing is sent anywhere.
    pub fn preview_network_failures(&self) -> u64 {
        self.client.preview_network_failures()
    }

    pub fn on_foreground(&self) {
        self.client.on_foreground();
    }

    pub fn on_background(&self) {
        self.client.on_background();
    }

    pub fn on_background_idle(&self) {
        self.client.on_background_idle();
    }
}

#[uniffi::export]
pub fn auth_production_edge_url() -> String {
    zc::auth::PRODUCTION_EDGE_URL.to_owned()
}

#[uniffi::export]
pub fn auth_callback_scheme() -> String {
    zc::auth::CALLBACK_SCHEME.to_owned()
}

#[uniffi::export]
pub fn workos_authorize_url(state: String) -> String {
    zc::auth::workos_authorize_url(&state)
}

#[uniffi::export]
pub fn parse_auth_callback(url: String) -> Option<AuthCallback> {
    zc::auth::parse_auth_callback(&url).map(Into::into)
}

#[uniffi::export]
pub async fn auth_exchange_code(edge_url: String, code: String) -> CoreResult<AuthExchange> {
    let exchange = zc::auth::exchange_code(&edge_url, &code).await?;
    Ok(AuthExchange {
        user: exchange.user.into(),
        tokens: exchange.tokens.into(),
    })
}

#[uniffi::export]
pub async fn auth_list_orgs(edge_url: String, access_token: String) -> CoreResult<Vec<AuthOrg>> {
    Ok(zc::auth::list_orgs(&edge_url, &access_token)
        .await?
        .into_iter()
        .map(Into::into)
        .collect())
}

#[uniffi::export]
pub async fn auth_refresh(
    edge_url: String,
    refresh_token: String,
    organization_id: Option<String>,
) -> CoreResult<AuthTokens> {
    Ok(
        zc::auth::refresh(&edge_url, &refresh_token, organization_id.as_deref())
            .await?
            .into(),
    )
}

#[uniffi::export]
pub fn jwt_expiry(jwt: String) -> Option<i64> {
    zc::auth::jwt_expiry(&jwt)
}

#[uniffi::export]
pub fn fallback_harnesses() -> Vec<HarnessInfo> {
    zc::catalog::fallback_harnesses()
        .into_iter()
        .map(Into::into)
        .collect()
}

#[uniffi::export]
pub fn fallback_models(harness: String) -> Vec<ModelInfo> {
    zc::catalog::fallback_models(&harness)
        .into_iter()
        .map(Into::into)
        .collect()
}

#[uniffi::export]
pub fn harness_label(harness: String) -> String {
    zc::catalog::harness_label(&harness)
}

#[uniffi::export]
pub fn model_label(harness: String, model: String) -> String {
    zc::catalog::model_label(&harness, &model)
}

#[uniffi::export]
pub fn reasoning_label(level: String) -> String {
    zc::catalog::reasoning_label(&level)
}

#[uniffi::export]
pub fn relative_time_label(at_ms: i64, now_ms: i64) -> String {
    zc::relative_time_label(at_ms, now_ms)
}

#[uniffi::export]
pub fn project_color_index(space_path: String) -> u32 {
    zc::project_color_index(&space_path)
}

#[uniffi::export]
pub fn project_color_count() -> u32 {
    zc::workspace::PROJECT_COLOR_COUNT
}

#[uniffi::export]
pub fn parse_user_message(content: String) -> ParsedUserMessage {
    zc::attachments::parse_user_message(&content).into()
}

#[uniffi::export]
pub fn max_attachment_bytes() -> u64 {
    zc::attachments::MAX_ATTACHMENT_BYTES as u64
}
