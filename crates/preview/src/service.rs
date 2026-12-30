use crate::{
    catalog::Catalog,
    discovery,
    login::{self, CallbackForwarder, CallbackRoutes, CallbackTunnels},
    mux::{self, BoxIo, Connector},
    peer::Peers,
    proxy, signaling,
};
use futures::{StreamExt, stream};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(crate) struct ProbeMemory {
    verdicts: HashMap<(u32, u64, SocketAddr), Verdict>,
    first_seen: HashMap<(u32, u64, SocketAddr), Instant>,
}
const PROBE_SETTLE: Duration = Duration::from_secs(3);
enum Verdict {
    Http,
    NotHttp {
        retry_at: Instant,
        backoff: Duration,
    },
}
const NOT_HTTP_INITIAL_BACKOFF: Duration = Duration::from_secs(4);
const SCAN_CADENCE: Duration = Duration::from_secs(2);
const SCAN_RESTING_MAX: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Activity {
    live: bool,
    owned: Option<u64>,
}

impl Activity {
    fn active(&self) -> bool {
        self.live || self.owned.is_some()
    }
}

#[derive(Default)]
struct ScanPace {
    resting: u32,
    last: Option<Activity>,
}

impl ScanPace {
    fn next(&mut self, activity: Activity) -> Duration {
        let unchanged = self.last.replace(activity) == Some(activity);
        if activity.live || !unchanged {
            self.resting = 0;
            return SCAN_CADENCE;
        }
        self.resting = self.resting.saturating_add(1).min(8);
        (SCAN_CADENCE * 2u32.pow(self.resting)).min(SCAN_RESTING_MAX)
    }

    fn reset(&mut self) {
        self.resting = 0;
        self.last = None;
    }
}
const NOT_HTTP_MAX_BACKOFF: Duration = Duration::from_secs(60);
const SETTLED_RESCAN_MIN: Duration = Duration::from_millis(100);

pub(crate) struct Planned<T> {
    pub known: Vec<(T, discovery::Listener)>,
    pub probe: Vec<(T, discovery::Listener)>,
    pub settling_until: Option<Instant>,
}

fn probe_key(listener: &discovery::Listener) -> (u32, u64, SocketAddr) {
    (listener.pid, listener.started_at, listener.address)
}

impl ProbeMemory {
    pub(crate) fn plan<T>(
        &mut self,
        candidates: Vec<(T, discovery::Listener)>,
        now: Instant,
    ) -> Planned<T> {
        let present: std::collections::HashSet<_> =
            candidates.iter().map(|(_, l)| probe_key(l)).collect();
        self.verdicts.retain(|key, _| present.contains(key));
        self.first_seen.retain(|key, _| present.contains(key));
        let mut planned = Planned {
            known: Vec::new(),
            probe: Vec::new(),
            settling_until: None,
        };
        for candidate in candidates {
            let key = probe_key(&candidate.1);
            let eligible = *self.first_seen.entry(key).or_insert(now) + PROBE_SETTLE;
            match self.verdicts.get(&key) {
                Some(Verdict::Http) => planned.known.push(candidate),
                Some(Verdict::NotHttp { retry_at, .. }) if *retry_at > now => {}
                _ if eligible > now => {
                    planned.settling_until = Some(
                        planned
                            .settling_until
                            .map_or(eligible, |until| until.min(eligible)),
                    );
                }
                _ => planned.probe.push(candidate),
            }
        }
        planned
    }
    pub(crate) fn record(&mut self, listener: &discovery::Listener, http: bool, now: Instant) {
        let key = probe_key(listener);
        let verdict = if http {
            Verdict::Http
        } else {
            let backoff = match self.verdicts.get(&key) {
                Some(Verdict::NotHttp { backoff, .. }) => (*backoff * 2).min(NOT_HTTP_MAX_BACKOFF),
                _ => NOT_HTTP_INITIAL_BACKOFF,
            };
            Verdict::NotHttp {
                retry_at: now + backoff,
                backoff,
            }
        };
        self.verdicts.insert(key, verdict);
    }
}
#[derive(Clone)]
pub struct PreviewService(Arc<Inner>);
struct TaskRegistry {
    started: bool,
    closed: bool,
    handles: Vec<tokio::task::JoinHandle<()>>,
}

