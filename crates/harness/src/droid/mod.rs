mod catalog;
mod dialogs;
mod history;
mod normalize;
mod subagents;

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    io::Write as _,
    path::{Path, PathBuf},
    time::Duration,
};

use async_trait::async_trait;
use futures::{
    FutureExt, StreamExt,
    future::BoxFuture,
    stream::{BoxStream, FuturesUnordered},
};
use serde_json::{Value, json};
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};
use zeron_proto::{
    AccessMode, AgentEvent, DoneStatus, HarnessId, McpServer, Model, ReasoningLevel, RunRequest,
    SteeringMode, UserInputAnswer, UserInputQuestion,
};

use crate::{
    Harness, HarnessError, PromptInstructions, RunControls, SteerMessage,
    jsonrpc::{Incoming, RpcClient},
    process::{Command, Stdio, owned::Child},
};
use normalize::string;

const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const START_TIMEOUT: Duration = Duration::from_secs(120);
const STOP_TIMEOUT: Duration = Duration::from_secs(10);
const SESSION_NOTIFICATION: &str = "droid.session_notification";
const NATIVE_SUBAGENT_TOOLS: &[(&str, &str)] = &[
    ("task-cli", "Task"),
    ("task-output-cli", "TaskOutput"),
    ("task-stop-cli", "TaskStop"),
    ("spawn-agent", "SpawnAgent"),
];

pub struct DroidHarness {
    executable: Option<PathBuf>,
    kill_grace: Duration,
    models_cache: crate::catalog::Catalog,
}

impl Default for DroidHarness {
    fn default() -> Self {
        Self {
            executable: None,
            kill_grace: Duration::from_secs(3),
            models_cache: Default::default(),
        }
    }
}

impl DroidHarness {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_executable(mut self, path: impl Into<PathBuf>) -> Self {
        self.executable = Some(path.into());
        self
    }

    pub fn resolve_executable(&self) -> Result<PathBuf, HarnessError> {
        if let Some(path) = self
            .executable
            .clone()
            .or_else(|| std::env::var_os("DROID_EXECUTABLE").map(PathBuf::from))
        {
            return crate::executable::validate_native_override(&path);
        }
        let home = crate::executable::home_or_current_dir();
        crate::executable::find_on_paths(
            "droid",
            vec![
                home.join(".local/bin/droid"),
                home.join(".npm-global/bin/droid"),
                PathBuf::from("/opt/homebrew/bin/droid"),
                PathBuf::from("/usr/local/bin/droid"),
            ],
        )
        .ok_or_else(|| {
            HarnessError::NotInstalled(
                "Factory Droid: install `droid` or set DROID_EXECUTABLE".into(),
            )
        })
    }

    fn context(&self) -> Result<crate::ModelContext, HarnessError> {
        crate::model_context::context(HarnessId::Droid, &self.resolve_executable()?, &[])
    }

    async fn discover_models(&self) -> Result<Vec<Model>, HarnessError> {
        let context = self.context()?;
        context.log();
        let mut host = Host::spawn(
            &context.binary_path,
            &std::env::current_dir()?,
            &BTreeMap::new(),
            false,
        )?;
        let result = host.call("droid.list_models", json!({}), RPC_TIMEOUT).await;
        host.shutdown(self.kill_grace).await;
        result.map(|result| catalog::models(&result))
    }
}

#[async_trait]
impl Harness for DroidHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Droid
    }
    fn display_name(&self) -> &str {
        "Factory Droid"
    }
    fn installed(&self) -> bool {
        self.resolve_executable().is_ok()
    }
    fn executable_path(&self) -> Option<PathBuf> {
        self.resolve_executable().ok()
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
    fn access_modes(&self) -> &[AccessMode] {
        &AccessMode::ALL
    }
    fn supports_plan(&self) -> bool {
        true
    }
    fn authoritative_prompt_end(&self) -> bool {
        true
    }
    fn stops_turn_in_place(&self) -> bool {
        true
    }
    fn same_runtime(&self, live: &RunRequest, next: &RunRequest) -> bool {
        launch_matches(live, next)
            && live.model == next.model
            && live.reasoning == next.reasoning
            && dialogs::access(live) == dialogs::access(next)
            && live.plan == next.plan
    }
    fn reconfigures_in_place(&self, live: &RunRequest, next: &RunRequest) -> bool {
        launch_matches(live, next)
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(self.model_catalog(false).await?.models)
    }
    fn model_context(&self) -> Result<Option<crate::ModelContext>, HarnessError> {
        self.context().map(Some)
    }
    async fn model_catalog(&self, force: bool) -> Result<crate::ModelCatalog, HarnessError> {
        self.models_cache
            .get_with_timeout(
                force,
                Duration::from_secs(25),
                || Ok(self.context()?.key()),
                || self.discover_models(),
            )
            .await
    }
    fn fallback_models(&self) -> Vec<Model> {
        vec![Model {
            id: "default".into(),
            label: "Droid default".into(),
            description: None,
            reasoning_levels: vec![],
            options: vec![],
            provider: None,
            default: false,
        }]
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.run_with_launch(request, controls, Launch::Coding)
            .await
    }

    async fn run_title(
        &self,
        mut request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        request.resume = None;
        request.worktree = None;
        request.attachments.clear();
        request.mcp = None;
        request.extra_mcp.clear();
        request.env.remove(McpServer::RUN_FILE_ENV);
        request.system_instructions = None;
        request.model_options.clear();
        request.auto_approve = false;
        request.access = AccessMode::Supervised;
        request.plan = false;
        let models = self
            .models_cache
            .cached_for(self.context()?.key())
            .unwrap_or_default();
        self.run_with_launch(request, controls, Launch::Title { models })
            .await
    }
}

