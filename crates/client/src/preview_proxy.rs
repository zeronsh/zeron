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
//! The port lives in `ClientInner::preview_proxy_port`. There are two
//! different "preview proxy ports", do not confuse them: this one is the
//! phone's own CONNECT listener; `Catalog::proxy_port` /
//! `PreviewSnapshot.proxy_port` are the *desktop daemon's* loopback proxy
//! port (daemon-owned, stable 7331 or a fallback). The phone never uses the
//! daemon's port.

use std::sync::Arc;

use zeron_preview::viewer::ViewerPeers;

use crate::client::ClientInner;

pub(crate) fn start(inner: &Arc<ClientInner>, viewer: &ViewerPeers) {
    let proxy = viewer.proxy(
        inner.cancel.child_token(),
        inner.preview_network_failures.clone(),
    );
    let cancel = inner.cancel.clone();
    let weak = Arc::downgrade(inner);
    crate::runtime::shared().spawn(async move {
        match proxy.serve().await {
            Ok(port) => {
                if let Some(inner) = weak.upgrade() {
                    inner.set_preview_proxy_port(port);
                }
                cancel.cancelled().await;
                if let Some(inner) = weak.upgrade() {
                    inner.set_preview_proxy_port(0);
                }
            }
            Err(error) => tracing::warn!(%error, "preview proxy unavailable"),
        }
    });
}
