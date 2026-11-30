//! A `localhost:<port>` link in a reply means the loopback of the device
//! hosting the chat — never this device's own (docs/preview-networking.md,
//! plan §16.7). [`Client::preview_target`] rewrites such a URL to the owning
//! device's preview service: the same `<device>.<project>.localhost` name the
//! desktop uses, loaded through the HTTP CONNECT proxy this device runs on
//! 127.0.0.1 ([`crate::preview_proxy`], announced via `preview_proxy_port`).

use std::sync::atomic::Ordering;

use zeron_preview::viewer::ViewerPeers;

use crate::client::Client;

/// Why a loopback URL cannot be rewritten for in-app viewing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PreviewError {
    /// No service of the chat's device listens on the URL's port (also: the
    /// URL is not a loopback URL, or the chat is unknown).
    #[error("no service of the device listens on that port")]
    NoService,
    /// The device hosting the chat is not in the preview signaling room, so
    /// no direct connection can reach it. Right after signaling reconnects
    /// this can be wrong for a few seconds (the room's catalogs arrive after
    /// the socket): viewers retry once [`ViewerPeers::changed`] fires rather
    /// than failing finally.
    #[error("the device hosting the chat is offline")]
    DeviceOffline,
    /// Direct connections did not start on this device, or it runs no preview
    /// proxy yet. Until T4a2 installs the listener this is the answer for any
    /// otherwise resolvable target.
    #[error("the direct path or the local preview proxy is unavailable")]
    DirectUnavailable,
}

/// Where the in-app webview loads a rewritten loopback URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewTarget {
    /// 127.0.0.1 port of this device's HTTP CONNECT proxy (never 0 in a
    /// returned target: no proxy yet means [`PreviewError::DirectUnavailable`]).
    pub proxy_port: u16,
    /// `http://<hostname>:<proxy_port>` plus the original path, query and
    /// fragment.
    pub url: String,
    /// The service's preview hostname; the webview scopes its proxy
    /// configuration (`matchDomains`) to it.
    pub hostname: String,
}

impl Client {
    /// Direct-path preview failures counted on this device: a P2P connection
    /// that could not be made, or a link that died under open streams or
    /// tunnels (once per dead link, not per stream; not a service that is
    /// gone or a dev server that hangs up). A local-only
    /// diagnostic for the relay/TURN decision (plan §11) — never sent
    /// anywhere.
    pub fn preview_network_failures(&self) -> u64 {
        self.inner.preview_network_failures.load(Ordering::Relaxed)
    }

    /// Rewrite `url` (`http://localhost:<port>/…`, or an already-rewritten
    /// `<device>.<project>.localhost` link) to the preview service of the
    /// device hosting `chat_id`, for the in-app preview webview.
    pub fn preview_target(&self, chat_id: &str, url: &str) -> Result<PreviewTarget, PreviewError> {
        let direct = self
            .inner
            .live()
            .and_then(|live| live.direct())
            .ok_or(PreviewError::DirectUnavailable)?;
        let (device, service) = self.select(direct, chat_id, url);
        let online = device
            .as_deref()
            .is_some_and(|device| direct.device_online(device));
        let proxy_port = self.inner.preview_proxy_port.load(Ordering::Acquire);
        decide(device, online, service, proxy_port, url)
    }

    /// The owning device and service for `url`: a known preview hostname
    /// resolves itself first; otherwise `localhost:<port>` means the device
    /// hosting `chat_id`. `(None, None)` when the URL is not loopback or the
    /// chat is unknown.
    fn select(
        &self,
        direct: &ViewerPeers,
        chat_id: &str,
        url: &str,
    ) -> (Option<String>, Option<zeron_proto::PreviewService>) {
        if let Some(hostname) = preview_host(url) {
            if let Some(service) = direct.service_for_hostname(hostname) {
                return (Some(service.device_id.clone()), Some(service));
            }
        }
        let Some(port) = zeron_proto::links::web::loopback_port(url) else {
            return (None, None);
        };
        let Ok(device) = self.chat_host(chat_id) else {
            return (None, None);
        };
        let service = direct.service_for(&device, port, Some(chat_id));
        (Some(device), service)
    }
}

/// The error, or the target, of a rewrite — every input already resolved, so
/// the decision order is testable: unknown device/URL ⇒ [`PreviewError::NoService`];
/// device not in the room ⇒ [`PreviewError::DeviceOffline`]; no service at the
/// port ⇒ `NoService`; no proxy bound ⇒ [`PreviewError::DirectUnavailable`].
fn decide(
    device: Option<String>,
    online: bool,
    service: Option<zeron_proto::PreviewService>,
    proxy_port: u16,
    url: &str,
) -> Result<PreviewTarget, PreviewError> {
    if device.is_none() {
        return Err(PreviewError::NoService);
    }
    if !online {
        return Err(PreviewError::DeviceOffline);
    }
    let service = service.ok_or(PreviewError::NoService)?;
    if proxy_port == 0 {
        return Err(PreviewError::DirectUnavailable);
    }
    Ok(PreviewTarget {
        proxy_port,
        url: rewrite(url, &service.hostname, proxy_port),
        hostname: service.hostname,
    })
}

/// The URL's authority host when it is a preview name
/// (`<device>.<project>.localhost`) — userinfo, port and a trailing dot
/// dropped; `None` for anything else.
fn preview_host(url: &str) -> Option<&str> {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = match authority.rsplit_once('@') {
        Some((_, host)) => host,
        None => authority,
    };
    let host = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next()?
    } else {
        host.split(':').next()?
    };
    let host = host.trim_end_matches('.');
    let lowercase = host.to_ascii_lowercase();
    zeron_preview::catalog::valid_hostname(&lowercase).then_some(host)
}