impl DroidHarness {
    async fn run_with_launch(
        &self,
        request: RunRequest,
        controls: RunControls,
        launch: Launch,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let params = launch.params(&request)?;
        let executable = self.resolve_executable()?;
        let mut host = Host::spawn(
            &executable,
            Path::new(&request.cwd),
            &request.env,
            launch.is_title(),
        )?;
        let (tx, rx) = mpsc::channel(256);
        let grace = self.kill_grace;
        let RunControls {
            request_input,
            realtime: _,
            execution_lease,
            mut steering,
            interrupt,
            turn,
        } = controls;
        turn.set_agent_pid(host.child.id());
        tokio::spawn(async move {
            let _lease = execution_lease;
            let consumer = tx.clone();
            let abandoned = async {
                tokio::select! {
                    _ = interrupt.cancelled() => {}
                    _ = consumer.closed() => {}
                }
            };
            tokio::pin!(abandoned);
            let opened = tokio::select! {
                biased;
                _ = &mut abandoned => None,
                opened = open(&mut host, &executable, &launch, &params, &request, &tx) => Some(opened),
            };
            match opened {
                Some(Ok(session)) => {
                    let mut runner = Runner::new(
                        &mut host,
                        launch,
                        tx,
                        request,
                        turn.clone(),
                        interrupt.clone(),
                        session,
                    );
                    let result = tokio::select! {
                        biased;
                        _ = consumer.closed() => {
                            runner.interrupt().await;
                            Ok(())
                        }
                        result = runner.run(&mut steering) => result,
                    };
                    runner.close(result).await;
                }
                Some(Err(error)) => {
                    let _ = tx.send(Output::Event(failed(&error, None))).await;
                }
                None => {}
            }
            host.shutdown(grace).await;
            turn.set_agent_pid(None);
        });
        Ok(
            futures::stream::unfold((rx, request_input), |(mut rx, input)| async move {
                loop {
                    match rx.recv().await? {
                        Output::Event(event) => return Some((Ok(event), (rx, input))),
                        Output::Input { questions, reply } => {
                            if !reply.is_closed() {
                                let _ = reply.send(input(questions));
                            }
                        }
                    }
                }
            })
            .boxed(),
        )
    }
}

fn launch_matches(live: &RunRequest, next: &RunRequest) -> bool {
    live.cwd == next.cwd
        && live.env == next.env
        && live.mcp == next.mcp
        && live.extra_mcp == next.extra_mcp
        && instructions_text(live) == instructions_text(next)
        && live.disable_native_subagents == next.disable_native_subagents
        && live.zeron_mcp_only == next.zeron_mcp_only
        && crate::same_model_options(&live.model_options, &next.model_options)
}

fn instructions_text(request: &RunRequest) -> Option<&str> {
    request
        .system_instructions
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

enum Launch {
    Coding,
    Title { models: Vec<Model> },
}

impl Launch {
    fn is_title(&self) -> bool {
        matches!(self, Self::Title { .. })
    }

    fn params(&self, request: &RunRequest) -> Result<Value, HarnessError> {
        Ok(match self {
            Self::Coding => {
                if request.zeron_mcp_only {
                    return Err(HarnessError::Protocol(
                        "Droid cannot hide its own MCP servers".into(),
                    ));
                }
                let mut params = json!({ "toolExecutionMode": "direct_only" });
                let mut servers = Vec::new();
                for server in request.mcp.iter().chain(&request.extra_mcp) {
                    if server.command.trim().is_empty() {
                        return Err(HarnessError::Protocol(
                            "Droid MCP requires a stdio command or an engine-provided proxy".into(),
                        ));
                    }
                    servers.push(json!({
                        "name": server.name,
                        "command": server.command,
                        "args": server.args,
                        "env": server.env,
                    }));
                }
                if !servers.is_empty() {
                    params["mcpServers"] = json!(servers);
                    params["blockOnMcpLoad"] = json!(true);
                }
                if request.disable_native_subagents {
                    params["disabledToolIds"] = json!(
                        NATIVE_SUBAGENT_TOOLS
                            .iter()
                            .map(|(_, name)| *name)
                            .collect::<Vec<_>>()
                    );
                }
                params
            }
            Self::Title { .. } => json!({
                "systemPrompt": crate::TITLE_INSTRUCTIONS,
                "disableBuiltinSkills": true,
                "autoRejectPermissionRequests": true,
                "privacyLevel": "private",
                "restrictToolIds": ["__no-tools__"],
                "autonomyLevel": "off",
                "interactionMode": "auto",
                "blockOnStartupLoad": true,
                "blockOnMcpLoad": true,
            }),
        })
    }

    fn reported(&self) -> &'static [&'static str] {
        match self {
            Self::Coding => &["toolExecutionMode"],
            Self::Title { .. } => &["systemPrompt", "autonomyLevel", "interactionMode"],
        }
    }
}

struct Host {
    child: Child,
    client: RpcClient,
    incoming: mpsc::Receiver<Incoming>,
    deferred: VecDeque<Incoming>,
    tail: crate::StderrTail,
    stderr: tokio::task::JoinHandle<()>,
    _title_settings: Option<tempfile::NamedTempFile>,
}

