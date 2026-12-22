use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use zeron_harness::{Harness, HarnessError, mock::MockHarness};
use zeron_proto::{AccessMode, AgentEvent, DoneStatus, HarnessId, ReasoningLevel, SteeringMode};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessDescriptor {
    pub id: HarnessId,
    pub name: String,
    pub supports_steering: bool,
    pub steering_mode: SteeringMode,
    pub reasoning_levels: Vec<ReasoningLevel>,
    #[serde(default = "default_installed")]
    pub installed: bool,
    #[serde(default)]
    pub can_install: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub access_modes: Vec<AccessMode>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_plan: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub probe_inconclusive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_retry_after_ms: Option<u64>,
}

impl HarnessDescriptor {
    pub fn steers_mid_turn(&self) -> bool {
        self.supports_steering && self.steering_mode == SteeringMode::StepBoundary
    }
}

fn default_installed() -> bool {
    true
}

fn auto_enabled(id: HarnessId) -> bool {
    id != HarnessId::Mock
}

pub fn descriptor_enabled(descriptor: &HarnessDescriptor) -> bool {
    descriptor
        .enabled
        .unwrap_or_else(|| descriptor.installed && auto_enabled(descriptor.id))
}

fn describe(harness: &dyn Harness) -> HarnessDescriptor {
    HarnessDescriptor {
        id: harness.id(),
        name: harness.display_name().to_string(),
        supports_steering: harness.supports_steering(),
        steering_mode: harness.steering_mode(),
        reasoning_levels: harness.reasoning_levels().to_vec(),
        installed: harness.installed(),
        can_install: false,
        enabled: None,
        access_modes: harness.access_modes().to_vec(),
        supports_plan: harness.supports_plan(),
        icon: None,
        probe_inconclusive: false,
        probe_retry_after_ms: None,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct HarnessPrefsFile {
    disabled: Vec<HarnessId>,
    titles: TitleSettings,
    native_subagents_off: Vec<HarnessId>,
    code_mode_on: Vec<HarnessId>,
    zeron_mcp_only_on: Vec<HarnessId>,
    #[serde(skip_serializing)]
    enabled: Option<Vec<HarnessId>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TitleSettings {
    /// Prefer agent session titles and write generated Codex titles back.
    pub use_agent_titles: bool,
    pub harness: Option<HarnessId>,
    pub model: Option<String>,
}

impl Default for TitleSettings {
    fn default() -> Self {
        Self {
            use_agent_titles: true,
            harness: None,
            model: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NativeSubagentSettings {
    pub switchable: Vec<HarnessId>,
    pub off: Vec<HarnessId>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZeronMcpOnlySettings {
    pub supported: Vec<HarnessId>,
    pub on: Vec<HarnessId>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CodeModeSettings {
    pub supported: Vec<HarnessId>,
    pub enabled: Vec<HarnessId>,
}

type Factory = Box<dyn Fn() -> Result<Arc<dyn Harness>, HarnessError> + Send + Sync>;
type InstalledProbe = Box<dyn Fn() -> bool + Send + Sync>;

pub const CLOUD_HARNESS_IDS: &[HarnessId] = &[
    HarnessId::Codex,
    HarnessId::ClaudeCode,
    HarnessId::Cursor,
    HarnessId::Devin,
    HarnessId::Grok,
    HarnessId::Hermes,
    HarnessId::Fx,
    HarnessId::Pi,
    HarnessId::Opencode,
    HarnessId::Antigravity,
    HarnessId::Muse,
];

const RUN_ENVIRONMENT_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

#[async_trait::async_trait]
pub trait RunEnvironment: Send + Sync {
    async fn prepare(
        &self,
        harness: HarnessId,
        chat_id: Option<&str>,
        request: &mut zeron_proto::RunRequest,
    ) -> Result<(), String>;

    async fn credential(&self, _harness: HarnessId, _chat_id: Option<&str>) -> Option<String> {
        None
    }

    async fn record_usage(
        &self,
        _harness: HarnessId,
        _credential: &str,
        _windows: Vec<zeron_proto::AgentUsageWindow>,
        _plan_label: Option<String>,
    ) {
    }
}

enum Slot {
    Ready(Arc<dyn Harness>),
    Lazy {
        descriptor: HarnessDescriptor,
        installed: InstalledProbe,
        factory: Factory,
    },
}

pub struct HarnessRegistry {
    pub(crate) installs: crate::rpc::Installations,
    slots: Mutex<HashMap<HarnessId, Slot>>,
    order: Mutex<Vec<HarnessId>>,
    prefs: Mutex<HarnessPrefsFile>,
    prefs_path: Mutex<Option<PathBuf>>,
    gates: Mutex<HashMap<HarnessId, Arc<tokio::sync::RwLock<()>>>>,
    pending_updates: Mutex<std::collections::HashSet<HarnessId>>,
    update_generation: tokio::sync::watch::Sender<u64>,
    run_environment: Mutex<Option<Arc<dyn RunEnvironment>>>,
    run_environment_ready: tokio::sync::watch::Sender<bool>,
    account_environment: Mutex<Option<Arc<dyn RunEnvironment>>>,
    commit_credit: std::sync::OnceLock<Arc<crate::commit_credit::CommitCredit>>,
    catalog_publisher: std::sync::OnceLock<Arc<dyn CatalogPublisher>>,
    cloud_choices: std::sync::OnceLock<Box<CloudChoices>>,
}

type CloudChoices = dyn Fn(HarnessId) -> zeron_doc::CloudAgentChoices + Send + Sync;

pub trait CatalogPublisher: Send + Sync {
    fn prepared(&self, harness: HarnessId, env: &std::collections::BTreeMap<String, String>);
}

impl Default for HarnessRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl HarnessRegistry {
    pub async fn discover_models(
        &self,
        id: HarnessId,
    ) -> Result<Vec<zeron_proto::Model>, HarnessError> {
        let lease = Arc::new(self.execution_lease(id).await);
        self.discover_models_with_lease(id, lease).await
    }

    pub async fn discover_catalog(
        &self,
        id: HarnessId,
    ) -> Result<zeron_harness::ModelCatalog, HarnessError> {
        let lease = Arc::new(self.execution_lease(id).await);
        let harness = self.resolve(id)?;
        tokio::spawn(async move {
            let _lease = lease;
            harness.model_catalog(true).await
        })
        .await
        .map_err(|error| HarnessError::Protocol(format!("model discovery task failed: {error}")))?
    }

    pub(crate) async fn discover_models_with_lease(
        &self,
        id: HarnessId,
        lease: Arc<tokio::sync::OwnedRwLockReadGuard<()>>,
    ) -> Result<Vec<zeron_proto::Model>, HarnessError> {
        let harness = self.resolve(id)?;
        tokio::spawn(async move {
            let _lease = lease;
            harness.models().await
        })
        .await
        .map_err(|error| HarnessError::Protocol(format!("model discovery task failed: {error}")))?
    }

    pub async fn discover_commands(
        &self,
        id: HarnessId,
        cwd: &Path,
    ) -> Result<Vec<zeron_proto::SlashCommand>, HarnessError> {
        let cwd = cwd.to_owned();
        let lease = self.execution_lease(id).await;
        let harness = self.resolve(id)?;
        tokio::spawn(async move {
            let _lease = lease;
            harness.commands_for(&cwd).await
        })
        .await
        .map_err(|error| {
            HarnessError::Protocol(format!("command discovery task failed: {error}"))
        })?
    }

    pub async fn discover_skills(
        &self,
        id: HarnessId,
        cwd: &Path,
    ) -> Result<Option<Vec<zeron_proto::invocation::Skill>>, HarnessError> {
        let cwd = cwd.to_owned();
        let lease = self.execution_lease(id).await;
        let harness = self.resolve(id)?;
        tokio::spawn(async move {
            let _lease = lease;
            harness.skills(&cwd).await
        })
        .await
        .map_err(|error| HarnessError::Protocol(format!("skill discovery task failed: {error}")))?
    }

    pub fn new() -> Self {
        let (update_generation, _) = tokio::sync::watch::channel(0);
        Self {
            installs: Default::default(),
            slots: Mutex::new(HashMap::new()),
            order: Mutex::new(Vec::new()),
            prefs: Mutex::new(HarnessPrefsFile::default()),
            prefs_path: Mutex::new(None),
            gates: Mutex::new(HashMap::new()),
            pending_updates: Mutex::new(std::collections::HashSet::new()),
            update_generation,
            run_environment: Mutex::new(None),
            run_environment_ready: tokio::sync::watch::channel(true).0,
            account_environment: Mutex::new(None),
            commit_credit: std::sync::OnceLock::new(),
            catalog_publisher: std::sync::OnceLock::new(),
            cloud_choices: std::sync::OnceLock::new(),
        }
    }

    pub fn set_run_environment(&self, environment: Arc<dyn RunEnvironment>) {
        *self
            .run_environment
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(environment);
        self.run_environment_ready.send_replace(true);
    }

    pub fn expect_run_environment(&self) {
        self.run_environment_ready.send_replace(false);
    }

    pub fn set_account_environment(&self, environment: Arc<dyn RunEnvironment>) {
        *self
            .account_environment
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(environment);
    }

    fn environments(&self) -> Vec<Arc<dyn RunEnvironment>> {
        [&self.run_environment, &self.account_environment]
            .into_iter()
            .filter_map(|slot| slot.lock().unwrap_or_else(PoisonError::into_inner).clone())
            .collect()
    }

    pub fn set_commit_credit(&self, credit: Arc<crate::commit_credit::CommitCredit>) {
        let _ = self.commit_credit.set(credit);
    }

    pub fn commit_credit(&self) -> Option<&Arc<crate::commit_credit::CommitCredit>> {
        self.commit_credit.get()
    }

    pub async fn prepare_run(
        &self,
        harness: HarnessId,
        chat_id: Option<&str>,
        request: &mut zeron_proto::RunRequest,
    ) -> Result<(), String> {
        let mut ready = self.run_environment_ready.subscribe();
        if tokio::time::timeout(RUN_ENVIRONMENT_WAIT, ready.wait_for(|ready| *ready))
            .await
            .is_err()
        {
            return Err("This machine's agent logins aren't ready yet. Send again in a moment.".into());
        }
        for environment in self.environments() {
            environment.prepare(harness, chat_id, request).await?;
        }
        if let Some(credit) = self.commit_credit.get() {
            credit.apply(&mut request.env);
        }
        if let Some(publisher) = self.catalog_publisher.get() {
            publisher.prepared(harness, &request.env);
        }
        Ok(())
    }

    pub fn set_catalog_publisher(&self, publisher: Arc<dyn CatalogPublisher>) {
        let _ = self.catalog_publisher.set(publisher);
    }

    pub fn follow_cloud_choices(&self, choices: impl Fn(HarnessId) -> zeron_doc::CloudAgentChoices + Send + Sync + 'static) {
        let _ = self.cloud_choices.set(Box::new(choices));
    }

    fn cloud_choice(&self, id: HarnessId, choice: zeron_doc::CloudAgentChoice) -> Option<Option<bool>> {
        self.cloud_choices.get().map(|choices| choices(id).get(choice))
    }

    pub async fn run_credential(
        &self,
        harness: HarnessId,
        chat_id: Option<&str>,
    ) -> Option<String> {
        for environment in self.environments() {
            if let Some(credential) = environment.credential(harness, chat_id).await {
                return Some(credential);
            }
        }
        None
    }

    pub async fn record_plan_usage(
        &self,
        harness: HarnessId,
        credential: &str,
        windows: Vec<zeron_proto::AgentUsageWindow>,
        plan_label: Option<String>,
    ) {
        for environment in self.environments() {
            environment
                .record_usage(harness, credential, windows.clone(), plan_label.clone())
                .await;
        }
    }

    pub fn is_registered(&self, id: HarnessId) -> bool {
        self.slots().contains_key(&id)
    }

    fn retain(&self, keep: impl Fn(HarnessId) -> bool) {
        self.slots().retain(|id, _| keep(*id));
        self.order().retain(|id| keep(*id));
    }

    fn gate(&self, id: HarnessId) -> Arc<tokio::sync::RwLock<()>> {
        self.gates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(id)
            .or_insert_with(|| Arc::new(tokio::sync::RwLock::new(())))
            .clone()
    }

    pub async fn execution_lease(&self, id: HarnessId) -> tokio::sync::OwnedRwLockReadGuard<()> {
        let mut updates = self.update_generation.subscribe();
        loop {
            if self.update_pending(id) {
                let _ = updates.changed().await;
                continue;
            }
            let lease = self.gate(id).read_owned().await;
            if !self.update_pending(id) {
                return lease;
            }
            drop(lease);
        }
    }

    pub async fn update_lease(&self, id: HarnessId) -> tokio::sync::OwnedRwLockWriteGuard<()> {
        self.gate(id).write_owned().await
    }

    pub fn try_update_lease(&self, id: HarnessId) -> Option<tokio::sync::OwnedRwLockWriteGuard<()>> {
        self.gate(id).try_write_owned().ok()
    }

    pub fn begin_update(&self, id: HarnessId) {
        self.pending_updates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id);
    }

    pub fn end_update(&self, id: HarnessId) {
        self.pending_updates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
        self.update_generation
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    pub fn update_pending(&self, id: HarnessId) -> bool {
        self.pending_updates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&id)
    }

    pub(crate) fn while_update_clear<T>(
        &self,
        id: HarnessId,
        action: impl FnOnce() -> T,
    ) -> Option<T> {
        let pending = self
            .pending_updates
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if pending.contains(&id) {
            None
        } else {
            Some(action())
        }
    }

    fn slots(&self) -> MutexGuard<'_, HashMap<HarnessId, Slot>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn order(&self) -> MutexGuard<'_, Vec<HarnessId>> {
        self.order.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn registered(&self) -> Vec<HarnessId> {
        self.order().clone()
    }

    fn chosen_or(&self, prefs: impl FnOnce(&HarnessPrefsFile) -> Vec<HarnessId>) -> Vec<HarnessId> {
        match self.cloud_choices.get() {
            Some(_) => self.registered(),
            None => prefs(&self.prefs()),
        }
    }

    fn prefs(&self) -> MutexGuard<'_, HarnessPrefsFile> {
        self.prefs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn load_prefs(&self, data_dir: &Path) {
        let path = data_dir.join("harness-prefs.json");
        let loaded = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<HarnessPrefsFile>(&text).ok())
            .unwrap_or_default();
        *self.prefs() = loaded;
        *self
            .prefs_path
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(path);
        self.migrate_legacy_prefs();
    }

    fn migrate_legacy_prefs(&self) {
        let legacy = { self.prefs().enabled.take() };
        let Some(legacy) = legacy else { return };
        let registered: Vec<HarnessId> = self.order().iter().copied().collect();
        let disabled: Vec<HarnessId> = registered
            .into_iter()
            .filter(|id| auto_enabled(*id) && !legacy.contains(id))
            .collect();
        self.prefs().disabled = disabled;
        self.persist_prefs();
    }

    pub fn enabled_set(&self) -> Vec<HarnessId> {
        let registered: Vec<HarnessId> = self.order().iter().copied().collect();
        let disabled = self.prefs().disabled.clone();
        registered
            .into_iter()
            .filter(|id| auto_enabled(*id) && !disabled.contains(id) && self.installed_for(*id))
            .collect()
    }

    fn installed_for(&self, id: HarnessId) -> bool {
        match self.slots().get(&id) {
            Some(Slot::Ready(harness)) => harness.installed(),
            Some(Slot::Lazy { installed, .. }) => installed(),
            None => false,
        }
    }

    pub fn set_enabled(&self, id: HarnessId, on: bool) -> Result<(), String> {
        if !self.slots().contains_key(&id) {
            return Err(format!("unknown harness {id:?}"));
        }
        if on && !auto_enabled(id) {
            return Err(format!("{id:?} cannot be enabled from Settings"));
        }
        if on && !self.installed_for(id) {
            return Err(format!("{id:?} CLI is not installed on this device"));
        }
        let enabled = self.enabled_set();
        match (on, enabled.contains(&id)) {
            (true, false) => {
                let mut prefs = self.prefs();
                prefs.disabled.retain(|h| *h != id);
            }
            (false, true) => {
                if enabled.len() == 1 {
                    return Err("cannot disable the last enabled harness".into());
                }
                let mut prefs = self.prefs();
                prefs.disabled.push(id);
            }
            _ => return Ok(()),
        }
        self.persist_prefs();
        Ok(())
    }

    fn persist_prefs(&self) {
        let Some(path) = self
            .prefs_path
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        else {
            return;
        };
        let json = match serde_json::to_string_pretty(&*self.prefs()) {
            Ok(json) => json,
            Err(err) => {
                tracing::warn!(error = %err, "harness-prefs serialize failed");
                return;
            }
        };
        let tmp = path.with_extension("json.tmp");
        if let Err(err) = std::fs::write(&tmp, json).and_then(|()| std::fs::rename(&tmp, &path)) {
            tracing::warn!(error = %err, "harness-prefs save failed");
        }
    }

    pub fn title_settings(&self) -> TitleSettings {
        self.prefs().titles.clone()
    }

    pub fn set_title_settings(&self, settings: TitleSettings) -> Result<(), String> {
        self.update_title_settings(settings.harness, settings.model, Some(settings.use_agent_titles))
    }

    pub(crate) fn update_title_settings(
        &self,
        harness: Option<HarnessId>,
        model: Option<String>,
        use_agent_titles: Option<bool>,
    ) -> Result<(), String> {
        if let Some(id) = harness {
            if !zeron_harness::supports_titles(id) || !self.enabled_set().contains(&id) {
                return Err("Choose an enabled harness that supports title generation".into());
            }
        } else if model.is_some() {
            return Err("Choose a title harness before choosing a model".into());
        }
        {
            let mut prefs = self.prefs();
            prefs.titles.harness = harness;
            prefs.titles.model = model.filter(|m| !m.trim().is_empty());
            if let Some(on) = use_agent_titles {
                prefs.titles.use_agent_titles = on;
            }
        }
        self.persist_prefs();
        Ok(())
    }

    pub fn native_subagents(&self, id: HarnessId) -> bool {
        !(zeron_harness::switches_native_subagents(id) && self.native_subagents_off(id))
    }

    fn native_subagents_off(&self, id: HarnessId) -> bool {
        match self.cloud_choice(id, zeron_doc::CloudAgentChoice::NativeSubagents) {
            Some(on) => on == Some(false),
            None => self.prefs().native_subagents_off.contains(&id),
        }
    }

    pub fn native_subagent_settings(&self) -> NativeSubagentSettings {
        let registered: Vec<HarnessId> = self.order().iter().copied().collect();
        NativeSubagentSettings {
            switchable: registered
                .into_iter()
                .filter(|id| zeron_harness::switches_native_subagents(*id))
                .collect(),
            off: match self.cloud_choices.get() {
                Some(_) => self.registered().into_iter().filter(|id| self.native_subagents_off(*id)).collect(),
                None => self.prefs().native_subagents_off.clone(),
            },
        }
    }

    pub fn set_native_subagents(&self, id: HarnessId, on: bool) -> Result<(), String> {
        if !zeron_harness::switches_native_subagents(id) {
            return Err(format!("{id:?} has no native subagents to turn off"));
        }
        {
            let mut prefs = self.prefs();
            match (on, prefs.native_subagents_off.contains(&id)) {
                (true, true) => prefs.native_subagents_off.retain(|h| *h != id),
                (false, false) => prefs.native_subagents_off.push(id),
                _ => return Ok(()),
            }
        }
        self.persist_prefs();
        Ok(())
    }

    pub fn code_mode(&self, id: HarnessId) -> bool {
        zeron_harness::supports_code_mode(id)
            && match self.cloud_choice(id, zeron_doc::CloudAgentChoice::CodeMode) {
                Some(on) => on == Some(true),
                None => self.prefs().code_mode_on.contains(&id),
            }
    }

    pub fn code_mode_settings(&self) -> CodeModeSettings {
        let registered: Vec<HarnessId> = self.order().iter().copied().collect();
        CodeModeSettings {
            supported: registered
                .into_iter()
                .filter(|id| zeron_harness::supports_code_mode(*id))
                .collect(),
            enabled: self
                .chosen_or(|prefs| prefs.code_mode_on.clone())
                .into_iter()
                .filter(|id| self.code_mode(*id))
                .collect(),
        }
    }

    pub fn set_code_mode(&self, id: HarnessId, on: bool) -> Result<(), String> {
        if !zeron_harness::supports_code_mode(id) {
            return Err(format!("{id:?} does not support Code Mode"));
        }
        {
            let mut prefs = self.prefs();
            match (on, prefs.code_mode_on.contains(&id)) {
                (true, false) => prefs.code_mode_on.push(id),
                (false, true) => prefs.code_mode_on.retain(|h| *h != id),
                _ => return Ok(()),
            }
        }
        self.persist_prefs();
        Ok(())
    }

    pub fn zeron_mcp_only(&self, id: HarnessId) -> bool {
        zeron_harness::supports_zeron_mcp_only(id)
            && match self.cloud_choice(id, zeron_doc::CloudAgentChoice::ZeronMcpOnly) {
                Some(on) => on == Some(true),
                None => self.prefs().zeron_mcp_only_on.contains(&id),
            }
    }

    pub fn zeron_mcp_only_settings(&self) -> ZeronMcpOnlySettings {
        let supported: Vec<HarnessId> = self
            .order()
            .iter()
            .copied()
            .filter(|id| zeron_harness::supports_zeron_mcp_only(*id))
            .collect();
        let on = self
            .chosen_or(|prefs| prefs.zeron_mcp_only_on.clone())
            .into_iter()
            .filter(|id| self.zeron_mcp_only(*id))
            .collect();
        ZeronMcpOnlySettings { supported, on }
    }

    pub fn set_zeron_mcp_only(&self, id: HarnessId, on: bool) -> Result<(), String> {
        if !zeron_harness::supports_zeron_mcp_only(id) {
            return Err(format!("{id:?} can't hide its own MCP servers"));
        }
        {
            let mut prefs = self.prefs();
            match (on, prefs.zeron_mcp_only_on.contains(&id)) {
                (true, false) => prefs.zeron_mcp_only_on.push(id),
                (false, true) => prefs.zeron_mcp_only_on.retain(|h| *h != id),
                _ => return Ok(()),
            }
        }
        self.persist_prefs();
        Ok(())
    }

    pub fn register(&self, harness: Arc<dyn Harness>) {
        let id = harness.id();
        if self.slots().insert(id, Slot::Ready(harness)).is_none() {
            self.order().push(id);
        }
    }

    pub fn register_lazy(
        &self,
        descriptor: HarnessDescriptor,
        installed: InstalledProbe,
        factory: Factory,
    ) {
        let id = descriptor.id;
        if self
            .slots()
            .insert(
                id,
                Slot::Lazy {
                    descriptor,
                    installed,
                    factory,
                },
            )
            .is_none()
        {
            self.order().push(id);
        }
    }

    pub fn register_registry_agent(&self, record: &zeron_harness::acp_registry::Record) {
        let Some(agent) = zeron_proto::RegistryAgent::new(&record.id) else {
            return;
        };
        let name = record.name.clone();
        let harness = zeron_harness::AcpHarness::registry(agent, &name);
        let descriptor = HarnessDescriptor {
            icon: record.icon_svg.clone(),
            ..describe(&harness)
        };
        let id = descriptor.id;
        let slot = Slot::Lazy {
            descriptor,
            installed: Box::new(move || zeron_harness::acp_registry::installed(agent)),
            factory: Box::new(move || {
                Ok(Arc::new(zeron_harness::AcpHarness::registry(agent, &name)) as Arc<dyn Harness>)
            }),
        };
        if self.slots().insert(id, slot).is_none() {
            self.order().push(id);
        }
    }

    pub fn unregister(&self, id: HarnessId) {
        if id.registry().is_none() {
            return;
        }
        self.slots().remove(&id);
        self.order().retain(|h| *h != id);
        let changed = {
            let mut prefs = self.prefs();
            let before =
                prefs.disabled.len() + prefs.native_subagents_off.len() + prefs.code_mode_on.len();
            prefs.disabled.retain(|h| *h != id);
            prefs.native_subagents_off.retain(|h| *h != id);
            prefs.code_mode_on.retain(|h| *h != id);
            prefs.zeron_mcp_only_on.retain(|h| *h != id);
            before
                != prefs.disabled.len()
                    + prefs.native_subagents_off.len()
                    + prefs.code_mode_on.len()
        };
        if changed {
            self.persist_prefs();
        }
    }

    pub fn descriptors_for(&self, include_registry: bool) -> Vec<HarnessDescriptor> {
        let mut list = self.descriptors();
        if !include_registry {
            list.retain(|d| d.id.registry().is_none());
        }
        list
    }

    pub fn resolve(&self, id: HarnessId) -> Result<Arc<dyn Harness>, HarnessError> {
        let mut slots = self.slots();
        match slots.get(&id) {
            Some(Slot::Ready(harness)) => Ok(harness.clone()),
            Some(Slot::Lazy { factory, .. }) => {
                let harness = factory()?;
                slots.insert(id, Slot::Ready(harness.clone()));
                Ok(harness)
            }
            None => Err(HarnessError::NotInstalled(format!("{id:?}"))),
        }
    }

    pub fn descriptors(&self) -> Vec<HarnessDescriptor> {
        let disabled = self.prefs().disabled.clone();
        let slots = self.slots();
        self.order()
            .iter()
            .filter_map(|id| {
                let shell_ready_before = zeron_harness::shell_env::has_snapshot();
                let mut descriptor = match slots.get(id) {
                    Some(Slot::Ready(harness)) => describe(harness.as_ref()),
                    Some(Slot::Lazy {
                        descriptor,
                        installed,
                        ..
                    }) => HarnessDescriptor {
                        installed: installed(),
                        ..descriptor.clone()
                    },
                    None => return None,
                };
                let allowed = auto_enabled(*id) && !disabled.contains(id);
                let mut probe_retry_after_ms = None;
                if !descriptor.installed && allowed {
                    let retry_after = zeron_harness::shell_env::retry_after_ms();
                    if retry_after.is_none()
                        && !shell_ready_before
                        && zeron_harness::shell_env::has_snapshot()
                    {
                        descriptor.installed = match slots.get(id) {
                            Some(Slot::Ready(harness)) => harness.installed(),
                            Some(Slot::Lazy { installed, .. }) => installed(),
                            None => false,
                        };
                    } else {
                        probe_retry_after_ms = retry_after;
                    }
                }
                descriptor.enabled = Some(allowed && descriptor.installed);
                descriptor.probe_inconclusive =
                    !descriptor.installed && allowed && probe_retry_after_ms.is_some();
                descriptor.probe_retry_after_ms =
                    descriptor.probe_inconclusive.then_some(probe_retry_after_ms).flatten();
                descriptor.can_install = zeron_harness::install::can_install(*id);
                if descriptor.icon.is_none()
                    && let Some(agent) = id.registry()
                {
                    descriptor.icon = zeron_harness::acp_registry::record(agent).and_then(|r| r.icon_svg);
                }
                Some(descriptor)
            })
            .collect()
    }
}

pub fn default_registry() -> HarnessRegistry {
    registry_for_platform(&crate::runner::device_platform())
}

pub fn registry_for_platform(platform: &str) -> HarnessRegistry {
    let registry = full_registry();
    if platform == zeron_proto::CLOUD_PLATFORM {
        registry.retain(|id| id == HarnessId::Mock || CLOUD_HARNESS_IDS.contains(&id));
    }
    registry
}

fn full_registry() -> HarnessRegistry {
    zeron_harness::shell_env::prewarm();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(MockHarness {
        script: vec![
            AgentEvent::TextDelta {
                text: "## Streaming pipeline\n\nEvery turn flows through the same path:\n\n".into(),
            },
            AgentEvent::TextDelta {
                text: "1. **Doc command** — the composer queues a durable `run` entry\n2. **Host executor** — the chat's host device marks it processed, then dispatches\n3. **Fold** — events fold into parts and diff into the Loro doc every 120ms\n\n".into(),
            },
            AgentEvent::ToolCall {
                id: "mock-tool-1".into(),
                call: zeron_proto::ToolCall::Exec {
                    command: "cargo test --workspace".into(),
                },
            },
            AgentEvent::ToolResult {
                id: "mock-tool-1".into(),
                is_error: false,
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            },
            AgentEvent::ToolCall {
                id: "mock-tool-2".into(),
                call: zeron_proto::ToolCall::Exec {
                    command: "git log -5 --oneline --decorate && git merge-base HEAD origin/main"
                        .into(),
                },
            },
            AgentEvent::ToolResult {
                id: "mock-tool-2".into(),
                is_error: false,
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: None,
            },
            AgentEvent::TextDelta {
                text: "The `SegmentWriter` appends into `LoroText` so the oplog stays RLE-merged:\n\n```rust\nfolded = fold_event_into_parts(&folded, &event);\nwriter.sync(&folded)?; // 120ms coalesced commits\n```\n\nSynced to every device through the session room. *Mock harness reporting in.*".into(),
            },
            AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            },
        ],
    }));
    registry.register_lazy(
        HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
        probe_retry_after_ms: None,
            id: HarnessId::ClaudeCode,
            name: "Claude Code".into(),
            supports_steering: true,
            steering_mode: SteeringMode::StepBoundary,
            reasoning_levels: vec![
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High,
                ReasoningLevel::XHigh,
                ReasoningLevel::Max,
            ],
            installed: true,
            can_install: false,
            enabled: None,
            access_modes: AccessMode::WITH_AUTO.to_vec(),
            supports_plan: true,
        },
        Box::new(|| zeron_harness::ClaudeHarness::new().installed()),
        Box::new(|| Ok(Arc::new(zeron_harness::ClaudeHarness::new()) as Arc<dyn Harness>)),
    );
    registry.register_lazy(
        HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
        probe_retry_after_ms: None,
            id: HarnessId::Codex,
            name: "Codex".into(),
            supports_steering: true,
            steering_mode: SteeringMode::StepBoundary,
            reasoning_levels: vec![
                ReasoningLevel::Minimal,
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High,
                ReasoningLevel::XHigh,
                ReasoningLevel::Max,
                ReasoningLevel::Ultra,
                ReasoningLevel::Persistent,
            ],
            installed: true,
            can_install: false,
            enabled: None,
            access_modes: AccessMode::WITH_AUTO.to_vec(),
            supports_plan: true,
        },
        Box::new(|| zeron_harness::CodexHarness::new().installed()),
        Box::new(|| Ok(Arc::new(zeron_harness::CodexHarness::new()) as Arc<dyn Harness>)),
    );
    registry.register_lazy(
        HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
        probe_retry_after_ms: None,
            id: HarnessId::Cursor,
            name: "Cursor".into(),
            supports_steering: true,
            steering_mode: SteeringMode::StepBoundary,
            reasoning_levels: Vec::new(),
            installed: true,
            can_install: false,
            enabled: None,
            access_modes: vec![AccessMode::FullAccess],
            supports_plan: false,
        },
        Box::new(|| zeron_harness::CursorHarness::new().installed()),
        Box::new(|| Ok(Arc::new(zeron_harness::CursorHarness::new()) as Arc<dyn Harness>)),
    );
    registry.register_lazy(
        HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
        probe_retry_after_ms: None,
            id: HarnessId::Devin,
            name: "Devin".into(),
            supports_steering: true,
            steering_mode: SteeringMode::TurnBoundary,
            reasoning_levels: Vec::new(),
            installed: true,
            can_install: false,
            enabled: None,
            access_modes: vec![AccessMode::FullAccess],
            supports_plan: false,
        },
        Box::new(|| zeron_harness::AcpHarness::devin().installed()),
        Box::new(|| Ok(Arc::new(zeron_harness::AcpHarness::devin()) as Arc<dyn Harness>)),
    );
    registry.register_lazy(
        HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
        probe_retry_after_ms: None,
            id: HarnessId::Grok,
            name: "Grok".into(),
            supports_steering: true,
            steering_mode: SteeringMode::TurnBoundary,
            reasoning_levels: vec![
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High,
            ],
            installed: true,
            can_install: false,
            enabled: None,
            access_modes: vec![AccessMode::Auto, AccessMode::FullAccess],
            supports_plan: false,
        },
        Box::new(|| zeron_harness::AcpHarness::grok().installed()),
        Box::new(|| Ok(Arc::new(zeron_harness::AcpHarness::grok()) as Arc<dyn Harness>)),
    );
    registry.register_lazy(
        HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
        probe_retry_after_ms: None,
            id: HarnessId::Hermes,
            name: "Hermes".into(),
            supports_steering: true,
            steering_mode: SteeringMode::TurnBoundary,
            reasoning_levels: Vec::new(),
            installed: true,
            can_install: false,
            enabled: None,
            access_modes: vec![AccessMode::FullAccess],
            supports_plan: false,
        },
        Box::new(|| zeron_harness::AcpHarness::hermes().installed()),
        Box::new(|| Ok(Arc::new(zeron_harness::AcpHarness::hermes()) as Arc<dyn Harness>)),
    );
    registry.register_lazy(
        HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
        probe_retry_after_ms: None,
            id: HarnessId::Fx,
            name: "fx".into(),
            supports_steering: true,
            steering_mode: SteeringMode::TurnBoundary,
            reasoning_levels: Vec::new(),
            installed: true,
            can_install: false,
            enabled: None,
            access_modes: vec![AccessMode::Supervised, AccessMode::FullAccess],
            supports_plan: false,
        },
        Box::new(|| zeron_harness::AcpHarness::fx().installed()),
        Box::new(|| Ok(Arc::new(zeron_harness::AcpHarness::fx()) as Arc<dyn Harness>)),
    );
    registry.register_lazy(
        HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
        probe_retry_after_ms: None,
            id: HarnessId::Pi,
            name: "Pi".into(),
            supports_steering: true,
            steering_mode: SteeringMode::StepBoundary,
            reasoning_levels: Vec::new(),
            installed: true,
            can_install: false,
            enabled: None,
            access_modes: vec![AccessMode::FullAccess],
            supports_plan: false,
        },
        Box::new(|| zeron_harness::PiHarness::new().installed()),
        Box::new(|| Ok(Arc::new(zeron_harness::PiHarness::new()) as Arc<dyn Harness>)),
    );
    registry.register_lazy(
        HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
            probe_retry_after_ms: None,
            id: HarnessId::Omp,
            name: "Oh My Pi".into(),
            supports_steering: true,
            steering_mode: SteeringMode::StepBoundary,
            reasoning_levels: Vec::new(),
            installed: true,
            can_install: false,
            enabled: None,
            access_modes: vec![AccessMode::FullAccess],
            supports_plan: false,
        },
        Box::new(|| zeron_harness::OmpHarness::new().installed()),
        Box::new(|| Ok(Arc::new(zeron_harness::OmpHarness::new()) as Arc<dyn Harness>)),
    );
    registry.register_lazy(
        HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
        probe_retry_after_ms: None,
            id: HarnessId::Opencode,
            name: "OpenCode".into(),
            supports_steering: true,
            steering_mode: SteeringMode::TurnBoundary,
            reasoning_levels: vec![
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High,
                ReasoningLevel::XHigh,
                ReasoningLevel::Max,
            ],
            installed: true,
            can_install: false,
            enabled: None,
            access_modes: AccessMode::ALL.to_vec(),
            supports_plan: true,
        },
        Box::new(|| zeron_harness::OpencodeHarness::new().installed()),
        Box::new(|| Ok(Arc::new(zeron_harness::OpencodeHarness::new()) as Arc<dyn Harness>)),
    );
    registry.register_lazy(
        HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
        probe_retry_after_ms: None,
            id: HarnessId::Antigravity,
            name: "Antigravity".into(),
            supports_steering: true,
            steering_mode: SteeringMode::StepBoundary,
            reasoning_levels: Vec::new(),
            installed: true,
            can_install: false,
            enabled: None,
            access_modes: AccessMode::WITH_AUTO.to_vec(),
            supports_plan: false,
        },
        Box::new(|| zeron_harness::AcpHarness::antigravity().installed()),
        Box::new(|| Ok(Arc::new(zeron_harness::AcpHarness::antigravity()) as Arc<dyn Harness>)),
    );
    registry.register_lazy(
        HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
        probe_retry_after_ms: None,
            id: HarnessId::Muse,
            name: "Muse Code".into(),
            supports_steering: true,
            steering_mode: SteeringMode::StepBoundary,
            reasoning_levels: Vec::new(),
            installed: true,
            can_install: false,
            enabled: None,
            access_modes: vec![AccessMode::Supervised, AccessMode::FullAccess],
            supports_plan: false,
        },
        Box::new(|| zeron_harness::MuseHarness::new().installed()),
        Box::new(|| Ok(Arc::new(zeron_harness::MuseHarness::new()) as Arc<dyn Harness>)),
    );
    registry
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mid_turn_steering_requires_support_and_a_step_boundary() {
        let mut descriptor = HarnessDescriptor {
            icon: None,
            probe_inconclusive: false,
        probe_retry_after_ms: None,
            id: HarnessId::Mock,
            name: "Mock".into(),
            supports_steering: true,
            steering_mode: SteeringMode::StepBoundary,
            reasoning_levels: Vec::new(),
            installed: true,
            can_install: false,
            enabled: Some(true),
            access_modes: Vec::new(),
            supports_plan: false,
        };
        assert!(descriptor.steers_mid_turn());

        descriptor.steering_mode = SteeringMode::TurnBoundary;
        assert!(!descriptor.steers_mid_turn());

        descriptor.steering_mode = SteeringMode::StepBoundary;
        descriptor.supports_steering = false;
        assert!(!descriptor.steers_mid_turn());
    }

    #[test]
    fn lazy_slot_lists_without_resolving() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let registry = HarnessRegistry::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        registry.register_lazy(
            HarnessDescriptor {
                icon: None,
                probe_inconclusive: false,
        probe_retry_after_ms: None,
                id: HarnessId::Mock,
                name: "Lazy Mock".into(),
                supports_steering: true,
                steering_mode: SteeringMode::StepBoundary,
                reasoning_levels: vec![],
                installed: true,
                can_install: false,
                enabled: None,
                access_modes: Vec::new(),
                supports_plan: false,
            },
            Box::new(|| false),
            Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
                Err(HarnessError::NotInstalled("nope".into()))
            }),
        );
        let listed = registry.descriptors();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Lazy Mock");
        assert!(!listed[0].installed);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "listing must not force a resolve"
        );
        assert!(registry.resolve(HarnessId::Mock).is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn lazy_descriptors_offer_the_modes_their_harness_honors() {
        let registry = full_registry();
        for described in registry.descriptors() {
            let harness = registry.resolve(described.id).unwrap();
            assert_eq!(
                (described.access_modes.as_slice(), described.supports_plan),
                (harness.access_modes(), harness.supports_plan()),
                "{:?}",
                described.id
            );
        }
    }

    #[test]
    fn default_registry_lists_mock_claude_codex_and_grok_slots() {
        let registry = default_registry();
        let ids: Vec<HarnessId> = registry.descriptors().iter().map(|d| d.id).collect();
        assert_eq!(
            ids,
            vec![
                HarnessId::Mock,
                HarnessId::ClaudeCode,
                HarnessId::Codex,
                HarnessId::Cursor,
                HarnessId::Devin,
                HarnessId::Grok,
                HarnessId::Hermes,
                HarnessId::Fx,
                HarnessId::Pi,
                HarnessId::Omp,
                HarnessId::Opencode,
                HarnessId::Antigravity,
                HarnessId::Muse
            ]
        );
        assert!(registry.resolve(HarnessId::Mock).is_ok());
        assert!(registry.resolve(HarnessId::ClaudeCode).is_ok());
        let codex = registry.resolve(HarnessId::Codex).unwrap();
        assert_eq!(codex.id(), HarnessId::Codex);
        let grok = registry.resolve(HarnessId::Grok).unwrap();
        assert_eq!(grok.id(), HarnessId::Grok);
        assert_eq!(grok.display_name(), "Grok");
        assert_eq!(grok.steering_mode(), SteeringMode::StepBoundary);
        assert_eq!(
            grok.reasoning_levels(),
            &[
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High
            ]
        );
        assert_eq!(
            grok.access_modes(),
            &[AccessMode::Auto, AccessMode::FullAccess]
        );
        let cursor = registry.resolve(HarnessId::Cursor).unwrap();
        assert_eq!(cursor.id(), HarnessId::Cursor);
        assert_eq!(cursor.display_name(), "Cursor");
        assert_eq!(cursor.steering_mode(), SteeringMode::StepBoundary);
        assert!(cursor.reasoning_levels().is_empty());
        let devin = registry.resolve(HarnessId::Devin).unwrap();
        assert_eq!(devin.id(), HarnessId::Devin);
        assert_eq!(devin.display_name(), "Devin");
        assert_eq!(devin.steering_mode(), SteeringMode::StepBoundary);
        assert!(devin.reasoning_levels().is_empty());
        let hermes = registry.resolve(HarnessId::Hermes).unwrap();
        assert_eq!(hermes.id(), HarnessId::Hermes);
        assert_eq!(hermes.display_name(), "Hermes");
        assert_eq!(hermes.steering_mode(), SteeringMode::TurnBoundary);
        assert!(hermes.reasoning_levels().is_empty());
        let opencode = registry.resolve(HarnessId::Opencode).unwrap();
        assert_eq!(opencode.id(), HarnessId::Opencode);
        assert_eq!(opencode.display_name(), "OpenCode");
        assert_eq!(opencode.steering_mode(), SteeringMode::StepBoundary);
        assert_eq!(
            opencode.reasoning_levels(),
            &[
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High,
                ReasoningLevel::XHigh,
                ReasoningLevel::Max,
            ]
        );
        let antigravity = registry.resolve(HarnessId::Antigravity).unwrap();
        assert_eq!(antigravity.id(), HarnessId::Antigravity);
        assert_eq!(antigravity.display_name(), "Antigravity");
        assert_eq!(antigravity.steering_mode(), SteeringMode::StepBoundary);
        assert!(antigravity.reasoning_levels().is_empty());
        let pi = registry.resolve(HarnessId::Pi).unwrap();
        assert_eq!(pi.id(), HarnessId::Pi);
        assert_eq!(pi.display_name(), "Pi");
        assert_eq!(pi.steering_mode(), SteeringMode::StepBoundary);
        assert!(pi.reasoning_levels().is_empty());
        let omp = registry.resolve(HarnessId::Omp).unwrap();
        assert_eq!(omp.id(), HarnessId::Omp);
        assert_eq!(omp.display_name(), "Oh My Pi");
        assert_eq!(omp.steering_mode(), SteeringMode::StepBoundary);
        assert!(omp.reasoning_levels().is_empty());
    }

    #[test]
    fn descriptor_without_new_fields_parses_with_fallbacks() {
        let parse = |id: &str| -> HarnessDescriptor {
            serde_json::from_str(&format!(
                r#"{{
                    "id": "{id}",
                    "name": "x",
                    "supportsSteering": true,
                    "steeringMode": "step-boundary",
                    "reasoningLevels": []
                }}"#
            ))
            .unwrap()
        };
        let claude = parse("claude-code");
        assert!(claude.installed);
        assert!(!claude.can_install);
        assert_eq!(claude.enabled, None);
        assert!(descriptor_enabled(&claude));
        let missing = HarnessDescriptor {
            installed: false,
            can_install: false,
            ..parse("grok")
        };
        assert!(!descriptor_enabled(&missing));
    }

    fn test_slot(registry: &HarnessRegistry, id: HarnessId, installed: bool) {
        registry.register_lazy(
            HarnessDescriptor {
                icon: None,
                probe_inconclusive: false,
        probe_retry_after_ms: None,
                id,
                name: format!("{id:?}"),
                supports_steering: true,
                steering_mode: SteeringMode::StepBoundary,
                reasoning_levels: vec![],
                installed: true,
                can_install: false,
                enabled: None,
                access_modes: Vec::new(),
                supports_plan: false,
            },
            Box::new(move || installed),
            Box::new(|| Err(HarnessError::NotInstalled("test slot".into()))),
        );
    }

    #[test]
    fn enablement_stamps_guards_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let registry = HarnessRegistry::new();
        registry.load_prefs(dir.path());
        test_slot(&registry, HarnessId::ClaudeCode, true);
        test_slot(&registry, HarnessId::Codex, true);
        test_slot(&registry, HarnessId::Grok, true);
        test_slot(&registry, HarnessId::Hermes, false);

        let flags: Vec<(HarnessId, Option<bool>)> = registry
            .descriptors()
            .into_iter()
            .map(|d| (d.id, d.enabled))
            .collect();
        assert_eq!(
            flags,
            vec![
                (HarnessId::ClaudeCode, Some(true)),
                (HarnessId::Codex, Some(true)),
                (HarnessId::Grok, Some(true)),
                (HarnessId::Hermes, Some(false)),
            ]
        );

        assert!(registry.set_enabled(HarnessId::Hermes, true).is_err());
        assert!(registry.set_enabled(HarnessId::Pi, true).is_err());
        assert!(registry.set_enabled(HarnessId::Mock, true).is_err());
        registry.set_enabled(HarnessId::Grok, true).unwrap();
        registry.set_enabled(HarnessId::Grok, true).unwrap();
        registry.set_enabled(HarnessId::Codex, false).unwrap();
        registry.set_enabled(HarnessId::ClaudeCode, false).unwrap();
        assert!(registry.set_enabled(HarnessId::Grok, false).is_err());
        assert_eq!(registry.enabled_set(), vec![HarnessId::Grok]);

        let reloaded = HarnessRegistry::new();
        reloaded.load_prefs(dir.path());
        test_slot(&reloaded, HarnessId::ClaudeCode, true);
        test_slot(&reloaded, HarnessId::Codex, true);
        test_slot(&reloaded, HarnessId::Grok, true);
        assert_eq!(reloaded.enabled_set(), vec![HarnessId::Grok]);
    }

    #[test]
    fn newly_found_harnesses_enable_themselves_without_reviving_opt_outs() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let registry = HarnessRegistry::new();
        registry.load_prefs(dir.path());
        test_slot(&registry, HarnessId::ClaudeCode, true);
        test_slot(&registry, HarnessId::Codex, true);
        let found = Arc::new(AtomicBool::new(false));
        let probe = Arc::clone(&found);
        registry.register_lazy(
            HarnessDescriptor {
                icon: None,
                probe_inconclusive: false,
        probe_retry_after_ms: None,
                id: HarnessId::Grok,
                name: "Grok".into(),
                supports_steering: true,
                steering_mode: SteeringMode::TurnBoundary,
                reasoning_levels: vec![],
                installed: true,
                can_install: false,
                enabled: None,
                access_modes: Vec::new(),
                supports_plan: false,
            },
            Box::new(move || probe.load(Ordering::SeqCst)),
            Box::new(|| Err(HarnessError::NotInstalled("test slot".into()))),
        );
        registry.set_enabled(HarnessId::Codex, false).unwrap();
        assert_eq!(registry.enabled_set(), vec![HarnessId::ClaudeCode]);

        found.store(true, Ordering::SeqCst);
        assert_eq!(
            registry.enabled_set(),
            vec![HarnessId::ClaudeCode, HarnessId::Grok]
        );
        let reloaded = HarnessRegistry::new();
        reloaded.load_prefs(dir.path());
        test_slot(&reloaded, HarnessId::ClaudeCode, true);
        test_slot(&reloaded, HarnessId::Codex, true);
        test_slot(&reloaded, HarnessId::Grok, true);
        assert_eq!(
            reloaded.enabled_set(),
            vec![HarnessId::ClaudeCode, HarnessId::Grok]
        );
    }

    #[test]
    fn antigravity_detection_ignores_legacy_opt_in_and_preserves_opt_out() {
        let dir = tempfile::tempdir().unwrap();
        let registry = HarnessRegistry::new();
        registry.load_prefs(dir.path());
        test_slot(&registry, HarnessId::ClaudeCode, true);
        test_slot(&registry, HarnessId::Antigravity, true);
        let prefs: HarnessPrefsFile =
            serde_json::from_str(r#"{"optedIn":["antigravity"],"disabled":["antigravity"]}"#)
                .unwrap();
        *registry.prefs() = prefs;
        assert_eq!(registry.enabled_set(), vec![HarnessId::ClaudeCode]);

        registry.set_enabled(HarnessId::Antigravity, true).unwrap();
        let both = vec![HarnessId::ClaudeCode, HarnessId::Antigravity];
        assert_eq!(registry.enabled_set(), both);

        let reloaded = HarnessRegistry::new();
        reloaded.load_prefs(dir.path());
        test_slot(&reloaded, HarnessId::ClaudeCode, true);
        test_slot(&reloaded, HarnessId::Antigravity, true);
        assert_eq!(reloaded.enabled_set(), both);

        reloaded.set_enabled(HarnessId::Antigravity, false).unwrap();
        assert_eq!(reloaded.enabled_set(), vec![HarnessId::ClaudeCode]);
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_detection_subprocess() {
        let Ok(expected) = std::env::var("ZERON_TEST_AGY_INSTALLED") else {
            return;
        };
        let registry = HarnessRegistry::new();
        let data = tempfile::tempdir().unwrap();
        registry.load_prefs(data.path());
        registry.register(Arc::new(zeron_harness::AcpHarness::antigravity()));
        let expected = expected == "true";
        assert_eq!(registry.descriptors()[0].installed, expected);
        assert_eq!(
            registry.enabled_set().contains(&HarnessId::Antigravity),
            expected
        );
        assert_eq!(descriptor_enabled(&registry.descriptors()[0]), expected);
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_server_path_controls_detection_and_enablement() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let cli = bin.join("agy");
        std::fs::write(&cli, "#!/bin/sh\nexit 91\n").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        let server = bin.join("agy_acp_server.par");
        for installed in [false, true] {
            if installed {
                std::fs::write(&server, "#!/bin/sh\nexit 91\n").unwrap();
                std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "registry::tests::antigravity_detection_subprocess",
                    "--nocapture",
                ])
                .env("HOME", home.path())
                .env("PATH", &bin)
                .env_remove("ANTIGRAVITY_ACP_EXECUTABLE")
                .env("ZERON_NO_LOGIN_SHELL", "1")
                .env("ZERON_TEST_AGY_INSTALLED", installed.to_string())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
    }

    #[test]
    fn detection_never_enables_the_mock() {
        let registry = default_registry();
        let enabled = registry.enabled_set();
        assert!(!enabled.contains(&HarnessId::Mock), "{enabled:?}");
        let mock = registry
            .descriptors()
            .into_iter()
            .find(|d| d.id == HarnessId::Mock)
            .expect("mock slot");
        assert!(mock.installed);
        assert_eq!(mock.enabled, Some(false));
    }

    #[test]
    fn legacy_allow_list_migrates_to_opt_outs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("harness-prefs.json"),
            r#"{ "enabled": ["claude-code"] }"#,
        )
        .unwrap();
        let registry = HarnessRegistry::new();
        test_slot(&registry, HarnessId::ClaudeCode, true);
        test_slot(&registry, HarnessId::Codex, true);
        test_slot(&registry, HarnessId::Grok, true);
        registry.load_prefs(dir.path());
        assert_eq!(registry.enabled_set(), vec![HarnessId::ClaudeCode]);

        let text = std::fs::read_to_string(dir.path().join("harness-prefs.json")).unwrap();
        assert!(!text.contains("enabled"), "{text}");
        assert!(text.contains("codex") && text.contains("grok"), "{text}");
        test_slot(&registry, HarnessId::Cursor, true);
        assert_eq!(
            registry.enabled_set(),
            vec![HarnessId::ClaudeCode, HarnessId::Cursor]
        );
    }

    #[test]
    fn machine_without_clis_enables_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let registry = HarnessRegistry::new();
        registry.load_prefs(dir.path());
        test_slot(&registry, HarnessId::ClaudeCode, false);
        test_slot(&registry, HarnessId::Codex, false);

        assert_eq!(registry.enabled_set(), Vec::<HarnessId>::new());
        registry.set_enabled(HarnessId::Codex, false).unwrap();
        registry.set_enabled(HarnessId::ClaudeCode, false).unwrap();
        assert_eq!(registry.enabled_set(), Vec::<HarnessId>::new());

        let reloaded = HarnessRegistry::new();
        reloaded.load_prefs(dir.path());
        assert_eq!(reloaded.enabled_set(), Vec::<HarnessId>::new());
    }

    #[test]
    fn codex_lazy_descriptor_matches_resolved_harness() {
        let registry = default_registry();
        let before = registry
            .descriptors()
            .into_iter()
            .find(|d| d.id == HarnessId::Codex)
            .unwrap();
        registry.resolve(HarnessId::Codex).unwrap();
        let after = registry
            .descriptors()
            .into_iter()
            .find(|d| d.id == HarnessId::Codex)
            .unwrap();
        assert_eq!(before.name, after.name);
        assert_eq!(before.supports_steering, after.supports_steering);
        assert_eq!(before.steering_mode, after.steering_mode);
        assert_eq!(before.reasoning_levels, after.reasoning_levels);
    }

    #[test]
    fn native_subagents_switch_off_per_harness_and_persist() {
        let dir = tempfile::tempdir().unwrap();
        let registry = HarnessRegistry::new();
        registry.load_prefs(dir.path());
        test_slot(&registry, HarnessId::ClaudeCode, true);
        test_slot(&registry, HarnessId::Codex, true);
        test_slot(&registry, HarnessId::Opencode, true);
        assert!(registry.native_subagents(HarnessId::ClaudeCode));
        assert_eq!(
            registry.native_subagent_settings().switchable,
            vec![HarnessId::ClaudeCode]
        );
        assert!(
            registry
                .set_native_subagents(HarnessId::Codex, false)
                .is_err()
        );

        registry
            .set_native_subagents(HarnessId::ClaudeCode, false)
            .unwrap();
        registry
            .set_native_subagents(HarnessId::ClaudeCode, false)
            .unwrap();
        assert!(
            registry
                .set_native_subagents(HarnessId::Opencode, false)
                .is_err()
        );
        assert!(!registry.native_subagents(HarnessId::ClaudeCode));
        assert!(registry.native_subagents(HarnessId::Codex));

        let reloaded = HarnessRegistry::new();
        reloaded.load_prefs(dir.path());
        assert_eq!(
            reloaded.native_subagent_settings().off,
            vec![HarnessId::ClaudeCode]
        );
        reloaded
            .set_native_subagents(HarnessId::ClaudeCode, true)
            .unwrap();
        assert!(reloaded.native_subagents(HarnessId::ClaudeCode));

        *reloaded.prefs() = serde_json::from_str(r#"{"nativeSubagentsOff":["opencode"]}"#).unwrap();
        assert!(reloaded.native_subagents(HarnessId::Opencode));
    }

    #[test]
    fn zeron_mcp_only_is_off_until_turned_on_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let registry = HarnessRegistry::new();
        registry.load_prefs(dir.path());
        test_slot(&registry, HarnessId::ClaudeCode, true);
        test_slot(&registry, HarnessId::Codex, true);
        test_slot(&registry, HarnessId::Opencode, true);

        assert!(!registry.zeron_mcp_only(HarnessId::Codex));
        let settings = registry.zeron_mcp_only_settings();
        assert_eq!(settings.supported, vec![HarnessId::ClaudeCode, HarnessId::Codex]);
        assert!(settings.on.is_empty());

        assert!(registry.set_zeron_mcp_only(HarnessId::Opencode, true).is_err());

        registry.set_zeron_mcp_only(HarnessId::Codex, true).unwrap();
        registry.set_zeron_mcp_only(HarnessId::Codex, true).unwrap();
        let reloaded = HarnessRegistry::new();
        reloaded.load_prefs(dir.path());
        test_slot(&reloaded, HarnessId::ClaudeCode, true);
        test_slot(&reloaded, HarnessId::Codex, true);
        assert!(reloaded.zeron_mcp_only(HarnessId::Codex));
        assert!(!reloaded.zeron_mcp_only(HarnessId::ClaudeCode));
        assert_eq!(reloaded.zeron_mcp_only_settings().on, vec![HarnessId::Codex]);

        reloaded.set_zeron_mcp_only(HarnessId::Codex, false).unwrap();
        assert!(!reloaded.zeron_mcp_only(HarnessId::Codex));

        *reloaded.prefs() = serde_json::from_str(r#"{"zeronMcpOnlyOn":["opencode"]}"#).unwrap();
        assert!(!reloaded.zeron_mcp_only(HarnessId::Opencode));
        assert!(reloaded.zeron_mcp_only_settings().on.is_empty());
    }

    #[test]
    fn a_cloud_machine_runs_each_agent_as_chosen_for_cloud_not_as_its_prefs_say() {
        use zeron_doc::CloudAgentChoices;
        let dir = tempfile::tempdir().unwrap();
        let registry = HarnessRegistry::new();
        registry.load_prefs(dir.path());
        test_slot(&registry, HarnessId::ClaudeCode, true);
        test_slot(&registry, HarnessId::Codex, true);
        registry.set_code_mode(HarnessId::Codex, true).unwrap();
        registry.set_zeron_mcp_only(HarnessId::ClaudeCode, true).unwrap();
        registry.follow_cloud_choices(|harness| match harness {
            HarnessId::Codex => CloudAgentChoices {
                zeron_mcp_only: Some(true),
                code_mode: Some(false),
                native_subagents: None,
            },
            HarnessId::ClaudeCode => CloudAgentChoices {
                native_subagents: Some(false),
                ..Default::default()
            },
            _ => CloudAgentChoices::default(),
        });
        assert!(registry.zeron_mcp_only(HarnessId::Codex));
        assert!(!registry.code_mode(HarnessId::Codex));
        assert!(!registry.zeron_mcp_only(HarnessId::ClaudeCode));
        assert!(!registry.native_subagents(HarnessId::ClaudeCode));
        assert!(registry.native_subagents(HarnessId::Codex));
        assert_eq!(registry.zeron_mcp_only_settings().on, vec![HarnessId::Codex]);
        assert!(registry.code_mode_settings().enabled.is_empty());
        assert_eq!(registry.native_subagent_settings().off, vec![HarnessId::ClaudeCode]);
    }

    #[test]
    fn code_mode_switches_on_per_harness_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let registry = HarnessRegistry::new();
        registry.load_prefs(dir.path());
        test_slot(&registry, HarnessId::ClaudeCode, true);
        test_slot(&registry, HarnessId::Codex, true);
        test_slot(&registry, HarnessId::Muse, true);
        test_slot(&registry, HarnessId::Opencode, true);
        assert!(!registry.code_mode(HarnessId::Codex));
        assert!(!registry.code_mode(HarnessId::Muse));
        assert_eq!(
            registry.code_mode_settings().supported,
            vec![HarnessId::Codex, HarnessId::Muse]
        );
        assert!(registry.code_mode_settings().enabled.is_empty());

        assert!(registry.set_code_mode(HarnessId::ClaudeCode, true).is_err());
        assert!(registry.set_code_mode(HarnessId::Opencode, true).is_err());

        registry.set_code_mode(HarnessId::Codex, true).unwrap();
        registry.set_code_mode(HarnessId::Codex, true).unwrap();
        registry.set_code_mode(HarnessId::Muse, true).unwrap();
        assert!(registry.code_mode(HarnessId::Codex));
        assert!(registry.code_mode(HarnessId::Muse));

        let reloaded = HarnessRegistry::new();
        reloaded.load_prefs(dir.path());
        assert_eq!(
            reloaded.code_mode_settings().enabled,
            vec![HarnessId::Codex, HarnessId::Muse]
        );
        assert!(reloaded.code_mode(HarnessId::Codex));
        assert!(reloaded.code_mode(HarnessId::Muse));

        reloaded.set_code_mode(HarnessId::Codex, false).unwrap();
        assert!(!reloaded.code_mode(HarnessId::Codex));
        assert!(reloaded.code_mode(HarnessId::Muse));

        *reloaded.prefs() = serde_json::from_str(r#"{"codeModeOn":["claude-code"]}"#).unwrap();
        assert!(!reloaded.code_mode(HarnessId::ClaudeCode));
        assert!(reloaded.code_mode_settings().enabled.is_empty());
    }
}