struct Inner {
    catalog: Catalog,
    stop: CancellationToken,
    tasks: Mutex<TaskRegistry>,
    callback_routes: CallbackRoutes,
    callback_tunnels: CallbackTunnels,
    signaling_wake: Arc<tokio::sync::Notify>,
    peers: std::sync::OnceLock<Peers>,
    streams: StreamServices,
    scan_wake: Arc<tokio::sync::Notify>,
}
type StreamServices = Arc<Mutex<Vec<(String, Arc<dyn Connector>)>>>;

#[derive(Clone, Default)]
pub struct Scope {
    pub chats: Vec<(String, PathBuf)>,
    pub terminals: HashMap<String, String>,
    pub reserved_ports: HashSet<u16>,
    pub live: bool,
}
pub type Projects = Arc<dyn Fn() -> Scope + Send + Sync>;

fn candidates(
    scope: Scope,
    origins: &mut discovery::Origins,
) -> Option<(Vec<(PathBuf, discovery::Listener)>, Activity)> {
    let Scope {
        chats,
        terminals,
        reserved_ports,
        live,
    } = scope;
    let mut canonical = HashMap::new();
    let chats: HashMap<String, PathBuf> = chats
        .into_iter()
        .filter_map(|(chat, cwd)| {
            let cwd = canonical
                .entry(cwd.clone())
                .or_insert_with(|| cwd.canonicalize().ok())
                .clone()?;
            Some((chat, cwd))
        })
        .collect();
    let mut roots: Vec<PathBuf> = chats
        .values()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    if roots.is_empty() {
        return Some((Vec::new(), Activity { live, owned: None }));
    }
    roots.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    let accept = |origin: &str| match origin.split_once(':') {
        Some(("chat", chat)) => chats.contains_key(chat),
        Some(("terminal", terminal)) => terminals.get(terminal).is_some_and(|chat| chats.contains_key(chat)),
        _ => false,
    };
    let owned = discovery::owned(origins, &accept)?;
    let listeners = discovery::owned_listeners(origins, &owned)?;
    let active = Activity {
        live,
        owned: (!owned.is_empty()).then(|| {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            owned.signature().hash(&mut hasher);
            let mut ports: Vec<(u32, SocketAddr)> =
                listeners.iter().map(|l| (l.pid, l.address)).collect();
            ports.sort_unstable();
            ports.hash(&mut hasher);
            hasher.finish()
        }),
    };
    Some((
        listeners
            .into_iter()
            .filter(|l| {
                l.zeron_owned
                    && l.address.port() != zeron_proto::PREVIEW_PROXY_PORT
                    && !reserved_ports.contains(&l.address.port())
                    && l.pid != std::process::id()
                    && !l.is_authentication_command()
                    && !l.is_test_run()
                    && !l.signing_in
            })
            .filter_map(|mut listener| {
                let chat = match listener.origin.as_deref()?.split_once(':')? {
                    ("chat", chat) => chat.to_owned(),
                    ("terminal", terminal) => terminals.get(terminal)?.clone(),
                    _ => return None,
                };
                let chat_root = chats.get(&chat)?;
                listener.chat_id = Some(chat);
                let root = roots
                    .iter()
                    .find(|root| listener.belongs_to(root))
                    .unwrap_or(chat_root)
                    .clone();
                Some((root, listener))
            })
            .collect(),
        active,
    ))
}
impl PreviewService {
    pub fn new(file: PathBuf, device_id: String, device_name: String) -> anyhow::Result<Self> {
        let signaling_wake = Arc::new(tokio::sync::Notify::new());
        Ok(Self(Arc::new(Inner {
            scan_wake: Arc::new(tokio::sync::Notify::new()),
            catalog: Catalog::open(file, device_id, device_name)?,
            stop: CancellationToken::new(),
            tasks: Mutex::new(TaskRegistry {
                started: false,
                closed: false,
                handles: Vec::new(),
            }),
            callback_routes: CallbackRoutes::notifying(signaling_wake.clone()),
            callback_tunnels: CallbackTunnels::default(),
            signaling_wake,
            peers: std::sync::OnceLock::new(),
            streams: StreamServices::default(),
        })))
    }
    pub fn serve_streams(&self, prefix: &str, handler: Arc<dyn Connector>) {
        let mut streams = self.0.streams.lock().unwrap();
        streams.retain(|(existing, _)| existing != prefix);
        streams.push((prefix.to_owned(), handler));
    }
    pub async fn peer_ready(&self, device: &str) -> bool {
        match self.0.peers.get() {
            Some(peers) => peers.ready(device).await.is_some(),
            None => false,
        }
    }
    pub fn warm_peer(&self, device: &str) {
        let Some(peers) = self.0.peers.get().cloned() else {
            return;
        };
        let device = device.to_owned();
        tokio::spawn(async move {
            if let Err(error) = peers.connect(&device).await {
                tracing::debug!(%error, "direct connection warm-up failed");
            }
        });
    }
    pub async fn open_peer_stream(
        &self,
        device: &str,
        service: &str,
    ) -> anyhow::Result<mux::Stream> {
        let peers = self.0.peers.get().cloned().ok_or_else(|| {
            anyhow::anyhow!("Direct connections to other devices aren't available")
        })?;
        peers.open(device, service, false).await
    }
    pub fn catalog(&self) -> &Catalog {
        &self.0.catalog
    }
    pub fn rescan(&self) {
        self.0.scan_wake.notify_one();
    }
    pub fn callback_routes(&self) -> CallbackRoutes {
        self.0.callback_routes.clone()
    }
    pub async fn open_login_tunnel(
        &self,
        login_id: &str,
        device: &str,
        port: u16,
        lifetime: Duration,
    ) -> anyhow::Result<()> {
        if self.0.callback_tunnels.contains(login_id) {
            return Ok(());
        }
        let peers = self.0.peers.get().cloned().ok_or_else(|| {
            anyhow::anyhow!(
                "Direct connections to other devices aren't available yet — try again in a moment."
            )
        })?;
        let device = device.to_owned();
        let service = login::service_id(login_id);
        let open: login::Opener = Arc::new(move || {
            let (peers, device, service) = (peers.clone(), device.clone(), service.clone());
            Box::pin(
                async move { Ok(Box::new(peers.open(&device, &service, false).await?) as BoxIo) },
            )
        });
        let forwarder = CallbackForwarder::bind(port, lifetime, open).await?;
        self.0.callback_tunnels.insert(login_id, forwarder);
        self.0.signaling_wake.notify_one();
        Ok(())
    }
    pub fn close_login_tunnel(&self, login_id: &str) {
        self.0.callback_tunnels.close(login_id);
    }
    fn signing_in(&self) -> signaling::SigningIn {
        let (routes, tunnels) = (
            self.0.callback_routes.clone(),
            self.0.callback_tunnels.clone(),
        );
        Arc::new(move || routes.any_live() || tunnels.any_live())
    }
    pub async fn start(
        &self,
        projects: Projects,
        signaling: Option<signaling::Config>,
    ) -> std::io::Result<()> {
        let connector = Arc::new(LocalConnector(
            self.0.catalog.clone(),
            self.0.callback_routes.clone(),
            self.0.streams.clone(),
            self.0.scan_wake.clone(),
        ));
        let mut tasks = self.0.tasks.lock().unwrap();
        if tasks.started || tasks.closed || self.0.stop.is_cancelled() {
            return Ok(());
        }
        let local = match mux::local(connector.clone(), self.0.stop.child_token()) {
            Ok(local) => local,
            Err(error) => {
                if tasks.closed || self.0.stop.is_cancelled() {
                    return Ok(());
                }
                return Err(error);
            }
        };
        let (peers, output) = Peers::new(
            self.0.catalog.device_id().into(),
            connector,
            self.0.stop.child_token(),
        );
        let _ = self.0.peers.set(peers.clone());
        let router = proxy::Router {
            catalog: self.0.catalog.clone(),
            local,
            peers: peers.clone(),
        };
        let proxy_catalog = self.0.catalog.clone();
        let proxy_stop = self.0.stop.clone();
        let listener_task = tokio::spawn(async move {
            loop {
                let binding = tokio::select! {
                    _ = proxy_stop.cancelled() => break,
                    binding = serve_proxy(router.clone(), &proxy_stop) => binding,
                };
                match binding {
                    Ok((port, tasks)) => {
                        proxy_catalog.set_proxy_status(port, None);
                        for task in tasks {
                            let _ = task.await;
                        }
                        break;
                    }
                    Err(error) => {
                        tracing::warn!(%error, "local previews could not start; retrying");
                        proxy_catalog.set_proxy_status(
                            zeron_proto::PREVIEW_PROXY_PORT,
                            Some(format!("Local previews could not start: {error}")),
                        )
                    }
                }
                tokio::select! { _ = proxy_stop.cancelled() => break, _ = tokio::time::sleep(Duration::from_secs(2)) => {} }
            }
        });
        tasks.handles.push(listener_task);
        let catalog = self.0.catalog.clone();
        let stop = self.0.stop.clone();
        let wake = self.0.scan_wake.clone();
        let scanner = tokio::spawn(async move {
            let mut memory = ProbeMemory::default();
            let mut origins = discovery::Origins::default();
            let mut pace = ScanPace::default();
            loop {
                let memory = &mut memory;
                let origins = &mut origins;
                let scan = async {
                    let projects = projects.clone();
                    let taken = std::mem::take(origins);
                    let scanned = tokio::task::spawn_blocking(move || {
                        let mut origins = taken;
                        (candidates(projects(), &mut origins), origins)
                    })
                    .await;
                    let (candidates, active) = match scanned {
                        Ok((Some(scanned), kept)) => {
                            *origins = kept;
                            scanned
                        }
                        Ok((None, kept)) => {
                            *origins = kept;
                            tracing::debug!(
                                "preview scan could not read processes; keeping the last result"
                            );
                            return (Activity { live: true, owned: None }, None);
                        }
                        Err(error) => {
                            tracing::warn!(%error, "preview scan failed; keeping the last result");
                            return (Activity { live: true, owned: None }, None);
                        }
                    };
                    let Planned {
                        known: mut servers,
                        probe,
                        settling_until,
                    } = memory.plan(candidates, Instant::now());
                    let probed: Vec<_> = stream::iter(probe)
                        .map(|(root, listener)| async move {
                            let http = discovery::is_http(listener.address).await;
                            (root, listener, http)
                        })
                        .buffer_unordered(12)
                        .collect()
                        .await;
                    let now = Instant::now();
                    for (root, listener, http) in probed {
                        memory.record(&listener, http, now);
                        if http {
                            servers.push((root, listener));
                        }
                    }
                    if let Err(error) = catalog.replace_local(servers) {
                        tracing::warn!(%error, "could not update preview services");
                    }
                    (active, settling_until)
                };
                let (activity, settling_until) = tokio::select! { _ = stop.cancelled() => break, scanned = scan => scanned };
                if !activity.active() && settling_until.is_none() {
                    pace.reset();
                    tokio::select! { _ = stop.cancelled() => break, _ = wake.notified() => {} }
                    continue;
                }
                let mut wait = pace.next(activity);
                if let Some(until) = settling_until {
                    wait = wait.min(
                        until
                            .saturating_duration_since(Instant::now())
                            .max(SETTLED_RESCAN_MIN),
                    );
                }
                if wait <= SCAN_CADENCE {
                    tokio::select! { _ = stop.cancelled() => break, _ = tokio::time::sleep(wait) => {} }
                } else {
                    tokio::select! {
                        _ = stop.cancelled() => break,
                        _ = tokio::time::sleep(wait) => {}
                        _ = wake.notified() => pace.reset(),
                    }
                }
            }
        });
        tasks.handles.push(scanner);
        if let Some(config) = signaling {
            tasks.handles.push(tokio::spawn(signaling::run_signing_in(
                config,
                self.0.catalog.clone(),
                peers,
                output,
                self.0.stop.child_token(),
                self.0.signaling_wake.clone(),
                self.signing_in(),
            )));
        }
        tasks.started = true;
        Ok(())
    }
    pub fn stop(&self) {
        self.0.stop.cancel();
        self.0.catalog.clear_remote();
    }
    pub async fn shutdown(&self) {
        self.stop();
        let handles = {
            let mut tasks = self.0.tasks.lock().unwrap();
            tasks.closed = true;
            std::mem::take(&mut tasks.handles)
        };
        for task in handles {
            let _ = task.await;
        }
    }
}
struct LocalConnector(Catalog, CallbackRoutes, StreamServices, Arc<tokio::sync::Notify>);
#[async_trait::async_trait]
impl Connector for LocalConnector {
    async fn connect(&self, id: &str) -> anyhow::Result<BoxIo> {
        self.connect_from(None, id).await
    }
    async fn connect_from(&self, peer: Option<&str>, id: &str) -> anyhow::Result<BoxIo> {
        let handler = self
            .2
            .lock()
            .unwrap()
            .iter()
            .find(|(prefix, _)| id.starts_with(prefix.as_str()))
            .map(|(_, handler)| handler.clone());
        if let Some(handler) = handler {
            return handler.connect_from(peer, id).await;
        }
        if let Some(port) = self.1.target(peer, id) {
            return CallbackRoutes::connect(port?).await;
        }
        let route = self
            .0
            .local_route(id)
            .ok_or_else(|| anyhow::anyhow!("preview service stopped"))?;
        let (pid, started_at) = (route.listener.pid, route.listener.started_at);
        let valid =
            tokio::task::spawn_blocking(move || discovery::same_process(pid, started_at)).await?;
        if !valid {
            self.3.notify_one();
        }
        anyhow::ensure!(valid, "preview process changed; waiting for rediscovery");
        Ok(Box::new(
            tokio::net::TcpStream::connect(route.listener.address).await?,
        ))
    }
}


