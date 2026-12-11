pub mod descriptor;
pub mod lists;
pub mod manager;
pub mod rpc;

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    task::{Poll, Waker},
    time::{Duration, Instant},
};

use serde_json::{Value as Json, json};
use zgx_desktop::{TaskSpawner, WindowContext};

use manager::{Config, SECONDARY_IDLE_EXIT_SECS, Spawner};
use rpc::{DialError, Rpc};

const CONNECT_WAIT: Duration = Duration::from_secs(20);
const SWITCH_WAIT: Duration = Duration::from_secs(15);

type Listener = Rc<dyn Fn(&Rpc)>;

pub async fn local_device(rpc: &Rpc) -> Option<String> {
    ask_until_answered(
        || rpc.call("LocalDevice", json!({})),
        || rpc.is_closed(),
        |wait| Box::pin(zgx::timer::sleep(wait)),
    )
    .await
}

async fn ask_until_answered<A, AF>(
    ask: A,
    closed: impl Fn() -> bool,
    sleep: impl Fn(Duration) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>,
) -> Option<String>
where
    A: Fn() -> AF,
    AF: std::future::Future<Output = Result<Json, String>>,
{
    let mut wait = Duration::from_millis(250);
    loop {
        if closed() {
            return None;
        }
        if let Ok(answer) = ask().await
            && let Some(id) = answer["deviceId"].as_str()
        {
            return Some(id.to_owned());
        }
        sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(5));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OrgTarget {
    org_id: String,
    user_id: String,
    profile_root: PathBuf,
    port: u16,
    token_file: PathBuf,
}

pub struct Engine {
    config: Result<Config, manager::Refusal>,
    rpc: RefCell<Option<Rpc>>,
    scope: RefCell<Option<String>>,
    target: RefCell<Option<OrgTarget>>,
    observed_org: RefCell<Option<String>>,
    target_gen: Cell<u64>,
    conn_gen: Cell<u64>,
    signed_in: Cell<bool>,
    restarting: Cell<bool>,
    listeners: RefCell<Vec<Listener>>,
    answered: Cell<bool>,
    down_since: Cell<Instant>,
    unreachable_listeners: RefCell<Vec<Rc<dyn Fn()>>>,
    tasks: RefCell<Option<TaskSpawner>>,
    supervising: Cell<bool>,
    supervisor_seq: Cell<u64>,
    supervisor_waker: RefCell<Option<Waker>>,
    spawner: RefCell<Spawner>,
}

thread_local! {
    static ENGINE: Rc<Engine> = Rc::new(Engine::new());
}

pub fn data_dir() -> Option<std::path::PathBuf> {
    get().data_dir()
}

pub fn get() -> Rc<Engine> {
    ENGINE.with(Rc::clone)
}

pub fn install(cx: &mut WindowContext) {
    let engine = get();
    *engine.tasks.borrow_mut() = Some(cx.tasks.clone());
    if !engine.supervising.get() {
        engine.supervising.set(true);
        cx.tasks.spawn(engine.clone().supervise());
    }
}

pub fn start_ahead() {
    let engine = get();
    if let Ok(config) = &engine.config
        && !descriptor::primary_profile_held(&config.data_dir, config.port)
    {
        engine.spawner.borrow_mut().start_if_due(config);
    }
}

struct Supervising(Rc<Engine>);

impl Drop for Supervising {
    fn drop(&mut self) {
        self.0.supervising.set(false);
        self.0.rpc.borrow_mut().take();
        self.0.down_since.set(Instant::now());
    }
}

impl Engine {
    fn new() -> Self {
        let account = crate::auth::endpoint();
        let config = Config::from_env(&account.edge, &account.client, account.port);
        match &config {
            Ok(config) => eprintln!("zeron-zgx: engine: {}", config.describe()),
            Err(why) => eprintln!("zeron-zgx: engine: refused ({why}); nothing that needs it works"),
        }
        Self {
            config,
            rpc: RefCell::default(),
            scope: RefCell::default(),
            target: RefCell::default(),
            observed_org: RefCell::default(),
            target_gen: Cell::new(0),
            conn_gen: Cell::new(0),
            signed_in: Cell::new(false),
            restarting: Cell::new(false),
            listeners: RefCell::default(),
            answered: Cell::new(false),
            down_since: Cell::new(Instant::now()),
            unreachable_listeners: RefCell::default(),
            tasks: RefCell::default(),
            supervising: Cell::new(false),
            supervisor_seq: Cell::new(0),
            supervisor_waker: RefCell::default(),
            spawner: RefCell::new(Spawner::new()),
        }
    }

    #[cfg(test)]
    fn test_engine(config: Config) -> Self {
        Self {
            config: Ok(config),
            rpc: RefCell::default(),
            scope: RefCell::default(),
            target: RefCell::default(),
            observed_org: RefCell::default(),
            target_gen: Cell::new(0),
            conn_gen: Cell::new(0),
            signed_in: Cell::new(true),
            restarting: Cell::new(false),
            listeners: RefCell::default(),
            answered: Cell::new(false),
            down_since: Cell::new(Instant::now()),
            unreachable_listeners: RefCell::default(),
            tasks: RefCell::default(),
            supervising: Cell::new(false),
            supervisor_seq: Cell::new(0),
            supervisor_waker: RefCell::default(),
            spawner: RefCell::new(Spawner::new()),
        }
    }

    pub fn started_engine(&self) -> bool {
        self.spawner.borrow().starting()
    }

    pub fn active_org(&self) -> Option<String> {
        self.target
            .borrow()
            .as_ref()
            .map(|t| t.org_id.clone())
            .or_else(|| self.observed_org.borrow().clone())
    }

    pub fn set_observed_org(&self, org_id: Option<String>) {
        *self.observed_org.borrow_mut() = org_id;
    }

    pub fn ipc_endpoint(&self) -> Option<(u16, std::path::PathBuf)> {
        let config = self.config.as_ref().ok()?;
        let port = self
            .target
            .borrow()
            .as_ref()
            .map_or(config.port, |t| t.port);
        Some((port, config.data_dir.clone()))
    }

    pub fn ipc_token_file(&self) -> Option<PathBuf> {
        self.target.borrow().as_ref().map(|t| t.token_file.clone())
    }

    pub fn ipc_target(&self) -> Option<(u16, PathBuf, Option<PathBuf>)> {
        let (port, data_dir) = self.ipc_endpoint()?;
        Some((port, data_dir, self.ipc_token_file()))
    }

    pub fn config(&self) -> Option<&Config> {
        self.config.as_ref().ok()
    }

    pub async fn stop(&self) -> Result<(), String> {
        let Some(rpc) = self.rpc.borrow().clone() else {
            return Err("offline".into());
        };
        match rpc.call("StopEngine", json!({})).await {
            Ok(_) => Ok(()),
            Err(error) if error == "closed" => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub fn current(&self) -> Option<Rpc> {
        self.rpc.borrow().clone()
    }

    pub fn data_dir(&self) -> Option<std::path::PathBuf> {
        self.config.as_ref().ok().map(|c| c.data_dir.clone())
    }

    pub fn spawn(&self, work: impl std::future::Future<Output = ()> + 'static) {
        if let Some(tasks) = &*self.tasks.borrow() {
            tasks.spawn(work);
        }
    }

    pub fn on_connect(&self, listener: impl Fn(&Rpc) + 'static) {
        let listener: Listener = Rc::new(listener);
        self.listeners.borrow_mut().push(listener.clone());
        let current = self.rpc.borrow().clone();
        if let Some(rpc) = current {
            listener(&rpc);
        }
    }

    pub fn on_unreachable(&self, listener: impl Fn() + 'static) {
        self.unreachable_listeners.borrow_mut().push(Rc::new(listener));
    }

    pub fn unreachable(&self) -> bool {
        says_unreachable(self.config.is_err(), self.answered.get(), self.can_start(), self.down_since.get().elapsed())
    }

    pub fn can_start(&self) -> bool {
        self.config.as_ref().is_ok_and(|config| config.startable().is_some())
    }

    pub async fn connection(&self, wait: Duration) -> Option<Rpc> {
        let until = Instant::now() + wait;
        loop {
            if let Some(rpc) = self.rpc.borrow().clone().filter(|rpc| !rpc.is_closed()) {
                return Some(rpc);
            }
            if self.config.is_err() || Instant::now() >= until {
                return None;
            }
            zgx::timer::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn connection_for_call(&self) -> Option<Rpc> {
        let until = Instant::now() + CONNECT_WAIT;
        loop {
            if let Some(rpc) = self.rpc.borrow().clone().filter(|rpc| !rpc.is_closed()) {
                return Some(rpc);
            }
            let waiting = keeps_waiting(self.answered.get(), self.can_start());
            if self.config.is_err() || (!waiting && Instant::now() >= until) {
                return None;
            }
            zgx::timer::sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn call(&self, method: &str, params: Json) -> Result<Json, String> {
        let Some(rpc) = self.connection_for_call().await else {
            return Err("offline".into());
        };
        rpc.call(method, params).await
    }

    pub async fn call_soon(&self, method: &str, params: Json) -> Result<Json, String> {
        let Some(rpc) = self.connection(CONNECT_WAIT).await else {
            return Err("offline".into());
        };
        rpc.call(method, params).await
    }

    pub fn session(&self, signed_in: bool) {
        self.signed_in.set(signed_in);
        self.follow_session();
    }

    pub fn keeps_chats_local(&self) -> bool {
        self.data_dir().is_some_and(|dir| zeron_proto::keeps_chats_local(&dir))
    }

    pub fn keep_chats_local(&self, on: bool) -> Result<(), String> {
        let dir = self.data_dir().ok_or("offline")?;
        zeron_proto::set_keep_chats_local(&dir, on).map_err(|error| error.to_string())?;
        if on && self.target.borrow().is_some() {
            // Leaving a secondary org daemon: drop only the client socket so the org
            // daemon keeps running until its idle exit, and reconnect primary local.
            *self.target.borrow_mut() = None;
            self.target_gen.set(self.target_gen.get().wrapping_add(1));
            self.conn_gen.set(self.conn_gen.get().wrapping_add(1));
            if let Some(old) = self.rpc.borrow_mut().take() {
                old.close();
            }
            self.scope.borrow_mut().take();
            self.wake_supervisor();
            return Ok(());
        }
        self.follow_session();
        Ok(())
    }

    fn wake_supervisor(&self) {
        self.supervisor_seq.set(self.supervisor_seq.get().wrapping_add(1));
        if let Some(waker) = self.supervisor_waker.borrow_mut().take() {
            waker.wake();
        }
    }

    async fn sleep_or_wake(&self, wait: Duration) {
        let seen = self.supervisor_seq.get();
        let mut timer = Box::pin(zgx::timer::sleep(wait));
        std::future::poll_fn(|cx| {
            if self.supervisor_seq.get() != seen {
                return Poll::Ready(());
            }
            *self.supervisor_waker.borrow_mut() = Some(cx.waker().clone());
            timer.as_mut().poll(cx)
        })
        .await;
    }

    fn attach_rpc(self: &Rc<Self>, rpc: Rpc) {
        let my_gen = self.conn_gen.get().wrapping_add(1);
        self.conn_gen.set(my_gen);
        self.answered.set(true);
        eprintln!("zeron-zgx: engine: connected");
        let old = self.rpc.borrow_mut().replace(rpc.clone());
        if let Some(old) = old {
            old.close();
        }
        self.scope.borrow_mut().take();
        self.restarting.set(false);
        let (me, info) = (self.clone(), rpc.clone());
        self.spawn(async move {
            if let Ok(answer) = info.call("EngineInfo", json!({})).await
                && me.conn_gen.get() == my_gen
            {
                *me.scope.borrow_mut() = answer["workspaceScope"].as_str().map(Into::into);
                me.follow_session();
            }
        });
        let (me, pump_rpc) = (self.clone(), rpc.clone());
        self.spawn(async move {
            let reason = pump_rpc.pump().await;
            if me.conn_gen.get() == my_gen {
                me.rpc.borrow_mut().take();
                me.down_since.set(Instant::now());
                eprintln!("zeron-zgx: engine: connection ended ({reason})");
                me.wake_supervisor();
            }
        });
        let listeners = self.listeners.borrow().clone();
        for listener in listeners {
            listener(&rpc);
        }
        self.wake_supervisor();
    }

    /// Connect to or spawn the detached engine daemon for `(org_id, user_id)` and
    /// retarget all ZGX subscriptions to it without stopping sibling org daemons.
    pub async fn switch_org(self: &Rc<Self>, org_id: &str, user_id: &str) -> Result<(), String> {
        if !descriptor::valid_profile_id(org_id) || !descriptor::valid_profile_id(user_id) {
            return Err("invalid".into());
        }
        let config = self.config.as_ref().map_err(|_| "offline".to_string())?.clone();
        if self.active_org().as_deref() == Some(org_id)
            && self.target.borrow().as_ref().is_some_and(|t| t.org_id == org_id && t.user_id == user_id)
            && self.rpc.borrow().as_ref().is_some_and(|r| !r.is_closed())
        {
            return Ok(());
        }

        let switch_id = self.target_gen.get().wrapping_add(1);
        self.target_gen.set(switch_id);
        let profile_root = descriptor::synced_profile_root(&config.data_dir, org_id, user_id);

        let (rpc, port, token_file) = self
            .connect_or_spawn_org(&config, &profile_root, org_id, switch_id)
            .await?;

        if self.target_gen.get() != switch_id {
            rpc.close();
            return Err("cancelled".into());
        }

        *self.target.borrow_mut() = Some(OrgTarget {
            org_id: org_id.to_string(),
            user_id: user_id.to_string(),
            profile_root,
            port,
            token_file,
        });
        *self.observed_org.borrow_mut() = Some(org_id.to_string());
        self.attach_rpc(rpc);
        Ok(())
    }

    async fn connect_or_spawn_org(
        &self,
        config: &Config,
        profile_root: &Path,
        org_id: &str,
        switch_id: u64,
    ) -> Result<(Rpc, u16, PathBuf), String> {
        if let Some((rpc, port, token_file)) = try_connect_profile(config, profile_root).await {
            return Ok((rpc, port, token_file));
        }

        if !descriptor::profile_held(profile_root) {
            if zeron_launch::data_dir_held(&config.data_dir) {
                // Pre-merge fallback: a legacy single daemon still holds data_dir/engine.lock
                // without per-profile engine.json, so switch active org on it instead of
                // spawning a conflicting legacy lock holder.
                if let Some(current) = self.rpc.borrow().clone().filter(|r| !r.is_closed()) {
                    current
                        .call("SelectOrg", json!({ "organizationId": org_id }))
                        .await?;
                    return Ok((current, config.port, config.data_dir.join("ipc-token")));
                }
            } else {
                manager::spawn_org(config, org_id, SECONDARY_IDLE_EXIT_SECS)?;
            }
        }

        let deadline = Instant::now() + SWITCH_WAIT;
        loop {
            if self.target_gen.get() != switch_id {
                return Err("cancelled".into());
            }
            if let Some((rpc, port, token_file)) = try_connect_profile(config, profile_root).await {
                return Ok((rpc, port, token_file));
            }
            if Instant::now() >= deadline {
                return Err("timed out".into());
            }
            zgx::timer::sleep(Duration::from_millis(100)).await;
        }
    }

    fn follow_session(&self) {
        if !self.signed_in.get() && self.target.borrow().is_some() {
            *self.target.borrow_mut() = None;
            *self.observed_org.borrow_mut() = None;
        }
        let scope = self.scope.borrow().clone();
        let keep_local = self.keeps_chats_local();
        if self.restarting.get() || !manager::needs_restart(scope.as_deref(), self.signed_in.get(), keep_local) {
            return;
        }
        let Some(rpc) = self.rpc.borrow().clone() else {
            return;
        };
        self.restarting.set(true);
        if keep_local {
            eprintln!("zeron-zgx: engine: chats kept on this device; starting it again on the local workspace");
        } else {
            eprintln!("zeron-zgx: engine: signed in on a local workspace; starting it again to sync");
        }
        self.spawn(async move {
            if let Err(error) = rpc.call("StopEngine", json!({})).await
                && error != "closed"
            {
                eprintln!("zeron-zgx: engine: didn't stop: {error}");
            }
        });
    }

    async fn supervise(self: Rc<Self>) {
        let _supervising = Supervising(self.clone());
        let Ok(config) = &self.config else {
            return;
        };
        let mut delay = Duration::from_millis(250);
        let mut said = None::<String>;
        let mut said_unreachable = false;
        let mut refused = None::<Option<String>>;
        loop {
            if self.rpc.borrow().is_some() {
                delay = Duration::from_millis(250);
                said = None;
                said_unreachable = false;
                refused = None;
                self.sleep_or_wake(Duration::from_secs(60)).await;
                continue;
            }
            let target = self.target.borrow().clone();
            let (port, token_path, token) = match &target {
                Some(t) => {
                    if let Some(desc) = descriptor::read_descriptor(&t.profile_root)
                        && desc.port > 0
                    {
                        let file = descriptor::token_file_for(&desc, &t.profile_root);
                        let tok = rpc::read_token_or_file(&config.data_dir, Some(&file));
                        if let Some(slot) = &mut *self.target.borrow_mut()
                            && slot.org_id == t.org_id
                        {
                            slot.port = desc.port;
                            slot.token_file = file.clone();
                        }
                        (desc.port, file, tok)
                    } else {
                        let tok = rpc::read_token_or_file(&config.data_dir, Some(&t.token_file));
                        (t.port, t.token_file.clone(), tok)
                    }
                }
                None => (
                    config.port,
                    config.data_dir.join("ipc-token"),
                    rpc::read_token(&config.data_dir),
                ),
            };
            let stale = refused.as_ref() == Some(&token);
            let mut refused_now = false;
            match &target {
                Some(t) => {
                    if !descriptor::profile_held(&t.profile_root)
                        && !zeron_launch::data_dir_held(&config.data_dir)
                    {
                        let _ = manager::spawn_org(config, &t.org_id, SECONDARY_IDLE_EXIT_SECS);
                    }
                }
                None => {
                    if !descriptor::primary_profile_held(&config.data_dir, config.port) {
                        self.spawner.borrow_mut().start_if_due(config);
                    }
                }
            }
            match rpc::connect(port, token.clone()).await {
                Ok(rpc) => {
                    delay = Duration::from_millis(250);
                    said = None;
                    said_unreachable = false;
                    refused = None;
                    self.attach_rpc(rpc);
                    continue;
                }
                Err(DialError::Refused) => {
                    refused = None;
                    if target.is_none() {
                        let mut spawner = self.spawner.borrow_mut();
                        if spawner.start_if_due(config) || spawner.held() || spawner.starting() {
                            delay = Duration::from_millis(100);
                        }
                    } else {
                        delay = Duration::from_millis(100);
                    }
                }
                Err(DialError::Unauthorized) => {
                    if stale && said.as_deref() != Some(STALE_TOKEN) {
                        eprintln!(
                            "zeron-zgx: engine: {STALE_TOKEN} ({}): trying it again less often",
                            token_path.display()
                        );
                        said = Some(STALE_TOKEN.to_string());
                    }
                    refused = Some(token);
                    refused_now = true;
                }
                Err(DialError::Other(error)) => {
                    refused = None;
                    if said.as_deref() != Some(&error) {
                        eprintln!("zeron-zgx: engine: can't connect: {error}");
                        said = Some(error);
                    }
                }
            }
            if !said_unreachable && self.rpc.borrow().is_none() && self.unreachable() {
                said_unreachable = true;
                let listeners = self.unreachable_listeners.borrow().clone();
                for listener in listeners {
                    listener();
                }
            }
            let waited = Instant::now();
            loop {
                let seq = self.supervisor_seq.get();
                self.sleep_or_wake(delay.min(TOKEN_LOOK)).await;
                let current_tok = match &*self.target.borrow() {
                    Some(t) => rpc::read_token_or_file(&config.data_dir, Some(&t.token_file)),
                    None => rpc::read_token(&config.data_dir),
                };
                let changed = refused.as_ref().is_some_and(|was| *was != current_tok);
                if self.supervisor_seq.get() != seq || changed || waited.elapsed() >= delay {
                    break;
                }
            }
            delay = next_delay(delay, stale && refused_now);
        }
    }
}

async fn try_connect_profile(config: &Config, profile_root: &Path) -> Option<(Rpc, u16, PathBuf)> {
    let desc = descriptor::read_descriptor(profile_root)?;
    if desc.port == 0 || !descriptor::profile_held(profile_root) {
        return None;
    }
    let token_file = descriptor::token_file_for(&desc, profile_root);
    let token = rpc::read_token_or_file(&config.data_dir, Some(&token_file));
    let rpc = rpc::connect(desc.port, token).await.ok()?;
    Some((rpc, desc.port, token_file))
}

const STALE_TOKEN: &str = "the engine refuses this window's token";
const TOKEN_LOOK: Duration = Duration::from_secs(3);
const STALE_TOKEN_WAIT: Duration = Duration::from_secs(60);

fn next_delay(delay: Duration, stale_token: bool) -> Duration {
    (delay * 2).min(if stale_token { STALE_TOKEN_WAIT } else { Duration::from_secs(3) })
}

fn keeps_waiting(answered: bool, startable: bool) -> bool {
    !answered && startable
}

fn says_unreachable(refused: bool, answered: bool, startable: bool, down_for: Duration) -> bool {
    refused || (!keeps_waiting(answered, startable) && down_for >= CONNECT_WAIT)
}

pub fn outcome(error: &str) -> &'static str {
    let lower = error.to_ascii_lowercase();
    if error == "offline" || error == "closed" || lower.contains("unreachable") {
        "offline"
    } else if lower.contains("signed out") || lower.contains("signed-in") || lower.contains("sign in") {
        "signed_out"
    } else {
        "failed"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(3600);

    fn run<T>(future: impl std::future::Future<Output = T>) -> T {
        let mut future = std::pin::pin!(future);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(out) = future.as_mut().poll(&mut cx) {
                return out;
            }
        }
    }

    #[test]
    fn this_device_is_asked_for_until_the_engine_answers() {
        let asks = Cell::new(0);
        let waits = RefCell::new(Vec::new());
        let here = run(ask_until_answered(
            || {
                asks.set(asks.get() + 1);
                let answer = match asks.get() {
                    1 => Err("closed".to_owned()),
                    2 => Ok(json!({})),
                    3 => Err("timed out".to_owned()),
                    _ => Ok(json!({ "deviceId": "mac" })),
                };
                std::future::ready(answer)
            },
            || false,
            |wait| {
                waits.borrow_mut().push(wait);
                Box::pin(std::future::ready(()))
            },
        ));
        assert_eq!(here.as_deref(), Some("mac"));
        assert_eq!(asks.get(), 4);
        assert_eq!(
            *waits.borrow(),
            [250, 500, 1000].map(Duration::from_millis).to_vec()
        );

        let closed = run(ask_until_answered(
            || std::future::ready(Err("closed".to_owned())),
            || true,
            |_| Box::pin(std::future::ready(())),
        ));
        assert_eq!(closed, None);
    }

    #[test]
    fn a_token_refused_again_is_dialled_less_often() {
        let dials_in_ten_minutes = |stale: bool| {
            let (mut delay, mut at, mut dials) = (Duration::from_millis(250), Duration::ZERO, 0);
            while at < Duration::from_secs(600) {
                dials += 1;
                at += delay;
                delay = next_delay(delay, stale);
            }
            dials
        };
        assert!(dials_in_ten_minutes(false) >= 195, "an engine starting is retried as before");
        assert!(dials_in_ten_minutes(true) <= 20, "{} dials", dials_in_ten_minutes(true));
        assert_eq!(next_delay(Duration::from_secs(3), false), Duration::from_secs(3));
        assert_eq!(next_delay(Duration::from_secs(40), true), STALE_TOKEN_WAIT);
    }

    #[test]
    fn a_launch_keeps_waiting_for_an_engine_it_can_start() {
        assert!(keeps_waiting(false, true));
        assert!(!says_unreachable(false, false, true, LONG));
    }

    #[test]
    fn nothing_waits_for_an_engine_that_can_t_come() {
        assert!(!keeps_waiting(false, false));
        assert!(!says_unreachable(false, false, false, Duration::ZERO));
        assert!(says_unreachable(false, false, false, CONNECT_WAIT));
        assert!(says_unreachable(true, false, true, Duration::ZERO));
    }

    #[test]
    fn losing_an_engine_that_answered_is_said_after_a_while() {
        assert!(!keeps_waiting(true, true));
        assert!(!says_unreachable(false, true, true, Duration::from_secs(1)));
        assert!(says_unreachable(false, true, true, CONNECT_WAIT));
    }

    fn mock_ws_daemon(expected_token: String, stop_seen: std::sync::Arc<std::sync::atomic::AtomicBool>) -> u16 {
        use std::sync::atomic::Ordering;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let expected = expected_token.clone();
                let stop_seen = stop_seen.clone();
                std::thread::spawn(move || {
                    let mut got_auth = None::<String>;
                    let Ok(mut socket) = tungstenite::accept_hdr(stream, |req: &tungstenite::handshake::server::Request, resp| {
                        got_auth = req
                            .headers()
                            .get(tungstenite::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        if got_auth.as_deref() != Some(format!("Bearer {expected}").as_str()) {
                            return Err(tungstenite::http::Response::builder().status(401).body(None).unwrap());
                        }
                        Ok(resp)
                    }) else {
                        return;
                    };
                    while let Ok(msg) = socket.read() {
                        if let tungstenite::Message::Text(text) = msg {
                            let req: Json = serde_json::from_str(&text).unwrap_or_default();
                            let method = req["method"].as_str().unwrap_or_default();
                            if method == "StopEngine" {
                                stop_seen.store(true, Ordering::Release);
                            }
                            let reply = json!({ "id": req["id"], "ok": { "workspaceScope": "synced" } }).to_string();
                            let _ = socket.send(tungstenite::Message::text(reply));
                        } else if matches!(msg, tungstenite::Message::Close(_)) {
                            break;
                        }
                    }
                });
            }
        });
        port
    }

    #[test]
    fn switch_org_targets_profile_descriptor_and_never_stops_previous_daemon() {
        use std::fs::File;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        let stop_a = Arc::new(AtomicBool::new(false));
        let stop_b = Arc::new(AtomicBool::new(false));
        let port_a = mock_ws_daemon("tok-a".into(), stop_a.clone());
        let port_b = mock_ws_daemon("tok-b".into(), stop_b.clone());

        let write_profile = |org_id: &str, user_id: &str, port: u16, token: &str| {
            let root = descriptor::synced_profile_root(&data_dir, org_id, user_id);
            std::fs::create_dir_all(&root).unwrap();
            let lock = File::options().create(true).read(true).write(true).open(root.join("engine.lock")).unwrap();
            lock.try_lock().unwrap();
            let token_file = root.join("ipc-token");
            std::fs::write(&token_file, token).unwrap();
            let desc = descriptor::EngineDescriptor {
                pid: 1000 + u32::from(port % 100),
                port,
                build_id: None,
                org_id: Some(org_id.into()),
                user_id: Some(user_id.into()),
                scope: "synced".into(),
                ipc_token_file: token_file,
                started_at_ms: 1_700_000_000_000,
            };
            std::fs::write(descriptor::descriptor_path(&root), serde_json::to_string(&desc).unwrap()).unwrap();
            lock
        };

        let _lock_a = write_profile("org_a", "user_1", port_a, "tok-a");
        let _lock_b = write_profile("org_b", "user_1", port_b, "tok-b");

        let config = Config::test_config(port_a, &data_dir);
        let engine = Rc::new(Engine::test_engine(config));
        let connected = Rc::new(Cell::new(0usize));
        let seen = connected.clone();
        engine.on_connect(move |_| seen.set(seen.get() + 1));

        // Connect Org A
        run(engine.switch_org("org_a", "user_1")).expect("switch to org_a");
        assert_eq!(engine.active_org().as_deref(), Some("org_a"));
        assert_eq!(engine.ipc_endpoint().map(|(p, _)| p), Some(port_a));
        assert_eq!(
            engine.ipc_token_file(),
            Some(descriptor::synced_profile_root(&data_dir, "org_a", "user_1").join("ipc-token"))
        );
        assert_eq!(connected.get(), 1);

        // Switch to Org B: must dial port_b + tok-b and NEVER call StopEngine on Org A
        run(engine.switch_org("org_b", "user_1")).expect("switch to org_b");
        assert_eq!(engine.active_org().as_deref(), Some("org_b"));
        assert_eq!(engine.ipc_endpoint().map(|(p, _)| p), Some(port_b));
        assert_eq!(
            engine.ipc_token_file(),
            Some(descriptor::synced_profile_root(&data_dir, "org_b", "user_1").join("ipc-token"))
        );
        assert_eq!(connected.get(), 2);
        assert!(!stop_a.load(Ordering::Acquire), "previous org daemon must never be stopped");
        assert!(!stop_b.load(Ordering::Acquire));

        // Switching back to Org A still works cleanly
        run(engine.switch_org("org_a", "user_1")).expect("switch back to org_a");
        assert_eq!(engine.active_org().as_deref(), Some("org_a"));
        assert_eq!(connected.get(), 3);
        assert!(!stop_b.load(Ordering::Acquire));

        // Invalid path traversal IDs are rejected
        assert_eq!(run(engine.switch_org("../evil", "user_1")), Err("invalid".into()));
    }
}
