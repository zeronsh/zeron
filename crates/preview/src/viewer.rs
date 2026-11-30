use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use zeron_proto::{PreviewService, PreviewSnapshot};

use crate::catalog::Catalog;
use crate::mux::{BoxIo, Connector, Stream};
use crate::peer::Peers;
use crate::proxy;
use crate::signaling;

const SUSPENSION_SURVIVES: Duration = Duration::from_secs(8);

struct Refuse;

#[async_trait::async_trait]
impl Connector for Refuse {
    async fn connect(&self, _service: &str) -> anyhow::Result<BoxIo> {
        anyhow::bail!("this device doesn't serve streams")
    }
}

#[derive(Clone)]
pub struct ViewerPeers {
    runtime: tokio::runtime::Handle,
    /// This device's copy of the room's catalogs: what every connected peer
    /// serves. Signaling keeps it current; reads here never wait.
    catalog: Catalog,
    peers: Peers,
    wake: Arc<Notify>,
    changes: Arc<watch::Sender<u64>>,
    resting: Arc<watch::Sender<bool>>,
    stop: CancellationToken,
}

impl ViewerPeers {
    pub fn start(
        runtime: &tokio::runtime::Handle,
        device_id: String,
        device_name: String,
        catalog_file: PathBuf,
        signaling: signaling::Config,
    ) -> anyhow::Result<Self> {
        let catalog = Catalog::open(catalog_file, device_id.clone(), device_name)?;
        let stop = CancellationToken::new();
        let (peers, outgoing) = {
            let _entered = runtime.enter();
            Peers::new(device_id, Arc::new(Refuse), stop.child_token())
        };
        let wake = Arc::new(Notify::new());
        let (resting, rest) = watch::channel(false);
        runtime.spawn(signaling::run_unless_resting(
            signaling,
            catalog.clone(),
            peers.clone(),
            outgoing,
            stop.child_token(),
            wake.clone(),
            rest,
        ));
        Ok(Self {
            runtime: runtime.clone(),
            catalog,
            peers,
            wake,
            changes: Arc::new(watch::channel(0).0),
            resting: Arc::new(resting),
            stop,
        })
    }

    /// Every service the room knows — this device's and its peers' — as last
    /// announced (plan §16.7: the catalog snapshot the mobile core reads).
    pub fn snapshot(&self) -> PreviewSnapshot {
        self.catalog.snapshot()
    }

    /// The service listening on `port` of `device` — what `localhost:<port>`
    /// in a chat means on the device hosting it. When several services of
    /// that device share the port, one the chat `chat` started wins.
    pub fn service_for(
        &self,
        device: &str,
        port: u16,
        chat: Option<&str>,
    ) -> Option<PreviewService> {
        pick_service(&self.catalog.snapshot().services, device, port, chat)
    }

    /// The service a preview hostname (`<device>.<project>.localhost`) names,
    /// this device's or a peer's — `None` when unknown or ambiguous between
    /// peers. A rewritten desktop link carries this name, so it resolves
    /// directly, without guessing from the port.
    pub fn service_for_hostname(&self, hostname: &str) -> Option<PreviewService> {
        self.catalog.by_hostname(hostname)
    }

    /// `device` is in the signaling room (or is this device). A device not
    /// in the room cannot be paired with: it is offline for preview purposes.
    pub fn device_online(&self, device: &str) -> bool {
        device == self.catalog.device_id() || self.catalog.remote_known(device)
    }

    /// This device's loopback HTTP CONNECT proxy for the in-app preview
    /// webview (T4a2): it validates CONNECT targets against this catalog and
    /// tunnels them over these peers, never to a socket of this device.
    /// `stop` ends it; `network_failures` counts failures of the direct path
    /// (no connection could be made, or the link died under a stream) — a
    /// local-only diagnostic for the relay/TURN decision (plan §11).
    pub fn proxy(
        &self,
        stop: CancellationToken,
        network_failures: Arc<AtomicU64>,
    ) -> proxy::ViewerProxy {
        proxy::ViewerProxy::new(
            self.catalog.clone(),
            Arc::new(self.peers.clone()),
            stop,
            network_failures,
        )
    }

    pub async fn ready(&self, device: &str) -> bool {
        self.peers.ready(device).await.is_some()
    }

    pub async fn open(&self, device: &str, service: &str) -> anyhow::Result<Stream> {
        self.peers.open(device, service, false).await
    }

    pub fn warm(&self, device: &str) {
        let peers = self.peers.clone();
        let device = device.to_owned();
        self.runtime.spawn(async move {
            if let Err(error) = peers.connect(&device).await {
                tracing::debug!(%error, "direct connection warm-up failed");
            }
        });
    }

    pub fn release_if_idle(&self, device: &str) {
        let peers = self.peers.clone();
        let device = device.to_owned();
        self.runtime.spawn(async move {
            if peers.ready(&device).await.is_some_and(|mux| mux.stream_count() == 0) {
                peers.remove(&device).await;
            }
        });
    }

    pub fn network_changed(&self) {
        let peers = self.peers.clone();
        self.runtime.spawn(async move { peers.clear().await });
        self.wake.notify_one();
        self.changes.send_modify(|n| *n += 1);
    }