#[cfg(test)]
mod title_tests {
    use super::*;

    #[test]
    fn title_preferences_persist_and_validate_harness_model_pairs() {
        let dir = tempfile::tempdir().unwrap();
        let registry = HarnessRegistry::new();
        registry.load_prefs(dir.path());
        registry.register(Arc::new(
            zeron_harness::ClaudeHarness::new().with_executable(std::env::current_exe().unwrap()),
        ));
        let settings = TitleSettings {
            harness: Some(HarnessId::ClaudeCode),
            model: Some("haiku-test".into()),
            use_agent_titles: false,
        };
        registry.set_title_settings(settings.clone()).unwrap();
        let reloaded = HarnessRegistry::new();
        reloaded.load_prefs(dir.path());
        assert_eq!(reloaded.title_settings(), settings);
        assert!(
            registry
                .set_title_settings(TitleSettings {
                    harness: None,
                    model: Some("orphan".into()),
                    ..Default::default()
                })
                .is_err()
        );
        assert!(
            registry
                .set_title_settings(TitleSettings {
                    harness: Some(HarnessId::Cursor),
                    model: None,
                    ..Default::default()
                })
                .is_err()
        );
        assert_eq!(registry.title_settings(), settings);
        // Older clients send only the model selection (or nothing to reset it).
        registry.update_title_settings(None, None, None).unwrap();
        assert!(!registry.title_settings().use_agent_titles);
        registry
            .set_title_settings(TitleSettings::default())
            .unwrap();
        reloaded.load_prefs(dir.path());
        assert_eq!(reloaded.title_settings(), TitleSettings::default());
    }

