use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeron_harness::{
    CatalogFailure, CatalogFailureCode, Harness, HarnessError, ModelCatalog, ModelContext,
};
use zeron_proto::Model;

const SCHEMA: u32 = 3;

#[derive(Serialize, Deserialize)]
struct Saved {
    schema_version: u32,
    fetched_at: u64,
    binary_version: Option<String>,
    catalog: Vec<Model>,
}

fn location(root: &Path, harness: &dyn Harness, context: &ModelContext) -> PathBuf {
    let id = serde_json::to_value(harness.id()).unwrap();
    root.join("model-catalogs")
        .join(id.as_str().unwrap())
        .join(format!("{}.json", context.hash))
}
fn read(path: &Path, context: &ModelContext) -> Option<Vec<Model>> {
    let saved: Saved = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (saved.schema_version == SCHEMA
        && saved.binary_version == context.binary_version
        && !saved.catalog.is_empty())
    .then_some(saved.catalog)
}
fn save(path: &Path, context: &ModelContext, models: &[Model]) -> std::io::Result<()> {
    if models.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(path.parent().unwrap())?;
    let bytes = serde_json::to_vec(&Saved {
        schema_version: SCHEMA,
        fetched_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        binary_version: context.binary_version.clone(),
        catalog: models.to_vec(),
    })?;
    let staging = path.with_extension(format!("{}.partial", uuid::Uuid::new_v4()));
    let result = (|| {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&staging)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&staging, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(staging);
    }
    result
}
struct PathCommitSlot {
    committed: std::sync::Mutex<u64>,
}

struct PathEntry {
    in_flight: usize,
    slot: Arc<PathCommitSlot>,
}

struct CommitState {
    next_gen: u64,
    paths: std::collections::HashMap<PathBuf, PathEntry>,
}

fn commit_state() -> &'static std::sync::Mutex<CommitState> {
    static STATE: std::sync::OnceLock<std::sync::Mutex<CommitState>> = std::sync::OnceLock::new();
    STATE.get_or_init(|| {
        std::sync::Mutex::new(CommitState {
            next_gen: 0,
            paths: std::collections::HashMap::new(),
        })
    })
}

struct PathCommitGuard {
    path: PathBuf,
    generation: u64,
    slot: Arc<PathCommitSlot>,
}

impl PathCommitGuard {
    fn enter(path: PathBuf) -> Self {
        let mut state = commit_state()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.next_gen = state.next_gen.wrapping_add(1).max(1);
        let generation = state.next_gen;
        let entry = state.paths.entry(path.clone()).or_insert_with(|| PathEntry {
            in_flight: 0,
            slot: Arc::new(PathCommitSlot {
                committed: std::sync::Mutex::new(0),
            }),
        });
        entry.in_flight += 1;
        let slot = entry.slot.clone();
        Self {
            path,
            generation,
            slot,
        }
    }
}

impl Drop for PathCommitGuard {
    fn drop(&mut self) {
        let mut state = commit_state()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let remove = match state.paths.get_mut(&self.path) {
            Some(entry) => {
                entry.in_flight = entry.in_flight.saturating_sub(1);
                entry.in_flight == 0
            }
            None => false,
        };
        if remove {
            state.paths.remove(&self.path);
        }
    }
}

fn commit_with_slot(slot: &PathCommitSlot, generation: u64, apply: impl FnOnce() -> bool) {
    let mut committed = slot
        .committed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if *committed > generation {
        return;
    }
    if apply() {
        *committed = generation;
    }
}

enum ContextCheck {
    Unchanged,
    Changed,
    Uncheckable,
}

async fn check_context(
    harness: &dyn Harness,
    expected: &ModelContext,
    budget: Duration,
) -> ContextCheck {
    match harness.resolve_model_context(budget).await {
        Ok(Some(now))
            if (now.hash == expected.hash && now.cacheable == expected.cacheable)
                || (!expected.cacheable
                    && expected.sample_fingerprint.is_some()
                    && now.sample_fingerprint == expected.sample_fingerprint) =>
        {
            ContextCheck::Unchanged
        }
        Ok(Some(_)) => ContextCheck::Changed,
        Ok(None) | Err(_) => ContextCheck::Uncheckable,
    }
}

fn static_fallback(harness: &dyn Harness) -> Result<ModelCatalog, HarnessError> {
    let models = harness.fallback_models();
    if models.is_empty() {
        return Err(HarnessError::Protocol(
            "model catalog unavailable; retry".into(),
        ));
    }
    Ok(ModelCatalog {
        models,
        source: "static",
    })
}

pub(crate) async fn list_with_lease(
    root: &Path,
    harness: Arc<dyn Harness>,
    force: bool,
    lease: Option<Arc<tokio::sync::OwnedRwLockReadGuard<()>>>,
) -> Result<Vec<Model>, HarnessError> {
    let root = root.to_path_buf();
    tokio::spawn(async move {
        let _lease = lease.clone();
        list_inner(&root, harness, force, lease).await
    })
    .await
    .map_err(|error| HarnessError::Protocol(format!("model discovery task failed: {error}")))?
}

#[cfg(test)]
async fn list(
    root: &Path,
    harness: Arc<dyn Harness>,
    force: bool,
) -> Result<Vec<Model>, HarnessError> {
    list_with_lease(root, harness, force, None).await
}

async fn list_inner(
    root: &Path,
    harness: Arc<dyn Harness>,
    force: bool,
    lease: Option<Arc<tokio::sync::OwnedRwLockReadGuard<()>>>,
) -> Result<Vec<Model>, HarnessError> {
    list_inner_with_claude_config(root, harness, force, lease, None).await
}

