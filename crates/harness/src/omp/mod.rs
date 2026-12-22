mod catalog;
pub(crate) mod sessions;
mod workers;

use crate::{
    Harness, HarnessError, RunControls,
    pi::{
        CONFIGURE_TIMEOUT, Launch, Process, STATE_QUERY_TIMEOUT,
        normalize::{Normalizer, string},
        response_data, ui,
    },
};
use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::mpsc;
use zeron_proto::{AgentEvent, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode};

const LABEL: &str = "Oh My Pi";
const MIN_VERSION: semver::Version = semver::Version::new(18, 11, 0);
const INPUT_LIMIT: usize = 64 * 1024 * 1024;
const FORM_NOTICE: &str = "\nOh My Pi asked a question that Zeron cannot show yet. The form's default answers were used.\n";

pub struct OmpHarness {
    models_cache: crate::catalog::Catalog,
    workspace_commands: crate::skills::CommandDiscovery,
    session_store: Option<PathBuf>,
    agent_dir: Option<PathBuf>,
    executable: Option<PathBuf>,
    interrupt_grace: Duration,
    kill_grace: Duration,
}
impl Default for OmpHarness {
    fn default() -> Self {
        Self {
            executable: None,
            session_store: None,
            agent_dir: None,
            models_cache: Default::default(),
            workspace_commands: Default::default(),
            interrupt_grace: Duration::from_secs(2),
            kill_grace: Duration::from_secs(3),
        }
    }
}
impl OmpHarness {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_executable(mut self, path: impl Into<PathBuf>) -> Self {
        self.executable = Some(path.into());
        self
    }
    pub fn with_session_store(mut self, path: impl Into<PathBuf>) -> Self {
        self.session_store = Some(path.into());
        self
    }
    pub fn with_agent_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.agent_dir = Some(path.into());
        self
    }
    pub fn with_graces(mut self, interrupt: Duration, kill: Duration) -> Self {
        self.interrupt_grace = interrupt;
        self.kill_grace = kill;
        self
    }
    pub fn resolve_executable(&self) -> Result<PathBuf, HarnessError> {
        if let Some(path) = self
            .executable
            .clone()
            .or_else(|| std::env::var_os("OMP_EXECUTABLE").map(PathBuf::from))
        {
            return crate::executable::validate_native_override(&path);
        }
        let home = crate::executable::home_or_current_dir();
        let mut candidates = vec![
            home.join(".local/bin/omp"),
            home.join(".bun/bin/omp"),
            home.join(".npm-global/bin/omp"),
            PathBuf::from("/opt/homebrew/bin/omp"),
            PathBuf::from("/usr/local/bin/omp"),
        ];
        if cfg!(windows)
            && let Some(local) = std::env::var_os("LOCALAPPDATA")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("USERPROFILE")
                        .filter(|value| !value.is_empty())
                        .map(|home| PathBuf::from(home).join("AppData").join("Local"))
                })
        {
            candidates.push(local.join("omp").join("omp"));
        }
        crate::executable::find_on_paths("omp", candidates).ok_or_else(|| {
            HarnessError::NotInstalled("Oh My Pi CLI: install omp or set OMP_EXECUTABLE".into())
        })
    }
    fn agent_dir(&self) -> PathBuf {
        sessions::agent_dir(self.agent_dir.clone())
    }
    fn spawn(
        &self,
        cwd: &Path,
        args: &[String],
        mcp: Option<&zeron_proto::McpServer>,
        extra_mcp: &[zeron_proto::McpServer],
        run_env: &std::collections::BTreeMap<String, String>,
    ) -> Result<Process, HarnessError> {
        let exe = self.resolve_executable()?;
        if self.executable.is_none()
            && let Some(version) = crate::executable::binary_version(&exe)
            && version < MIN_VERSION
        {
            return Err(HarnessError::Protocol(format!(
                "Oh My Pi {version} is unsupported; update omp to {MIN_VERSION} or newer"
            )));
        }
        let mut all = vec!["--mode".into(), "rpc-ui".into(), "--allow-home".into()];
        all.extend_from_slice(args);
        crate::pi::spawn(Launch {
            label: LABEL,
            exe: &exe,
            args: all,
            agent_dir: self.agent_dir.clone(),
            unset: sessions::PROFILE_VARS,
            cwd,
            mcp,
            extra_mcp,
            run_env,
        })
    }
    async fn probe_commands(&self, cwd: &Path) -> Result<Value, HarnessError> {
        let mut process = self.spawn(
            cwd,
            &["--no-session".into()],
            None,
            &[],
            &crate::catalog_env::get(HarnessId::Omp),
        )?;
        let (mut tx, rx) = tokio::sync::oneshot::channel();
        let grace = self.kill_grace;
        tokio::spawn(async move {
            let result = tokio::select! {
                result=tokio::time::timeout(Duration::from_secs(60),async {
                    let mut backlog = vec![];
                    handshake(&mut process, &mut backlog).await?;
                    process.query(json!({"type":"get_available_commands"}),&mut backlog).await
                })=>result.unwrap_or_else(|_|Err(HarnessError::Protocol("Oh My Pi discovery timed out".into()))),
                _=tx.closed()=>Err(HarnessError::Protocol("Oh My Pi discovery cancelled".into())),
            };
            process.shutdown(grace).await;
            let _ = tx.send(result);
        });
        rx.await
            .map_err(|_| HarnessError::Protocol("Oh My Pi discovery task failed".into()))?
    }
}
async fn handshake(process: &mut Process, backlog: &mut Vec<Value>) -> Result<usize, HarnessError> {
    let ready = loop {
        let frame = process.next().await?;
        if frame["type"] == "ready" {
            break frame;
        }
        if frame["type"] == "extension_ui_request" {
            process
                .dialogs
                .request(process.transport.client.clone(), &frame);
        } else {
            backlog.push(frame);
        }
    };
    if ready["supportedProtocolVersions"]
        .as_array()
        .is_some_and(|versions| versions.iter().any(|v| v == 2))
    {
        process
            .query(
                json!({"type":"negotiate_protocol","protocolVersion":2}),
                backlog,
            )
            .await?;
    }
    Ok(ready["maxReassembledFrameBytes"]
        .as_u64()
        .map_or(INPUT_LIMIT, |limit| {
            usize::try_from(limit).unwrap_or(usize::MAX)
        }))
}
fn credential_providers(agent: &Path) -> String {
    use rusqlite::{Connection, OpenFlags};
    let read = || -> rusqlite::Result<String> {
        let db = Connection::open_with_flags(
            agent.join("agent.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(Duration::from_millis(250))?;
        let mut query = db.prepare(
            "SELECT provider, credential_type, identity_key, disabled_cause IS NULL, \
             CAST(CASE WHEN credential_type = 'api_key' AND json_valid(data) \
             THEN json_extract(data, '$.key') END AS TEXT) \
             FROM auth_credentials ORDER BY 1, 2, 3, 4, 5",
        )?;
        let rows = query.query_map([], |row| {
            Ok(json!([
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, Option<String>>(4)?,
            ])
            .to_string()
                + "\n")
        })?;
        rows.collect()
    };
    read().unwrap_or_default()
}
fn effective_thinking_level(desired: &str, levels: &[Value]) -> Option<&'static str> {
    const ORDER: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
    let rank = ORDER
        .iter()
        .position(|s| *s == desired)
        .unwrap_or(ORDER.len() - 1);
    let supported = |s: &&str| levels.iter().any(|v| v == *s);
    ORDER[..=rank]
        .iter()
        .rev()
        .copied()
        .find(supported)
        .or_else(|| ORDER[rank + 1..].iter().copied().find(supported))
}
fn thinking_selected(request: &RunRequest) -> bool {
    request.reasoning.is_some()
        || request
            .model_options
            .get(catalog::THINKING_OPTION)
            .is_some_and(|v| v == "off")
}
#[async_trait]
impl Harness for OmpHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Omp
    }
    fn display_name(&self) -> &str {
        LABEL
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    fn installed(&self) -> bool {
        self.resolve_executable().is_ok()
    }
    fn executable_path(&self) -> Option<PathBuf> {
        self.resolve_executable().ok()
    }
    fn deterministic_turn_end(&self) -> bool {
        true
    }
    fn reconfigures_in_place(&self, live: &RunRequest, next: &RunRequest) -> bool {
        let model = |r: &RunRequest| r.model.as_deref().filter(|m| *m != "default").is_some();
        live.cwd == next.cwd
            && (model(next) || !model(live))
            && (thinking_selected(next) || !thinking_selected(live))
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(self.model_catalog(false).await?.models)
    }
    fn model_context(&self) -> Result<Option<crate::ModelContext>, HarnessError> {
        let root = self.agent_dir();
        crate::model_context::context_salted(
            HarnessId::Omp,
            &self.resolve_executable()?,
            &[
                root.join("config.yml"),
                root.join("models.yml"),
                root.join(".env"),
            ],
            credential_providers(&root).as_bytes(),
        )
        .map(Some)
    }
    async fn model_catalog(&self, force: bool) -> Result<crate::ModelCatalog, HarnessError> {
        self.models_cache
            .get_with_timeout(
                force,
                Duration::from_secs(65),
                || Ok(self.model_context()?.expect("Oh My Pi model context").key()),
                || async {
                    catalog::models(&self.resolve_executable()?, self.agent_dir.as_deref()).await
                },
            )
            .await
    }
    async fn commands(&self) -> Result<Vec<zeron_proto::SlashCommand>, HarnessError> {
        self.commands_for(&std::env::current_dir()?).await
    }
    async fn commands_for(
        &self,
        cwd: &Path,
    ) -> Result<Vec<zeron_proto::SlashCommand>, HarnessError> {
        self.workspace_commands
            .get(cwd, async {
                Ok(catalog::commands(&self.probe_commands(cwd).await?))
            })
            .await
    }
    async fn skills(
        &self,
        cwd: &Path,
    ) -> Result<Option<Vec<zeron_proto::invocation::Skill>>, HarnessError> {
        let mut skills = crate::skills::discover(HarnessId::Omp, cwd).await?;
        let commands = self.commands_for(cwd).await?;
        crate::skills::attach_advertised_commands(HarnessId::Omp, &mut skills, &commands);
        Ok(Some(skills))
    }
    fn fallback_models(&self) -> Vec<Model> {
        vec![Model {
            default: false,
            id: "default".into(),
            label: "Oh My Pi default".into(),
            provider: None,
            description: Some("Model configured in Oh My Pi".into()),
            reasoning_levels: vec![],
            options: vec![],
        }]
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let mut request = request;
        let store = sessions::Store::new(self.session_store.clone(), self.agent_dir.clone());
        let mut lost_context = None;
        let mut args = match &request.resume {
            Some(id) => match store.resume_args(id, Path::new(&request.cwd)) {
                Ok(args) => args,
                Err(error) => {
                    if !store.never_submitted(id) {
                        lost_context = Some(format!(
                            "Oh My Pi could not restore session {id}; starting a new session without the previous context: {error}"
                        ));
                    }
                    request.resume = None;
                    vec![]
                }
            },
            None => vec![],
        };
        if request.resume.is_some()
            && let Some(model) = request
                .model
                .as_deref()
                .filter(|m| *m != "default" && !m.starts_with('-'))
        {
            args.extend(["--model".into(), model.into()]);
        }
        args.extend(crate::pi::append_system_prompt_args(&request));
        let process = self.spawn(
            Path::new(&request.cwd),
            &args,
            request.mcp.as_ref(),
            &request.extra_mcp,
            &request.env,
        )?;
        let (tx, rx) = mpsc::channel(256);
        let kill_grace = self.kill_grace;
        let interrupt_grace = self.interrupt_grace;
        tokio::spawn(async move {
            let mut runner = Runner {
                store,
                process,
                tx,
                request,
                norm: Normalizer::for_omp(LABEL),
                workers: Default::default(),
                watching_workers: false,
                active: true,
                interrupted: false,
                initial_pending: true,
                opener: None,
                unsettled: false,
                unacked: HashSet::new(),
                outstanding: HashSet::new(),
                deliveries: VecDeque::new(),
                queued: VecDeque::new(),
                barrier: None,
                session: String::new(),
                assistant: uuid::Uuid::new_v4().to_string(),
                lost_context,
                input_limit: INPUT_LIMIT,
                parked: None,
            };
            let RunControls {
                realtime: _,
                execution_lease: _lease,
                request_input,
                mut steering,
                interrupt,
                turn: _,
            } = controls;
            runner.process.dialogs.input = Some(std::sync::Arc::from(request_input));
            let consumer = runner.tx.clone();
            let result = tokio::select! {
                result=runner.run(&mut steering)=>result,
                _=interrupt.cancelled()=>{ runner.interrupt(interrupt_grace).await; Ok(()) },
                _=consumer.closed()=>Ok(()),
            };
            if let Err(error) = result {
                runner.norm.error = Some(runner.process.failure_message(error).await);
            }
            for event in runner.workers.disconnect() {
                let _ = runner.emit(event).await;
            }
            runner.process.shutdown(kill_grace).await;
            let _ = runner.finish().await;
        });
        Ok(
            futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|v| (v, rx)) })
                .boxed(),
        )
    }
}
struct Runner {
    store: sessions::Store,
    process: Process,
    tx: mpsc::Sender<Result<AgentEvent, HarnessError>>,
    request: RunRequest,
    norm: Normalizer,
    workers: workers::Workers,
    watching_workers: bool,
    active: bool,
    interrupted: bool,
    initial_pending: bool,
    opener: Option<String>,
    unsettled: bool,
    unacked: HashSet<String>,
    outstanding: HashSet<String>,
    deliveries: VecDeque<String>,
    queued: VecDeque<crate::SteerMessage>,
    barrier: Option<(String, tokio::time::Instant)>,
    session: String,
    assistant: String,
    lost_context: Option<String>,
    input_limit: usize,
    parked: Option<String>,
}
impl Runner {
    async fn emit(&self, event: AgentEvent) -> Result<(), HarnessError> {
        self.tx
            .send(Ok(event))
            .await
            .map_err(|_| HarnessError::Protocol("Oh My Pi event consumer closed".into()))
    }
    async fn started(&self, model: String) -> Result<(), HarnessError> {
        self.emit(AgentEvent::SessionStarted {
            harness: HarnessId::Omp,
            model,
            tools: vec![],
            cwd: self.request.cwd.clone(),
            session_id: self.session.clone(),
            assistant_message_id: self.assistant.clone(),
        })
        .await
    }
    async fn finish(&mut self) -> Result<(), HarnessError> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        self.unsettled = false;
        self.parked = None;
        self.barrier = None;
        self.process.dialogs.cancel(&self.process.transport.client);
        self.emit(AgentEvent::Done {
            status: if self.interrupted {
                zeron_proto::DoneStatus::Interrupted
            } else {
                self.norm.status()
            },
            result: None,
            error: self.norm.error.clone(),
            session_id: (!self.session.is_empty()).then(|| self.session.clone()),
        })
        .await
    }
    async fn images(&self, text: &str, paths: &[String]) -> Value {
        let text = serde_json::to_string(text).map_or(usize::MAX, |s| s.len());
        let room = self
            .input_limit
            .saturating_sub(text)
            .saturating_sub(1 << 20);
        crate::pi::load_images_capped(paths, 20 * 1024 * 1024, (room / 4 * 3) as u64).await
    }
    async fn begin_parked_command(&mut self) -> Result<(), HarnessError> {
        let Some(id) = self.parked.take() else {
            return Ok(());
        };
        if self.deliveries.contains(&id) {
            self.confirm_delivery(Some(&id)).await?;
            let _ = self.tx.reserve_many(self.tx.max_capacity()).await;
        }
        Ok(())
    }
    fn submit(&mut self, text: String, images: Value) -> Result<String, HarnessError> {
        let id = self.process.transport.client.request(
            json!({"type":"prompt","message":text,"images":images,"streamingBehavior":if self.initial_pending {"followUp"} else {"steer"}}),
        )?;
        self.unacked.insert(id.clone());
        self.outstanding.insert(id.clone());
        Ok(id)
    }
    async fn bootstrap(&mut self, backlog: &mut Vec<Value>) -> Result<Value, HarnessError> {
        self.input_limit = handshake(&mut self.process, backlog).await?;
        self.process
            .query(json!({"type":"set_steering_mode","mode":"all"}), backlog)
            .await?;
        let request = self.request.clone();
        self.configure(&request, backlog).await?;
        let commands = self
            .process
            .query(json!({"type":"get_available_commands"}), backlog)
            .await?;
        self.emit(AgentEvent::AvailableCommands {
            commands: catalog::commands(&commands),
        })
        .await?;
        self.process
            .query(json!({"type":"get_state"}), backlog)
            .await
    }
    /// Subagents are an optional OMP capability, independent of protocol v2.
    /// Use the already authenticated session transport; never open a worker-
    /// supplied path, load another session or issue a worker control command.
    async fn watch_workers(&mut self, backlog: &mut Vec<Value>) -> Result<(), HarnessError> {
        if self.request.disable_native_subagents {
            return Ok(());
        }
        let end = tokio::time::Instant::now() + Duration::from_secs(3);
        let result = tokio::time::timeout_at(
            end,
            self.process.query(
                json!({"type":"set_subagent_subscription","level":"events"}),
                backlog,
            ),
        )
        .await;
        if !matches!(result,Ok(Ok(ref data)) if data["level"]=="events") {
            tracing::debug!("OMP worker event subscription unavailable");
            return Ok(());
        }
        self.watching_workers = true;
        let Ok(Ok(roster)) = tokio::time::timeout_at(
            end,
            self.process.query(json!({"type":"get_subagents"}), backlog),
        )
        .await
        else {
            return Ok(());
        };
        for worker in roster["subagents"]
            .as_array()
            .into_iter()
            .flatten()
            .take(workers::MAX_LIVE)
        {
            let Some(id) = worker["id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 512)
            else {
                continue;
            };
            if !matches!(worker["status"].as_str(), Some("pending" | "running")) {
                continue;
            }
            // If we already captured the start, its complete live stream is
            // in the queue. Do not replay the same transcript a second time.
            if backlog.iter().any(|f| {
                f["type"] == "subagent_lifecycle"
                    && f["payload"]["status"] == "started"
                    && f["payload"]["id"] == id
            }) {
                continue;
            }
            let start = self.workers.start(&self.session, worker);
            if start.is_empty() {
                continue;
            }
            for ev in start {
                self.emit(ev).await?;
            }
            let result = tokio::time::timeout_at(
                end,
                self.process.query(
                    json!({"type":"get_subagent_messages","subagentId":id,"fromByte":0}),
                    backlog,
                ),
            )
            .await;
            let events = match result {
                Ok(Ok(history))
                    if worker["sessionFile"]
                        .as_str()
                        .is_some_and(|f| history["sessionFile"] == f)
                        && history["fromByte"] == 0
                        && history["nextByte"]
                            .as_u64()
                            .is_some_and(|size| size <= 8 * 1024 * 1024)
                        && history["messages"]
                            .as_array()
                            .is_some_and(|m| m.len() <= 2048) =>
                {
                    self.workers
                        .hydrate(id, history["messages"].as_array().expect("checked above"))
                }
                _ => self.workers.history_unavailable(id),
            };
            for ev in events {
                self.emit(ev).await?;
            }
        }
        Ok(())
    }
    async fn configure(
        &mut self,
        request: &RunRequest,
        backlog: &mut Vec<Value>,
    ) -> Result<(), HarnessError> {
        if let Some(model) = request.model.as_deref().filter(|s| *s != "default") {
            let models = self
                .process
                .query(json!({"type":"get_available_models"}), backlog)
                .await?;
            let options = models["models"]
                .as_array()
                .ok_or_else(|| HarnessError::Protocol("Oh My Pi returned no models".into()))?;
            let found = options
                .iter()
                .find(|m| format!("{}/{}", string(m, "provider"), string(m, "id")) == model)
                .or_else(|| {
                    let mut matches = options.iter().filter(|m| string(m, "id") == model);
                    let first = matches.next()?;
                    matches.next().is_none().then_some(first)
                })
                .ok_or_else(|| {
                    HarnessError::Protocol(format!("Oh My Pi model is not available: {model}"))
                })?;
            self.process
                .query(
                    json!({"type":"set_model","provider":found["provider"],"modelId":found["id"]}),
                    backlog,
                )
                .await?;
        }
        if thinking_selected(request) {
            let supported = self
                .process
                .query(json!({"type":"get_available_thinking_levels"}), backlog)
                .await?;
            let levels = supported["levels"].as_array().cloned().unwrap_or_default();
            let desired = if request
                .model_options
                .get(catalog::THINKING_OPTION)
                .is_some_and(|v| v == "off")
            {
                "off".to_string()
            } else {
                serde_json::to_value(request.reasoning)
                    .unwrap()
                    .as_str()
                    .unwrap_or("medium")
                    .to_owned()
            };
            let effective = effective_thinking_level(&desired, &levels).ok_or_else(|| {
                HarnessError::Protocol("Oh My Pi returned no supported thinking level".into())
            })?;
            self.process
                .query(
                    json!({"type":"set_thinking_level","level":effective}),
                    backlog,
                )
                .await?;
        }
        Ok(())
    }
    async fn run(
        &mut self,
        steering: &mut mpsc::Receiver<crate::SteerMessage>,
    ) -> Result<(), HarnessError> {
        let mut backlog = vec![];
        let state = tokio::time::timeout(Duration::from_secs(120), self.bootstrap(&mut backlog))
            .await
            .map_err(|_| HarnessError::Protocol("Oh My Pi startup timed out".into()))??;
        self.session = string(&state, "sessionId").into();
        if self.session.is_empty() {
            return Err(HarnessError::Protocol(
                "Oh My Pi get_state omitted sessionId".into(),
            ));
        }
        if self
            .request
            .resume
            .as_ref()
            .is_some_and(|id| id != &self.session)
        {
            return Err(HarnessError::Protocol(
                "Oh My Pi resumed a different session".into(),
            ));
        }
        if let Some(file) = state["sessionFile"].as_str() {
            self.store.remember(&self.session, Path::new(file))?;
        }
        self.norm.window = state["model"]["contextWindow"].as_u64();
        self.started(state["model"]["id"].as_str().unwrap_or("default").into())
            .await?;
        if let Some(message) = self.lost_context.take() {
            self.emit(AgentEvent::Error { message }).await?;
        }
        self.watch_workers(&mut backlog).await?;
        for frame in backlog {
            if frame["type"] == "extension_ui_request" && frame["method"] == "notify" {
                continue;
            }
            self.frame(frame).await?;
        }
        self.workers.end_hydration();
        let images = self
            .images(&self.request.prompt, &self.request.attachments)
            .await;
        self.opener = Some(self.submit(self.request.prompt.clone(), images)?);
        let mut open = true;
        loop {
            if self.unacked.is_empty()
                && let Some(steer) = self.queued.pop_front()
            {
                if let Some(next) = &steer.config {
                    let mut backlog = vec![];
                    tokio::time::timeout(CONFIGURE_TIMEOUT, self.configure(next, &mut backlog))
                        .await
                        .map_err(|_| {
                            HarnessError::Protocol(format!(
                                "{LABEL} did not apply the model change within {}s",
                                CONFIGURE_TIMEOUT.as_secs()
                            ))
                        })??;
                    self.request.model = next.model.clone();
                    self.request.reasoning = next.reasoning;
                    self.request.model_options = next.model_options.clone();
                    for frame in backlog {
                        self.frame(frame).await?;
                    }
                }
                let parked = !self.active;
                if parked {
                    self.norm.reset();
                    self.active = true;
                }
                let images = self.images(&steer.prompt, &steer.attachments).await;
                let id = self.submit(steer.prompt.clone(), images)?;
                if parked {
                    self.parked = Some(id.clone());
                    self.opener = Some(id.clone());
                }
                self.deliveries.push_back(id);
                self.barrier = None;
            }
            if !self.active && !open && self.queued.is_empty() {
                return Ok(());
            }
            let deadline = self
                .barrier
                .as_ref()
                .map_or_else(tokio::time::Instant::now, |(_, deadline)| *deadline);
            tokio::select! {
                incoming=self.process.next()=>self.frame(incoming?).await?,
                steer=steering.recv(),if open=>match steer {Some(steer)=>self.queued.push_back(steer),None=>open=false},
                _=tokio::time::sleep_until(deadline),if self.barrier.is_some()=>{
                    return Err(HarnessError::Protocol(format!(
                        "{LABEL} did not answer a state query within {}s",
                        STATE_QUERY_TIMEOUT.as_secs()
                    )));
                }
            }
        }
    }
    async fn confirm_delivery(&mut self, id: Option<&str>) -> Result<(), HarnessError> {
        let removed = match id {
            Some(id) => self
                .deliveries
                .iter()
                .position(|d| d == id)
                .and_then(|at| self.deliveries.remove(at)),
            None => self.deliveries.pop_front(),
        };
        if removed.is_some() {
            let old = std::mem::replace(&mut self.assistant, uuid::Uuid::new_v4().to_string());
            self.emit(AgentEvent::Steered {
                assistant_message_id: Some(old),
                next_assistant_message_id: Some(self.assistant.clone()),
            })
            .await?;
        }
        Ok(())
    }
    async fn completed(&mut self, id: &str) -> Result<(), HarnessError> {
        self.unacked.remove(id);
        if self.outstanding.remove(id) {
            if self.deliveries.iter().any(|d| d == id) {
                self.confirm_delivery(Some(id)).await?;
            }
            if self.opener.as_deref() == Some(id) {
                self.initial_pending = false;
            }
        }
        self.settle_if_idle()
    }
    fn settle_if_idle(&mut self) -> Result<(), HarnessError> {
        if self.active
            && !self.unsettled
            && self.outstanding.is_empty()
            && self.queued.is_empty()
            && self.barrier.is_none()
        {
            let id = self
                .process
                .transport
                .client
                .request(json!({"type":"get_state"}))?;
            self.barrier = Some((id, tokio::time::Instant::now() + STATE_QUERY_TIMEOUT));
        }
        Ok(())
    }
    async fn state(&mut self, data: Value) -> Result<(), HarnessError> {
        let session = data["sessionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| HarnessError::Protocol("Oh My Pi get_state omitted sessionId".into()))?;
        let changed = self.session != session;
        self.session = session.into();
        if let Some(file) = data["sessionFile"].as_str() {
            self.store.remember(&self.session, Path::new(file))?;
        }
        if changed {
            for ev in self.workers.disconnect() {
                self.emit(ev).await?;
            }
            self.started(data["model"]["id"].as_str().unwrap_or("default").into())
                .await?;
        }
        self.norm.window = data["model"]["contextWindow"].as_u64().or(self.norm.window);
        if !self.interrupted {
            while !self.deliveries.is_empty() {
                self.confirm_delivery(None).await?;
            }
        }
        self.finish().await
    }
    async fn interrupt(&mut self, grace: Duration) {
        self.interrupted = true;
        self.process.dialogs.cancel(&self.process.transport.client);
        self.queued.clear();
        self.deliveries.clear();
        if !self.active {
            return;
        }
        let Ok(abort) = self
            .process
            .transport
            .client
            .request(json!({"type":"abort_and_restore_queue"}))
        else {
            return;
        };
        let _ = tokio::time::timeout(grace, async {
            while let Ok(frame) = self.process.next().await {
                if frame["id"] == abort && frame["type"] == "response" {
                    break;
                }
                if self.frame(frame).await.is_err() {
                    break;
                }
            }
        })
        .await;
    }
    async fn frame(&mut self, frame: Value) -> Result<(), HarnessError> {
        match string(&frame, "type") {
            "subagent_lifecycle" | "subagent_progress" | "subagent_event" => {
                if self.watching_workers {
                    for event in self.workers.observe(&self.session, &frame) {
                        self.emit(event).await?;
                    }
                }
                return Ok(());
            }
            "extension_ui_request" => {
                if !self.active {
                    ui::Dialogs::new(LABEL).request(self.process.transport.client.clone(), &frame);
                    tracing::debug!(method = %string(&frame, "method"), "Oh My Pi UI request outside a run");
                    return Ok(());
                }
                self.begin_parked_command().await?;
                self.process
                    .dialogs
                    .request(self.process.transport.client.clone(), &frame);
                if frame["method"] == "notify" {
                    self.emit(AgentEvent::TextDelta {
                        text: format!("\n{}\n", string(&frame, "message")),
                    })
                    .await?;
                } else if frame["method"] == "form" {
                    self.emit(AgentEvent::TextDelta {
                        text: FORM_NOTICE.into(),
                    })
                    .await?;
                }
                return Ok(());
            }
            "available_commands_update" => {
                return self
                    .emit(AgentEvent::AvailableCommands {
                        commands: catalog::commands(&frame),
                    })
                    .await;
            }
            "notice" if frame["level"] == "error" => {
                if self.active {
                    return self
                        .emit(AgentEvent::Error {
                            message: format!("{LABEL}: {}", string(&frame, "message")),
                        })
                        .await;
                }
                tracing::warn!(message = %string(&frame, "message"), "Oh My Pi notice outside a run");
                return Ok(());
            }
            "command_output" if self.active => {
                self.begin_parked_command().await?;
                return self
                    .emit(AgentEvent::TextDelta {
                        text: string(&frame, "text").into(),
                    })
                    .await;
            }
            "response" => {
                if frame["id"].is_null() && frame["command"] == "parse" {
                    return Err(HarnessError::Protocol(format!(
                        "Oh My Pi could not read a message from Zeron: {}",
                        frame["error"].as_str().unwrap_or("parse failure")
                    )));
                }
                let id = string(&frame, "id").to_owned();
                if self
                    .barrier
                    .as_ref()
                    .is_some_and(|(barrier, _)| *barrier == id)
                {
                    self.barrier = None;
                    if self.active && self.outstanding.is_empty() && self.queued.is_empty() {
                        return self.state(response_data(frame, LABEL)?).await;
                    }
                    return Ok(());
                }
                if !self.outstanding.contains(&id) {
                    return Ok(());
                }
                if frame["success"] != true {
                    let message = format!(
                        "Oh My Pi prompt: {}",
                        frame["error"].as_str().unwrap_or("command failed")
                    );
                    if self.opener.as_deref() == Some(id.as_str()) {
                        if self.deliveries.contains(&id) {
                            self.confirm_delivery(Some(&id)).await?;
                        }
                        self.norm.error = Some(message.clone());
                    } else {
                        self.deliveries.retain(|d| *d != id);
                    }
                    self.emit(AgentEvent::Error { message }).await?;
                    if self.unacked.contains(&id) {
                        return self.completed(&id).await;
                    }
                    return Ok(());
                }
                self.unacked.remove(&id);
                if frame["data"]["agentInvoked"] == false {
                    return self.completed(&id).await;
                }
                return Ok(());
            }
            "prompt_result" => {
                let id = string(&frame, "id").to_owned();
                if !self.outstanding.contains(&id) {
                    return Ok(());
                }
                match string(&frame, "status") {
                    "aborted" if !self.interrupted => self.norm.aborted = true,
                    "error" => {
                        self.norm.error = Some(
                            frame["error"]["message"]
                                .as_str()
                                .unwrap_or("Oh My Pi provider failed")
                                .to_owned(),
                        )
                    }
                    _ => {}
                }
                if frame["sessionSettled"] == false {
                    self.unsettled = true;
                }
                return self.completed(&id).await;
            }
            "session_settled" => {
                self.unsettled = false;
                return self.settle_if_idle();
            }
            "agent_start" => {
                self.store.mark_submitted(&self.session)?;
                if !self.active {
                    self.active = true;
                    self.unsettled = true;
                    self.opener = None;
                    self.norm.reset();
                    self.assistant = uuid::Uuid::new_v4().to_string();
                    self.started(
                        self.request
                            .model
                            .clone()
                            .unwrap_or_else(|| "default".into()),
                    )
                    .await?;
                }
            }
            "message_start" if frame["message"]["role"] == "user" => {
                if self.initial_pending {
                    self.initial_pending = false;
                } else {
                    self.confirm_delivery(None).await?;
                }
            }
            _ => {}
        }
        for event in self.norm.map(&frame) {
            self.emit(event).await?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use serde_json::json;
    #[test]
    fn thinking_level_falls_back_down_then_up_and_fails_only_without_levels() {
        let pick = |desired: &str, levels: serde_json::Value| {
            super::effective_thinking_level(desired, levels.as_array().unwrap())
        };
        assert_eq!(pick("off", json!(["low", "high"])), Some("low"));
        assert_eq!(pick("high", json!(["off", "low"])), Some("low"));
        assert_eq!(pick("medium", json!(["off", "low", "high"])), Some("low"));
        assert_eq!(pick("low", json!(["off", "low", "high"])), Some("low"));
        assert_eq!(pick("off", json!([])), None);
    }
    #[test]
    fn credential_key_follows_logins_not_token_refreshes() {
        let dir = tempfile::tempdir().unwrap();
        let db = rusqlite::Connection::open(dir.path().join("agent.db")).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE auth_credentials (id INTEGER PRIMARY KEY, provider TEXT NOT NULL,
               credential_type TEXT NOT NULL, data TEXT NOT NULL, disabled_cause TEXT,
               identity_key TEXT, created_at INTEGER, updated_at INTEGER, salt TEXT);
             INSERT INTO auth_credentials (provider, credential_type, data, identity_key) VALUES
               ('anthropic', 'oauth', '{\"access\":\"a1\",\"refresh\":\"r1\",\"expires\":1}', 'acct-1'),
               ('deepseek', 'api_key', '{\"key\":\"sk-1\",\"source\":\"login\"}', NULL);",
        )
        .unwrap();
        let key = || super::credential_providers(dir.path());
        let mut seen = vec![key()];
        assert!(
            seen[0].contains("acct-1") && seen[0].contains("sk-1"),
            "{}",
            seen[0]
        );
        for (change, keeps) in [
            (
                "UPDATE auth_credentials SET data = '{\"access\":\"a2\",\"refresh\":\"r2\",\"expires\":2}', updated_at = 2 WHERE provider = 'anthropic'",
                true,
            ),
            (
                "UPDATE auth_credentials SET identity_key = 'acct-2' WHERE provider = 'anthropic'",
                false,
            ),
            (
                "UPDATE auth_credentials SET data = '{\"key\":\"sk-2\",\"source\":\"login\"}' WHERE provider = 'deepseek'",
                false,
            ),
            (
                "UPDATE auth_credentials SET disabled_cause = 'revoked' WHERE provider = 'deepseek'",
                false,
            ),
            (
                "INSERT INTO auth_credentials (provider, credential_type, data, identity_key) VALUES ('zai', 'oauth', '{}', 'z')",
                false,
            ),
            ("DELETE FROM auth_credentials WHERE provider = 'zai'", false),
        ] {
            db.execute_batch(change).unwrap();
            let now = key();
            assert_eq!(&now == seen.last().unwrap(), keeps, "{change}");
            seen.push(now);
        }
        assert_eq!(seen[1], seen[0]);
        assert_eq!(super::credential_providers(&dir.path().join("missing")), "");
    }
}