impl Host {
    fn spawn(
        exe: &Path,
        cwd: &Path,
        env: &BTreeMap<String, String>,
        title: bool,
    ) -> Result<Self, HarnessError> {
        let mut command = Command::new(exe);
        crate::process::owned::configure(&mut command);
        crate::compose_child_path(&mut command, exe);
        for key in [
            McpServer::RUN_FILE_ENV,
            McpServer::TOKEN_ENV,
            McpServer::TOKEN_FILE_ENV,
            zeron_proto::ORIGIN_ENV,
        ] {
            command.env_remove(key);
        }
        crate::apply_run_env(&mut command, env);
        command
            .args([
                "exec",
                "--input-format",
                "stream-jsonrpc",
                "--output-format",
                "stream-jsonrpc",
            ])
            .env("FACTORY_DROID_AUTO_UPDATE_ENABLED", "false")
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let title_settings = if title {
            let mut file = tempfile::Builder::new()
                .prefix("zeron-droid-title-")
                .suffix(".json")
                .tempfile()?;
            file.write_all(br#"{"hooks":{"hooksDisabled":true}}"#)?;
            command.arg("--settings").arg(file.path());
            Some(file)
        } else {
            None
        };
        let mut child = Child::new(command.spawn().map_err(|error| {
            crate::executable::spawn_error(error, Some(cwd), || crate::executable::binary_hint(exe))
        })?);
        let tail = crate::StderrTail::default();
        let capture = tail.clone();
        let mut lines = crate::lossy_lines::lossy_lines(child.stderr.take().expect("piped stderr"));
        let stderr = tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                capture.push(&line);
            }
            capture.close();
        });
        let (client, incoming) = RpcClient::factory(
            child.stdin.take().expect("piped stdin"),
            child.stdout.take().expect("piped stdout"),
        );
        Ok(Self {
            child,
            client,
            incoming,
            deferred: VecDeque::new(),
            tail,
            stderr,
            _title_settings: title_settings,
        })
    }

    async fn next(&mut self) -> Result<Incoming, HarnessError> {
        if let Some(frame) = self.deferred.pop_front() {
            return Ok(frame);
        }
        self.next_wire().await
    }

    async fn next_wire(&mut self) -> Result<Incoming, HarnessError> {
        tokio::select! {
            biased;
            frame = self.incoming.recv() => match frame {
                None | Some(Incoming::Eof) => {
                    self.tail.wait_closed().await;
                    let detail = self
                        .tail
                        .snapshot()
                        .map(|tail| format!(": {}", crate::redact_secrets(&tail)))
                        .unwrap_or_default();
                    Err(HarnessError::Protocol(format!("Droid stdout closed{detail}")))
                }
                Some(frame) => Ok(frame),
            },
            status = self.child.wait() => Err(HarnessError::Protocol(
                crate::crash_message("Droid", status.ok(), &self.tail),
            )),
        }
    }

    async fn call(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, HarnessError> {
        self.call_inner(method, params, timeout, false, false).await
    }

    async fn call_inner(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        retain_notices: bool,
        retain_requests: bool,
    ) -> Result<Value, HarnessError> {
        let mut response = self.client.request_now(method, params);
        tokio::time::timeout(timeout, async {
            loop {
                tokio::select! {
                    result = &mut response => {
                        if retain_notices && !retain_requests {
                            for _ in 0..256 {
                                let Ok(frame) = self.incoming.try_recv() else { break };
                                self.retain_frame(frame, retain_notices, retain_requests);
                            }
                        }
                        return result;
                    },
                    frame = self.next_wire() => {
                        self.retain_frame(frame?, retain_notices, retain_requests);
                    }
                }
            }
        })
        .await
        .map_err(|_| HarnessError::Protocol(format!("{method} timed out")))?
    }

    fn retain_frame(&mut self, frame: Incoming, retain_notices: bool, retain_requests: bool) {
        let retain = match &frame {
            Incoming::Notification { .. } => retain_notices,
            Incoming::Request { .. } => retain_requests,
            Incoming::Eof => true,
        };
        if retain && self.deferred.len() < 256 {
            self.deferred.push_back(frame);
        } else if let Incoming::Request { id, method, .. } = frame {
            dialogs::refuse(&self.client, &id, &method);
        }
    }
    async fn shutdown(&mut self, grace: Duration) {
        self.client.close_stdin();
        self.child.shutdown(grace).await;
        self.stderr.abort();
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stderr.abort();
    }
}

struct Session {
    id: String,
    settings: Value,
    model_settings: ModelSettings,
    resumed: bool,
}

struct ModelSettings {
    defaults: Option<Value>,
    catalog: Vec<Model>,
    probe: Option<PathBuf>,
}

impl ModelSettings {
    async fn discover_if_needed(&mut self, request: &RunRequest, effective: &Value) {
        let needed = match requested_model(request) {
            None => true,
            Some(model) => {
                model != "auto"
                    && request.reasoning.is_none()
                    && (model != string(effective, "modelId")
                        || effective["reasoningEffort"].is_null())
                    && !self
                        .catalog
                        .iter()
                        .any(|row| row.id == model && !row.reasoning_levels.is_empty())
            }
        };
        if needed
            && let Some(executable) = self.probe.take()
            && let Ok(probe) = probe_defaults(&executable, request).await
        {
            self.defaults = Some(probe["settings"].clone());
            for discovered in catalog::models(&json!({"models":probe["availableModels"]})) {
                match self.catalog.iter_mut().find(|row| row.id == discovered.id) {
                    Some(row) if row.reasoning_levels.is_empty() => {
                        row.reasoning_levels = discovered.reasoning_levels;
                    }
                    None => self.catalog.push(discovered),
                    _ => {}
                }
            }
        }
    }
}

