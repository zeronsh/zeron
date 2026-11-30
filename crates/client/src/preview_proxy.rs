//! This device's preview HTTP CONNECT proxy (plan §14 "Localhost trên
//! mobile", T4a2). It listens on 127.0.0.1 only, on a system-picked port, and
//! its CONNECT tunnels ride direct P2P streams to the device hosting each
//! preview service — it never connects to a socket of this phone. The
//! protocol is plain HTTP CONNECT (not SOCKS5): iOS `ProxyConfiguration` and
//! Android `ProxyController` both speak it for their matched domains.
//!
//! Lifecycle: the proxy starts when direct connections start (a live client
//! joining signaling) and stops with the client (`ClientInner::cancel`).
//! Eager, not lazy on the first `preview_target`: the webview configures its
//! proxy once from the returned target, so a target must already carry the
//! real port — a lazily bound proxy would fail the first rewrite with
//! `DirectUnavailable` for no reason.
//!
//! A supervisor keeps it alive. The OS can take a backgrounded app's
//! listening socket (iOS does), and an accept loop can give up after
//! persistent errors: when the listener ends, the published port goes back to
//! 0 (`preview_target` answers `DirectUnavailable`) and it rebinds, on a *new*
//! port, after a growing delay. [`crate::Client::on_foreground`] wakes the
//! supervisor, which checks that the listener still answers (it sends its own
//! port an origin-form request and expects the proxy's own 400 — the one
//! socket of this device this module ever opens) and
//! rebinds at once if not. A webview configured with the old port must
//! re-run `preview_target` and reconfigure.
//!
//! The port lives in `ClientInner::preview_proxy_port`. There are two
//! different "preview proxy ports", do not confuse them: this one is the
//! phone's own CONNECT listener; `Catalog::proxy_port` /
//! `PreviewSnapshot.proxy_port` are the *desktop daemon's* loopback proxy
//! port (daemon-owned, stable 7331 or a fallback). The phone never uses the
//! daemon's port.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use zeron_preview::proxy::ViewerProxy;
use zeron_preview::viewer::ViewerPeers;

use crate::client::ClientInner;

/// First delay before rebinding a dead listener; doubles up to [`RETRY_MAX`].
const RETRY_BASE: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
/// A listener that lived this long resets the rebind delay.
const HEALTHY_FOR: Duration = Duration::from_secs(60);

pub(crate) fn start(inner: &Arc<ClientInner>, viewer: &ViewerPeers) {
    let viewer = viewer.clone();
    let failures = inner.preview_network_failures.clone();
    let weak = Arc::downgrade(inner);
    let recheck = inner.preview_proxy_recheck.clone();
    let cancel = inner.cancel.clone();
    crate::runtime::shared().spawn(supervise(
        move |stop| viewer.proxy(stop, failures.clone()),
        move |port| {
            if let Some(inner) = weak.upgrade() {
                inner.set_preview_proxy_port(port);
            }
        },
        recheck,
        cancel,
        RETRY_BASE,
    ));
}

/// Keep a [`ViewerProxy`] listening: publish its port while it runs, 0 while
/// it doesn't, rebind (new port) with backoff when it ends or stops
/// answering a `recheck`.
async fn supervise(
    make: impl Fn(CancellationToken) -> ViewerProxy,
    publish: impl Fn(u16),
    recheck: Arc<Notify>,
    cancel: CancellationToken,
    retry_base: Duration,
) {
    let mut retry = retry_base;
    loop {
        if cancel.is_cancelled() {
            return;
        }
        let run = cancel.child_token();
        let started = Instant::now();
        match make(run.clone()).serve().await {
            Ok((port, ended)) => {
                publish(port);
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => {
                            run.cancel();
                            publish(0);
                            return;
                        }
                        _ = ended.cancelled() => break,
                        _ = recheck.notified() => {
                            if !listening(port).await {
                                tracing::warn!(port, "preview proxy stopped answering; rebinding");
                                break;
                            }
                        }
                    }
                }
                run.cancel();
                publish(0);
                if started.elapsed() >= HEALTHY_FOR {
                    retry = retry_base;
                }
            }
            Err(error) => tracing::warn!(%error, "preview proxy unavailable"),
        }
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = recheck.notified() => {}
            _ = tokio::time::sleep(retry) => {}
        }
        retry = (retry * 2).min(RETRY_MAX);
    }
}