/// `http://<hostname>:<proxy_port>` + the path, query and fragment of `url`
/// (its loopback authority — host, port, any userinfo — is dropped).
fn rewrite(url: &str, hostname: &str, proxy_port: u16) -> String {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let path = match rest.find(|c| c == '/' || c == '?' || c == '#') {
        Some(at) => &rest[at..],
        None => "",
    };
    format!("http://{hostname}:{proxy_port}{path}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ClientConfig, Credentials, DemoOptions};
    use crate::events::NullListener;
    use std::sync::Arc;

    fn demo_client() -> (Client, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let config = ClientConfig::new("https://edge.invalid", dir.path());
        let client = Client::new(
            config,
            Credentials::Demo(DemoOptions::default()),
            Arc::new(NullListener),
        )
        .unwrap();
        (client, dir)
    }

    fn service() -> zeron_proto::PreviewService {
        zeron_proto::PreviewService {
            id: "svc".into(),
            project_id: "project".into(),
            project_name: "my-app".into(),
            project_cwd: "/work/my-app".into(),
            device_id: "laptop".into(),
            device_name: "MacBook".into(),
            hostname: "macbook.my-app.localhost".into(),
            name: "Vite".into(),
            port: 3000,
            pid: 1,
            cwd: "/work/my-app".into(),
            started_at: 1,
            zeron_owned: true,
            chat_id: Some("chat".into()),
            process: "node vite".into(),
        }
    }

    // ── decide: every branch, in decision order ─────────────────────────────

    #[test]
    fn an_unknown_device_or_url_is_no_service() {
        assert_eq!(
            decide(None, false, None, 4199, "http://localhost:3000/"),
            Err(PreviewError::NoService)
        );
        // … and it outranks every other outcome.
        assert_eq!(
            decide(None, true, Some(service()), 4199, "http://localhost:3000/"),
            Err(PreviewError::NoService)
        );
    }

    #[test]
    fn an_offline_device_is_device_offline() {
        assert_eq!(
            decide(Some("laptop".into()), false, Some(service()), 4199, "http://localhost:3000/"),
            Err(PreviewError::DeviceOffline)
        );
        // Offline outranks a missing service and a missing proxy.
        assert_eq!(
            decide(Some("laptop".into()), false, None, 0, "http://localhost:3000/"),
            Err(PreviewError::DeviceOffline)
        );
    }

    #[test]
    fn nothing_on_the_port_is_no_service() {
        assert_eq!(
            decide(Some("laptop".into()), true, None, 4199, "http://localhost:3000/"),
            Err(PreviewError::NoService)
        );
        // … even with the proxy up.
        assert_eq!(
            decide(Some("laptop".into()), true, None, 4199, "x"),
            Err(PreviewError::NoService)
        );
    }

    #[test]
    fn an_unbound_proxy_is_direct_unavailable() {
        assert_eq!(
            decide(Some("laptop".into()), true, Some(service()), 0, "http://localhost:3000/"),
            Err(PreviewError::DirectUnavailable)
        );
    }

    #[test]
    fn everything_present_rewrites_to_the_preview_host() {
        assert_eq!(
            decide(
                Some("laptop".into()),
                true,
                Some(service()),
                4199,
                "http://localhost:3000/docs?a=1#top"
            ),
            Ok(PreviewTarget {
                proxy_port: 4199,
                url: "http://macbook.my-app.localhost:4199/docs?a=1#top".into(),
                hostname: "macbook.my-app.localhost".into(),
            })
        );
    }

    // ── preview_host ────────────────────────────────────────────────────────

    #[test]
    fn preview_host_accepts_only_three_label_localhost_names() {
        assert_eq!(
            preview_host("http://macbook.my-app.localhost:7331/x"),
            Some("macbook.my-app.localhost")
        );
        assert_eq!(
            preview_host("http://macbook.my-app.localhost./"),
            Some("macbook.my-app.localhost")
        );
        assert_eq!(
            preview_host("https://MacBook.My-App.localhost"),
            Some("MacBook.My-App.localhost")
        );
        for url in [
            "http://localhost:3000",
            "http://127.0.0.1:3000",
            "http://a.b.c.localhost",
            "http://foo.localhost.evil.test",
            "http://a..localhost/",
        ] {
            assert_eq!(preview_host(url), None, "{url}");
        }
    }

    // ── rewrite ─────────────────────────────────────────────────────────────

    #[test]
    fn the_target_keeps_the_original_path_query_and_fragment() {
        assert_eq!(
            rewrite("http://localhost:3000/docs?a=1#top", "macbook.my-app.localhost", 4199),
            "http://macbook.my-app.localhost:4199/docs?a=1#top"
        );
        assert_eq!(
            rewrite("http://127.0.0.1:8080", "macbook.my-app.localhost", 4199),
            "http://macbook.my-app.localhost:4199"
        );
        assert_eq!(
            rewrite("http://[::1]:3000/", "macbook.my-app.localhost", 4199),
            "http://macbook.my-app.localhost:4199/"
        );
    }

    // ── Client::preview_target without direct peers (demo) ──────────────────

    #[test]
    fn without_direct_connections_the_target_is_unavailable() {
        // Demo mode never joins preview signaling: no direct peers at all.
        let (client, _dir) = demo_client();
        assert_eq!(
            client.preview_target("any-chat", "http://localhost:3000/"),
            Err(PreviewError::DirectUnavailable)
        );
        assert_eq!(
            client.preview_target("any-chat", "https://example.com:3000/x"),
            Err(PreviewError::DirectUnavailable)
        );
    }
}