async fn open(
    host: &mut Host,
    executable: &Path,
    launch: &Launch,
    params: &Value,
    request: &RunRequest,
    tx: &mpsc::Sender<Output>,
) -> Result<Session, HarnessError> {
    let opening = |mut session: Value| {
        for (key, value) in params.as_object().into_iter().flatten() {
            session[key] = value.clone();
        }
        session
    };
    let loaded = match &request.resume {
        Some(id) => {
            let load = opening(json!({ "sessionId": id }));
            match host.call("droid.load_session", load, START_TIMEOUT).await {
                Ok(session) => Some((id.clone(), session)),
                Err(HarnessError::Protocol(message))
                    if message.contains("Session not found (code -32004)") =>
                {
                    let text = "Droid started without the previous context because the saved \
                                session was not found.\n\n";
                    let _ = tx
                        .send(Output::Event(AgentEvent::TextDelta { text: text.into() }))
                        .await;
                    None
                }
                Err(error) => return Err(error),
            }
        }
        None => None,
    };
    let resumed = loaded.is_some();
    let (id, session) = match loaded {
        Some(loaded) => loaded,
        None => {
            let start = opening(json!({ "machineId": "default", "cwd": request.cwd }));
            let session = host
                .call("droid.initialize_session", start, START_TIMEOUT)
                .await?;
            let id = string(&session, "sessionId").to_owned();
            if id.is_empty() {
                return Err(HarnessError::Protocol(
                    "Droid initialize_session returned no session id".into(),
                ));
            }
            (id, session)
        }
    };
    let cwd = session["cwd"].as_str().map(Path::new);
    if cwd.map_or(resumed, |cwd| cwd != Path::new(&request.cwd)) {
        return Err(HarnessError::Protocol(
            "Droid restored a different working directory; refusing to prompt".into(),
        ));
    }
    let settings = &session["settings"];
    for key in launch.reported() {
        if settings[*key] != params[*key] {
            return Err(HarnessError::Protocol(format!(
                "Droid opened the session without the requested {key}; refusing to prompt"
            )));
        }
    }
    Ok(Session {
        id,
        settings: settings.clone(),
        model_settings: ModelSettings {
            defaults: (!resumed).then(|| settings.clone()),
            catalog: catalog::models(&json!({"models":session["availableModels"]})),
            probe: resumed.then(|| executable.to_owned()),
        },
        resumed,
    })
}