/// This proxy, and not just something, answers on `port`: an origin-form
/// request, which only this proxy refuses with its own 400 text. (Another
/// app that took the freed port would answer differently or not at all.)
async fn listening(port: u16) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let probe = async {
        let mut socket =
            tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await?;
        socket
            .write_all(b"GET / HTTP/1.1\r\nHost: probe.localhost\r\nConnection: close\r\n\r\n")
            .await?;
        let mut reply = Vec::new();
        socket.take(4096).read_to_end(&mut reply).await?;
        std::io::Result::Ok(reply)
    };
    match tokio::time::timeout(Duration::from_secs(2), probe).await {
        Ok(Ok(reply)) => {
            let reply = String::from_utf8_lossy(&reply);
            reply.starts_with("HTTP/1.1 400") && reply.contains(zeron_preview::proxy::REFUSED_TEXT)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};

    use zeron_preview::catalog::Catalog;
    use zeron_preview::proxy::{OpenError, Opened, ServiceOpener};

    use super::*;

    struct NeverOpened;
    #[async_trait::async_trait]
    impl ServiceOpener for NeverOpened {
        async fn open(&self, _: &str, _: &str, _: bool) -> Result<Opened, OpenError> {
            Err(OpenError {
                network: false,
                link: None,
                error: anyhow::anyhow!("not under test"),
            })
        }
    }

    struct Harness {
        port: Arc<AtomicU16>,
        /// The running proxy's stop token: cancelling it kills its listener
        /// as a dead accept loop would.
        listener_stop: Arc<Mutex<Option<CancellationToken>>>,
        recheck: Arc<Notify>,
        cancel: CancellationToken,
        _dir: tempfile::TempDir,
    }

    fn harness() -> Harness {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(
            dir.path().join("direct-peers.json"),
            "phone".into(),
            "iPhone".into(),
        )
        .unwrap();
        let port = Arc::new(AtomicU16::new(0));
        let listener_stop = Arc::new(Mutex::new(None::<CancellationToken>));
        let recheck = Arc::new(Notify::new());
        let cancel = CancellationToken::new();
        let stops = listener_stop.clone();
        let published = port.clone();
        tokio::spawn(supervise(
            move |stop| {
                *stops.lock().unwrap() = Some(stop.clone());
                ViewerProxy::new(
                    catalog.clone(),
                    Arc::new(NeverOpened),
                    stop,
                    Arc::new(AtomicU64::new(0)),
                )
            },
            move |p| published.store(p, Ordering::Release),
            recheck.clone(),
            cancel.clone(),
            Duration::from_millis(10),
        ));
        Harness {
            port,
            listener_stop,
            recheck,
            cancel,
            _dir: dir,
        }
    }

    async fn until(what: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready() {
            assert!(Instant::now() < deadline, "timed out: {what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn a_dead_listener_clears_the_port_and_rebinds_on_a_new_one() {
        let h = harness();
        until("first bind", || h.port.load(Ordering::Acquire) != 0).await;
        let first = h.port.load(Ordering::Acquire);
        assert!(listening(first).await);

        // The listener dies (the OS took the socket, accept gave up).
        h.listener_stop.lock().unwrap().take().unwrap().cancel();
        until("rebound", || {
            let now = h.port.load(Ordering::Acquire);
            now != 0 && now != first
        })
        .await;
        let second = h.port.load(Ordering::Acquire);
        assert!(listening(second).await);
        assert!(!listening(first).await, "the old listener is gone");
        h.cancel.cancel();
        until("port cleared on shutdown", || {
            h.port.load(Ordering::Acquire) == 0
        })
        .await;
    }

    #[tokio::test]
    async fn a_recheck_leaves_a_healthy_listener_alone() {
        let h = harness();
        until("bind", || h.port.load(Ordering::Acquire) != 0).await;
        let port = h.port.load(Ordering::Acquire);
        h.recheck.notify_one();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(h.port.load(Ordering::Acquire), port);
        assert!(listening(port).await);
        h.cancel.cancel();
    }

    #[tokio::test]
    async fn only_this_proxy_passes_the_health_check() {
        use tokio::io::AsyncWriteExt;
        // Something else that took the port, and answers 400 too.
        let other = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = other.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = other.accept().await {
                let _ = socket
                    .write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 5\r\n\r\nother")
                    .await;
            }
        });
        assert!(!listening(port).await);
        // And a port nothing listens on.
        let closed = {
            let l = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            l.local_addr().unwrap().port()
        };
        assert!(!listening(closed).await);
    }
}
