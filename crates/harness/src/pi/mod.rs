mod catalog;
pub(crate) use catalog::provider_name;
pub(crate) mod history;
mod mcp;
pub(crate) mod normalize;
pub(crate) mod rpc;
pub(crate) mod sessions;
pub(crate) mod ui;

use crate::{
    Harness, HarnessError, RunControls,
    process::{Command, Stdio, owned::Child},
};
use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use normalize::{Normalizer, string};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::mpsc;
use zeron_proto::{AgentEvent, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode};

pub(crate) const STATE_QUERY_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const CONFIGURE_TIMEOUT: Duration = Duration::from_secs(30);
const IDLE_QUEUE_TIMEOUT: Duration = Duration::from_secs(15);
const IDLE_QUEUE_POLL: Duration = Duration::from_millis(250);

pub struct PiHarness {
    models_cache: crate::catalog::Catalog,
    workspace_commands: crate::skills::CommandDiscovery,
    session_store: Option<PathBuf>,
    agent_dir: Option<PathBuf>,
    executable: Option<PathBuf>,
    interrupt_grace: Duration,
    kill_grace: Duration,
    idle_queue_timeout: Duration,
}
impl Default for PiHarness {
    fn default() -> Self {
        Self {
            executable: None,
            session_store: None,
            agent_dir: None,
            models_cache: Default::default(),
            workspace_commands: Default::default(),
            interrupt_grace: Duration::from_secs(2),
            kill_grace: Duration::from_secs(3),
            idle_queue_timeout: IDLE_QUEUE_TIMEOUT,
        }
    }
}
const NO_MCP_SINCE: semver::Version = semver::Version::new(1, 0, 4);

fn no_mcp_arg(version: Option<semver::Version>) -> Option<String> {
    (version? >= NO_MCP_SINCE).then(|| "--no-mcp".to_owned())
}

pub(crate) fn append_system_prompt_args(request: &RunRequest) -> Vec<String> {
    match request.system_instructions.as_deref().map(str::trim) {
        Some(instr) if !instr.is_empty() => {
            vec!["--append-system-prompt".into(), instr.to_owned()]
        }
        _ => Vec::new(),
    }
}