async fn list_inner_with_claude_config(
    root: &Path,
    harness: Arc<dyn Harness>,
    force: bool,
    lease: Option<Arc<tokio::sync::OwnedRwLockReadGuard<()>>>,
    claude_config_override: Option<&Path>,
) -> Result<Vec<Model>, HarnessError> {
    let hosted = crate::hosted_models::HostedModels::shared(root);
    let overlay = |catalog: ModelCatalog, cli: Option<&str>| {
        let source = if catalog.source == "static" {
            crate::hosted_models::Source::BuiltIn
        } else {
            crate::hosted_models::Source::Cli
        };
        hosted.apply(harness.id(), catalog.models, cli, source)
    };
    let initial_budget = if force {
        Duration::from_millis(1500)
    } else {
        Duration::from_millis(100)
    };
    let mut initial = harness
        .resolve_model_context(initial_budget)
        .await
        .map_err(|error| {
            let failure = CatalogFailure::from(error);
            tracing::warn!(code = %failure.code, error = %failure, "Model discovery context unavailable");
            HarnessError::from(failure)
        })?;
    if initial.is_none() && !force && harness.id() == zeron_proto::HarnessId::ClaudeCode {
        initial = harness
            .resolve_model_context(Duration::from_millis(1500))
            .await
            .map_err(|error| {
                let failure = CatalogFailure::from(error);
                tracing::warn!(code = %failure.code, error = %failure, "Model discovery context unavailable");
                HarnessError::from(failure)
            })?;
    }
    if harness.id() == zeron_proto::HarnessId::ClaudeCode
        && initial.as_ref().is_some_and(|ctx| !ctx.cacheable)
    {
        let seed_root = root.to_path_buf();
        let seed_cfg = claude_config_override.map(Path::to_path_buf);
        let seeded = tokio::task::spawn_blocking(move || match seed_cfg {
            Some(cfg) => crate::agent_accounts::seed_verified_claude_bindings_for(&seed_root, &cfg),
            None => crate::agent_accounts::seed_verified_claude_bindings_from_data_dir(&seed_root),
        })
        .await
        .unwrap_or(false);
        if seeded {
            initial = harness
                .resolve_model_context(Duration::from_millis(1500))
                .await
                .map_err(|error| {
                    let failure = CatalogFailure::from(error);
                    tracing::warn!(code = %failure.code, error = %failure, "Model discovery context unavailable");
                    HarnessError::from(failure)
                })?;
        }
    }
    let Some(context) = initial else {
        if harness.id() == zeron_proto::HarnessId::ClaudeCode {
            let result = tokio::spawn({
                let harness = harness.clone();
                async move {
                    let _lease = lease;
                    harness.model_catalog_uncached().await
                }
            })
            .await
            .map_err(|error| {
                HarnessError::Protocol(format!("model discovery task failed: {error}"))
            })?;
            let cli = tokio::task::spawn_blocking({
                let harness = harness.clone();
                move || {
                    harness
                        .executable_path()
                        .and_then(|path| zeron_harness::binary_version(&path))
                }
            })
            .await
            .ok()
            .flatten();
            if harness
                .resolve_model_context(Duration::from_millis(1500))
                .await
                .ok()
                .flatten()
                .is_some()
            {
                return Err(HarnessError::Protocol(
                    "model discovery context changed; retry".into(),
                ));
            }
            let catalog = match result {
                Ok(catalog) if !catalog.models.is_empty() => catalog,
                Err(error) if !CatalogFailure::classify(&error).allows_stale() => {
                    if CatalogFailure::classify(&error) == CatalogFailureCode::AuthRequired {
                        ModelCatalog {
                            models: harness.fallback_models(),
                            source: "static",
                        }
                    } else {
                        return Err(CatalogFailure::from(error).into());
                    }
                }
                result => {
                    tracing::warn!(
                        ok = result.is_ok(),
                        "Model discovery unavailable without verifiable context"
                    );
                    static_fallback(harness.as_ref())?
                }
            };
            tracing::info!(
                harness = ?harness.id(),
                source = catalog.source,
                binary_version = ?cli,
                model_count = catalog.models.len(),
                "Model discovery"
            );
            return Ok(overlay(catalog, cli.as_deref()));
        }
        return tokio::spawn({
            let harness = harness.clone();
            async move {
                let _lease = lease;
                harness.model_catalog(force).await
            }
        })
        .await
        .map_err(|error| HarnessError::Protocol(format!("model discovery task failed: {error}")))?
        .map(|catalog| overlay(catalog, None));
    };
    enum RefreshOutcome {
        Done(Result<ModelCatalog, HarnessError>),
        ContextChanged,
        Uncheckable,
    }
    let path = location(root, harness.as_ref(), &context);
    let disk = context.cacheable.then(|| read(&path, &context)).flatten();
    let commit_guard = context
        .cacheable
        .then(|| PathCommitGuard::enter(path.clone()));
    let mut refresh = tokio::spawn({
        let harness = harness.clone();
        let context = context.clone();
        let path = path.clone();
        async move {
            let _lease = lease;
            let commit_guard = commit_guard;
            let result = harness
                .model_catalog_with_context(force, Some(&context))
                .await;
            match check_context(harness.as_ref(), &context, Duration::from_millis(1500)).await {
                ContextCheck::Unchanged => {}
                ContextCheck::Changed => return RefreshOutcome::ContextChanged,
                ContextCheck::Uncheckable => return RefreshOutcome::Uncheckable,
            }
            if let Some(ref guard) = commit_guard {
                let commit_gen = guard.generation;
                let retire = match &result {
                    Err(error) => {
                        let code = CatalogFailure::classify(error);
                        tracing::warn!(%code, %error, "Model discovery failed");
                        !code.allows_stale()
                    }
                    Ok(_) => false,
                };
                let to_save = match &result {
                    Ok(catalog) if catalog.source == "live" || catalog.source == "cache" => {
                        Some((catalog.source == "live", catalog.models.clone()))
                    }
                    _ => None,
                };
                if retire || to_save.is_some() {
                    let commit_path = path.clone();
                    let commit_context = context.clone();
                    let commit_slot = guard.slot.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        commit_with_slot(&commit_slot, commit_gen, || {
                            if retire {
                                match std::fs::remove_file(&commit_path) {
                                    Ok(()) => true,
                                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                        true
                                    }
                                    Err(error) => {
                                        tracing::warn!(%error, "Could not retire model catalog");
                                        false
                                    }
                                }
                            } else if let Some((is_live, models)) = to_save {
                                if !is_live && read(&commit_path, &commit_context).is_some() {
                                    return false;
                                }
                                match save(&commit_path, &commit_context, &models) {
                                    Ok(()) => true,
                                    Err(error) => {
                                        tracing::warn!(%error, "Could not persist model catalog");
                                        false
                                    }
                                }
                            } else {
                                false
                            }
                        });
                    })
                    .await;
                    match check_context(harness.as_ref(), &context, Duration::from_millis(1500))
                        .await
                    {
                        ContextCheck::Unchanged => {}
                        ContextCheck::Changed => return RefreshOutcome::ContextChanged,
                        ContextCheck::Uncheckable => return RefreshOutcome::Uncheckable,
                    }
                }
            }
            RefreshOutcome::Done(result)
        }
    });
    let (result, fast_disk) = if disk.is_some() && !force {
        match tokio::time::timeout(Duration::from_millis(100), &mut refresh).await {
            Ok(outcome) => (Some(outcome), disk),
            Err(_) => {
                match check_context(harness.as_ref(), &context, Duration::from_millis(100)).await {
                    ContextCheck::Unchanged => {
                        match futures::future::FutureExt::now_or_never(&mut refresh) {
                            Some(outcome) => (Some(outcome), disk),
                            None => (None, disk),
                        }
                    }
                    ContextCheck::Changed => {
                        return Err(HarnessError::Protocol(
                            "model discovery context changed; retry".into(),
                        ));
                    }
                    ContextCheck::Uncheckable => match refresh.await {
                        Ok(RefreshOutcome::Done(res)) => (Some(Ok(RefreshOutcome::Done(res))), disk),
                        other => (Some(other), None),
                    },
                }
            }
        }
    } else {
        (Some(refresh.await), disk)
    };
    let catalog = match result {
        Some(Ok(RefreshOutcome::ContextChanged)) => {
            return Err(HarnessError::Protocol(
                "model discovery context changed; retry".into(),
            ));
        }
        Some(Ok(RefreshOutcome::Uncheckable)) => {
            return Err(HarnessError::Protocol(
                "model discovery context unavailable; retry".into(),
            ));
        }
        Some(Ok(RefreshOutcome::Done(Ok(catalog)))) if !catalog.models.is_empty() => catalog,
        Some(Ok(RefreshOutcome::Done(Err(error)))) if !CatalogFailure::classify(&error).allows_stale() => {
            if harness.id() == zeron_proto::HarnessId::ClaudeCode
                && CatalogFailure::classify(&error) == CatalogFailureCode::AuthRequired
            {
                ModelCatalog {
                    models: harness.fallback_models(),
                    source: "static",
                }
            } else {
                return Err(CatalogFailure::from(error).into());
            }
        }
        result => {
            tracing::warn!(ok = result.is_some(), binary_path = %context.binary_path.display(), binary_version = ?context.binary_version, "Model discovery unavailable");
            match fast_disk {
                Some(models) => ModelCatalog {
                    models,
                    source: "cache",
                },
                None => match result {
                    // (Its own reason when it gave one, so the picker can say it.)
                    Some(Ok(RefreshOutcome::Done(Err(error)))) if harness.fallback_models().is_empty() => {
                        return Err(CatalogFailure::from(error).into());
                    }
                    _ => static_fallback(harness.as_ref())?,
                },
            }
        }
    };
    tracing::info!(harness = ?harness.id(), source = catalog.source, binary_path = %context.binary_path.display(), binary_version = ?context.binary_version, model_count = catalog.models.len(), "Model discovery");
    Ok(overlay(catalog, context.binary_version.as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context(hash: &str) -> ModelContext {
        ModelContext {
            hash: hash.into(),
            sample_fingerprint: None,
            binary_path: "fixture".into(),
            binary_version: Some("1.0.0".into()),
            cacheable: true,
        }
    }
    fn models() -> Vec<Model> {
        vec![Model {
            default: false,
            id: "live".into(),
            label: "Live".into(),
            provider: None,
            description: None,
            reasoning_levels: vec![],
            options: vec![],
        }]
    }
    struct Probe {
        account: std::sync::atomic::AtomicUsize,
        fail: std::sync::atomic::AtomicBool,
        delay: std::sync::atomic::AtomicBool,
        forced: std::sync::atomic::AtomicBool,
        cached: std::sync::atomic::AtomicBool,
        failure: std::sync::Mutex<String>,
        harness: zeron_proto::HarnessId,
        no_fallback: std::sync::atomic::AtomicBool,
    }
    impl Probe {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                account: 1.into(),
                fail: false.into(),
                delay: false.into(),
                forced: false.into(),
                cached: false.into(),
                failure: std::sync::Mutex::new("offline".into()),
                harness: zeron_proto::HarnessId::Codex,
                no_fallback: false.into(),
            })
        }
    }
    use std::sync::atomic::Ordering::SeqCst;
    #[async_trait::async_trait]
    impl Harness for Probe {
        fn id(&self) -> zeron_proto::HarnessId {
            self.harness
        }
        fn display_name(&self) -> &str {
            "Fixture"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> zeron_proto::SteeringMode {
            zeron_proto::SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
            &[]
        }
        fn model_context(&self) -> Result<Option<ModelContext>, HarnessError> {
            Ok(Some(context(&self.account.load(SeqCst).to_string())))
        }
        fn fallback_models(&self) -> Vec<Model> {
            if self.no_fallback.load(SeqCst) {
                return Vec::new();
            }
            let mut rows = models();
            rows[0].id = "static".into();
            rows
        }
        async fn models(&self) -> Result<Vec<Model>, HarnessError> {
            Ok(models())
        }
        async fn model_catalog(&self, force: bool) -> Result<ModelCatalog, HarnessError> {
            self.forced.store(force, SeqCst);
            if self.delay.load(SeqCst) {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            if self.fail.load(SeqCst) {
                return Err(HarnessError::Protocol(self.failure.lock().unwrap().clone()));
            }
            Ok(ModelCatalog {
                models: models(),
                source: if self.cached.load(SeqCst) {
                    "cache"
                } else {
                    "live"
                },
            })
        }
        async fn run(
            &self,
            _: zeron_proto::RunRequest,
            _: zeron_harness::RunControls,
        ) -> Result<
            futures::stream::BoxStream<'static, Result<zeron_proto::AgentEvent, HarnessError>>,
            HarnessError,
        > {
            unreachable!()
        }
    }
    #[tokio::test]
    async fn background_refresh_holds_lease_after_cached_reply() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        list(dir.path(), probe.clone(), false).await.unwrap();
        probe.delay.store(true, SeqCst);
        let gate = Arc::new(tokio::sync::RwLock::new(()));
        let lease = Arc::new(gate.clone().read_owned().await);
        list_with_lease(dir.path(), probe, false, Some(lease))
            .await
            .unwrap();
        assert!(
            gate.try_write().is_err(),
            "background probe must block updates"
        );
        let _writer = tokio::time::timeout(Duration::from_secs(2), gate.write())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn cancelled_catalog_request_holds_lease_until_probe_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let probe = Probe::new();
        probe.delay.store(true, SeqCst);
        let gate = Arc::new(tokio::sync::RwLock::new(()));
        let lease = Arc::new(gate.clone().read_owned().await);
        let task = tokio::spawn({
            let probe = probe.clone();
            async move { list_with_lease(&root, probe, true, Some(lease)).await }
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while !probe.forced.load(SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        task.abort();
        let _ = task.await;
        assert!(
            gate.try_write().is_err(),
            "cancelled RPC must not unlock a running probe"
        );
        let _writer = tokio::time::timeout(Duration::from_secs(2), gate.write())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn auth_and_missing_binary_failures_retire_disk_instead_of_serving_it() {
        for message in ["not logged in", "spawn ENOENT"] {
            let dir = tempfile::tempdir().unwrap();
            let probe = Probe::new();
            list(dir.path(), probe.clone(), false).await.unwrap();
            probe.fail.store(true, SeqCst);
            *probe.failure.lock().unwrap() = message.into();
            let error = list(dir.path(), probe.clone(), true).await.unwrap_err();
            assert!(!CatalogFailure::classify(&error).allows_stale());
            let context = probe.model_context().unwrap().unwrap();
            assert!(!location(dir.path(), probe.as_ref(), &context).exists());
        }
    }
    #[tokio::test]
    async fn logged_out_claude_uses_curated_rows_instead_of_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut probe = Probe::new();
        Arc::get_mut(&mut probe).unwrap().harness = zeron_proto::HarnessId::ClaudeCode;
        list(dir.path(), probe.clone(), false).await.unwrap();
        probe.fail.store(true, SeqCst);
        *probe.failure.lock().unwrap() = "authentication required".into();
        assert_eq!(list(dir.path(), probe, true).await.unwrap()[0].id, "static");
    }

    #[tokio::test]
    async fn successful_memory_catalog_is_saved_if_disk_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        probe.cached.store(true, SeqCst);
        assert_eq!(
            list(dir.path(), probe.clone(), false).await.unwrap(),
            models()
        );
        let context = probe.model_context().unwrap().unwrap();
        assert_eq!(
            read(&location(dir.path(), probe.as_ref(), &context), &context),
            Some(models())
        );
    }

    #[tokio::test]
    async fn live_catalog_persists_and_same_context_failure_uses_disk_before_static() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        assert_eq!(
            list(dir.path(), probe.clone(), true).await.unwrap(),
            models()
        );
        assert!(probe.forced.load(SeqCst));
        let restarted = Probe::new();
        restarted.fail.store(true, SeqCst);
        assert_eq!(
            list(dir.path(), restarted.clone(), false).await.unwrap(),
            models()
        );
        restarted.account.store(2, SeqCst);
        assert_eq!(
            list(dir.path(), restarted, false).await.unwrap()[0].id,
            "static"
        );
        assert!(!dir.path().join("model-catalogs/codex/2.json").exists());
    }
    #[tokio::test]
    async fn slow_live_probe_returns_disk_and_finishes_in_background() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        let context = probe.model_context().unwrap().unwrap();
        let path = location(dir.path(), probe.as_ref(), &context);
        let mut old = models();
        old[0].id = "old-live".into();
        save(&path, &context, &old).unwrap();
        probe.delay.store(true, SeqCst);
        assert_eq!(list(dir.path(), probe, false).await.unwrap(), old);
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(read(&path, &context), Some(models()));
    }
    #[tokio::test]
    async fn a_forced_list_waits_for_the_probe_over_the_kept_one() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        let context = probe.model_context().unwrap().unwrap();
        let path = location(dir.path(), probe.as_ref(), &context);
        let mut old = models();
        old[0].id = "old-live".into();
        save(&path, &context, &old).unwrap();
        probe.delay.store(true, SeqCst);
        assert_eq!(list(dir.path(), probe, true).await.unwrap(), models());
    }
    #[tokio::test]
    async fn a_forced_list_waits_for_the_agent_instead_of_its_disk_copy() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        let context = probe.model_context().unwrap().unwrap();
        let path = location(dir.path(), probe.as_ref(), &context);
        let mut old = models();
        old[0].id = "old-live".into();
        save(&path, &context, &old).unwrap();
        probe.delay.store(true, SeqCst);
        assert_eq!(list(dir.path(), probe, true).await.unwrap(), models());
    }

    #[tokio::test]
    async fn no_models_anywhere_says_the_agents_own_reason() {
        let dir = tempfile::tempdir().unwrap();
        let mut probe = Probe::new();
        Arc::get_mut(&mut probe).unwrap().harness = zeron_proto::HarnessId::Cursor;
        probe.no_fallback.store(true, SeqCst);
        probe.fail.store(true, SeqCst);
        *probe.failure.lock().unwrap() = "cursor model discovery failed: 503 upstream".into();
        let error = list(dir.path(), probe, true).await.unwrap_err();
        assert!(error.to_string().contains("503"), "{error}");
    }

    #[tokio::test]
    async fn account_swap_during_probe_never_publishes_or_persists_old_account() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        probe.delay.store(true, SeqCst);
        let swap = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            probe.account.store(2, SeqCst);
        };
        let (result, _) = tokio::join!(list(dir.path(), probe.clone(), false), swap);
        assert!(result.is_err());
        assert!(!dir.path().join("model-catalogs").exists());
    }

    #[test]
    fn saved_catalog_roundtrip_rejects_corrupt_empty_and_future_schemas() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let context = context("first");
        assert!(read(&path, &context).is_none());
        save(&path, &context, &models()).unwrap();
        assert_eq!(read(&path, &context), Some(models()));
        let mut wrong = context.clone();
        wrong.binary_version = Some("2.0.0".into());
        assert!(read(&path, &wrong).is_none());
        for value in ["broken".to_owned(), serde_json::json!({"schema_version":SCHEMA + 1,"fetched_at":0,"binary_version":"1.0.0","catalog":models()}).to_string(), serde_json::json!({"schema_version":1,"fetched_at":0,"binary_version":"1.0.0","catalog":models()}).to_string(), serde_json::json!({"schema_version":SCHEMA,"fetched_at":0,"binary_version":"1.0.0","catalog":[]}).to_string()] {
            std::fs::write(&path, value).unwrap(); assert!(read(&path, &context).is_none());
        }
    }

    #[tokio::test]
    async fn none_context_bypasses_disk_cache_holds_lease_and_uses_fallback_on_error() {
        struct UnverifiedProbe {
            sample: std::sync::atomic::AtomicUsize,
            uncheckable: std::sync::atomic::AtomicBool,
            slow_first_budget: std::sync::atomic::AtomicBool,
            fail: std::sync::atomic::AtomicBool,
            delay: std::sync::atomic::AtomicBool,
            started: std::sync::atomic::AtomicBool,
            context_calls: std::sync::atomic::AtomicUsize,
            uncached_calls: std::sync::atomic::AtomicUsize,
            saw_initial_context: std::sync::atomic::AtomicBool,
            auth_fail: std::sync::atomic::AtomicBool,
        }
        #[async_trait::async_trait]
        impl Harness for UnverifiedProbe {
            fn id(&self) -> zeron_proto::HarnessId {
                zeron_proto::HarnessId::ClaudeCode
            }
            fn display_name(&self) -> &str {
                "Claude"
            }
            fn supports_steering(&self) -> bool {
                false
            }
            fn steering_mode(&self) -> zeron_proto::SteeringMode {
                zeron_proto::SteeringMode::TurnBoundary
            }
            fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
                &[]
            }
            fn model_context(&self) -> Result<Option<ModelContext>, HarnessError> {
                self.context_calls.fetch_add(1, SeqCst);
                if self.uncheckable.load(SeqCst) {
                    return Ok(None);
                }
                let sample = self.sample.load(SeqCst);
                Ok(Some(ModelContext {
                    hash: format!("opaque-{sample}"),
                    sample_fingerprint: Some(format!("opaque-{sample}")),
                    binary_path: "fixture".into(),
                    binary_version: Some("1.0.0".into()),
                    cacheable: false,
                }))
            }
            async fn resolve_model_context(
                &self,
                budget: Duration,
            ) -> Result<Option<ModelContext>, HarnessError> {
                if self.slow_first_budget.load(SeqCst) && budget <= Duration::from_millis(100) {
                    self.context_calls.fetch_add(1, SeqCst);
                    return Ok(None);
                }
                self.model_context()
            }
            fn fallback_models(&self) -> Vec<Model> {
                let mut rows = models();
                rows[0].id = "static".into();
                rows
            }
            async fn models(&self) -> Result<Vec<Model>, HarnessError> {
                Ok(models())
            }
            async fn model_catalog(&self, _force: bool) -> Result<ModelCatalog, HarnessError> {
                self.started.store(true, SeqCst);
                if self.delay.load(SeqCst) {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                if self.auth_fail.load(SeqCst) {
                    return Err(HarnessError::Protocol("authentication required".into()));
                }
                if self.fail.load(SeqCst) {
                    return Err(HarnessError::Protocol("offline".into()));
                }
                Ok(ModelCatalog {
                    models: models(),
                    source: "live",
                })
            }
            async fn model_catalog_uncached(&self) -> Result<ModelCatalog, HarnessError> {
                self.uncached_calls.fetch_add(1, SeqCst);
                self.model_catalog(true).await
            }
            async fn model_catalog_with_context(
                &self,
                force: bool,
                context: Option<&ModelContext>,
            ) -> Result<ModelCatalog, HarnessError> {
                if context.is_some() {
                    self.saw_initial_context.store(true, SeqCst);
                }
                self.model_catalog(force).await
            }
            async fn run(
                &self,
                _: zeron_proto::RunRequest,
                _: zeron_harness::RunControls,
            ) -> Result<
                futures::stream::BoxStream<'static, Result<zeron_proto::AgentEvent, HarnessError>>,
                HarnessError,
            > {
                unreachable!()
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let probe = Arc::new(UnverifiedProbe {
            sample: 1.into(),
            uncheckable: false.into(),
            slow_first_budget: false.into(),
            fail: false.into(),
            delay: false.into(),
            started: false.into(),
            context_calls: 0.into(),
            uncached_calls: 0.into(),
            saw_initial_context: false.into(),
            auth_fail: false.into(),
        });
        assert_eq!(list(dir.path(), probe.clone(), false).await.unwrap(), models());
        assert!(probe.saw_initial_context.load(SeqCst));
        assert_eq!(probe.context_calls.load(SeqCst), 2);
        assert!(!dir.path().join("model-catalogs").exists());

        probe.slow_first_budget.store(true, SeqCst);
        assert_eq!(
            list(dir.path(), probe.clone(), false).await.unwrap(),
            models(),
            "startup context read exceeding 100ms must retry with bounded budget and discover live models"
        );
        probe.slow_first_budget.store(false, SeqCst);

        probe.delay.store(true, SeqCst);
        let swap = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            probe.sample.store(2, SeqCst);
        };
        let (swapped, _) = tokio::join!(list(dir.path(), probe.clone(), false), swap);
        assert!(
            swapped.is_err(),
            "switching between two unverified opaque accounts mid-probe must trigger context-change retry"
        );
        assert!(!dir.path().join("model-catalogs").exists());

        let become_uncheckable = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            probe.uncheckable.store(true, SeqCst);
        };
        let (err_after_uncheckable, _) =
            tokio::join!(list(dir.path(), probe.clone(), false), become_uncheckable);
        assert!(
            err_after_uncheckable
                .unwrap_err()
                .to_string()
                .contains("context unavailable; retry"),
            "when credentials cannot be verified after probe, return retryable error instead of unverified live models or silent static"
        );

        probe.delay.store(false, SeqCst);
        let stale_ctx = context("stale-claude");
        let stale_path = location(dir.path(), probe.as_ref(), &stale_ctx);
        let mut stale_rows = models();
        stale_rows[0].id = "stale-disk".into();
        save(&stale_path, &stale_ctx, &stale_rows).unwrap();
        assert_eq!(
            list(dir.path(), probe.clone(), false).await.unwrap(),
            models(),
            "persistently uncheckable Keychain context must still run bounded uncached live discovery and ignore account-scoped disk cache"
        );
        assert_eq!(probe.uncached_calls.load(SeqCst), 1);
        assert_eq!(read(&stale_path, &stale_ctx), Some(stale_rows.clone()));
        assert_eq!(
            std::fs::read_dir(stale_path.parent().unwrap())
                .unwrap()
                .count(),
            1,
            "uncached discovery must not create any new disk cache file"
        );

        probe.auth_fail.store(true, SeqCst);
        assert_eq!(
            list(dir.path(), probe.clone(), false).await.unwrap()[0].id,
            "static",
            "AuthRequired during uncached Claude discovery returns curated static rows"
        );
        probe.auth_fail.store(false, SeqCst);

        probe.delay.store(true, SeqCst);
        let became_verifiable = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            probe.uncheckable.store(false, SeqCst);
        };
        let (recheck_err, _) =
            tokio::join!(list(dir.path(), probe.clone(), false), became_verifiable);
        assert!(
            recheck_err
                .unwrap_err()
                .to_string()
                .contains("context changed; retry"),
            "when context becomes verifiable during uncached Claude discovery, return retryable context-change error"
        );
        probe.uncheckable.store(true, SeqCst);

        probe.started.store(false, SeqCst);
        let uncached_gate = Arc::new(tokio::sync::RwLock::new(()));
        let uncached_lease = Arc::new(uncached_gate.clone().read_owned().await);
        let uncached_root = dir.path().to_path_buf();
        let uncached_task = tokio::spawn({
            let probe = probe.clone();
            async move { list_with_lease(&uncached_root, probe, false, Some(uncached_lease)).await }
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while !probe.started.load(SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        uncached_task.abort();
        let _ = uncached_task.await;
        assert!(uncached_gate.try_write().is_err());
        let _writer = tokio::time::timeout(Duration::from_secs(2), uncached_gate.write())
            .await
            .unwrap();
        probe.delay.store(false, SeqCst);
        let _ = std::fs::remove_dir_all(dir.path().join("model-catalogs"));

        probe.uncheckable.store(false, SeqCst);
        probe.fail.store(true, SeqCst);
        assert_eq!(
            list(dir.path(), probe.clone(), false).await.unwrap()[0].id,
            "static"
        );

        probe.fail.store(false, SeqCst);
        probe.delay.store(true, SeqCst);
        probe.started.store(false, SeqCst);
        let gate = Arc::new(tokio::sync::RwLock::new(()));
        let lease = Arc::new(gate.clone().read_owned().await);
        let root = dir.path().to_path_buf();
        let task = tokio::spawn({
            let probe = probe.clone();
            async move { list_with_lease(&root, probe, false, Some(lease)).await }
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while !probe.started.load(SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        task.abort();
        let _ = task.await;
        assert!(gate.try_write().is_err());
        let _writer = tokio::time::timeout(Duration::from_secs(2), gate.write())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn fast_path_retains_disk_after_long_check_and_honors_completed_auth_failure() {
        struct RaceProbe {
            mode: std::sync::atomic::AtomicU8,
            context_reads: std::sync::atomic::AtomicUsize,
        }
        #[async_trait::async_trait]
        impl Harness for RaceProbe {
            fn id(&self) -> zeron_proto::HarnessId {
                zeron_proto::HarnessId::ClaudeCode
            }
            fn display_name(&self) -> &str {
                "Claude"
            }
            fn supports_steering(&self) -> bool {
                false
            }
            fn steering_mode(&self) -> zeron_proto::SteeringMode {
                zeron_proto::SteeringMode::TurnBoundary
            }
            fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
                &[]
            }
            fn model_context(&self) -> Result<Option<ModelContext>, HarnessError> {
                Ok(Some(context("race-claude")))
            }
            async fn resolve_model_context(
                &self,
                budget: Duration,
            ) -> Result<Option<ModelContext>, HarnessError> {
                let n = self.context_reads.fetch_add(1, SeqCst);
                let mode = self.mode.load(SeqCst);
                if mode == 1 && n == 1 && budget <= Duration::from_millis(100) {
                    return Ok(None);
                }
                if mode == 2 && n == 1 && budget <= Duration::from_millis(100) {
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
                Ok(Some(context("race-claude")))
            }
            fn fallback_models(&self) -> Vec<Model> {
                let mut rows = models();
                rows[0].id = "static".into();
                rows
            }
            async fn models(&self) -> Result<Vec<Model>, HarnessError> {
                Ok(models())
            }
            async fn model_catalog(&self, _force: bool) -> Result<ModelCatalog, HarnessError> {
                tokio::time::sleep(Duration::from_millis(130)).await;
                if self.mode.load(SeqCst) == 2 {
                    return Err(HarnessError::Protocol("authentication required".into()));
                }
                Err(HarnessError::Protocol("offline".into()))
            }
            async fn run(
                &self,
                _: zeron_proto::RunRequest,
                _: zeron_harness::RunControls,
            ) -> Result<
                futures::stream::BoxStream<'static, Result<zeron_proto::AgentEvent, HarnessError>>,
                HarnessError,
            > {
                unreachable!()
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let probe = Arc::new(RaceProbe {
            mode: 1.into(),
            context_reads: 0.into(),
        });
        let ctx = context("race-claude");
        let path = location(dir.path(), probe.as_ref(), &ctx);
        let mut cached = models();
        cached[0].id = "cached-live".into();
        save(&path, &ctx, &cached).unwrap();

        assert_eq!(
            list(dir.path(), probe.clone(), false).await.unwrap()[0].id,
            "cached-live",
            "when short check is uncheckable but long check verifies Done with transient error, retain disk fallback"
        );

        probe.mode.store(2, SeqCst);
        probe.context_reads.store(0, SeqCst);
        assert_eq!(
            list(dir.path(), probe.clone(), false).await.unwrap()[0].id,
            "static",
            "when AuthRequired refresh completes during the short context check, honor it instead of returning retired disk"
        );
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn older_auth_failure_never_deletes_newer_saved_catalog() {
        struct OrderedCommitProbe {
            probes: std::sync::atomic::AtomicUsize,
            paused_post_check: tokio::sync::Notify,
            release_post_check: tokio::sync::Notify,
            pause_next_context: std::sync::atomic::AtomicBool,
        }
        #[async_trait::async_trait]
        impl Harness for OrderedCommitProbe {
            fn id(&self) -> zeron_proto::HarnessId {
                zeron_proto::HarnessId::ClaudeCode
            }
            fn display_name(&self) -> &str {
                "Claude"
            }
            fn supports_steering(&self) -> bool {
                false
            }
            fn steering_mode(&self) -> zeron_proto::SteeringMode {
                zeron_proto::SteeringMode::TurnBoundary
            }
            fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
                &[]
            }
            fn model_context(&self) -> Result<Option<ModelContext>, HarnessError> {
                Ok(Some(context("ordered-claude")))
            }
            async fn resolve_model_context(
                &self,
                _budget: Duration,
            ) -> Result<Option<ModelContext>, HarnessError> {
                if self.pause_next_context.swap(false, SeqCst) {
                    self.paused_post_check.notify_one();
                    self.release_post_check.notified().await;
                }
                self.model_context()
            }
            fn fallback_models(&self) -> Vec<Model> {
                let mut rows = models();
                rows[0].id = "static".into();
                rows
            }
            async fn models(&self) -> Result<Vec<Model>, HarnessError> {
                Ok(models())
            }
            async fn model_catalog(&self, _force: bool) -> Result<ModelCatalog, HarnessError> {
                let call = self.probes.fetch_add(1, SeqCst);
                if call == 0 {
                    self.pause_next_context.store(true, SeqCst);
                    return Err(HarnessError::Protocol("authentication required".into()));
                }
                Ok(ModelCatalog {
                    models: models(),
                    source: "live",
                })
            }
            async fn run(
                &self,
                _: zeron_proto::RunRequest,
                _: zeron_harness::RunControls,
            ) -> Result<
                futures::stream::BoxStream<'static, Result<zeron_proto::AgentEvent, HarnessError>>,
                HarnessError,
            > {
                unreachable!()
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let probe = Arc::new(OrderedCommitProbe {
            probes: 0.into(),
            paused_post_check: tokio::sync::Notify::new(),
            release_post_check: tokio::sync::Notify::new(),
            pause_next_context: false.into(),
        });
        let ctx = context("ordered-claude");
        let path = location(dir.path(), probe.as_ref(), &ctx);

        let root_a = dir.path().to_path_buf();
        let probe_a = probe.clone();
        let refresh_a = tokio::spawn(async move { list(&root_a, probe_a, true).await });
        probe.paused_post_check.notified().await;

        assert_eq!(list(dir.path(), probe.clone(), true).await.unwrap(), models());
        assert_eq!(read(&path, &ctx), Some(models()));

        for idx in 0..80 {
            let other = dir.path().join(format!("other-{idx}.json"));
            let guard = PathCommitGuard::enter(other);
            commit_with_slot(&guard.slot, guard.generation, || true);
            drop(guard);
        }

        let path_a = dir.path().join("slow-path-a.json");
        let path_b = dir.path().join("fast-path-b.json");
        let guard_a = PathCommitGuard::enter(path_a);
        let slot_a = guard_a.slot.clone();
        let gen_a = guard_a.generation;
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let slow_commit = std::thread::spawn(move || {
            commit_with_slot(&slot_a, gen_a, || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                true
            });
        });
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let guard_b = PathCommitGuard::enter(path_b);
        commit_with_slot(&guard_b.slot, guard_b.generation, || true);
        drop(guard_b);
        release_tx.send(()).unwrap();
        slow_commit.join().unwrap();
        drop(guard_a);

        probe.release_post_check.notify_one();
        assert_eq!(refresh_a.await.unwrap().unwrap()[0].id, "static");
        assert_eq!(
            read(&path, &ctx),
            Some(models()),
            "an older AuthRequired refresh resuming after churn and a newer save must not delete the newer disk catalog"
        );
        assert!(
            !commit_state()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .paths
                .contains_key(&path),
            "path commit guard must be discarded once no in-flight refreshes remain for that path"
        );
    }

    #[tokio::test]
    async fn context_change_during_disk_commit_returns_retryable_error() {
        struct PostCommitSwitchProbe {
            reads: std::sync::atomic::AtomicUsize,
        }
        #[async_trait::async_trait]
        impl Harness for PostCommitSwitchProbe {
            fn id(&self) -> zeron_proto::HarnessId {
                zeron_proto::HarnessId::ClaudeCode
            }
            fn display_name(&self) -> &str {
                "Claude"
            }
            fn supports_steering(&self) -> bool {
                false
            }
            fn steering_mode(&self) -> zeron_proto::SteeringMode {
                zeron_proto::SteeringMode::TurnBoundary
            }
            fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
                &[]
            }
            fn model_context(&self) -> Result<Option<ModelContext>, HarnessError> {
                let n = self.reads.fetch_add(1, SeqCst);
                let hash = if n >= 2 { "account-b" } else { "account-a" };
                Ok(Some(context(hash)))
            }
            async fn models(&self) -> Result<Vec<Model>, HarnessError> {
                Ok(models())
            }
            async fn model_catalog(&self, _force: bool) -> Result<ModelCatalog, HarnessError> {
                Ok(ModelCatalog {
                    models: models(),
                    source: "live",
                })
            }
            async fn run(
                &self,
                _: zeron_proto::RunRequest,
                _: zeron_harness::RunControls,
            ) -> Result<
                futures::stream::BoxStream<'static, Result<zeron_proto::AgentEvent, HarnessError>>,
                HarnessError,
            > {
                unreachable!()
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let probe = Arc::new(PostCommitSwitchProbe { reads: 0.into() });
        let err = list(dir.path(), probe, true).await.unwrap_err();
        assert!(
            err.to_string().contains("context changed; retry"),
            "login switch during blocking disk commit must return context-change retry instead of old account's models: {err}"
        );
    }

    #[tokio::test]
    async fn context_becoming_verifiable_during_cli_version_lookup_triggers_retry() {
        struct VersionRaceProbe {
            verifiable: std::sync::atomic::AtomicBool,
        }
        #[async_trait::async_trait]
        impl Harness for VersionRaceProbe {
            fn id(&self) -> zeron_proto::HarnessId {
                zeron_proto::HarnessId::ClaudeCode
            }
            fn display_name(&self) -> &str {
                "Claude"
            }
            fn supports_steering(&self) -> bool {
                false
            }
            fn steering_mode(&self) -> zeron_proto::SteeringMode {
                zeron_proto::SteeringMode::TurnBoundary
            }
            fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
                &[]
            }
            fn executable_path(&self) -> Option<PathBuf> {
                self.verifiable.store(true, SeqCst);
                None
            }
            fn model_context(&self) -> Result<Option<ModelContext>, HarnessError> {
                if self.verifiable.load(SeqCst) {
                    Ok(Some(context("now-verifiable")))
                } else {
                    Ok(None)
                }
            }
            async fn models(&self) -> Result<Vec<Model>, HarnessError> {
                Ok(models())
            }
            async fn model_catalog_uncached(&self) -> Result<ModelCatalog, HarnessError> {
                Ok(ModelCatalog {
                    models: models(),
                    source: "live",
                })
            }
            async fn run(
                &self,
                _: zeron_proto::RunRequest,
                _: zeron_harness::RunControls,
            ) -> Result<
                futures::stream::BoxStream<'static, Result<zeron_proto::AgentEvent, HarnessError>>,
                HarnessError,
            > {
                unreachable!()
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let probe = Arc::new(VersionRaceProbe {
            verifiable: false.into(),
        });
        let err = list(dir.path(), probe, false).await.unwrap_err();
        assert!(
            err.to_string().contains("context changed; retry"),
            "login becoming resolvable during CLI version lookup must trigger retry: {err}"
        );
    }

    #[tokio::test]
    async fn uncacheable_claude_sample_becoming_verified_mid_probe_keeps_live_result() {
        struct BindingTransitionProbe {
            start_cacheable: std::sync::atomic::AtomicBool,
            end_cacheable: std::sync::atomic::AtomicBool,
            change_sample: std::sync::atomic::AtomicBool,
            probed: std::sync::atomic::AtomicBool,
            probe_calls: std::sync::atomic::AtomicUsize,
        }
        #[async_trait::async_trait]
        impl Harness for BindingTransitionProbe {
            fn id(&self) -> zeron_proto::HarnessId {
                zeron_proto::HarnessId::ClaudeCode
            }
            fn display_name(&self) -> &str {
                "Claude"
            }
            fn supports_steering(&self) -> bool {
                false
            }
            fn steering_mode(&self) -> zeron_proto::SteeringMode {
                zeron_proto::SteeringMode::TurnBoundary
            }
            fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
                &[]
            }
            fn model_context(&self) -> Result<Option<ModelContext>, HarnessError> {
                let after = self.probed.load(SeqCst);
                let cacheable = if after {
                    self.end_cacheable.load(SeqCst)
                } else {
                    self.start_cacheable.load(SeqCst)
                };
                let fp = if after && self.change_sample.load(SeqCst) {
                    "sample-fp-2"
                } else {
                    "sample-fp-1"
                };
                let hash = if cacheable {
                    "verified-account-key".to_string()
                } else {
                    fp.to_string()
                };
                Ok(Some(ModelContext {
                    hash,
                    sample_fingerprint: Some(fp.into()),
                    binary_path: "fixture".into(),
                    binary_version: Some("1.0.0".into()),
                    cacheable,
                }))
            }
            async fn models(&self) -> Result<Vec<Model>, HarnessError> {
                Ok(models())
            }
            async fn model_catalog_with_context(
                &self,
                _force: bool,
                _context: Option<&ModelContext>,
            ) -> Result<ModelCatalog, HarnessError> {
                self.probe_calls.fetch_add(1, SeqCst);
                self.probed.store(true, SeqCst);
                Ok(ModelCatalog {
                    models: models(),
                    source: "live",
                })
            }
            async fn run(
                &self,
                _: zeron_proto::RunRequest,
                _: zeron_harness::RunControls,
            ) -> Result<
                futures::stream::BoxStream<'static, Result<zeron_proto::AgentEvent, HarnessError>>,
                HarnessError,
            > {
                unreachable!()
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let probe = Arc::new(BindingTransitionProbe {
            start_cacheable: false.into(),
            end_cacheable: true.into(),
            change_sample: false.into(),
            probed: false.into(),
            probe_calls: 0.into(),
        });
        assert_eq!(
            list(dir.path(), probe.clone(), false).await.unwrap(),
            models(),
            "verifying the same sampled credentials mid-probe must return the live result without retrying"
        );
        assert_eq!(probe.probe_calls.load(SeqCst), 1);
        assert!(
            !dir.path().join("model-catalogs").exists(),
            "uncacheable request must not persist to disk cache even after binding is verified mid-probe"
        );

        probe.probed.store(false, SeqCst);
        probe.change_sample.store(true, SeqCst);
        let changed = list(dir.path(), probe.clone(), false).await.unwrap_err();
        assert!(
            changed.to_string().contains("context changed; retry"),
            "an actual credential sample change mid-probe must still trigger context-change retry: {changed}"
        );

        probe.probed.store(false, SeqCst);
        probe.change_sample.store(false, SeqCst);
        probe.start_cacheable.store(true, SeqCst);
        probe.end_cacheable.store(false, SeqCst);
        let downgraded = list(dir.path(), probe, false).await.unwrap_err();
        assert!(
            downgraded.to_string().contains("context changed; retry"),
            "a cacheable request whose context becomes uncacheable mid-probe must not persist and must retry: {downgraded}"
        );
    }

    #[tokio::test]
    async fn startup_list_models_before_account_detection_seeds_verified_slot_and_hits_disk_cache() {
        struct OpaqueStartupProbe {
            credentials: std::sync::Mutex<serde_json::Value>,
            fail_live: std::sync::atomic::AtomicBool,
            probe_calls: std::sync::atomic::AtomicUsize,
        }
        #[async_trait::async_trait]
        impl Harness for OpaqueStartupProbe {
            fn id(&self) -> zeron_proto::HarnessId {
                zeron_proto::HarnessId::ClaudeCode
            }
            fn display_name(&self) -> &str {
                "Claude"
            }
            fn supports_steering(&self) -> bool {
                false
            }
            fn steering_mode(&self) -> zeron_proto::SteeringMode {
                zeron_proto::SteeringMode::TurnBoundary
            }
            fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
                &[]
            }
            fn model_context(&self) -> Result<Option<ModelContext>, HarnessError> {
                let creds = self.credentials.lock().unwrap().clone();
                if let Some((acct, org)) =
                    zeron_harness::model_context::verified_claude_binding_for_test(&creds)
                {
                    let org_tag = org.as_deref().unwrap_or("none");
                    Ok(Some(ModelContext {
                        hash: format!("verified-{acct}-{org_tag}"),
                        sample_fingerprint: Some(creds.to_string()),
                        binary_path: "fixture".into(),
                        binary_version: Some("1.0.0".into()),
                        cacheable: true,
                    }))
                } else {
                    Ok(Some(ModelContext {
                        hash: format!("uncached-{}", creds),
                        sample_fingerprint: Some(creds.to_string()),
                        binary_path: "fixture".into(),
                        binary_version: Some("1.0.0".into()),
                        cacheable: false,
                    }))
                }
            }
            fn fallback_models(&self) -> Vec<Model> {
                let mut rows = models();
                rows[0].id = "static".into();
                rows
            }
            async fn models(&self) -> Result<Vec<Model>, HarnessError> {
                Ok(models())
            }
            async fn model_catalog_with_context(
                &self,
                _force: bool,
                _context: Option<&ModelContext>,
            ) -> Result<ModelCatalog, HarnessError> {
                self.probe_calls.fetch_add(1, SeqCst);
                if self.fail_live.load(SeqCst) {
                    return Err(HarnessError::Protocol("offline".into()));
                }
                Ok(ModelCatalog {
                    models: models(),
                    source: "live",
                })
            }
            async fn run(
                &self,
                _: zeron_proto::RunRequest,
                _: zeron_harness::RunControls,
            ) -> Result<
                futures::stream::BoxStream<'static, Result<zeron_proto::AgentEvent, HarnessError>>,
                HarnessError,
            > {
                unreachable!()
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let slots_dir = data_dir.join("agent-accounts").join("claude-code");
        std::fs::create_dir_all(&slots_dir).unwrap();
        let claude_cfg = dir.path().join("claude.json");

        let write_slot = |name: &str, account_key: &str, org: Option<&str>, at: &str, rt: &str, verified: bool| {
            let mut oa = serde_json::json!({
                "accountUuid": account_key,
                "emailAddress": format!("{account_key}@example.com"),
            });
            if let Some(org) = org {
                oa.as_object_mut()
                    .unwrap()
                    .insert("organizationUuid".into(), serde_json::json!(org));
            }
            let slot = serde_json::json!({
                "id": name,
                "harness": zeron_proto::HarnessId::ClaudeCode,
                "accountKey": account_key,
                "profile": {
                    "email": format!("{account_key}@example.com"),
                    "authKind": zeron_proto::AgentAuthKind::Oauth
                },
                "credentials": {
                    "claudeAiOauth": {
                        "accessToken": at,
                        "refreshToken": rt,
                        "expiresAt": 2000
                    }
                },
                "claudeConfig": { "oauthAccount": oa },
                "savedAt": 100,
                "credentialsVerified": verified
            });
            std::fs::write(slots_dir.join(format!("{name}.json")), slot.to_string()).unwrap();
        };

        write_slot(
            "slot-verified",
            "startup-cold-acct",
            Some("startup-cold-org"),
            "startup-cold-at-1",
            "startup-cold-rt-1",
            true,
        );
        write_slot(
            "slot-org-mismatch",
            "startup-mismatch-acct",
            Some("startup-org-one"),
            "startup-mismatch-at-1",
            "startup-mismatch-rt-1",
            true,
        );
        write_slot(
            "slot-legacy",
            "startup-legacy-acct",
            Some("startup-legacy-org"),
            "startup-legacy-at-1",
            "startup-legacy-rt-1",
            false,
        );

        let verified_creds = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "startup-cold-at-1",
                "refreshToken": "startup-cold-rt-1",
                "expiresAt": 2000
            }
        });
        assert!(
            zeron_harness::model_context::verified_claude_binding_for_test(&verified_creds)
                .is_none()
        );
        std::fs::write(
            &claude_cfg,
            serde_json::json!({
                "oauthAccount": {
                    "accountUuid": "startup-cold-acct",
                    "organizationUuid": "startup-cold-org",
                    "emailAddress": "startup-cold-acct@example.com"
                }
            })
            .to_string(),
        )
        .unwrap();

        let probe = Arc::new(OpaqueStartupProbe {
            credentials: std::sync::Mutex::new(verified_creds),
            fail_live: true.into(),
            probe_calls: 0.into(),
        });
        let verified_ctx = context("verified-startup-cold-acct-startup-cold-org");
        let cached_path = location(&data_dir, probe.as_ref(), &verified_ctx);
        let mut persisted = models();
        persisted[0].id = "cached-claude-subscription".into();
        save(&cached_path, &verified_ctx, &persisted).unwrap();

        let listed = list_inner_with_claude_config(
            &data_dir,
            probe.clone(),
            false,
            None,
            Some(&claude_cfg),
        )
        .await
        .unwrap();
        assert_eq!(
            listed[0].id, "cached-claude-subscription",
            "non-forced startup ListModels before account detection must seed verified slot binding and hit the persisted disk catalog"
        );

        let mismatch_creds = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "startup-mismatch-at-1",
                "refreshToken": "startup-mismatch-rt-1",
                "expiresAt": 2000
            }
        });
        std::fs::write(
            &claude_cfg,
            serde_json::json!({
                "oauthAccount": {
                    "accountUuid": "startup-mismatch-acct",
                    "organizationUuid": "startup-org-two",
                    "emailAddress": "startup-mismatch-acct@example.com"
                }
            })
            .to_string(),
        )
        .unwrap();
        *probe.credentials.lock().unwrap() = mismatch_creds.clone();
        let mismatch_ctx = context("verified-startup-mismatch-acct-startup-org-one");
        save(&location(&data_dir, probe.as_ref(), &mismatch_ctx), &mismatch_ctx, &persisted)
            .unwrap();
        let mismatch_listed = list_inner_with_claude_config(
            &data_dir,
            probe.clone(),
            false,
            None,
            Some(&claude_cfg),
        )
        .await
        .unwrap();
        assert_eq!(
            mismatch_listed[0].id, "static",
            "slot whose organization scope differs from active config must not be seeded or hit disk cache"
        );
        assert!(
            zeron_harness::model_context::verified_claude_binding_for_test(&mismatch_creds)
                .is_none()
        );

        let legacy_creds = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "startup-legacy-at-1",
                "refreshToken": "startup-legacy-rt-1",
                "expiresAt": 2000
            }
        });
        std::fs::write(
            &claude_cfg,
            serde_json::json!({
                "oauthAccount": {
                    "accountUuid": "startup-legacy-acct",
                    "organizationUuid": "startup-legacy-org",
                    "emailAddress": "startup-legacy-acct@example.com"
                }
            })
            .to_string(),
        )
        .unwrap();
        *probe.credentials.lock().unwrap() = legacy_creds.clone();
        let legacy_listed = list_inner_with_claude_config(
            &data_dir,
            probe,
            false,
            None,
            Some(&claude_cfg),
        )
        .await
        .unwrap();
        assert_eq!(
            legacy_listed[0].id, "static",
            "unverified legacy slot must not be seeded"
        );
        assert!(
            zeron_harness::model_context::verified_claude_binding_for_test(&legacy_creds).is_none()
        );
    }
}
