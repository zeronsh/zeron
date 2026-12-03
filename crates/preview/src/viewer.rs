use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use crate::catalog::Catalog;
use crate::mux::{BoxIo, Connector, Stream};
use crate::peer::Peers;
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
            catalog,
            peers.clone(),
            outgoing,
            stop.child_token(),
            wake.clone(),
            rest,
        ));
        Ok(Self {
            runtime: runtime.clone(),
            peers,
            wake,
            changes: Arc::new(watch::channel(0).0),
            resting: Arc::new(resting),
            stop,
        })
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
