pub mod direct;
pub mod lists;
pub mod manager;
pub mod rpc;

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use serde_json::{Value as Json, json};
use zgx_desktop::{TaskSpawner, WindowContext};

use direct::HostRuntimeState;
use manager::{Config, Spawner};
use rpc::{DialError, Rpc};

const CONNECT_WAIT: Duration = Duration::from_secs(20);
const SWITCH_POLL: Duration = Duration::from_millis(100);

type Listener = Rc<dyn Fn(&Rpc)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveTarget {
    Local,
    Remote(String),
    Disconnected(String),
}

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

pub struct Engine {
    config: Result<Config, manager::Refusal>,
    rpc: RefCell<Option<Rpc>>,
    target: RefCell<ActiveTarget>,
    target_epoch: Cell<u64>,
    switch_wakers: RefCell<Vec<std::task::Waker>>,
    host_states: RefCell<HashMap<String, HostRuntimeState>>,
    listeners: RefCell<Vec<Listener>>,
    reset_listeners: RefCell<Vec<Rc<dyn Fn()>>>,
    host_listeners: RefCell<Vec<Rc<dyn Fn()>>>,
    answered: Cell<bool>,
    down_since: Cell<Instant>,
    unreachable_listeners: RefCell<Vec<Rc<dyn Fn()>>>,
    tasks: RefCell<Option<TaskSpawner>>,
    supervising: Cell<bool>,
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
        && !zeron_launch::data_dir_held(&config.data_dir)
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
        let config = Config::from_env();
        match &config {
            Ok(config) => eprintln!("zeron-zgx: engine: {}", config.describe()),
            Err(why) => eprintln!("zeron-zgx: engine: refused ({why}); nothing that needs it works"),
        }
        Self {
            config,
            rpc: RefCell::default(),
            target: RefCell::new(ActiveTarget::Local),
            target_epoch: Cell::new(0),
            switch_wakers: RefCell::default(),
            host_states: RefCell::default(),
            listeners: RefCell::default(),
            reset_listeners: RefCell::default(),
            host_listeners: RefCell::default(),
            answered: Cell::new(false),
            down_since: Cell::new(Instant::now()),
            unreachable_listeners: RefCell::default(),
            tasks: RefCell::default(),
            supervising: Cell::new(false),
            spawner: RefCell::new(Spawner::new()),
        }
    }

    pub fn active_target(&self) -> ActiveTarget {
        self.target.borrow().clone()
    }

    pub fn active_remote_host(&self) -> Option<String> {
        match &*self.target.borrow() {
            ActiveTarget::Remote(id) => Some(id.clone()),
            ActiveTarget::Local | ActiveTarget::Disconnected(_) => None,
        }
    }

    pub fn is_remote(&self) -> bool {
        !matches!(*self.target.borrow(), ActiveTarget::Local)
    }

    pub fn host_state(&self, id: &str) -> HostRuntimeState {
        self.host_states
            .borrow()
            .get(id)
            .cloned()
            .unwrap_or_else(|| HostRuntimeState { status: "disconnected".into(), ..Default::default() })
    }

    pub fn set_host_state(&self, id: &str, state: HostRuntimeState) {
        self.host_states.borrow_mut().insert(id.to_owned(), state);
        self.notify_hosts();
    }

    pub fn clear_host_state(&self, id: &str) {
        self.host_states.borrow_mut().remove(id);
        self.notify_hosts();
    }

    pub fn on_reset(&self, listener: impl Fn() + 'static) {
        self.reset_listeners.borrow_mut().push(Rc::new(listener));
    }

    pub fn on_host_change(&self, listener: impl Fn() + 'static) {
        self.host_listeners.borrow_mut().push(Rc::new(listener));
    }

    fn notify_hosts(&self) {
        let listeners = self.host_listeners.borrow().clone();
        for listener in listeners {
            listener();
        }
    }

    fn bump_epoch(&self) {
        self.target_epoch.set(self.target_epoch.get().wrapping_add(1));
        for waker in self.switch_wakers.borrow_mut().drain(..) {
            waker.wake();
        }
    }

    async fn race_switch<F: std::future::Future>(&self, epoch: u64, fut: F) -> Option<F::Output> {
        let mut fut = std::pin::pin!(fut);
        std::future::poll_fn(|cx| {
            if self.target_epoch.get() != epoch {
                return std::task::Poll::Ready(None);
            }
            if let std::task::Poll::Ready(out) = fut.as_mut().poll(cx) {
                return std::task::Poll::Ready(Some(out));
            }
            self.switch_wakers.borrow_mut().push(cx.waker().clone());
            std::task::Poll::Pending
        })
        .await
    }

    fn switch_target(&self, next: ActiveTarget) {
        let prev = self.target.borrow().clone();
        if prev == next {
            return;
        }
        if let ActiveTarget::Remote(old_id) = &prev {
            let mut st = self.host_state(old_id);
            st.status = "disconnected".into();
            st.error = None;
            self.host_states.borrow_mut().insert(old_id.clone(), st);
        }
        *self.target.borrow_mut() = next.clone();
        self.bump_epoch();
        self.answered.set(false);
        self.down_since.set(Instant::now());
        if let Some(old_rpc) = self.rpc.borrow_mut().take() {
            old_rpc.close();
        }
        // Clear host-owned caches before the next host connects so identical session IDs never mix.
        let reset = self.reset_listeners.borrow().clone();
        for listener in reset {
            listener();
        }
        if let ActiveTarget::Remote(id) = &next {
            let mut st = self.host_state(id);
            st.status = "connecting".into();
            st.error = None;
            self.host_states.borrow_mut().insert(id.clone(), st);
        } else if let ActiveTarget::Disconnected(id) = &next {
            let mut st = self.host_state(id);
            st.status = "disconnected".into();
            self.host_states.borrow_mut().insert(id.clone(), st);
        }
        self.notify_hosts();
    }

    pub fn switch_to_local(&self) {
        self.switch_target(ActiveTarget::Local);
    }

    pub fn switch_to_remote(&self, host_id: String) {
        self.switch_target(ActiveTarget::Remote(host_id));
    }

    pub fn disconnect_remote(&self) {
        let current = self.target.borrow().clone();
        if let ActiveTarget::Remote(id) = current {
            self.switch_target(ActiveTarget::Disconnected(id));
        }
    }

    pub fn reconnect_remote(&self, host_id: String) {
        let current = self.target.borrow().clone();
        if current == ActiveTarget::Remote(host_id.clone()) {
            // Force a fresh dial even if already targeting this host.
            self.bump_epoch();
            if let Some(old_rpc) = self.rpc.borrow_mut().take() {
                old_rpc.close();
            }
            let mut st = self.host_state(&host_id);
            st.status = "connecting".into();
            st.error = None;
            self.host_states.borrow_mut().insert(host_id, st);
            self.notify_hosts();
        } else {
            self.switch_target(ActiveTarget::Remote(host_id));
        }
    }

    pub fn started_engine(&self) -> bool {
        self.spawner.borrow().starting()
    }

    pub fn ipc_endpoint(&self) -> Option<(u16, std::path::PathBuf)> {
        self.config.as_ref().ok().map(|c| (c.port, c.data_dir.clone()))
    }

    pub fn config(&self) -> Option<&Config> {
        self.config.as_ref().ok()
    }

    pub async fn stop(&self) -> Result<(), String> {
        if self.is_remote() {
            self.disconnect_remote();
            return Ok(());
        }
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
        !self.is_remote() && self.config.as_ref().is_ok_and(|config| config.startable().is_some())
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

    async fn sleep_unless_switched(&self, delay: Duration, epoch: u64, poll_token: Option<(&std::path::Path, &Option<Option<String>>)>) {
        let waited = Instant::now();
        loop {
            if self.target_epoch.get() != epoch {
                break;
            }
            let left = delay.saturating_sub(waited.elapsed());
            if left.is_zero() {
                break;
            }
            if self.race_switch(epoch, zgx::timer::sleep(left.min(SWITCH_POLL))).await.is_none() {
                break;
            }
            if let Some((data_dir, refused)) = poll_token
                && refused.as_ref().is_some_and(|was| *was != rpc::read_token(data_dir))
            {
                break;
            }
        }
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
        let mut last_epoch = self.target_epoch.get();
        loop {
            let epoch = self.target_epoch.get();
            if epoch != last_epoch {
                last_epoch = epoch;
                delay = Duration::from_millis(250);
                said = None;
                said_unreachable = false;
                refused = None;
            }
            match self.active_target() {
                ActiveTarget::Local => {
                    let token = rpc::read_token(&config.data_dir);
                    let stale = refused.as_ref() == Some(&token);
                    let mut refused_now = false;
                    if !zeron_launch::data_dir_held(&config.data_dir) {
                        self.spawner.borrow_mut().start_if_due(config);
                    }
                    match rpc::connect(config.port, token.clone()).await {
                        Ok(rpc) => {
                            if self.target_epoch.get() != epoch {
                                rpc.close();
                                continue;
                            }
                            delay = Duration::from_millis(250);
                            said = None;
                            said_unreachable = false;
                            refused = None;
                            self.answered.set(true);
                            eprintln!("zeron-zgx: engine: connected (local)");
                            *self.rpc.borrow_mut() = Some(rpc.clone());
                            self.notify_hosts();
                            let listeners = self.listeners.borrow().clone();
                            for listener in listeners {
                                listener(&rpc);
                            }
                            let reason = rpc.pump().await;
                            if self.rpc.borrow().as_ref().is_some_and(|cur| cur.same(&rpc)) {
                                self.rpc.borrow_mut().take();
                            }
                            self.down_since.set(Instant::now());
                            self.notify_hosts();
                            eprintln!("zeron-zgx: engine: connection ended ({reason})");
                        }
                        Err(DialError::Refused) => {
                            refused = None;
                            let mut spawner = self.spawner.borrow_mut();
                            if spawner.start_if_due(config) || spawner.held() || spawner.starting() {
                                delay = Duration::from_millis(100);
                            }
                        }
                        Err(DialError::Unauthorized) => {
                            if stale && said.as_deref() != Some(STALE_TOKEN) {
                                eprintln!(
                                    "zeron-zgx: engine: {STALE_TOKEN} ({}): trying it again less often",
                                    config.data_dir.join("ipc-token").display()
                                );
                                said = Some(STALE_TOKEN.to_string());
                            }
                            refused = Some(token);
                            refused_now = true;
                        }
                        Err(DialError::Tls(error) | DialError::Incompatible(error) | DialError::Other(error)) => {
                            refused = None;
                            if said.as_deref() != Some(&error) {
                                eprintln!("zeron-zgx: engine: can't connect: {error}");
                                said = Some(error);
                            }
                        }
                    }
                    if self.target_epoch.get() != epoch {
                        continue;
                    }
                    if !said_unreachable && self.rpc.borrow().is_none() && self.unreachable() {
                        said_unreachable = true;
                        let listeners = self.unreachable_listeners.borrow().clone();
                        for listener in listeners {
                            listener();
                        }
                    }
                    self.sleep_unless_switched(delay, epoch, Some((&config.data_dir, &refused))).await;
                    delay = next_delay(delay, stale && refused_now);
                }
                ActiveTarget::Remote(host_id) => {
                    let mut connecting = self.host_state(&host_id);
                    connecting.status = "connecting".into();
                    self.set_host_state(&host_id, connecting);

                    let data_dir = config.data_dir.clone();
                    let load_id = host_id.clone();
                    let Some(loaded) = self
                        .race_switch(
                            epoch,
                            run_blocking_result(move || direct::load_host_credentials(&data_dir, &load_id)),
                        )
                        .await
                    else {
                        continue;
                    };
                    let (host, token, trust) = match loaded {
                        Ok(tuple) => tuple,
                        Err(err) => {
                            if self.target_epoch.get() != epoch {
                                continue;
                            }
                            self.set_host_state(
                                &host_id,
                                HostRuntimeState {
                                    status: "error".into(),
                                    error: Some(err),
                                    ..self.host_state(&host_id)
                                },
                            );
                            self.sleep_unless_switched(Duration::from_secs(5), epoch, None).await;
                            continue;
                        }
                    };
                    let expected_device = host.last_device_id.clone();
                    let Some(dialed) = self
                        .race_switch(
                            epoch,
                            rpc::connect_direct(host.address.clone(), token, trust, expected_device),
                        )
                        .await
                    else {
                        continue;
                    };
                    match dialed {
                        Ok((rpc, info)) => {
                            if self.target_epoch.get() != epoch {
                                rpc.close();
                                continue;
                            }
                            delay = Duration::from_secs(1);
                            said = None;
                            said_unreachable = false;
                            self.answered.set(true);
                            let _ = direct::HostStore::in_data_dir(&config.data_dir)
                                .update_device_id(&host_id, &info.device_id);
                            self.set_host_state(
                                &host_id,
                                HostRuntimeState {
                                    status: "connected".into(),
                                    error: None,
                                    version: Some(info.version.clone()),
                                    compatible: Some(true),
                                    device_id: Some(info.device_id.clone()),
                                },
                            );
                            eprintln!("zeron-zgx: engine: connected to remote host `{}` (v{})", host.name, info.version);
                            *self.rpc.borrow_mut() = Some(rpc.clone());
                            let listeners = self.listeners.borrow().clone();
                            for listener in listeners {
                                listener(&rpc);
                            }
                            let reason = rpc.pump().await;
                            if self.rpc.borrow().as_ref().is_some_and(|cur| cur.same(&rpc)) {
                                self.rpc.borrow_mut().take();
                            }
                            self.down_since.set(Instant::now());
                            if self.target_epoch.get() == epoch {
                                let mut st = self.host_state(&host_id);
                                st.status = "reconnecting".into();
                                st.error = Some(format!("Connection lost ({reason}); reconnecting…"));
                                self.set_host_state(&host_id, st);
                            }
                            eprintln!("zeron-zgx: engine: remote connection ended ({reason})");
                        }
                        Err(err) => {
                            if self.target_epoch.get() != epoch {
                                continue;
                            }
                            let (status, compatible, slow) = match &err {
                                DialError::Unauthorized => ("auth_error", None, true),
                                DialError::Tls(_) => ("tls_error", None, true),
                                DialError::Incompatible(_) => ("incompatible", Some(false), true),
                                DialError::Refused | DialError::Other(_) => ("reconnecting", None, false),
                            };
                            let msg = err.describe();
                            if said.as_deref() != Some(&msg) {
                                eprintln!("zeron-zgx: engine: remote host `{}` failed: {msg}", host.name);
                                said = Some(msg.clone());
                            }
                            let mut st = self.host_state(&host_id);
                            st.status = status.into();
                            st.error = Some(msg);
                            if compatible.is_some() {
                                st.compatible = compatible;
                            }
                            self.set_host_state(&host_id, st);
                            if slow {
                                delay = delay.max(Duration::from_secs(15));
                            }
                        }
                    }
                    if self.target_epoch.get() != epoch {
                        continue;
                    }
                    if !said_unreachable && self.rpc.borrow().is_none() && self.unreachable() {
                        said_unreachable = true;
                        let listeners = self.unreachable_listeners.borrow().clone();
                        for listener in listeners {
                            listener();
                        }
                    }
                    self.sleep_unless_switched(delay, epoch, None).await;
                    delay = (delay * 2).min(Duration::from_secs(30));
                }
                ActiveTarget::Disconnected(_) => {
                    self.sleep_unless_switched(Duration::from_secs(60), epoch, None).await;
                }
            }
        }
    }
}

const STALE_TOKEN: &str = "the engine refuses this window's token";
const TOKEN_LOOK: Duration = Duration::from_secs(3);
const STALE_TOKEN_WAIT: Duration = Duration::from_secs(60);

async fn run_blocking_result<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, mut rx) = zgx::task::latest::<Result<T, String>>();
    std::thread::Builder::new()
        .name("zeron-direct-load".into())
        .spawn(move || {
            let _ = tx.send(work());
        })
        .map_err(|e| e.to_string())?;
    rx.recv().await.ok_or_else(|| "Operation cancelled.".to_owned())?
}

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
}
