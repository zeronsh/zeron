//!
//! Two listeners share the forwarding logic below:
//!
//! - the desktop daemon's loopback proxy ([`serve`] + [`Router`]): browsers
//!   navigate to it directly, and macOS WebKit reaches it through a
//!   per-domain CONNECT configuration; its streams come from the local mux
//!   or from peers.
//! - a viewer (phone) proxy ([`ViewerProxy`]): the in-app webview's CONNECT
//!   endpoint on 127.0.0.1. It never opens a socket on its own device —
//!   every tunnel rides a direct P2P stream to the device hosting the
//!   service (plan §14 "Localhost trên mobile", T4a2).
use crate::{
    catalog::Catalog,
    mux::{BoxIo, Io, Mux, Stream},
    peer::Peers,
};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::{
    Request, Response, StatusCode,
    body::Incoming,
    header::{self, HeaderMap, HeaderValue},
};
use hyper_util::rt::TokioIo;
use std::{
    convert::Infallible,
    sync::{
        Arc,
        atomic::{AtomicU16, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use zeron_proto::PreviewService;

type Body = UnsyncBoxBody<Bytes, hyper::Error>;
fn tunnel_slot() -> anyhow::Result<tokio::sync::SemaphorePermit<'static>> {
    static TUNNELS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(128);
    Ok(TUNNELS.try_acquire()?)
}
#[derive(Clone)]
pub struct Router {
    pub catalog: Catalog,
    pub local: Mux,
    pub peers: Peers,
}
impl Router {
    async fn open(&self, device: &str, service: &str, websocket: bool) -> anyhow::Result<Stream> {
        if device == self.catalog.device_id() {
            self.local.open(service, websocket).await
        } else {
            self.peers.open(device, service, websocket).await
        }
    }
    async fn connect_loopback(
        &self,
        mut request: Request<Incoming>,
    ) -> anyhow::Result<Response<Body>> {
        let authority = request
            .uri()
            .authority()
            .ok_or_else(|| anyhow::anyhow!("invalid preview CONNECT"))?;
        let port = self.catalog.snapshot().proxy_port;
        anyhow::ensure!(
            authority.port_u16() == Some(port)
                && self
                    .catalog
                    .by_hostname(&authority.host().to_ascii_lowercase())
                    .is_some(),
            "unknown preview CONNECT target"
        );
        let permit = tunnel_slot()?;
        let lifecycle = self.local.clone();
        let mut socket =
            tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await?;
        let upgrade = hyper::upgrade::on(&mut request);
        tokio::spawn(async move {
            let _permit = permit;
            tokio::select! { _ = lifecycle.closed() => {}, _ = async {
                if let Ok(browser) = upgrade.await {
                    let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(browser), &mut socket).await;
                }
            } => {} }
        });
        Ok(Response::new(empty_body()))
    }
    async fn request(&self, request: Request<Incoming>) -> anyhow::Result<Response<Body>> {
        if request.method() == hyper::Method::CONNECT {
            return self.connect_loopback(request).await;
        }
        anyhow::ensure!(
            request.uri().scheme().is_none(),
            "only origin-form HTTP requests are supported"
        );
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .ok_or_else(|| anyhow::anyhow!("missing preview hostname"))?
            .to_ascii_lowercase();
        let authority: hyper::http::uri::Authority = host.parse()?;
        anyhow::ensure!(
            authority.port_u16().unwrap_or(80) == self.catalog.snapshot().proxy_port,
            "incorrect preview proxy port"
        );
        let service = self.catalog.by_hostname(authority.host()).ok_or_else(|| {
            anyhow::anyhow!(
                "This preview is not running. Start the project's dev server and try again."
            )
        })?;
        let upgrade = websocket_upgrade(request.headers());
        let stream = self.open(&service.device_id, &service.id, upgrade).await?;
        let lifecycle = self.local.clone();
        forward(
            request,
            upgrade,
            &host,
            &service,
            stream,
            async move { lifecycle.closed().await },
            None,
        )
        .await
    }
}

/// The request asks for a WebSocket upgrade (RFC 6455's header pair).
fn websocket_upgrade(headers: &HeaderMap) -> bool {
    headers
        .get(header::UPGRADE)
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
        && connection_has(headers, "upgrade")
}

/// Forward one validated preview request over the service's already-open
/// stream. `host` is the authority exactly as the browser sent it
/// (`<hostname>:<proxy-port>`): Host/Origin stay intact, and redirects to
/// the service's own loopback origin are rewritten back to it. An upgrade's
/// byte stream is piped verbatim once the server answers 101; a copy error
/// there, or a stream that dies before the response head, counts as a
/// network failure when a counter is supplied (the P2P stream broke).
async fn forward<I: Io + 'static>(
    mut request: Request<Incoming>,
    upgrade: bool,
    host: &str,
    service: &PreviewService,
    stream: I,
    lifecycle: impl std::future::Future<Output = ()> + Send + 'static,
    network_failures: Option<Arc<AtomicU64>>,
) -> anyhow::Result<Response<Body>> {
    let tunnel_permit = upgrade.then(tunnel_slot).transpose()?;
    let browser_upgrade = upgrade.then(|| hyper::upgrade::on(&mut request));
    let upstream_host = format!("localhost:{}", service.port);
    let preview_origin = format!("http://{host}");
    // Preserve the browser's origin and authority together. In particular,
    // Next.js Server Actions compare Origin with X-Forwarded-Host; rewriting
    // only Origin to the ephemeral backend would reject valid submissions.
    strip_hop_headers(request.headers_mut(), upgrade);
    request
        .headers_mut()
        .insert(header::HOST, HeaderValue::from_str(host)?);
    request
        .headers_mut()
        .insert("x-forwarded-host", HeaderValue::from_str(host)?);
    request
        .headers_mut()
        .insert("x-forwarded-proto", HeaderValue::from_static("http"));
    // Never pass client-supplied proxy credentials to a project server.
    request.headers_mut().remove(header::PROXY_AUTHORIZATION);
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    let connection = tokio::spawn(async move {
        let _ = connection.with_upgrades().await;
    });
    // Aborting a disconnected browser's pending request tears down its
    // upstream mux stream too, even when no response headers arrive.
    let guard = AbortOnDrop(Some(connection.abort_handle()));
    let mut response = match sender.send_request(request).await {
        Ok(response) => response,
        Err(error) => {
            // The stream died before a response head: the direct path broke.
            if let Some(failures) = &network_failures {
                failures.fetch_add(1, Ordering::Relaxed);
            }
            return Err(error.into());
        }
    };
    if response.status() == StatusCode::SWITCHING_PROTOCOLS {
        anyhow::ensure!(upgrade, "unsolicited server upgrade");
        let server_upgrade = hyper::upgrade::on(&mut response);
        let browser_upgrade = browser_upgrade.unwrap();
        tokio::spawn(async move {
            let _guard = guard;
            let _permit = tunnel_permit;
            tokio::select! { _ = lifecycle => {}, _ = async {
                if let Ok((browser, server)) = tokio::try_join!(browser_upgrade, server_upgrade) {
                    if tokio::io::copy_bidirectional(&mut TokioIo::new(browser), &mut TokioIo::new(server)).await.is_err() {
                        if let Some(failures) = network_failures {
                            failures.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            } => {} }
        });
    } else {
        // The response body's guard aborts the connection on cancellation;
        // it is retained until the last streamed byte is consumed.
        let (mut parts, body) = response.into_parts();
        strip_hop_headers(&mut parts.headers, false);
        rewrite_location(&mut parts.headers, &upstream_host, &preview_origin);
        return Ok(Response::from_parts(
            parts,
            GuardedBody {
                body,
                _guard: guard,
            }
            .boxed_unsync(),
        ));
    }
    strip_hop_headers(response.headers_mut(), true);
    Ok(response.map(BodyExt::boxed_unsync))
}

// ── the viewer device's CONNECT proxy (plan §14, T4a2) ─────────────────────

/// What the viewer proxy opens service streams through: the room's [`Peers`]
/// in production, a fake in tests.
#[async_trait::async_trait]
pub trait ServiceOpener: Send + Sync + 'static {
    async fn open(&self, device: &str, service: &str, websocket: bool) -> anyhow::Result<BoxIo>;
}

#[async_trait::async_trait]
impl ServiceOpener for Peers {
    async fn open(&self, device: &str, service: &str, websocket: bool) -> anyhow::Result<BoxIo> {
        Ok(Box::new(
            Peers::open(self, device, service, websocket).await?,
        ))
    }
}

/// A phone's loopback proxy for its in-app preview webview. It listens on
/// 127.0.0.1 only, on a random port; the webview is configured (iOS
/// `ProxyConfiguration` / Android `ProxyController`) to use it for preview
/// hostnames alone.
///
/// Both CONNECT-proxy clients send CONNECT for those hosts (WebKit's
/// per-domain CONNECT configuration does on macOS/iOS; Chromium does for
/// matched domains); should one send absolute-form HTTP instead, that is
/// accepted too and reduced to origin-form. Either way the target host must
/// name a preview service in the signaling room's catalog, at this proxy's
/// own port — anything else is refused, and no code path here ever connects
/// to a socket of this device: tunnel bytes only cross a direct P2P stream
/// to the hosting device.
///
/// Direct-path failures (pairing/open failures, tunnels cut mid-stream) are
/// counted in `network_failures`: a local-only diagnostic for the relay/TURN
/// decision (plan §11 — preview has no fallback today), never sent anywhere.
#[derive(Clone)]
pub struct ViewerProxy(Arc<ViewerInner>);

struct ViewerInner {
    catalog: Catalog,
    opener: Arc<dyn ServiceOpener>,
    stop: CancellationToken,
    network_failures: Arc<AtomicU64>,
    /// The bound port; 0 until [`ViewerProxy::serve`] binds.
    port: AtomicU16,
}

impl ViewerProxy {
    pub fn new(
        catalog: Catalog,
        opener: Arc<dyn ServiceOpener>,
        stop: CancellationToken,
        network_failures: Arc<AtomicU64>,
    ) -> Self {
        Self(Arc::new(ViewerInner {
            catalog,
            opener,
            stop,
            network_failures,
            port: AtomicU16::new(0),
        }))
    }

    /// Bind 127.0.0.1 on a system-picked port and serve until `stop` cancels.
    /// IPv4 loopback only: the webview is configured with a literal
    /// 127.0.0.1 endpoint. Returns the bound port.
    pub async fn serve(&self) -> anyhow::Result<u16> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        self.0.port.store(port, Ordering::Relaxed);
        let slots = Arc::new(tokio::sync::Semaphore::new(64));
        let proxy = self.clone();
        let stop = self.0.stop.clone();
        tokio::spawn(async move {
            loop {
                let accepted = tokio::select! { _ = stop.cancelled() => break, result = listener.accept() => result };
                let Ok((socket, _)) = accepted else {
                    break;
                };
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    drop(socket);
                    continue;
                };
                let proxy = proxy.clone();
                let stop = stop.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let service = hyper::service::service_fn(move |request| {
                        let proxy = proxy.clone();
                        async move {
                            Ok::<_, Infallible>(
                                proxy
                                    .request(request)
                                    .await
                                    .unwrap_or_else(|e| error(e.to_string())),
                            )
                        }
                    });
                    let mut builder = hyper::server::conn::http1::Builder::new();
                    builder
                        .timer(hyper_util::rt::TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(15));
                    tokio::select! { _ = stop.cancelled() => {}, _ = builder.serve_connection(TokioIo::new(socket), service).with_upgrades() => {} }
                });
            }
        });
        Ok(port)
    }

    async fn request(&self, request: Request<Incoming>) -> anyhow::Result<Response<Body>> {
        if request.method() == hyper::Method::CONNECT {
            return self.connect(request).await;
        }
        self.forward_request(request).await
    }

    /// CONNECT `<preview-hostname>:<this proxy's port>`: validate the target
    /// against the room's catalog, answer 200, then serve the tunneled bytes
    /// as another HTTP connection whose requests each ride a P2P stream.
    /// The tunnel is opaque to us, so WebSocket/HMR traffic passes.
    async fn connect(&self, mut request: Request<Incoming>) -> anyhow::Result<Response<Body>> {
        let authority = request
            .uri()
            .authority()
            .ok_or_else(|| anyhow::anyhow!("invalid preview CONNECT"))?;
        anyhow::ensure!(
            authority.port_u16() == Some(self.0.port.load(Ordering::Relaxed))
                && self
                    .0
                    .catalog
                    .by_hostname(&authority.host().to_ascii_lowercase())
                    .is_some(),
            "unknown preview CONNECT target"
        );
        let permit = tunnel_slot()?;
        let upgraded = hyper::upgrade::on(&mut request);
        let proxy = self.clone();
        let stop = self.0.stop.clone();
        tokio::spawn(async move {
            let _permit = permit;
            tokio::select! { _ = stop.cancelled() => {}, _ = async {
                if let Ok(browser) = upgraded.await {
                    let service = hyper::service::service_fn(move |request| {
                        let proxy = proxy.clone();
                        async move {
                            Ok::<_, Infallible>(
                                proxy.forward_request(request).await.unwrap_or_else(|e| error(e.to_string())),
                            )
                        }
                    });
                    let mut builder = hyper::server::conn::http1::Builder::new();
                    builder.timer(hyper_util::rt::TokioTimer::new()).header_read_timeout(Duration::from_secs(15));
                    let _ = builder.serve_connection(browser, service).with_upgrades().await;
                }
            } => {} }
        });
        Ok(Response::new(empty_body()))
    }

    /// One proxied HTTP request: from a CONNECT tunnel, or sent to this
    /// listener directly (absolute-form reduced to origin-form). The host
    /// must be a catalog preview service at this proxy's port.
    async fn forward_request(
        &self,
        mut request: Request<Incoming>,
    ) -> anyhow::Result<Response<Body>> {
        let absolute = request.uri().scheme().is_some();
        let host = if absolute {
            let authority = request
                .uri()
                .authority()
                .ok_or_else(|| anyhow::anyhow!("invalid preview request"))?
                .as_str()
                .to_ascii_lowercase();
            let path = request
                .uri()
                .path_and_query()
                .map(|pq| pq.as_str())
                .unwrap_or("/")
                .to_owned();
            *request.uri_mut() = path.parse()?;
            authority
        } else {
            request
                .headers()
                .get(header::HOST)
                .and_then(|h| h.to_str().ok())
                .ok_or_else(|| anyhow::anyhow!("missing preview hostname"))?
                .to_ascii_lowercase()
        };
        let authority: hyper::http::uri::Authority = host.parse()?;
        anyhow::ensure!(
            authority.port_u16().unwrap_or(80) == self.0.port.load(Ordering::Relaxed),
            "incorrect preview proxy port"
        );
        let service = self
            .0
            .catalog
            .by_hostname(authority.host())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "This preview is not running. Start the project's dev server and try again."
                )
            })?;
        let upgrade = websocket_upgrade(request.headers());
        let stream = match self
            .0
            .opener
            .open(&service.device_id, &service.id, upgrade)
            .await
        {
            Ok(stream) => stream,
            Err(error) => {
                self.0.network_failures.fetch_add(1, Ordering::Relaxed);
                return Err(error);
            }
        };
        forward(
            request,
            upgrade,
            &host,
            &service,
            stream,
            self.0.stop.clone().cancelled_owned(),
            Some(self.0.network_failures.clone()),
        )
        .await
    }
}