async fn serve_proxy(
    router: proxy::Router,
    stop: &CancellationToken,
) -> anyhow::Result<(u16, Vec<tokio::task::JoinHandle<()>>)> {
    match proxy::serve(router.clone(), zeron_proto::PREVIEW_PROXY_PORT, stop.child_token()).await {
        Err(error) if address_in_use(&error) => {
            tracing::info!(
                port = zeron_proto::PREVIEW_PROXY_PORT,
                "the preview proxy's port is taken; listening on another"
            );
            proxy::serve(router, 0, stop.child_token()).await
        }
        served => served,
    }
}

fn address_in_use(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::AddrInUse)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn listener(pid: u32, port: u16) -> discovery::Listener {
        discovery::Listener {
            pid,
            parent: 1,
            cwd: "/work/app".into(),
            args: vec!["node".into()],
            started_at: 1_000,
            address: ([127, 0, 0, 1], port).into(),
            zeron_owned: true,
            origin: Some("chat:chat".into()),
            chat_id: Some("chat".into()),
            signing_in: false,
            test_run: false,
        }
    }
    fn at(t0: Instant, secs: u64) -> Instant {
        t0 + Duration::from_secs(secs)
    }
    #[test]
    fn a_confirmed_http_server_is_never_probed_again() {
        let mut memory = ProbeMemory::default();
        let t0 = Instant::now();
        let planned = memory.plan(vec![((), listener(7, 8081))], t0);
        assert!(planned.known.is_empty() && planned.probe.is_empty(), "settling");
        let planned = memory.plan(vec![((), listener(7, 8081))], at(t0, 3));
        assert!(planned.known.is_empty());
        assert_eq!(planned.probe.len(), 1);
        memory.record(&planned.probe[0].1, true, at(t0, 3));
        for cycle in 2..1_000u64 {
            let now = at(t0, 2 * cycle);
            let planned = memory.plan(vec![((), listener(7, 8081))], now);
            assert_eq!(planned.known.len(), 1, "cycle {cycle} must reuse the verdict");
            assert!(planned.probe.is_empty(), "cycle {cycle} must not send a request");
            assert_eq!(planned.settling_until, None);
        }
    }
    #[test]
    fn non_http_listeners_back_off_and_reused_ports_are_probed_afresh() {
        let mut memory = ProbeMemory::default();
        let t0 = Instant::now();
        let probe = |memory: &mut ProbeMemory, pid, secs| {
            memory.plan(vec![((), listener(pid, 8081))], at(t0, secs)).probe
        };
        assert!(probe(&mut memory, 7, 0).is_empty(), "settling");
        let probed = probe(&mut memory, 7, 3);
        assert_eq!(probed.len(), 1);
        memory.record(&probed[0].1, false, at(t0, 3));
        assert!(probe(&mut memory, 7, 5).is_empty(), "the very next cycle is skipped");
        let probed = probe(&mut memory, 7, 8);
        assert_eq!(probed.len(), 1, "retried after the initial backoff");
        memory.record(&probed[0].1, false, at(t0, 8));
        assert!(probe(&mut memory, 7, 13).is_empty(), "backoff doubled");
        assert!(probe(&mut memory, 8, 13).is_empty(), "a new listener settles first");
        let probed = probe(&mut memory, 8, 16);
        assert_eq!(probed.len(), 1);
        memory.record(&probed[0].1, true, at(t0, 16));
        assert!(probe(&mut memory, 7, 17).is_empty());
        let planned = memory.plan(vec![((), listener(7, 8081))], at(t0, 20));
        assert!(planned.known.is_empty());
        assert_eq!(planned.probe.len(), 1);
    }
    #[test]
    fn listeners_are_probed_only_once_they_have_stayed_up() {
        let t0 = Instant::now();
        let mut memory = ProbeMemory::default();
        let planned = memory.plan(vec![((), listener(7, 8081))], at(t0, 60));
        assert!(planned.probe.is_empty());
        assert_eq!(planned.settling_until, Some(at(t0, 60) + PROBE_SETTLE));
        let mut memory = ProbeMemory::default();
        for secs in [0, 2] {
            assert!(memory.plan(vec![((), listener(7, 8081))], at(t0, secs)).probe.is_empty());
        }
        let planned = memory.plan(Vec::<((), _)>::new(), at(t0, 4));
        assert!(planned.probe.is_empty() && planned.settling_until.is_none());
        assert!(memory.plan(vec![((), listener(7, 8081))], at(t0, 6)).probe.is_empty());
        assert!(memory.plan(vec![((), listener(7, 8081))], at(t0, 8)).probe.is_empty());
        assert_eq!(memory.plan(vec![((), listener(7, 8081))], at(t0, 9)).probe.len(), 1);
        let mut memory = ProbeMemory::default();
        memory.plan(vec![((), listener(7, 8081))], t0);
        let both = || vec![((), listener(7, 8081)), ((), listener(9, 8082))];
        let planned = memory.plan(both(), at(t0, 2));
        assert_eq!(planned.settling_until, Some(t0 + PROBE_SETTLE));
        let planned = memory.plan(both(), t0 + PROBE_SETTLE - Duration::from_millis(1));
        assert!(planned.probe.is_empty());
        let planned = memory.plan(both(), t0 + PROBE_SETTLE);
        assert_eq!(planned.probe.len(), 1);
        assert_eq!(planned.probe[0].1.pid, 7);
        assert_eq!(planned.settling_until, Some(at(t0, 2) + PROBE_SETTLE));
        assert!(PROBE_SETTLE > SCAN_CADENCE, "never the scan right after the first sighting");
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_chats_server_is_found_and_nothing_alive_parks_the_scan() {
        let folder = tempfile::tempdir().unwrap();
        let chat = format!("idle-test-{}", std::process::id());
        let scope = |live| Scope {
            chats: vec![(chat.clone(), folder.path().to_path_buf())],
            terminals: HashMap::new(),
            reserved_ports: HashSet::new(),
            live,
        };
        let mut origins = discovery::Origins::default();
        let (found, active) = candidates(scope(false), &mut origins).unwrap();
        assert!(found.is_empty());
        assert!(!active.active(), "nothing of this chat runs: nothing to scan for");
        let (_, active) = candidates(scope(true), &mut origins).unwrap();
        assert!(active.active(), "a live run keeps the cadence before its process exists");

        struct Kill(std::process::Child);
        impl Drop for Kill {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut child = std::process::Command::new("python3")
            .args([
                "-c",
                "import socket,sys,time\ns=socket.socket()\ns.bind(('127.0.0.1',0))\ns.listen()\nprint(s.getsockname()[1],flush=True)\ntime.sleep(60)",
            ])
            .current_dir(folder.path())
            .env(zeron_proto::ORIGIN_ENV, zeron_proto::chat_origin(&chat))
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let server = Kill(child);
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(stdout), &mut line).unwrap();
        let port: u16 = line.trim().parse().unwrap();
        let (found, active) = candidates(scope(false), &mut origins).unwrap();
        assert!(active.active() && !active.live, "a process the chat started is alive");
        let (_, again) = candidates(scope(false), &mut origins).unwrap();
        assert_eq!(again, active, "the same process, listening the same: unchanged");
        assert!(
            found.iter().any(|(_, l)| l.address.port() == port
                && l.pid == server.0.id()
                && l.chat_id.as_deref() == Some(chat.as_str())),
            "the chat's server is listed: {:?}",
            found.iter().map(|(_, l)| (l.pid, l.address)).collect::<Vec<_>>()
        );
        drop(server);
        let (found, active) = candidates(scope(false), &mut origins).unwrap();
        assert!(found.is_empty() && !active.active(), "gone with its process");
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_test_runs_fixture_server_is_never_a_candidate() {
        let folder = tempfile::tempdir().unwrap();
        let chat = format!("fixture-test-{}", std::process::id());
        let scope = || Scope {
            chats: vec![(chat.clone(), folder.path().to_path_buf())],
            terminals: HashMap::new(),
            reserved_ports: HashSet::new(),
            live: true,
        };
        struct Kill(std::process::Child);
        impl Drop for Kill {
            fn drop(&mut self) {
                drop(self.0.stdin.take());
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let server = |runner: &str| {
            let mut child = std::process::Command::new("bash")
                .args([
                    "-c",
                    r#"(exec -a "$RUNNER" bash -c 'python3 -c "$SERVER"; true'); true"#,
                ])
                .env("RUNNER", runner)
                .env(
                    "SERVER",
                    "import socket,sys\ns=socket.socket()\ns.bind(('127.0.0.1',0))\ns.listen()\nprint(s.getsockname()[1],flush=True)\nsys.stdin.read()",
                )
                .current_dir(folder.path())
                .env(zeron_proto::ORIGIN_ENV, zeron_proto::chat_origin(&chat))
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let stdout = child.stdout.take().unwrap();
            let mut line = String::new();
            std::io::BufRead::read_line(&mut std::io::BufReader::new(stdout), &mut line).unwrap();
            (Kill(child), line.trim().parse::<u16>().unwrap())
        };
        let (_dev, dev_port) = server("bash");
        let (_fixture, fixture_port) = server("vitest");
        let mut origins = discovery::Origins::default();
        let (found, _) = candidates(scope(), &mut origins).unwrap();
        let ports: Vec<u16> = found.iter().map(|(_, l)| l.address.port()).collect();
        assert!(ports.contains(&dev_port), "the dev server is listed: {ports:?}");
        assert!(!ports.contains(&fixture_port), "the fixture is not: {ports:?}");
    }
    #[test]
    fn scans_slow_down_only_while_what_runs_is_unchanged() {
        let warm = Activity { live: false, owned: Some(1) };
        let mut pace = ScanPace::default();
        assert_eq!(pace.next(warm), SCAN_CADENCE, "first sight of it");
        let waits: Vec<_> = (0..6).map(|_| pace.next(warm).as_secs()).collect();
        assert_eq!(waits, [4, 8, 16, 30, 30, 30]);
        assert_eq!(pace.next(Activity { live: false, owned: Some(2) }), SCAN_CADENCE);
        assert_eq!(pace.next(Activity { live: false, owned: Some(2) }).as_secs(), 4);
        let live = Activity { live: true, owned: Some(2) };
        for _ in 0..5 {
            assert_eq!(pace.next(live), SCAN_CADENCE);
        }
        assert_eq!(pace.next(warm), SCAN_CADENCE);
        assert_eq!(pace.next(warm).as_secs(), 4);
        pace.reset();
        assert_eq!(pace.next(warm), SCAN_CADENCE);
    }
    #[test]
    fn backoff_is_capped() {
        let mut memory = ProbeMemory::default();
        let mut now = Instant::now();
        memory.plan(vec![((), listener(7, 8081))], now);
        for _ in 0..20 {
            memory.record(&listener(7, 8081), false, now);
            now += NOT_HTTP_MAX_BACKOFF;
        }
        let probe = memory.plan(vec![((), listener(7, 8081))], now).probe;
        assert_eq!(probe.len(), 1, "still retried once per max backoff");
    }
    #[tokio::test]
    async fn start_after_stop_exits_cleanly_without_spawning_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let service = PreviewService::new(
            dir.path().join("names.json"),
            "dev".into(),
            "Dev".into(),
        )
        .unwrap();
        service.stop();
        service
            .start(Arc::new(Scope::default), None)
            .await
            .unwrap();
        assert!(service.0.tasks.lock().unwrap().handles.is_empty());
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_start_and_shutdown_leaves_no_unjoined_tasks() {
        for _ in 0..8 {
            let dir = tempfile::tempdir().unwrap();
            let service = PreviewService::new(
                dir.path().join("names.json"),
                "dev".into(),
                "Dev".into(),
            )
            .unwrap();
            let starter = service.clone();
            let stopper = service.clone();
            let start_task = tokio::spawn(async move {
                let _ = starter.start(Arc::new(Scope::default), None).await;
            });
            let stop_task = tokio::spawn(async move {
                stopper.shutdown().await;
            });
            start_task.await.unwrap();
            stop_task.await.unwrap();
            let registry = service.0.tasks.lock().unwrap();
            assert!(registry.closed);
            assert!(registry.handles.is_empty());
        }
    }
    #[cfg(unix)]
    #[test]
    fn start_on_shutting_down_runtime_returns_error_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let service = PreviewService::new(
            dir.path().join("names.json"),
            "dev".into(),
            "Dev".into(),
        )
        .unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let handle = rt.handle().clone();
        drop(rt);
        let _guard = handle.enter();
        let result = futures::executor::block_on(service.start(Arc::new(Scope::default), None));
        assert!(result.is_err());
        assert!(!service.0.tasks.lock().unwrap().started);
        let barrier = std::sync::Barrier::new(2);
        let (r1, r2) = std::thread::scope(|scope| {
            let t1 = scope.spawn(|| {
                let _guard = handle.enter();
                barrier.wait();
                futures::executor::block_on(service.start(Arc::new(Scope::default), None))
            });
            let t2 = scope.spawn(|| {
                let _guard = handle.enter();
                barrier.wait();
                futures::executor::block_on(service.start(Arc::new(Scope::default), None))
            });
            (t1.join().unwrap(), t2.join().unwrap())
        });
        assert!(r1.is_err());
        assert!(r2.is_err());
        assert!(!service.0.tasks.lock().unwrap().started);
    }
}