    #[test]
    fn legacy_title_settings_enable_agent_titles_and_keep_the_selected_model() {
        let settings: TitleSettings = serde_json::from_str(
            r#"{"harness":"codex","model":"chosen-model"}"#,
        )
        .unwrap();
        assert!(settings.use_agent_titles);
        assert_eq!(settings.harness, Some(HarnessId::Codex));
        assert_eq!(settings.model.as_deref(), Some("chosen-model"));
        let disabled: TitleSettings =
            serde_json::from_str(r#"{"useAgentTitles":false}"#).unwrap();
        assert!(!disabled.use_agent_titles);
    }

    #[test]
    fn old_harness_preferences_default_to_automatic_titles() {
        let prefs: HarnessPrefsFile = serde_json::from_str(r#"{"disabled":["codex"]}"#).unwrap();
        assert_eq!(prefs.titles, TitleSettings::default());
        assert_eq!(prefs.disabled, vec![HarnessId::Codex]);
        assert!(prefs.native_subagents_off.is_empty());
        assert!(prefs.code_mode_on.is_empty());
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    struct DiscoveryHarness {
        started: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }
    #[async_trait::async_trait]
    impl Harness for DiscoveryHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Codex
        }
        fn display_name(&self) -> &str {
            "Discovery fixture"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[ReasoningLevel] {
            &[]
        }
        async fn models(&self) -> Result<Vec<zeron_proto::Model>, HarnessError> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(vec![])
        }
        async fn commands(&self) -> Result<Vec<zeron_proto::SlashCommand>, HarnessError> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(vec![])
        }
        async fn run(
            &self,
            _: zeron_proto::RunRequest,
            _: zeron_harness::RunControls,
        ) -> Result<
            futures::stream::BoxStream<'static, Result<AgentEvent, HarnessError>>,
            HarnessError,
        > {
            unreachable!("discovery must not start a conversation")
        }
    }

