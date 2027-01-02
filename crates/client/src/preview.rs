
use std::sync::atomic::Ordering;

use zeron_preview::viewer::ViewerPeers;

use crate::client::Client;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PreviewError {
    #[error("no service of the device listens on that port")]
    NoService,
    #[error("the device hosting the chat is offline")]
    DeviceOffline,
    #[error("the direct path or the local preview proxy is unavailable")]
    DirectUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewTarget {
    pub proxy_port: u16,
    pub url: String,
    pub hostname: String,
}

impl Client {
    pub fn preview_network_failures(&self) -> u64 {
        self.inner.preview_network_failures.load(Ordering::Relaxed)
    }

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


    #[test]
    fn an_unknown_device_or_url_is_no_service() {
        assert_eq!(
            decide(None, false, None, 4199, "http://localhost:3000/"),
            Err(PreviewError::NoService)
        );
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


    #[test]
    fn without_direct_connections_the_target_is_unavailable() {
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