fn empty_body() -> Body {
    Full::new(Bytes::new())
        .map_err(|never: Infallible| match never {})
        .boxed_unsync()
}

struct AbortOnDrop(Option<tokio::task::AbortHandle>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}
struct GuardedBody {
    body: Incoming,
    _guard: AbortOnDrop,
}
impl hyper::body::Body for GuardedBody {
    type Data = Bytes;
    type Error = hyper::Error;
    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
        std::pin::Pin::new(&mut self.body).poll_frame(cx)
    }
    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }
    fn size_hint(&self) -> hyper::body::SizeHint {
        self.body.size_hint()
    }
}
fn connection_has(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|v| v.trim().eq_ignore_ascii_case(token))
}
fn strip_hop_headers(headers: &mut HeaderMap, upgrade: bool) {
    let nominated: Vec<String> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|v| v.trim().to_ascii_lowercase())
        .collect();
    for name in nominated {
        if !(upgrade && name == "upgrade") {
            headers.remove(name);
        }
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-connection",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
    ] {
        headers.remove(name);
    }
    if upgrade {
        headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    } else {
        headers.remove(header::UPGRADE);
    }
}
fn rewrite_location(headers: &mut HeaderMap, upstream: &str, preview: &str) {
    if let Some(value) = headers.get(header::LOCATION).and_then(|v| v.to_str().ok()) {
        let prefix = format!("http://{upstream}");
        if let Some(path) = value.strip_prefix(&prefix).filter(|path| {
            path.is_empty()
                || path.starts_with('/')
                || path.starts_with('?')
                || path.starts_with('#')
        }) {
            if let Ok(value) = HeaderValue::from_str(&format!("{preview}{path}")) {
                headers.insert(header::LOCATION, value);
            }
        }
    }
}
fn error(message: String) -> Response<Body> {
    let mut response = Response::new(
        Full::new(Bytes::from(message))
            .map_err(|never: Infallible| match never {})
            .boxed_unsync(),
    );
    *response.status_mut() = StatusCode::BAD_GATEWAY;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
pub async fn serve(
    router: Router,
    port: u16,
    stop: CancellationToken,
) -> anyhow::Result<(u16, Vec<tokio::task::JoinHandle<()>>)> {
    let v4 = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let port = v4.local_addr()?.port();
    let mut sockets = vec![v4];
    match TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, port)).await {
        Ok(v6) => sockets.push(v6),
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::EAFNOSUPPORT | libc::EPROTONOSUPPORT | libc::EADDRNOTAVAIL)
            ) => {}
        Err(error) => return Err(error.into()),
    }
    let slots = Arc::new(tokio::sync::Semaphore::new(128));
    let mut listeners = Vec::new();
    for listener in sockets {
        let router = router.clone();
        let stop = stop.clone();
        let slots = slots.clone();
        listeners.push(tokio::spawn(async move {
            loop {
                let accepted = tokio::select! { _ = stop.cancelled() => break, result = listener.accept() => result };
                let Ok((socket, _)) = accepted else { break; };
                let Ok(permit) = slots.clone().try_acquire_owned() else { drop(socket); continue; };
                let router = router.clone(); let stop = stop.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let service = hyper::service::service_fn(move |request| {
                        let router = router.clone();
                        async move { Ok::<_, Infallible>(router.request(request).await.unwrap_or_else(|e| error(e.to_string()))) }
                    });
                    let mut builder = hyper::server::conn::http1::Builder::new();
                    builder.timer(hyper_util::rt::TokioTimer::new()).header_read_timeout(Duration::from_secs(15));
                    tokio::select! { _ = stop.cancelled() => {}, _ = builder.serve_connection(TokioIo::new(socket), service).with_upgrades() => {} }
                });
            }
        }));
    }
    Ok((port, listeners))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::service::service_fn;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn service(port: u16) -> PreviewService {
        PreviewService {
            id: "svc".into(),
            project_id: "project".into(),
            project_name: "my-app".into(),
            project_cwd: "/work/my-app".into(),
            device_id: "laptop".into(),
            device_name: "MacBook".into(),
            hostname: "macbook.my-app.localhost".into(),
            name: "Vite".into(),
            port,
            pid: 1,
            cwd: "/work/my-app".into(),
            started_at: 1,
            zeron_owned: true,
            chat_id: Some("chat".into()),
            process: "node vite".into(),
        }
    }

    fn catalog(port: u16) -> (Catalog, tempfile::TempDir) {
        let temp = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(
            temp.path().join("direct-peers.json"),
            "phone".into(),
            "iPhone".into(),
        )
        .unwrap();
        catalog.set_remote("laptop", vec![service(port)]).unwrap();
        (catalog, temp)
    }

    /// Every opened stream is one upstream dev-server HTTP connection.
    struct FakeUpstream;
    #[async_trait::async_trait]
    impl ServiceOpener for FakeUpstream {
        async fn open(
            &self,
            device: &str,
            service: &str,
            _websocket: bool,
        ) -> anyhow::Result<BoxIo> {
            assert_eq!(device, "laptop");
            assert_eq!(service, "svc");
            let (phone_side, upstream_side) = tokio::io::duplex(1 << 16);
            tokio::spawn(async move {
                let service = service_fn(|mut request: Request<Incoming>| async move {
                    if websocket_upgrade(request.headers()) {
                        let upgraded = hyper::upgrade::on(&mut request);
                        tokio::spawn(async move {
                            if let Ok(io) = upgraded.await {
                                // Echo: HMR frames are opaque bytes both ways.
                                let mut io = TokioIo::new(io);
                                let mut buf = [0u8; 4096];
                                while let Ok(n) = io.read(&mut buf).await {
                                    if n == 0 || io.write_all(&buf[..n]).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        });
                        let mut response = Response::new(empty_body());
                        *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
                        response
                            .headers_mut()
                            .insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
                        response
                            .headers_mut()
                            .insert(header::UPGRADE, HeaderValue::from_static("websocket"));
                        return Ok::<_, Infallible>(response);
                    }
                    if request.uri().path() == "/redirect" {
                        let mut response = Response::new(empty_body());
                        *response.status_mut() = StatusCode::FOUND;
                        response.headers_mut().insert(
                            header::LOCATION,
                            HeaderValue::from_static("http://localhost:3000/home"),
                        );
                        return Ok(response);
                    }
                    let echoed_host = request
                        .headers()
                        .get(header::HOST)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_owned();
                    Ok(Response::new(
                        Full::new(Bytes::from(format!("upstream-body host={echoed_host}")))
                            .map_err(|never: Infallible| match never {})
                            .boxed_unsync(),
                    ))
                });
                let mut builder = hyper::server::conn::http1::Builder::new();
                builder.timer(hyper_util::rt::TokioTimer::new());
                let _ = builder
                    .serve_connection(TokioIo::new(upstream_side), service)
                    .with_upgrades()
                    .await;
            });
            Ok(Box::new(phone_side))
        }
    }

    struct FailingUpstream;
    #[async_trait::async_trait]
    impl ServiceOpener for FailingUpstream {
        async fn open(&self, _: &str, _: &str, _: bool) -> anyhow::Result<BoxIo> {
            anyhow::bail!("P2P pairing failed")
        }
    }

    /// The P2P stream opens, then dies before any response.
    struct DroppedUpstream;
    #[async_trait::async_trait]
    impl ServiceOpener for DroppedUpstream {
        async fn open(&self, _: &str, _: &str, _: bool) -> anyhow::Result<BoxIo> {
            let (phone_side, upstream_side) = tokio::io::duplex(1 << 10);
            drop(upstream_side);
            Ok(Box::new(phone_side))
        }
    }

    fn proxy(
        opener: Arc<dyn ServiceOpener>,
    ) -> (ViewerProxy, Arc<AtomicU64>, Catalog, tempfile::TempDir) {
        proxy_for_service_on(opener, 3000)
    }

    fn proxy_for_service_on(
        opener: Arc<dyn ServiceOpener>,
        service_port: u16,
    ) -> (ViewerProxy, Arc<AtomicU64>, Catalog, tempfile::TempDir) {
        let (catalog, temp) = catalog(service_port);
        let failures = Arc::new(AtomicU64::new(0));
        let proxy = ViewerProxy::new(
            catalog.clone(),
            opener,
            CancellationToken::new(),
            failures.clone(),
        );
        (proxy, failures, catalog, temp)
    }

    /// Read one HTTP response head (through the blank line).
    async fn read_head(socket: &mut tokio::net::TcpStream) -> String {
        let mut bytes = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = socket.read(&mut buf).await.unwrap();
            assert!(n > 0, "connection closed before the response head");
            bytes.extend_from_slice(&buf[..n]);
            if bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                return String::from_utf8_lossy(&bytes).into_owned();
            }
        }
    }

    async fn connect_tunnel(port: u16, authority: &str) -> tokio::net::TcpStream {
        let mut socket = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        socket
            .write_all(
                format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n").as_bytes(),
            )
            .await
            .unwrap();
        socket
    }

    #[tokio::test]
    async fn a_connect_tunnel_carries_http_over_the_p2p_stream() {
        let (proxy, _failures, _catalog, _temp) = proxy(Arc::new(FakeUpstream));
        let port = proxy.serve().await.unwrap();
        let authority = format!("macbook.my-app.localhost:{port}");
        let mut socket = connect_tunnel(port, &authority).await;
        let head = read_head(&mut socket).await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        socket
            .write_all(
                format!("GET /docs?a=1 HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut body = String::new();
        socket.read_to_string(&mut body).await.unwrap();
        assert!(body.starts_with("HTTP/1.1 200"), "{body}");
        // Host is preserved as the preview authority the browser sent.
        assert!(
            body.contains(&format!("upstream-body host={authority}")),
            "{body}"
        );
    }

    #[tokio::test]
    async fn a_loopback_redirect_is_rewritten_to_the_preview_host() {
        let (proxy, _failures, _catalog, _temp) = proxy(Arc::new(FakeUpstream));
        let port = proxy.serve().await.unwrap();
        let authority = format!("macbook.my-app.localhost:{port}");
        let mut socket = connect_tunnel(port, &authority).await;
        read_head(&mut socket).await;
        socket
            .write_all(
                format!("GET /redirect HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut body = String::new();
        socket.read_to_string(&mut body).await.unwrap();
        assert!(
            body.contains(&format!("location: http://{authority}/home")),
            "{body}"
        );
    }

    #[tokio::test]
    async fn a_websocket_upgrade_pipes_bytes_both_ways() {
        let (proxy, _failures, _catalog, _temp) = proxy(Arc::new(FakeUpstream));
        let port = proxy.serve().await.unwrap();
        let authority = format!("macbook.my-app.localhost:{port}");
        let mut socket = connect_tunnel(port, &authority).await;
        read_head(&mut socket).await;
        socket
            .write_all(
                format!(
                    "GET /hmr HTTP/1.1\r\nHost: {authority}\r\nConnection: upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let head = read_head(&mut socket).await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        // HMR frames are opaque to the tunnel: any bytes cross unchanged.
        socket.write_all(b"ping-frame").await.unwrap();
        let mut echoed = [0u8; 10];
        socket.read_exact(&mut echoed).await.unwrap();
        assert_eq!(&echoed, b"ping-frame");
    }

    #[tokio::test]
    async fn unknown_hosts_and_wrong_ports_are_refused() {
        let (proxy, _failures, _catalog, _temp) = proxy(Arc::new(FakeUpstream));
        let port = proxy.serve().await.unwrap();
        for authority in [
            format!("evil.example.com:{port}"),
            format!("macbook.my-app.localhost.evil.test:{port}"),
            format!("macbook.unknown.localhost:{port}"),
            format!("localhost:{port}"),
            format!("macbook.my-app.localhost:3000"), // not the proxy's port
        ] {
            let mut socket = connect_tunnel(port, &authority).await;
            let head = read_head(&mut socket).await;
            assert!(head.starts_with("HTTP/1.1 502"), "{authority}: {head}");
        }
        // So is a plain request for a stranger host, tunnel-free.
        let mut socket = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        socket
            .write_all(
                format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut body = String::new();
        socket.read_to_string(&mut body).await.unwrap();
        assert!(body.starts_with("HTTP/1.1 502"), "{body}");
    }

    #[tokio::test]
    async fn the_proxy_never_connects_to_this_devices_own_loopback() {
        // A rogue server on this phone, on the very port the service listens
        // on its host: nothing may ever dial it.
        let rogue = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let rogue_port = rogue.local_addr().unwrap().port();
        let (dialed, mut sightings) = tokio::sync::mpsc::channel(1);
        tokio::spawn(async move {
            while let Ok((socket, _)) = rogue.accept().await {
                let _ = dialed.send(()).await;
                drop(socket);
            }
        });
        let (proxy, _failures, _catalog, _temp) =
            proxy_for_service_on(Arc::new(FakeUpstream), rogue_port);
        let port = proxy.serve().await.unwrap();
        let authority = format!("macbook.my-app.localhost:{port}");
        let mut socket = connect_tunnel(port, &authority).await;
        read_head(&mut socket).await;
        socket
            .write_all(
                format!("GET / HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut body = String::new();
        socket.read_to_string(&mut body).await.unwrap();
        assert!(body.contains("upstream-body"), "{body}");
        assert!(
            sightings.try_recv().is_err(),
            "the phone dialed its own localhost"
        );
    }

    #[tokio::test]
    async fn absolute_form_requests_are_accepted() {
        let (proxy, _failures, _catalog, _temp) = proxy(Arc::new(FakeUpstream));
        let port = proxy.serve().await.unwrap();
        let mut socket = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        socket
            .write_all(
                format!(
                    "GET http://macbook.my-app.localhost:{port}/docs HTTP/1.1\r\nHost: macbook.my-app.localhost:{port}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut body = String::new();
        socket.read_to_string(&mut body).await.unwrap();
        assert!(body.contains("upstream-body"), "{body}");
    }

    #[tokio::test]
    async fn a_pairing_failure_counts_as_a_network_failure() {
        let (proxy, failures, _catalog, _temp) = proxy(Arc::new(FailingUpstream));
        let port = proxy.serve().await.unwrap();
        let authority = format!("macbook.my-app.localhost:{port}");
        let mut socket = connect_tunnel(port, &authority).await;
        read_head(&mut socket).await;
        socket
            .write_all(
                format!("GET / HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut body = String::new();
        socket.read_to_string(&mut body).await.unwrap();
        assert!(body.starts_with("HTTP/1.1 502"), "{body}");
        assert_eq!(failures.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn a_stream_that_dies_before_the_response_counts_as_a_network_failure() {
        let (proxy, failures, _catalog, _temp) = proxy(Arc::new(DroppedUpstream));
        let port = proxy.serve().await.unwrap();
        let authority = format!("macbook.my-app.localhost:{port}");
        let mut socket = connect_tunnel(port, &authority).await;
        read_head(&mut socket).await;
        socket
            .write_all(
                format!("GET / HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut body = String::new();
        socket.read_to_string(&mut body).await.unwrap();
        assert!(body.starts_with("HTTP/1.1 502"), "{body}");
        assert_eq!(failures.load(Ordering::Relaxed), 1);
    }
}