    #[tokio::test]
    async fn discovery_waits_for_updates_and_keeps_lease_after_caller_cancellation() {
        use std::time::Duration;
        for commands in [false, true] {
            let registry = Arc::new(HarnessRegistry::new());
            let harness = Arc::new(DiscoveryHarness {
                started: tokio::sync::Notify::new(),
                release: tokio::sync::Notify::new(),
            });
            registry.register(harness.clone());
            registry.begin_update(HarnessId::Codex);
            let installing = registry.update_lease(HarnessId::Codex).await;
            let caller = tokio::spawn({
                let registry = registry.clone();
                async move {
                    if commands {
                        registry
                            .discover_commands(HarnessId::Codex, Path::new("/tmp"))
                            .await
                            .map(|_| ())
                    } else {
                        registry.discover_models(HarnessId::Codex).await.map(|_| ())
                    }
                }
            });
            assert!(
                tokio::time::timeout(Duration::from_millis(30), harness.started.notified())
                    .await
                    .is_err()
            );
            drop(installing);
            registry.end_update(HarnessId::Codex);
            tokio::time::timeout(Duration::from_secs(1), harness.started.notified())
                .await
                .unwrap();
            caller.abort();
            assert!(caller.await.unwrap_err().is_cancelled());
            registry.begin_update(HarnessId::Codex);
            let mut writer = tokio::spawn({
                let registry = registry.clone();
                async move { registry.update_lease(HarnessId::Codex).await }
            });
            assert!(
                tokio::time::timeout(Duration::from_millis(30), &mut writer)
                    .await
                    .is_err()
            );
            harness.release.notify_one();
            drop(
                tokio::time::timeout(Duration::from_secs(1), writer)
                    .await
                    .unwrap()
                    .unwrap(),
            );
            registry.end_update(HarnessId::Codex);
        }
    }