impl PiHarness {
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
    #[doc(hidden)]
    pub fn with_idle_queue_timeout(mut self, timeout: Duration) -> Self {
        self.idle_queue_timeout = timeout;
        self
    }
    pub fn resolve_executable(&self) -> Result<PathBuf, HarnessError> {
        if let Some(path) = self
            .executable
            .clone()
            .or_else(|| std::env::var_os("PI_EXECUTABLE").map(PathBuf::from))
        {
            return crate::executable::validate_native_override(&path);
        }
        let home = crate::executable::home_or_current_dir();
        crate::executable::find_on_paths(
            "pi",
            vec![
                home.join(".local/bin/pi"),
                home.join(".npm-global/bin/pi"),
                PathBuf::from("/opt/homebrew/bin/pi"),
                PathBuf::from("/usr/local/bin/pi"),
            ],
        )
        .ok_or_else(|| {
            HarnessError::NotInstalled(
                "Pi CLI: install Pi or set PI_EXECUTABLE (the pi-acp adapter is not used)".into(),
            )
        })
    }
    async fn probe(&self, cwd: &Path, models: bool) -> Result<Value, HarnessError> {
        let mut process = self.spawn(
            cwd,
            &["--no-session".into()],
            None,
            &[],
            None,
            &crate::catalog_env::get(HarnessId::Pi),
        )?;
        let (mut tx, rx) = tokio::sync::oneshot::channel();
        let grace = self.kill_grace;
        tokio::spawn(async move {
            let result = tokio::select! {
                result=tokio::time::timeout(Duration::from_secs(60),async {
                    if models {Ok(serde_json::to_value(catalog::models(&mut process).await?).unwrap())}
                    else {process.query(json!({"type":"get_commands"}),&mut vec![]).await}
                })=>result.unwrap_or_else(|_|Err(HarnessError::Protocol("Pi discovery timed out".into()))),
                _=tx.closed()=>Err(HarnessError::Protocol("Pi discovery cancelled".into())),
            };
            process.shutdown(grace).await;
            let _ = tx.send(result);
        });
        rx.await
            .map_err(|_| HarnessError::Protocol("Pi discovery task failed".into()))?
    }
    fn spawn(
        &self,
        cwd: &Path,
        args: &[String],
        mcp: Option<&zeron_proto::McpServer>,
        extra_mcp: &[zeron_proto::McpServer],
        history: Option<&history::PriorHistory>,
        run_env: &std::collections::BTreeMap<String, String>,
    ) -> Result<Process, HarnessError> {
        let exe = self.resolve_executable()?;
        if self.executable.is_none() {
            if let Some(version) = crate::executable::binary_version(&exe) {
                if version < semver::Version::new(0, 85, 1) {
                    return Err(HarnessError::Protocol(format!(
                        "Pi {version} is unsupported; update Pi to 0.85.1 or newer"
                    )));
                }
            }
        }
        let mut all = vec!["--mode".into(), "rpc".into(), "--no-themes".into()];
        all.extend_from_slice(args);
        spawn(Launch {
            label: "Pi",
            exe: &exe,
            args: all,
            agent_dir: self.agent_dir.clone(),
            unset: &[],
            cwd,
            mcp,
            extra_mcp,
            history,
            run_env,
        })
    }
}
pub(crate) struct Launch<'a> {
    pub label: &'static str,
    pub exe: &'a Path,
    pub args: Vec<String>,
    pub agent_dir: Option<PathBuf>,
    pub unset: &'static [&'static str],
    pub cwd: &'a Path,
    pub mcp: Option<&'a zeron_proto::McpServer>,
    pub extra_mcp: &'a [zeron_proto::McpServer],
    pub history: Option<&'a history::PriorHistory>,
    pub run_env: &'a std::collections::BTreeMap<String, String>,
}
pub(crate) fn spawn(launch: Launch<'_>) -> Result<Process, HarnessError> {
    let mut cmd = Command::new(launch.exe);
    crate::process::owned::configure(&mut cmd);
    crate::compose_child_path(&mut cmd, launch.exe);
    if let Some(dir) = &launch.agent_dir {
        cmd.env("PI_CODING_AGENT_DIR", dir);
        for key in launch.unset {
            cmd.env_remove(key);
        }
    }
    crate::apply_run_env(&mut cmd, launch.run_env);
    cmd.args(&launch.args)
        .current_dir(launch.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let scratch = self::mcp::configure_all(&mut cmd, launch.mcp, launch.extra_mcp, launch.history)?;
    let child = crate::process::spawn_agent(&mut cmd).map_err(|e| {
        crate::executable::spawn_error(e, Some(launch.cwd), || {
            crate::executable::binary_hint(launch.exe)
        })
    })?;
    let mut child = Child::new(child);
    let tail = crate::StderrTail::default();
    let mut lines = crate::lossy_lines::lossy_lines(child.stderr.take().expect("piped stderr"));
    let stderr = tail.clone();
    let stderr_task = tokio::spawn(async move {
        while let Ok(Some(line)) = lines.next_line().await {
            stderr.push(&line);
        }
        stderr.close();
    });
    let transport = rpc::Transport::new(
        launch.label,
        child.stdin.take().expect("piped stdin"),
        child.stdout.take().expect("piped stdout"),
    );
    Ok(Process {
        label: launch.label,
        child,
        _scratch: scratch,
        transport,
        tail,
        stderr_task,
        dialogs: ui::Dialogs::new(launch.label),
        exit_deadline: None,
    })
}
pub(crate) struct Process {
    pub label: &'static str,
    pub child: Child,
    _scratch: Option<crate::scratch::ScratchDir>,
    pub transport: rpc::Transport,
    pub tail: crate::StderrTail,
    stderr_task: tokio::task::JoinHandle<()>,
    pub dialogs: ui::Dialogs,
    exit_deadline: Option<tokio::time::Instant>,
}
impl Drop for Process {
    fn drop(&mut self) {
        self.stderr_task.abort();
    }
}
impl Process {
    pub async fn next(&mut self) -> Result<Value, HarnessError> {
        loop {
            tokio::select! {
                biased;
                _ = async {
                    match self.exit_deadline {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending().await,
                    }
                } => return Err(HarnessError::Protocol(format!("{} exited", self.label))),
                status = self.child.wait(), if self.exit_deadline.is_none() => {
                    status?;
                    self.exit_deadline = Some(tokio::time::Instant::now() + Duration::from_millis(100));
                }
                frame = self.transport.incoming.recv() => return frame.unwrap_or_else(|| Err(HarnessError::Protocol(format!("{} disconnected", self.label)))),
            }
        }
    }
    pub async fn query(
        &mut self,
        command: Value,
        backlog: &mut Vec<Value>,
    ) -> Result<Value, HarnessError> {
        self.try_query(command, backlog).await?
    }
    async fn try_query(
        &mut self,
        command: Value,
        backlog: &mut Vec<Value>,
    ) -> Result<Result<Value, HarnessError>, HarnessError> {
        let id = self.transport.client.request(command)?;
        loop {
            let frame = self.next().await?;
            if frame["type"] == "response" && frame["id"] == id {
                return Ok(response_data(frame, self.label));
            }
            if frame["type"] == "extension_ui_request" {
                self.dialogs.request(self.transport.client.clone(), &frame);
            } else {
                backlog.push(frame);
            }
        }
    }
    /// Whether the extension put the earlier conversation into the session.
    pub(crate) async fn confirm_history(
        &mut self,
        history: &history::PriorHistory,
        backlog: &mut Vec<Value>,
    ) -> Result<bool, HarnessError> {
        match self.try_query(json!({"type":"get_entries"}), backlog).await? {
            Ok(entries) if history.added_to(&entries) => Ok(true),
            Ok(_) => {
                tracing::warn!(agent = self.label, "earlier conversation was not added to the session");
                Ok(false)
            }
            Err(error) => {
                tracing::warn!(agent = self.label, %error, "could not confirm the earlier conversation");
                Ok(false)
            }
        }
    }
    pub async fn failure_message(&mut self, error: HarnessError) -> String {
        let status = tokio::time::timeout(Duration::from_millis(250), self.child.wait())
            .await
            .ok()
            .and_then(Result::ok);
        if status.is_none() {
            return error.to_string();
        }
        self.tail.wait_closed().await;
        crate::crash_message(self.label, status, &self.tail)
    }
    pub async fn shutdown(&mut self, grace: Duration) {
        self.dialogs.cancel(&self.transport.client);
        self.transport.close_input_for_teardown();
        self.child.shutdown(grace).await;
    }
}
fn thinking_selected(request: &RunRequest) -> bool {
    request.reasoning.is_some()
        || request
            .model_options
            .get("pi_thinking")
            .is_some_and(|v| v == "off")
}
pub(crate) fn response_data(frame: Value, label: &str) -> Result<Value, HarnessError> {
    if frame["success"] == true {
        Ok(frame["data"].clone())
    } else {
        Err(HarnessError::Protocol(format!(
            "{label} {}: {}",
            string(&frame, "command"),
            frame["error"].as_str().unwrap_or("command failed")
        )))
    }
}
#[async_trait]
impl Harness for PiHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Pi
    }
    fn display_name(&self) -> &str {
        "Pi"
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
        let root = sessions::agent_dir(self.agent_dir.clone());
        crate::model_context::context(
            HarnessId::Pi,
            &self.resolve_executable()?,
            &[root.join("models.json"), root.join("settings.json")],
        )
        .map(Some)
    }
    async fn model_catalog(&self, force: bool) -> Result<crate::ModelCatalog, HarnessError> {
        self.models_cache
            .get_with_timeout(
                force,
                Duration::from_secs(65),
                || Ok(self.model_context()?.expect("Pi model context").key()),
                || async {
                    let value = self.probe(&std::env::current_dir()?, true).await?;
                    serde_json::from_value(value).map_err(|e| HarnessError::Protocol(e.to_string()))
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
                Ok(catalog::commands(&self.probe(cwd, false).await?))
            })
            .await
    }
    async fn skills(
        &self,
        cwd: &Path,
    ) -> Result<Option<Vec<zeron_proto::invocation::Skill>>, HarnessError> {
        let mut skills = crate::skills::discover(HarnessId::Pi, cwd).await?;
        let commands = self.commands_for(cwd).await?;
        crate::skills::attach_advertised_commands(HarnessId::Pi, &mut skills, &commands);
        Ok(Some(skills))
    }
    fn fallback_models(&self) -> Vec<Model> {
        vec![Model {
            default: false,
            id: "default".into(),
            label: "Pi default".into(),
            provider: None,
            description: Some("Model configured in Pi".into()),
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
        let args = match &request.resume {
            Some(id) => match store.resume_args(id, Path::new(&request.cwd)) {
                Ok(args) => args,
                Err(error) => {
                    lost_context = Some(format!(
                        "Pi could not restore session {id}; starting a new session without the previous context: {error}"
                    ));
                    vec![]
                }
            },
            None => vec![],
        };
        if lost_context.is_some() {
            request.resume = None;
        }
        let mut args = args;
        if request.zeron_mcp_only {
            let version = self
                .resolve_executable()
                .ok()
                .and_then(|exe| crate::executable::binary_version(&exe));
            args.extend(no_mcp_arg(version));
        }
        args.extend(append_system_prompt_args(&request));
        let turn = controls.turn.clone();
        let history = turn.take_prior_context().map(history::PriorHistory::new);
        let process = self.spawn(
            Path::new(&request.cwd),
            &args,
            request.mcp.as_ref(),
            &request.extra_mcp,
            history.as_ref(),
            &request.env,
        )?;
        let (tx, rx) = mpsc::channel(256);
        let kill_grace = self.kill_grace;
        let interrupt_grace = self.interrupt_grace;
        let idle_queue_timeout = self.idle_queue_timeout;
        tokio::spawn(async move {
            let mut runner = Runner {
                store,
                interrupted: false,
                extension_commands: HashSet::new(),
                auto_compaction: true,
                initial_pending: true,
                deliveries: VecDeque::new(),
                native_queue: Vec::new(),
                queued: VecDeque::new(),
                process,
                tx,
                request,
                norm: Normalizer::default(),
                active: true,
                epoch: 0,
                pending: HashMap::new(),
                session: String::new(),
                assistant: uuid::Uuid::new_v4().to_string(),
                lost_context,
                history,
                turn,
                recheck_state: false,
                state_deadline: None,
                idle_queue_timeout,
                idle_queue_deadline: None,
                idle_poll: None,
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
            runner.process.shutdown(kill_grace).await;
            let _ = runner.finish().await;
        });
        Ok(
            futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|v| (v, rx)) })
                .boxed(),
        )
    }
}
#[derive(Clone)]
enum Pending {
    Prompt(u64),
    Barrier(u64),
    Command(u64),
    EmptyEntries(u64, String),
    EmptyState(u64, String, bool),
}
struct Delivery {
    epoch: u64,
    queued: bool,
    opens_turn: bool,
}
struct Runner {
    extension_commands: HashSet<String>,
    auto_compaction: bool,
    interrupted: bool,
    initial_pending: bool,
    deliveries: VecDeque<Delivery>,
    native_queue: Vec<String>,
    queued: VecDeque<crate::SteerMessage>,
    store: sessions::Store,
    process: Process,
    tx: mpsc::Sender<Result<AgentEvent, HarnessError>>,
    request: RunRequest,
    norm: Normalizer,
    active: bool,
    epoch: u64,
    pending: HashMap<String, Pending>,
    session: String,
    assistant: String,
    lost_context: Option<String>,
    history: Option<history::PriorHistory>,
    turn: crate::TurnControl,
    recheck_state: bool,
    state_deadline: Option<tokio::time::Instant>,
    idle_queue_timeout: Duration,
    idle_queue_deadline: Option<tokio::time::Instant>,
    idle_poll: Option<tokio::time::Instant>,
}
impl Runner {
    async fn emit(&self, event: AgentEvent) -> Result<(), HarnessError> {
        self.tx
            .send(Ok(event))
            .await
            .map_err(|_| HarnessError::Protocol("Pi event consumer closed".into()))
    }
    async fn started(&self, model: String) -> Result<(), HarnessError> {
        self.emit(AgentEvent::SessionStarted {
            harness: HarnessId::Pi,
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
        self.idle_queue_deadline = None;
        self.idle_poll = None;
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
    fn control_command(&self, text: &str) -> Option<Value> {
        let name = text
            .trim()
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_start_matches('/');
        if self.extension_commands.contains(name) {
            None
        } else {
            catalog::builtin(text, self.auto_compaction)
        }
    }
    fn submit(&mut self, text: String, images: Value, steer: bool) -> Result<(), HarnessError> {
        self.store.mark_submitted(&self.session)?;
        let control = self.control_command(&text);
        let command=control.clone().unwrap_or_else(||json!({"type":"prompt","message":text,"images":images,"streamingBehavior":if steer {"steer"}else{"followUp"}}));
        let id = self.process.transport.client.request(command)?;
        self.pending.insert(
            id,
            if control.is_some() {
                Pending::Command(self.epoch)
            } else {
                Pending::Prompt(self.epoch)
            },
        );
        Ok(())
    }
    fn prompt(&mut self, text: String, images: Value) -> Result<(), HarnessError> {
        self.epoch += 1;
        self.active = true;
        self.norm.reset();
        self.submit(text, images, false)
    }
    async fn bootstrap(&mut self, backlog: &mut Vec<Value>) -> Result<Value, HarnessError> {
        if !self
            .store
            .steering_mode_configured(Path::new(&self.request.cwd))
        {
            self.process
                .query(json!({"type":"set_steering_mode","mode":"all"}), backlog)
                .await?;
        }
        let request = self.request.clone();
        self.configure(&request, backlog).await?;
        let commands = self
            .process
            .query(json!({"type":"get_commands"}), backlog)
            .await?;
        self.extension_commands = commands["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["source"] == "extension")
            .map(|c| string(c, "name").to_owned())
            .collect();
        self.emit(AgentEvent::AvailableCommands {
            commands: catalog::commands(&commands),
        })
        .await?;
        if let Some(history) = self.history.take()
            && self.process.confirm_history(&history, backlog).await?
        {
            self.turn.note_context_added();
        }
        self.process
            .query(json!({"type":"get_state"}), backlog)
            .await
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
                .ok_or_else(|| HarnessError::Protocol("Pi returned no models".into()))?;
            let found = options
                .iter()
                .find(|m| format!("{}/{}", string(m, "provider"), string(m, "id")) == model)
                .or_else(|| {
                    let mut matches = options.iter().filter(|m| string(m, "id") == model);
                    let first = matches.next()?;
                    matches.next().is_none().then_some(first)
                })
                .ok_or_else(|| {
                    HarnessError::Protocol(format!("Pi model is not available: {model}"))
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
                .get("pi_thinking")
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
            let order = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
            let rank = order
                .iter()
                .position(|s| *s == desired)
                .unwrap_or(order.len() - 1);
            let effective = order[..=rank]
                .iter()
                .rev()
                .find(|s| levels.iter().any(|v| v == **s))
                .ok_or_else(|| {
                    HarnessError::Protocol("Pi returned no supported thinking level".into())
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
            .map_err(|_| HarnessError::Protocol("Pi startup timed out".into()))??;
        self.session = string(&state, "sessionId").into();
        if self.session.is_empty() {
            return Err(HarnessError::Protocol(
                "Pi get_state omitted sessionId".into(),
            ));
        }
        if self
            .request
            .resume
            .as_ref()
            .is_some_and(|id| id != &self.session)
        {
            return Err(HarnessError::Protocol(
                "Pi resumed a different session".into(),
            ));
        }
        if let Some(file) = state["sessionFile"].as_str() {
            self.store.remember(&self.session, Path::new(file))?;
        }
        self.auto_compaction = state["autoCompactionEnabled"].as_bool().unwrap_or(true);
        self.norm.window = state["model"]["contextWindow"].as_u64();
        self.started(state["model"]["id"].as_str().unwrap_or("default").into())
            .await?;
        if let Some(message) = self.lost_context.take() {
            self.emit(AgentEvent::Error { message }).await?;
        }
        for frame in backlog {
            self.frame(frame).await?;
        }
        let images = load_images(&self.request.attachments).await;
        self.prompt(self.request.prompt.clone(), images)?;
        let mut open = true;
        loop {
            if self.deliveries.iter().all(|delivery| delivery.queued)
                && !self.initial_pending
                && !self.pending.values().any(|p| {
                    matches!(
                        p,
                        Pending::Prompt(_)
                            | Pending::Barrier(_)
                            | Pending::Command(_)
                            | Pending::EmptyEntries(..)
                            | Pending::EmptyState(..)
                    )
                })
            {
                if !self.queued.front().is_some_and(|s| {
                    (self.active && self.control_command(&s.prompt).is_some())
                        || (!self.deliveries.is_empty()
                            && s.prompt.strip_prefix('/').is_some_and(|command| {
                                self.extension_commands
                                    .contains(command.split_whitespace().next().unwrap_or(""))
                            }))
                }) {
                    if let Some(steer) = self.queued.pop_front() {
                        if let Some(next) = &steer.config {
                            let mut backlog = vec![];
                            tokio::time::timeout(
                                CONFIGURE_TIMEOUT,
                                self.configure(next, &mut backlog),
                            )
                            .await
                            .map_err(|_| {
                                HarnessError::Protocol(format!(
                                    "Pi did not apply the model change within {}s",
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
                        let opens_turn = !self.active;
                        if opens_turn {
                            self.norm.reset();
                        }
                        self.epoch += 1;
                        self.active = true;
                        let images = load_images(&steer.attachments).await;
                        self.submit(steer.prompt.clone(), images, true)?;
                        self.deliveries.push_back(Delivery {
                            epoch: self.epoch,
                            queued: false,
                            opens_turn,
                        });
                    }
                }
            }
            if !self.active && !open && self.queued.is_empty() {
                return Ok(());
            }
            if !self.pending.values().any(|p| {
                matches!(
                    p,
                    Pending::Barrier(_) | Pending::EmptyEntries(..) | Pending::EmptyState(..)
                )
            }) {
                self.state_deadline = None;
            }
            let state_deadline = self.state_deadline;
            let idle_poll = self.idle_poll;
            tokio::select! {
                incoming=self.process.next()=>self.frame(incoming?).await?,
                steer=steering.recv(),if open=>match steer {Some(steer)=>self.queued.push_back(steer),None=>open=false},
                _ = tokio::time::sleep_until(state_deadline.unwrap_or_else(tokio::time::Instant::now)),
                    if state_deadline.is_some() =>
                {
                    return Err(HarnessError::Protocol(format!(
                        "Pi did not answer a state query within {}s",
                        STATE_QUERY_TIMEOUT.as_secs()
                    )));
                }
                _ = tokio::time::sleep_until(idle_poll.unwrap_or_else(tokio::time::Instant::now)),
                    if idle_poll.is_some() =>
                {
                    self.idle_poll = None;
                    if self.active {
                        self.query_state(json!({"type":"get_state"}), Pending::Barrier(self.epoch))?;
                    }
                }
            }
        }
    }
    async fn confirm_delivery(&mut self) -> Result<(), HarnessError> {
        if self.deliveries.pop_front().is_some() {
            let old = std::mem::replace(&mut self.assistant, uuid::Uuid::new_v4().to_string());
            self.emit(AgentEvent::Steered {
                assistant_message_id: Some(old),
                next_assistant_message_id: Some(self.assistant.clone()),
            })
            .await?;
        }
        Ok(())
    }
    async fn interrupt(&mut self, grace: Duration) {
        self.interrupted = true;
        self.process.dialogs.cancel(&self.process.transport.client);
        self.queued.clear();
        self.deliveries.clear();
        if !self.active {
            return;
        }
        let _ = self
            .process
            .transport
            .client
            .request(json!({"type":"clear_queue"}));
        let Ok(abort) = self
            .process
            .transport
            .client
            .request(json!({"type":"abort"}))
        else {
            return;
        };
        let _ = tokio::time::timeout(grace, async {
            while let Ok(frame) = self.process.next().await {
                if frame["id"] == abort && frame["success"] == true {
                    break;
                }
                if self.frame(frame).await.is_err() {
                    break;
                }
            }
        })
        .await;
    }
    fn query_state(&mut self, command: Value, pending: Pending) -> Result<(), HarnessError> {
        let id = self.process.transport.client.request(command)?;
        self.pending.insert(id, pending);
        self.state_deadline = Some(tokio::time::Instant::now() + STATE_QUERY_TIMEOUT);
        self.idle_poll = None;
        Ok(())
    }
    async fn rejected(&mut self, epoch: u64, error: HarnessError) -> Result<(), HarnessError> {
        let message = error.to_string();
        let opened = match self.deliveries.iter().position(|d| d.epoch == epoch) {
            Some(0) if self.deliveries[0].opens_turn => {
                self.confirm_delivery().await?;
                true
            }
            Some(index) => {
                self.deliveries.remove(index);
                false
            }
            None => std::mem::take(&mut self.initial_pending),
        };
        if opened {
            self.norm.error = Some(message.clone());
        }
        self.emit(AgentEvent::Error { message }).await?;
        if epoch == self.epoch && self.active {
            self.query_state(json!({"type":"get_state"}), Pending::Barrier(epoch))?;
        }
        Ok(())
    }
    async fn state(&mut self, data: Value, empty_proof: Option<bool>) -> Result<(), HarnessError> {
        let session = data["sessionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| HarnessError::Protocol("Pi get_state omitted sessionId".into()))?;
        let changed = self.session != session;
        self.session = session.into();
        let file = data["sessionFile"].as_str().map(Path::new);
        if let Some(file) = file {
            self.store.remember(&self.session, file)?;
        }
        // Pi keeps a new session in memory until its first model turn.
        if self.turn.context_added() && (changed || file.is_some_and(Path::exists)) {
            self.turn.note_context_saved();
        }
        if changed {
            self.started(data["model"]["id"].as_str().unwrap_or("default").into())
                .await?;
        }
        self.auto_compaction = data["autoCompactionEnabled"]
            .as_bool()
            .unwrap_or(self.auto_compaction);
        self.norm.window = data["model"]["contextWindow"].as_u64().or(self.norm.window);
        if self.pending.values().any(|p| {
            matches!(
                p,
                Pending::Prompt(_)
                    | Pending::Command(_)
                    | Pending::EmptyEntries(..)
                    | Pending::EmptyState(..)
            )
        }) {
            return Ok(());
        }
        let busy = data["isStreaming"] != false || data["isCompacting"] != false;
        let queued = data["pendingMessageCount"].as_u64().unwrap_or(0);
        if busy {
            self.idle_queue_deadline = None;
            self.recheck_state = true;
            return Ok(());
        }
        if queued > 0 {
            let now = tokio::time::Instant::now();
            let deadline = *self
                .idle_queue_deadline
                .get_or_insert(now + self.idle_queue_timeout);
            if now < deadline {
                self.recheck_state = true;
                self.idle_poll = Some(now + IDLE_QUEUE_POLL);
                return Ok(());
            }
            tracing::warn!(
                queued,
                "Pi stayed idle with input queued for {:?}; settling the turn",
                self.idle_queue_timeout
            );
        }
        self.recheck_state = false;
        if file.is_some_and(|p| {
            p.metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        }) && data["messageCount"] == 0
            && !self.interrupted
        {
            if let Some(clean) = empty_proof {
                if clean {
                    self.store
                        .remember_empty(&data, Path::new(&self.request.cwd))?;
                }
            } else {
                let pending = Pending::EmptyEntries(self.epoch, self.session.clone());
                self.query_state(json!({"type":"get_entries"}), pending)?;
                return Ok(());
            }
        }
        self.initial_pending = false;
        if !self.interrupted {
            if self.deliveries.iter().any(|delivery| delivery.queued) {
                return Err(HarnessError::Protocol(
                    "Pi settled with unconsumed steering messages".into(),
                ));
            }
            while !self.deliveries.is_empty() {
                self.confirm_delivery().await?;
            }
        }
        self.finish().await
    }
    async fn frame(&mut self, frame: Value) -> Result<(), HarnessError> {
        if frame["type"] == "queue_update" {
            let queue: Vec<String> = frame["steering"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|text| text.as_str().map(str::to_owned))
                .collect();
            if queue.len() > self.native_queue.len()
                && queue.starts_with(&self.native_queue)
                && let Some(delivery) = self.deliveries.back_mut()
                && self.pending.values().any(
                    |pending| matches!(pending, Pending::Prompt(epoch) if *epoch == delivery.epoch),
                )
            {
                delivery.queued = true;
            }
            self.native_queue = queue;
            return Ok(());
        }
        if frame["type"] == "extension_ui_request" {
            if !self.active {
                ui::Dialogs::new("Pi").request(self.process.transport.client.clone(), &frame);
                tracing::debug!(method = %string(&frame, "method"), "Pi UI request outside a run");
                return Ok(());
            }
            self.process
                .dialogs
                .request(self.process.transport.client.clone(), &frame);
            if frame["method"] == "notify" {
                self.emit(AgentEvent::TextDelta {
                    text: format!("\n{}\n", string(&frame, "message")),
                })
                .await?;
            }
            return Ok(());
        }
        if frame["type"] == "response" {
            let Some(pending) = self.pending.remove(string(&frame, "id")) else {
                return Ok(());
            };
            let data = match (response_data(frame, self.process.label), &pending) {
                (Ok(data), _) => data,
                (Err(error), Pending::Prompt(epoch) | Pending::Command(epoch)) => {
                    return self.rejected(*epoch, error).await;
                }
                (Err(error), _) => return Err(error),
            };
            if let Pending::Command(epoch) = pending {
                if epoch == self.epoch {
                    self.initial_pending = false;
                    self.confirm_delivery().await?;
                    let text = if data.is_null() {
                        "Pi command completed.".into()
                    } else {
                        serde_json::to_string_pretty(&data).unwrap()
                    };
                    self.emit(AgentEvent::TextDelta { text }).await?;
                    self.query_state(json!({"type":"get_state"}), Pending::Barrier(epoch))?;
                }
                return Ok(());
            }
            match pending {
                Pending::Prompt(epoch) if epoch == self.epoch && self.active => {
                    self.query_state(json!({"type":"get_state"}), Pending::Barrier(epoch))?;
                }
                Pending::Barrier(epoch) if epoch == self.epoch && self.active => {
                    self.state(data, None).await?;
                }
                Pending::EmptyEntries(epoch, session) if epoch == self.epoch && self.active => {
                    let clean = data["entries"].as_array().is_some_and(|entries| {
                        entries.iter().all(|entry| {
                            matches!(
                                entry["type"].as_str(),
                                Some("model_change" | "thinking_level_change")
                            )
                        })
                    });
                    self.query_state(
                        json!({"type":"get_state"}),
                        Pending::EmptyState(epoch, session, clean),
                    )?;
                }
                Pending::EmptyState(epoch, session, clean)
                    if epoch == self.epoch && self.active =>
                {
                    let proof = (data["sessionId"] == session).then_some(clean);
                    self.state(data, proof).await?;
                }
                _ => {}
            }
            return Ok(());
        }
        if frame["type"] == "agent_start" {
            self.store.mark_submitted(&self.session)?;
        }
        if frame["type"] == "agent_start" && !self.active {
            self.epoch += 1;
            self.active = true;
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
        if frame["type"] == "message_start" && frame["message"]["role"] == "user" {
            if self.initial_pending {
                self.initial_pending = false;
            } else {
                self.confirm_delivery().await?;
            }
        }
        for event in self.norm.map(&frame) {
            self.emit(event).await?;
        }
        if frame["type"] == "agent_settled" {
            self.query_state(json!({"type":"get_state"}), Pending::Barrier(self.epoch))?;
        } else if matches!(string(&frame, "type"), "compaction_end" | "auto_retry_end")
            && self.active
            && std::mem::take(&mut self.recheck_state)
        {
            self.query_state(json!({"type":"get_state"}), Pending::Barrier(self.epoch))?;
        }
        Ok(())
    }
}
pub(crate) async fn load_images(paths: &[String]) -> Value {
    load_images_capped(paths, 20 * 1024 * 1024, u64::MAX).await
}

pub(crate) async fn load_images_capped(paths: &[String], each: u64, total: u64) -> Value {
    use base64::Engine;
    let mut images = vec![];
    let mut inlined = 0u64;
    for path in paths {
        let cap = each.min(total.saturating_sub(inlined));
        let owned = std::path::PathBuf::from(path);
        let read = tokio::task::spawn_blocking(move || {
            crate::bounded_file::read_if_header(&owned, cap, 12, |head| {
                if head.starts_with(b"\x89PNG") {
                    Some("image/png")
                } else if head.starts_with(b"\xff\xd8\xff") {
                    Some("image/jpeg")
                } else if head.starts_with(b"GIF8") {
                    Some("image/gif")
                } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP") {
                    Some("image/webp")
                } else {
                    None
                }
            })
            .map(|found| {
                found.map(|(mime, bytes)| {
                    let len = bytes.len() as u64;
                    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                    (mime, len, data)
                })
            })
        })
        .await;
        match read {
            Ok(Ok(Some((mime, len, data)))) => {
                inlined += len;
                images.push(json!({"type":"image","data":data,"mimeType":mime}));
            }
            Ok(Ok(None)) => {
                tracing::debug!(%path, "Attachment is not an inlinable image; path ref only");
            }
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::FileTooLarge => {
                tracing::debug!(%path, "Attachment over inline cap; path ref only");
            }
            Ok(Err(error)) => {
                tracing::warn!(%path, %error, "Attachment unreadable; path ref only");
            }
            Err(error) => {
                tracing::warn!(%path, %error, "Attachment reader task failed; path ref only");
            }
        }
    }
    Value::Array(images)
}

#[cfg(test)]
mod tests {
    use super::{load_images, load_images_capped};

    #[tokio::test]
    async fn unsupported_or_missing_attachments_do_not_fail_the_turn() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("a.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nrest").unwrap();
        let svg = dir.path().join("b.svg");
        std::fs::write(&svg, b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
        let missing = dir.path().join("gone.jpg");
        let images = load_images(&[
            svg.display().to_string(),
            missing.display().to_string(),
            png.display().to_string(),
        ])
        .await;
        let images = images.as_array().unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(images[0]["mimeType"], "image/png");
    }

    #[tokio::test]
    async fn files_over_either_cap_ride_as_path_refs_only() {
        use base64::Engine;
        let dir = tempfile::tempdir().unwrap();
        let png = |name: &str, len: usize| {
            let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
            bytes.resize(len, b'.');
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path.display().to_string()
        };
        let paths = [
            png("first", 8),
            png("big", 12),
            png("third", 8),
            png("small", 4),
        ];
        let images = load_images_capped(&paths, 10, 15).await;
        let lengths: Vec<_> = images
            .as_array()
            .unwrap()
            .iter()
            .map(|image| {
                base64::engine::general_purpose::STANDARD
                    .decode(image["data"].as_str().unwrap())
                    .unwrap()
                    .len()
            })
            .collect();
        assert_eq!(lengths, [8, 4]);
    }

    #[tokio::test]
    async fn huge_and_non_regular_files_are_skipped_without_reading() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("ok.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nbody").unwrap();

        let huge = dir.path().join("huge.bin");
        let file = std::fs::File::create(&huge).unwrap();
        file.set_len(2 * 1024 * 1024 * 1024).unwrap();
        drop(file);

        let mut paths = vec![huge.display().to_string(), png.display().to_string()];
        #[cfg(unix)]
        {
            let zero = dir.path().join("zero.png");
            std::os::unix::fs::symlink("/dev/zero", &zero).unwrap();
            paths.push(zero.display().to_string());
        }

        let images = load_images(&paths).await;
        let images = images.as_array().unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(images[0]["mimeType"], "image/png");
    }
}

#[cfg(test)]
mod zeron_mcp_only_tests {
    use super::no_mcp_arg;

    #[test]
    fn no_mcp_only_where_pi_knows_it() {
        let v = |s: &str| Some(semver::Version::parse(s).unwrap());
        assert_eq!(no_mcp_arg(v("1.0.4")).as_deref(), Some("--no-mcp"));
        assert_eq!(no_mcp_arg(v("1.2.0")).as_deref(), Some("--no-mcp"));
        assert_eq!(no_mcp_arg(v("1.0.3")), None);
        assert_eq!(no_mcp_arg(v("0.85.1")), None);
        assert_eq!(no_mcp_arg(None), None);
    }
}