async fn probe_defaults(executable: &Path, request: &RunRequest) -> Result<Value, HarnessError> {
    let scratch = tempfile::tempdir()?;
    let mut env: BTreeMap<_, _> = request
        .env
        .iter()
        .filter(|(key, _)| {
            matches!(
                key.as_str(),
                "FACTORY_API_KEY" | "FACTORY_HOME_OVERRIDE" | "DROID_FIXTURE_LOG"
            )
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if let Some(home) = env.get_mut("FACTORY_HOME_OVERRIDE") {
        *home = Path::new(&request.cwd)
            .join(&*home)
            .to_string_lossy()
            .into_owned();
    }
    let mut host = Host::spawn(executable, scratch.path(), &env, true)?;
    let result = host
        .call(
            "droid.initialize_session",
            json!({
                "machineId": "default",
                "cwd": scratch.path(),
                "toolExecutionMode": "direct_only",
                "restrictToolIds": ["__no-tools__"],
                "autoRejectPermissionRequests": true,
            }),
            RPC_TIMEOUT,
        )
        .await;
    host.shutdown(Duration::from_secs(3)).await;
    result
}

fn failed(error: &HarnessError, session_id: Option<String>) -> AgentEvent {
    AgentEvent::Done {
        status: DoneStatus::Errored,
        result: None,
        error: Some(normalize::sign_in_error(&error.to_string())),
        session_id,
    }
}

enum Output {
    Event(AgentEvent),
    Input {
        questions: Vec<UserInputQuestion>,
        reply: oneshot::Sender<oneshot::Receiver<Vec<UserInputAnswer>>>,
    },
}

#[derive(Default)]
struct Turn {
    id: Option<String>,
    first_request: String,
    error: Option<String>,
    text: bool,
    stop_by: Option<Instant>,
}

struct Runner<'a> {
    host: &'a mut Host,
    launch: Launch,
    tx: mpsc::Sender<Output>,
    request: RunRequest,
    control: crate::TurnControl,
    interrupt: crate::CancellationToken,
    session_id: String,
    settings: Value,
    model_settings: ModelSettings,
    assistant: String,
    turn: Option<Turn>,
    completed: HashSet<String>,
    normalizer: normalize::Normalizer,
    alias_probe_at: Option<Instant>,
    acknowledgements: FuturesUnordered<BoxFuture<'static, Result<Value, HarnessError>>>,
    dialogs: dialogs::Dialogs,
    deliveries: HashMap<String, Option<String>>,
    instructions: PromptInstructions,
    instruction_request: Option<String>,
    children: subagents::Subagents,
}

impl<'a> Runner<'a> {
    fn new(
        host: &'a mut Host,
        launch: Launch,
        tx: mpsc::Sender<Output>,
        request: RunRequest,
        control: crate::TurnControl,
        interrupt: crate::CancellationToken,
        session: Session,
    ) -> Self {
        let Session {
            id: session_id,
            settings,
            model_settings,
            resumed,
        } = session;
        let mut instructions = PromptInstructions::new(
            HarnessId::Droid,
            instructions_text(&request),
            resumed.then_some(session_id.as_str()),
            false,
        );
        instructions.bind_session_id(&session_id);
        Self {
            children: subagents::Subagents::new(&request.env, &request.cwd, &session_id),
            host,
            launch,
            tx,
            request,
            control,
            interrupt,
            session_id,
            settings,
            model_settings,
            assistant: uuid::Uuid::new_v4().to_string(),
            turn: None,
            completed: HashSet::new(),
            normalizer: Default::default(),
            alias_probe_at: None,
            acknowledgements: FuturesUnordered::new(),
            dialogs: Default::default(),
            deliveries: HashMap::new(),
            instructions,
            instruction_request: None,
        }
    }

    async fn emit(&mut self, event: AgentEvent) {
        let _ = self.tx.send(Output::Event(event)).await;
    }

    async fn run(
        &mut self,
        steering: &mut mpsc::Receiver<SteerMessage>,
    ) -> Result<(), HarnessError> {
        if !self.ready_to_prompt(true).await? {
            self.control.retire_after_turn();
            self.finish(DoneStatus::Interrupted, None).await;
            return Ok(());
        }
        self.emit(AgentEvent::SessionStarted {
            harness: HarnessId::Droid,
            model: string(&self.settings, "modelId").into(),
            tools: vec![],
            cwd: self.request.cwd.clone(),
            session_id: self.session_id.clone(),
            assistant_message_id: self.assistant.clone(),
        })
        .await;
        let Some(first_request) = self.send_message(
            self.request.prompt.clone(),
            self.request.attachments.clone(),
        ) else {
            self.control.retire_after_turn();
            self.finish(DoneStatus::Interrupted, None).await;
            return Ok(());
        };
        self.turn = Some(Turn {
            first_request,
            ..Turn::default()
        });
        let mut queued = VecDeque::new();
        let mut mailbox_open = !self.launch.is_title();
        let mut child_poll = tokio::time::interval(subagents::POLL);
        child_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            if self.turn.is_none() {
                if let Some(message) = queued.pop_front() {
                    if !self.prompt(message).await? {
                        return Ok(());
                    }
                } else if !mailbox_open && self.children.pending() == 0 {
                    return Ok(());
                }
            }
            let stop_by = self.turn.as_ref().and_then(|turn| turn.stop_by);
            tokio::select! {
                biased;
                _ = self.interrupt.cancelled() => {
                    self.interrupt().await;
                    return Ok(());
                }
                _ = child_poll.tick(), if self.children.pending() > 0 => {
                    let events = self.child_io(|children| children.poll()).await;
                    self.child_events(events).await;
                }
                frame = self.host.next() => match frame? {
                    Incoming::Notification { method, params } if method == SESSION_NOTIFICATION => {
                        self.notification(params).await;
                    }
                    Incoming::Request { id, method, params } => {
                        self.server_request(id, &method, &params).await;
                    }
                    _ => {}
                },
                _ = self.control.stop_requested(), if self.turn.is_some() => self.stop(),
                ack = self.acknowledgements.next(), if !self.acknowledgements.is_empty() => {
                    if self.interrupt.is_cancelled() {
                        self.interrupt().await;
                        return Ok(());
                    }
                    if let Some(ack) = ack {
                        ack?;
                    }
                }
                answer = self.dialogs.next(), if self.dialogs.has_pending() => {
                    if let Some((key, result)) = answer {
                        self.dialogs.answer(&self.host.client, &key, result);
                    }
                }
                message = steering.recv(), if mailbox_open => match message {
                    Some(message) if self.turn.is_none() => {
                        if !self.prompt(message).await? {
                            return Ok(());
                        }
                    }
                    Some(message)
                        if stop_by.is_some() || message.config.is_some()
                            || self.instruction_request.is_some() || !queued.is_empty() =>
                    {
                        queued.push_back(message);
                    }
                    Some(message) => {
                        if self.follow_up(message.prompt, message.attachments, message.message_id).is_none() {
                            self.interrupt().await;
                            return Ok(());
                        }
                    }
                    None => mailbox_open = false,
                },
                _ = self.control.stop_requested(), if self.turn.is_none() => {}
                _ = overdue(stop_by) => {
                    return Err(HarnessError::Protocol(format!(
                        "Droid did not complete its interrupted turn within {} seconds",
                        STOP_TIMEOUT.as_secs()
                    )));
                }
            }
        }
    }

    fn track(&self, response: BoxFuture<'static, Result<Value, HarnessError>>) {
        self.acknowledgements.push(Box::pin(async move {
            tokio::time::timeout(RPC_TIMEOUT, response)
                .await
                .map_err(|_| HarnessError::Protocol("Droid request timed out".into()))?
        }));
    }

    fn send_message(&mut self, text: String, images: Vec<String>) -> Option<String> {
        let (text, attached) = self
            .instructions
            .prepare(&text, crate::starts_with_slash_command(&text));
        let mut params = json!({ "text": text });
        if !images.is_empty() {
            params["imagePaths"] = json!(images);
        }
        let prompt = self
            .host
            .client
            .prepare_request("droid.add_user_message", params);
        if self.interrupt.is_cancelled() || self.control.stop_requested().now_or_never().is_some() {
            return None;
        }
        let (id, response) = self
            .host
            .client
            .send_prepared(prompt, Some(self.interrupt.clone()));
        self.track(response);
        if attached {
            self.instruction_request = Some(id.clone());
        }
        Some(id)
    }

    fn follow_up(
        &mut self,
        text: String,
        images: Vec<String>,
        message_id: Option<String>,
    ) -> Option<String> {
        let id = self.send_message(text, images)?;
        self.deliveries.insert(id.clone(), message_id);
        Some(id)
    }

    async fn prompt(&mut self, message: SteerMessage) -> Result<bool, HarnessError> {
        if let Some(config) = message.config {
            self.request.model = config.model;
            self.request.reasoning = config.reasoning;
            self.request.access = config.access;
            self.request.auto_approve = config.auto_approve;
            self.request.plan = config.plan;
        }
        let first_request = if self.ready_to_prompt(false).await? {
            self.follow_up(
                message.prompt,
                message.attachments,
                message.message_id.clone(),
            )
        } else {
            None
        };
        let Some(first_request) = first_request else {
            self.control.retire_after_turn();
            if let Some(message_id) = message.message_id {
                self.emit(AgentEvent::SteerRejected { message_id }).await;
            }
            self.finish(DoneStatus::Interrupted, None).await;
            return Ok(false);
        };
        self.turn = Some(Turn {
            first_request,
            ..Turn::default()
        });
        Ok(true)
    }

    async fn ready_to_prompt(&mut self, startup: bool) -> Result<bool, HarnessError> {
        let control = self.control.clone();
        let interrupt = self.interrupt.clone();
        tokio::select! {
            biased;
            _ = interrupt.cancelled() => return Ok(false),
            _ = control.stop_requested() => return Ok(false),
            result = self.prepare_prompt(startup) => result?,
        }
        Ok(!interrupt.is_cancelled() && control.stop_requested().now_or_never().is_none())
    }

    async fn prepare_prompt(&mut self, startup: bool) -> Result<(), HarnessError> {
        self.configure(startup).await?;
        let frames = std::mem::take(&mut self.host.deferred);
        for frame in frames {
            match frame {
                Incoming::Notification { method, params } if method == SESSION_NOTIFICATION => {
                    self.notification(params).await;
                }
                Incoming::Request { id, method, .. } => {
                    dialogs::refuse(&self.host.client, &id, &method)
                }
                Incoming::Eof => {
                    return Err(HarnessError::Protocol(
                        "Droid stdout closed before prompting".into(),
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn stop(&mut self) {
        let Some(turn) = self.turn.as_mut().filter(|turn| turn.stop_by.is_none()) else {
            return;
        };
        turn.stop_by = Some(Instant::now() + STOP_TIMEOUT);
        self.dialogs.cancel(&self.host.client);
        self.track(
            self.host
                .client
                .request_now("droid.interrupt_session", json!({})),
        );
    }

    async fn configure(&mut self, startup: bool) -> Result<(), HarnessError> {
        self.model_settings
            .discover_if_needed(&self.request, &self.settings)
            .await;
        let wanted = settings(
            &self.launch,
            &self.request,
            &self.settings,
            self.model_settings.defaults.as_ref(),
            &self.model_settings.catalog,
        )?;
        let (id, ack) = self
            .host
            .client
            .request_with_id("droid.update_session_settings", wanted.clone());
        self.track(ack);
        self.settings = tokio::time::timeout(RPC_TIMEOUT, self.settings_updated(&id))
            .await
            .map_err(|_| {
                HarnessError::Protocol("droid.update_session_settings timed out".into())
            })??;
        for (key, value) in wanted.as_object().into_iter().flatten() {
            if self.settings.get(key) != Some(value) {
                return Err(HarnessError::Protocol(format!(
                    "Droid changed requested {key}; refusing to send a prompt under different settings"
                )));
            }
        }
        let checked = self.launch.is_title() || self.request.disable_native_subagents;
        if checked {
            self.load_tool_catalog(checked).await?;
        } else if startup {
            let _ = self.load_tool_catalog(false).await;
        }
        Ok(())
    }

    async fn load_tool_catalog(&mut self, checked: bool) -> Result<(), HarnessError> {
        let timeout = if checked {
            START_TIMEOUT
        } else {
            Duration::from_millis(500)
        };
        let catalog = self
            .host
            .call_inner(
                "droid.list_tools",
                json!({}),
                timeout,
                true,
                self.turn.is_some(),
            )
            .await?;
        let tools = catalog["tools"]
            .as_array()
            .filter(|tools| !tools.is_empty())
            .ok_or_else(|| HarnessError::Protocol("Droid returned no tool catalog".into()))?;
        if checked
            && tools.iter().any(|tool| {
                let id = string(tool, "id");
                let name = string(tool, "llmId");
                let allowed = tool["currentlyAllowed"].as_bool();
                id.is_empty()
                    || allowed.is_none()
                    || ((self.launch.is_title()
                        || NATIVE_SUBAGENT_TOOLS
                            .iter()
                            .any(|(denied_id, denied_name)| {
                                id == *denied_id || id == *denied_name || name == *denied_name
                            }))
                        && allowed == Some(true))
            })
        {
            return Err(HarnessError::Protocol(
                if self.launch.is_title() {
                    "Droid title tools remain enabled or their availability is unknown"
                } else {
                    "Droid native subagents remain enabled or their availability is unknown"
                }
                .into(),
            ));
        }
        self.normalizer.set_mcp_aliases(tools);
        Ok(())
    }

    async fn settings_updated(&mut self, request: &str) -> Result<Value, HarnessError> {
        loop {
            tokio::select! {
                ack = self.acknowledgements.next(), if !self.acknowledgements.is_empty() => {
                    if let Some(ack) = ack {
                        ack?;
                    }
                }
                frame = self.host.next() => match frame? {
                    Incoming::Notification { method, params } if method == SESSION_NOTIFICATION => {
                        let notification = &params["notification"];
                        if notification["type"] == "settings_updated"
                            && notification["requestId"] == request
                        {
                            return Ok(notification["settings"].clone());
                        }
                        self.notification(params).await;
                    }
                    Incoming::Request { id, method, .. } => {
                        dialogs::refuse(&self.host.client, &id, &method);
                    }
                    _ => {}
                },
            }
        }
    }

    async fn notification(&mut self, params: Value) {
        if params["sessionId"]
            .as_str()
            .is_some_and(|id| id != self.session_id)
        {
            return;
        }
        let notification = &params["notification"];
        match string(notification, "type") {
            "child_session_available" => {
                let id = string(notification, "childSessionId");
                let tool = string(notification, "toolUseId");
                if id != self.session_id && self.normalizer.is_spawn(tool) {
                    let prompt = self
                        .normalizer
                        .spawn_prompt(tool)
                        .unwrap_or_else(|| string(notification, "description"));
                    let events = self.children.start(id, tool, prompt);
                    self.child_events(events).await;
                }
            }
            "tool_progress_update" => {
                let update = notification["update"].clone();
                let events = self
                    .child_io(move |children| children.progress(&update))
                    .await;
                self.child_events(events).await;
            }
            "child_session_settled" => {
                let id = string(notification, "childSessionId").to_owned();
                let status = string(notification, "status").to_owned();
                let events = self
                    .child_io(move |children| children.settle(&id, &status))
                    .await;
                self.child_events(events).await;
            }
            "create_message" => self.consumed(notification).await,
            "queued_messages_discarded" => {
                let discarded = normalize::discarded(notification);
                if self
                    .instruction_request
                    .as_deref()
                    .is_some_and(|id| discarded.contains(&id))
                {
                    self.instruction_request = None;
                }
                let mut lost = false;
                for id in discarded {
                    if let Some(message_id) = self.deliveries.remove(id) {
                        lost = true;
                        if let Some(message_id) = message_id {
                            self.emit(AgentEvent::SteerRejected { message_id }).await;
                        }
                    }
                }
                if lost {
                    self.emit(AgentEvent::Error {
                        message: "Droid discarded queued messages; they were not delivered. \
                                  Send them again."
                            .into(),
                    })
                    .await;
                }
            }
            "agent_turn_completed" => self.turn_completed(notification).await,
            _ => {
                if notification["type"] == "tool_call"
                    && self
                        .normalizer
                        .missing_mcp_alias(string(&notification["toolUse"], "name"))
                    && self
                        .alias_probe_at
                        .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
                {
                    self.alias_probe_at = Some(Instant::now());
                    let _ = self.load_tool_catalog(false).await;
                }
                let Some(turn) = &mut self.turn else { return };
                let Some(event) = self.normalizer.event(notification) else {
                    return;
                };
                match &event {
                    AgentEvent::Error { message } => turn.error = Some(message.clone()),
                    AgentEvent::TextDelta { text } => turn.text |= !text.is_empty(),
                    _ => {}
                }
                self.emit(event).await;
            }
        }
    }

    async fn consumed(&mut self, notification: &Value) {
        let message = &notification["message"];
        let Some(request) = notification["requestId"]
            .as_str()
            .filter(|_| message["role"] == "user")
        else {
            return;
        };
        let Some(message_id) = message["id"].as_str().filter(|id| !id.is_empty()) else {
            return;
        };
        if let Some(turn) = self
            .turn
            .as_mut()
            .filter(|turn| turn.first_request == request && turn.id.is_none())
        {
            turn.id = Some(message_id.to_owned());
        }
        if self.instruction_request.as_deref() == Some(request) {
            self.instruction_request = None;
            self.instructions.acknowledge_sent(true);
        }
        if self.deliveries.remove(request).is_some() {
            let previous = std::mem::replace(&mut self.assistant, uuid::Uuid::new_v4().to_string());
            self.emit(AgentEvent::Steered {
                assistant_message_id: Some(previous),
                next_assistant_message_id: Some(self.assistant.clone()),
            })
            .await;
        }
    }

    async fn turn_completed(&mut self, notification: &Value) {
        let Some(turn) = &self.turn else { return };
        let id = notification["turnId"].as_str();
        if id.is_some_and(|id| {
            self.completed.contains(id) || turn.id.as_deref().is_some_and(|own| own != id)
        }) {
            return;
        }
        self.completed.extend(id.map(str::to_owned));
        if self.instruction_request.as_deref() == Some(turn.first_request.as_str()) {
            self.instruction_request = None;
        }
        let mut error = turn.error.clone();
        if notification["reason"] == "model_authentication_failed" {
            let message = normalize::authentication_error(
                error
                    .as_deref()
                    .unwrap_or("Droid model authentication failed"),
            );
            self.emit(AgentEvent::Error {
                message: message.clone(),
            })
            .await;
            error = Some(message);
        }
        self.finish(normalize::terminal(notification), error).await;
    }

    async fn child_events(&mut self, events: Vec<AgentEvent>) {
        self.control.set_background(self.children.pending());
        for event in events {
            self.emit(event).await;
        }
    }

    async fn child_io(
        &mut self,
        operation: impl FnOnce(&mut subagents::Subagents) -> Vec<AgentEvent> + Send + 'static,
    ) -> Vec<AgentEvent> {
        let mut children = self.children.take();
        match tokio::task::spawn_blocking(move || {
            let events = operation(&mut children);
            (children, events)
        })
        .await
        {
            Ok((children, events)) => {
                self.children = children;
                events
            }
            Err(_) => Vec::new(),
        }
    }
    async fn finish(&mut self, status: DoneStatus, error: Option<String>) {
        self.turn = None;
        self.dialogs.cancel(&self.host.client);
        self.emit(AgentEvent::Done {
            status,
            result: None,
            error,
            session_id: Some(self.session_id.clone()),
        })
        .await;
    }

    async fn interrupt(&mut self) {
        drop(
            self.host
                .client
                .request_now("droid.interrupt_session", json!({})),
        );
        if let Some(turn) = self.turn.take() {
            self.finish(DoneStatus::Interrupted, turn.error).await;
        }
    }

    async fn close(&mut self, result: Result<(), HarnessError>) {
        self.dialogs.cancel(&self.host.client);
        let status = if result.is_err() {
            DoneStatus::Errored
        } else {
            DoneStatus::Interrupted
        };
        let events = self.child_io(move |children| children.close(status)).await;
        self.child_events(events).await;
        if let Err(error) = result {
            self.turn = None;
            let done = failed(&error, Some(self.session_id.clone()));
            self.emit(done).await;
        }
    }

    async fn server_request(&mut self, id: Value, method: &str, params: &Value) {
        let asking = !self.launch.is_title()
            && self
                .turn
                .as_ref()
                .is_some_and(|turn| turn.stop_by.is_none());
        match method {
            "droid.request_permission" if asking => self.permission(id, params).await,
            "droid.ask_user" if asking => {
                let questions = dialogs::questions(params);
                if questions.is_empty() {
                    self.host.client.respond(&id, dialogs::cancel_questions());
                } else {
                    let native = questions.clone();
                    self.dialogs
                        .ask(
                            &self.tx,
                            id,
                            questions,
                            move |answers| dialogs::question_response(&native, &answers),
                            dialogs::cancel_questions(),
                        )
                        .await;
                }
            }
            _ => dialogs::refuse(&self.host.client, &id, method),
        }
    }

    async fn permission(&mut self, id: Value, params: &Value) {
        let access = dialogs::access(&self.request);
        let (question, option) = match dialogs::spec(params) {
            Some(spec) => {
                let Some(plan) = dialogs::plan(spec) else {
                    let message = "Droid supplied an empty or oversized plan; approval cancelled";
                    return self.refuse_permission(&id, message.into()).await;
                };
                self.plan(plan).await;
                let question = crate::approval::question(
                    "Approve plan",
                    "Droid wants to start implementing this plan. Allow it?",
                );
                (Some(question), dialogs::proceed(access))
            }
            None => (dialogs::permission_question(params, access), "proceed_once"),
        };
        if !dialogs::offered(params, option) {
            let message =
                format!("Droid did not offer {option}; approval cancelled without changing access");
            return self.refuse_permission(&id, message).await;
        }
        let proceed = json!({ "selectedOption": option });
        let Some(question) = question else {
            return self.host.client.respond(&id, proceed);
        };
        let asked = question.clone();
        self.dialogs
            .ask(
                &self.tx,
                id,
                vec![question],
                move |answers| {
                    if crate::approval::approved(&asked, &answers) {
                        proceed
                    } else {
                        dialogs::cancel_permission()
                    }
                },
                dialogs::cancel_permission(),
            )
            .await;
    }

    async fn refuse_permission(&mut self, id: &Value, message: String) {
        self.host.client.respond(id, dialogs::cancel_permission());
        self.emit(AgentEvent::Error { message }).await;
    }

    async fn plan(&mut self, plan: String) {
        let Some(turn) = &mut self.turn else { return };
        let text = if turn.text {
            format!("\n\n{plan}")
        } else {
            plan
        };
        turn.text = true;
        self.emit(AgentEvent::TextDelta { text }).await;
    }
}

async fn overdue(stop_by: Option<Instant>) {
    match stop_by {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn requested_model(request: &RunRequest) -> Option<&str> {
    request.model.as_deref().filter(|model| *model != "default")
}

fn settings(
    launch: &Launch,
    request: &RunRequest,
    effective: &Value,
    defaults: Option<&Value>,
    models: &[Model],
) -> Result<Value, HarnessError> {
    let model = requested_model(request)
        .or_else(|| defaults.and_then(|settings| settings["modelId"].as_str()))
        .filter(|model| !model.is_empty())
        .ok_or_else(|| HarnessError::Protocol("Droid returned no default model".into()))?;
    let current = &effective["reasoningEffort"];
    let effort = match launch {
        _ if model == "auto" => json!("none"),
        Launch::Coding => request.reasoning.map_or_else(
            || {
                if let Some(defaults) =
                    defaults.filter(|settings| model == string(settings, "modelId"))
                    && !defaults["reasoningEffort"].is_null()
                {
                    defaults["reasoningEffort"].clone()
                } else if model == string(effective, "modelId") && !current.is_null() {
                    current.clone()
                } else {
                    catalog::title_effort(model, None, &json!("none"), models)
                }
            },
            |level| json!(level),
        ),
        Launch::Title { models } => {
            catalog::title_effort(model, request.reasoning, current, models)
        }
    };
    Ok(json!({
        "modelId": model, "specModeModelId": model,
        "reasoningEffort": effort, "specModeReasoningEffort": effort,
        "autonomyLevel": dialogs::autonomy(dialogs::access(request)),
        "interactionMode": if request.plan { "spec" } else { "auto" },
    }))
}
