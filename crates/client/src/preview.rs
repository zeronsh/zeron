//! A `localhost:<port>` link in a reply means the loopback of the device
//! hosting the chat — never this device's own (docs/preview-networking.md,
//! plan §16.7). [`Client::preview_target`] rewrites such a URL to the owning
//! device's preview service: the same `<device>.<project>.localhost` name the
//! desktop uses, loaded through the HTTP CONNECT proxy this device runs on
//! 127.0.0.1 (the proxy listener itself is T4a2; see `preview_proxy_port`).

use std::sync::atomic::Ordering;

use crate::client::Client;

/// Why a loopback URL cannot be rewritten for in-app viewing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PreviewError {
    /// No service of the chat's device listens on the URL's port (also: the
    /// URL is not a loopback URL, or the chat is unknown).
    #[error("no service of the device listens on that port")]
    NoService,
    /// The device hosting the chat is not in the preview signaling room, so
    /// no direct connection can reach it.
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
    /// `http://<hostname>:<proxy_port>` plus the original path and query.
    pub url: String,
    /// The service's preview hostname; the webview scopes its proxy
    /// configuration (`matchDomains`) to it.
    pub hostname: String,
}

impl Client {
    /// Rewrite `url` (`http://localhost:<port>/…`) to the preview service of
    /// the device hosting `chat_id`, for the in-app preview webview.
    pub fn preview_target(&self, chat_id: &str, url: &str) -> Result<PreviewTarget, PreviewError> {
        let port = zeron_proto::links::web::loopback_port(url).ok_or(PreviewError::NoService)?;
        let direct = self
            .inner
            .live()
            .and_then(|live| live.direct())
            .ok_or(PreviewError::DirectUnavailable)?;
        let device = self.chat_host(chat_id).map_err(|_| PreviewError::NoService)?;
        if !direct.device_online(&device) {
            return Err(PreviewError::DeviceOffline);
        }
        let service = direct
            .service_for(&device, port, Some(chat_id))
            .ok_or(PreviewError::NoService)?;
        let proxy_port = self.inner.preview_proxy_port.load(Ordering::Acquire);
        if proxy_port == 0 {
            return Err(PreviewError::DirectUnavailable);
        }
        Ok(PreviewTarget {
            proxy_port,
            url: rewrite(url, &service.hostname, proxy_port),
            hostname: service.hostname,
        })
    }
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

    #[test]
    fn a_non_loopback_url_has_no_service() {
        let (client, _dir) = demo_client();
        assert_eq!(
            client.preview_target("any-chat", "https://example.com:3000/x"),
            Err(PreviewError::NoService)
        );
    }

    #[test]
    fn without_direct_connections_the_target_is_unavailable() {
        // Demo mode never joins preview signaling: no direct peers at all.
        let (client, _dir) = demo_client();
        assert_eq!(
            client.preview_target("any-chat", "http://localhost:3000/"),
            Err(PreviewError::DirectUnavailable)
        );
    }

    #[test]
    fn the_target_keeps_the_original_path_and_query() {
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
}