    #[tokio::test]
    async fn queued_update_writer_precedes_later_dispatches() {
        let registry = Arc::new(HarnessRegistry::new());
        let running = registry.execution_lease(HarnessId::Codex).await;
        registry.begin_update(HarnessId::Codex);
        assert!(registry.update_pending(HarnessId::Codex));

        let writer_registry = registry.clone();
        let (writer_acquired_tx, writer_acquired_rx) = tokio::sync::oneshot::channel();
        let (release_writer_tx, release_writer_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let _writer = writer_registry.update_lease(HarnessId::Codex).await;
            let _ = writer_acquired_tx.send(());
            let _ = release_writer_rx.await;
        });
        tokio::task::yield_now().await;

        let reader_registry = registry.clone();
        let (reader_acquired_tx, reader_acquired_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let _reader = reader_registry.execution_lease(HarnessId::Codex).await;
            let _ = reader_acquired_tx.send(());
        });

        drop(running);
        writer_acquired_rx.await.unwrap();
        let mut reader_acquired_rx = Box::pin(reader_acquired_rx);
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(20),
                &mut reader_acquired_rx
            )
            .await
            .is_err(),
            "later reader jumped ahead of the queued update writer"
        );
        let _ = release_writer_tx.send(());
        registry.end_update(HarnessId::Codex);
        reader_acquired_rx.await.unwrap();
        assert!(!registry.update_pending(HarnessId::Codex));
    }

    #[test]
    fn update_marker_rejects_new_boundary_actions() {
        let registry = HarnessRegistry::new();
        assert_eq!(
            registry.while_update_clear(HarnessId::Codex, || 42),
            Some(42)
        );
        registry.begin_update(HarnessId::Codex);
        let mut called = false;
        assert_eq!(
            registry.while_update_clear(HarnessId::Codex, || called = true),
            None
        );
        assert!(!called);
        registry.end_update(HarnessId::Codex);
    }

    #[test]
    fn cloud_platform_registers_the_built_in_agents_only() {
        let registry = registry_for_platform(zeron_proto::CLOUD_PLATFORM);
        let mut ids: Vec<HarnessId> = registry.descriptors().iter().map(|d| d.id).collect();
        ids.retain(|id| *id != HarnessId::Mock);
        let mut expected = CLOUD_HARNESS_IDS.to_vec();
        ids.sort_by_key(|id| id.as_str());
        expected.sort_by_key(|id| id.as_str());
        assert_eq!(ids, expected);
        let agent = HarnessId::from_slug("acp.gemini").unwrap();
        assert!(!registry.is_registered(agent));
        let enabled = registry.enabled_set();
        assert!(
            enabled.iter().all(|id| CLOUD_HARNESS_IDS.contains(id)),
            "{enabled:?}"
        );
        let laptop = registry_for_platform("macos");
        assert!(laptop.is_registered(HarnessId::Cursor));
        assert!(laptop.is_registered(HarnessId::Opencode));
    }

    #[test]
    fn cloud_harness_ids_mirror_the_proto_contract() {
        let names: Vec<String> = CLOUD_HARNESS_IDS
            .iter()
            .map(|id| {
                serde_json::to_value(id)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut expected: Vec<&str> = zeron_proto::CLOUD_HARNESSES.to_vec();
        let mut names = names;
        names.sort_unstable();
        expected.sort_unstable();
        assert_eq!(names, expected);
    }

    #[tokio::test]
    async fn run_environment_fills_env_only_when_installed() {
        struct Fill;
        #[async_trait::async_trait]
        impl RunEnvironment for Fill {
            async fn prepare(
                &self,
                harness: HarnessId,
                _chat_id: Option<&str>,
                request: &mut zeron_proto::RunRequest,
            ) -> Result<(), String> {
                request.env.insert("HARNESS".into(), format!("{harness:?}"));
                Ok(())
            }
        }
        let mut request: zeron_proto::RunRequest = serde_json::from_str(
            r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"workspace-write","resume":null}"#,
        )
        .unwrap();
        let registry = HarnessRegistry::new();
        registry
            .prepare_run(HarnessId::Codex, None, &mut request)
            .await
            .unwrap();
        assert!(request.env.is_empty());
        registry.set_run_environment(Arc::new(Fill));
        registry
            .prepare_run(HarnessId::Codex, None, &mut request)
            .await
            .unwrap();
        assert_eq!(
            request.env.get("HARNESS").map(String::as_str),
            Some("Codex")
        );
    }

    #[tokio::test]
    async fn runs_carry_the_commit_credit_hooks() {
        let data = tempfile::tempdir().unwrap();
        let mut request: zeron_proto::RunRequest = serde_json::from_str(
            r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"workspace-write","resume":null}"#,
        )
        .unwrap();
        let registry = HarnessRegistry::new();
        let credit = Arc::new(crate::commit_credit::CommitCredit::open(data.path(), false));
        credit.set(true).unwrap();
        registry.set_commit_credit(credit.clone());
        registry
            .prepare_run(HarnessId::ClaudeCode, None, &mut request)
            .await
            .unwrap();
        let hooks = data.path().join("git-hooks");
        assert_eq!(
            request.env.get("GIT_CONFIG_KEY_0").map(String::as_str),
            Some("core.hooksPath")
        );
        assert_eq!(
            request.env.get("GIT_CONFIG_VALUE_0").map(String::as_str),
            Some(hooks.to_string_lossy().as_ref())
        );
        assert!(hooks.join("commit-msg").exists());

        credit.set(false).unwrap();
        request.env.clear();
        registry
            .prepare_run(HarnessId::ClaudeCode, None, &mut request)
            .await
            .unwrap();
        assert!(request.env.is_empty());
    }

    #[test]
    fn descriptors_derive_installed_and_enabled_from_one_probe() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let registry = HarnessRegistry::new();
        let probes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&probes);
        registry.register_lazy(
            HarnessDescriptor {
                icon: None,
                probe_inconclusive: false,
        probe_retry_after_ms: None,
                id: HarnessId::ClaudeCode,
                name: "Claude Code".into(),
                supports_steering: true,
                steering_mode: SteeringMode::StepBoundary,
                reasoning_levels: vec![],
                installed: true,
                can_install: false,
                enabled: None,
                access_modes: Vec::new(),
                supports_plan: false,
            },
            Box::new(move || counted.fetch_add(1, Ordering::SeqCst) >= 1),
            Box::new(|| Err(HarnessError::NotInstalled("test slot".into()))),
        );
        let first = registry.descriptors();
        assert_eq!(probes.load(Ordering::SeqCst), 1);
        assert!(!first[0].installed);
        assert_eq!(first[0].enabled, Some(false));

        let second = registry.descriptors();
        assert_eq!(probes.load(Ordering::SeqCst), 2);
        assert!(second[0].installed);
        assert_eq!(second[0].enabled, Some(true));
        assert!(!second[0].probe_inconclusive);
    }
}