    pub fn foreground(&self, away: Duration) {
        if away >= SUSPENSION_SURVIVES {
            let peers = self.peers.clone();
            self.runtime.spawn(async move { peers.clear().await });
        }
        self.wake.notify_one();
        self.changes.send_modify(|n| *n += 1);
    }

    pub fn rest(&self, rest: bool) {
        self.resting.send_replace(rest);
    }

    pub async fn changed(&self) {
        let mut changes = self.changes.subscribe();
        let _ = changes.changed().await;
    }

    pub fn stop(&self) {
        self.stop.cancel();
    }
}

/// `device_id == device && port == port`; a service the chat started
/// (`chat_id == chat`) beats another on the same port.
fn pick_service(
    services: &[PreviewService],
    device: &str,
    port: u16,
    chat: Option<&str>,
) -> Option<PreviewService> {
    let mut fallback: Option<&PreviewService> = None;
    for service in services {
        if service.device_id != device || service.port != port {
            continue;
        }
        if chat.is_some() && service.chat_id.as_deref() == chat {
            return Some(service.clone());
        }
        if fallback.is_none() {
            fallback = Some(service);
        }
    }
    fallback.cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signaling::{Config, TokenSource};

    struct NoToken;
    #[async_trait::async_trait]
    impl TokenSource for NoToken {
        async fn token(&self) -> anyhow::Result<String> {
            anyhow::bail!("unused")
        }
    }

    fn service(device: &str, port: u16, chat: Option<&str>, hostname: &str) -> PreviewService {
        PreviewService {
            id: format!("{hostname}-{port}"),
            project_id: "project".into(),
            project_name: "my-app".into(),
            project_cwd: "/work/my-app".into(),
            device_id: device.into(),
            device_name: "MacBook".into(),
            hostname: hostname.into(),
            name: "Vite".into(),
            port,
            pid: 1,
            cwd: "/work/my-app".into(),
            started_at: 1,
            zeron_owned: true,
            chat_id: chat.map(str::to_owned),
            process: "node vite".into(),
        }
    }

    fn viewer() -> (ViewerPeers, tempfile::TempDir) {
        let temp = tempfile::tempdir().unwrap();
        let peers = ViewerPeers::start(
            &tokio::runtime::Handle::current(),
            "phone".into(),
            "iPhone".into(),
            temp.path().join("direct-peers.json"),
            Config {
                edge_url: "https://edge.invalid".into(),
                org_id: "org".into(),
                tokens: Arc::new(NoToken),
            },
        )
        .unwrap();
        (peers, temp)
    }

    #[tokio::test]
    async fn service_for_matches_device_and_port_preferring_the_chat() {
        let (peers, _temp) = viewer();
        peers.catalog.set_remote(
            "laptop",
            vec![
                service("laptop", 3000, Some("other-chat"), "macbook.my-app.localhost"),
                service("laptop", 3000, Some("chat"), "macbook.my-app-api.localhost"),
                service("laptop", 8080, None, "macbook.my-app-docs.localhost"),
            ],
        )
        .unwrap();
        let chosen = peers.service_for("laptop", 3000, Some("chat")).unwrap();
        assert_eq!(chosen.hostname, "macbook.my-app-api.localhost");
        // A rewritten link carrying the preview hostname resolves by name.
        let by_name = peers
            .service_for_hostname("macbook.my-app-api.localhost")
            .unwrap();
        assert_eq!(by_name.port, 3000);
        assert_eq!(by_name.chat_id.as_deref(), Some("chat"));
        assert!(peers.service_for_hostname("macbook.unknown.localhost").is_none());
        // Without a chat preference the first service on the port answers.
        let any = peers.service_for("laptop", 3000, None).unwrap();
        assert_eq!(any.port, 3000);
        // Wrong device, wrong port, unknown device: nothing.
        assert!(peers.service_for("laptop", 9999, Some("chat")).is_none());
        assert!(peers.service_for("phone", 3000, None).is_none());
        assert!(peers.service_for("desktop", 3000, None).is_none());
        peers.stop();
    }

    #[tokio::test]
    async fn a_device_is_online_once_the_room_knows_it() {
        let (peers, _temp) = viewer();
        assert!(peers.device_online("phone"), "this device itself");
        assert!(!peers.device_online("laptop"));
        peers.catalog.set_remote("laptop", Vec::new()).unwrap();
        assert!(peers.device_online("laptop"), "even with no services");
        peers.catalog.remove_remote("laptop");
        assert!(!peers.device_online("laptop"));
        peers.stop();
    }

    #[tokio::test]
    async fn the_snapshot_carries_remote_services() {
        let (peers, _temp) = viewer();
        peers
            .catalog
            .set_remote("laptop", vec![service("laptop", 3000, None, "macbook.my-app.localhost")])
            .unwrap();
        let snapshot = peers.snapshot();
        assert_eq!(snapshot.services.len(), 1);
        assert_eq!(snapshot.services[0].device_id, "laptop");
        peers.stop();
    }
}
