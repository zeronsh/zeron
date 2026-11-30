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
/// byte stream is piped verbatim once the server answers 101; a tunnel
/// that ends, or a stream that dies before the response head, counts as a
/// network failure when a counter is supplied and the direct link itself is
/// down by then (see [`LinkFailures`]).
async fn forward<I: Io + 'static>(
    mut request: Request<Incoming>,
    upgrade: bool,
    host: &str,
    service: &PreviewService,
    stream: I,
    lifecycle: impl std::future::Future<Output = ()> + Send + 'static,
    failures: Option<LinkFailures>,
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
            // No response head: a network failure only if the direct link
            // itself is down (a dev server that hangs up is not one).
            if let Some(failures) = &failures {
                failures.note();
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
                    let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(browser), &mut TokioIo::new(server)).await;
                    // The tunnel ended: a network failure only if the link died under it.
                    if let Some(failures) = failures {
                        failures.note();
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
    async fn open(&self, device: &str, service: &str, websocket: bool)
    -> Result<Opened, OpenError>;
}

/// Whether the direct link under a stream is down — what separates a network
/// failure from the service on the far end simply not answering.
pub type LinkProbe = Arc<dyn Fn() -> bool + Send + Sync>;

/// The direct link (one mux) a stream rides: a process-unique, increasing
/// `id` and a probe of whether it is down.
#[derive(Clone)]
pub struct Link {
    pub id: u64,
    pub down: LinkProbe,
}

/// An opened service stream, with the link it rides.
pub struct Opened {
    pub io: BoxIo,
    pub link: Link,
}

/// Why a stream could not be opened. `network` is set when the direct path
/// could not be established or died (pairing/connect failure, mux closed);
/// it is clear when the far device answered that the service is gone or the
/// open timed out on a healthy link. `link` is the dead link when there was
/// one to blame (a failed connect has none).
pub struct OpenError {
    pub network: bool,
    pub link: Option<u64>,
    pub error: anyhow::Error,
}

#[async_trait::async_trait]
impl ServiceOpener for Peers {
    async fn open(
        &self,
        device: &str,
        service: &str,
        websocket: bool,
    ) -> Result<Opened, OpenError> {
        let mux = Peers::connect(self, device)
            .await
            .map_err(|error| OpenError {
                network: true,
                link: None,
                error,
            })?;
        match mux.open(service, websocket).await {
            Ok(stream) => {
                let probe = mux.clone();
                Ok(Opened {
                    io: Box::new(stream),
                    link: Link {
                        id: mux.id(),
                        down: Arc::new(move || probe.is_closed()),
                    },
                })
            }
            Err(error) => Err(OpenError {
                network: mux.is_closed(),
                link: Some(mux.id()),
                error,
            }),
        }
    }
}

/// The network-failure count. A failure is counted once per dead link
/// (mux), however many streams or tunnels it took down with it; a failed
/// connect, which has no link, is counted each time.
struct Ledger {
    counter: Arc<AtomicU64>,
    /// Newest dead link already counted, per device (ids only increase).
    counted: std::sync::Mutex<std::collections::HashMap<String, u64>>,
}

impl Ledger {
    fn connect_failed(&self) {
        self.counter.fetch_add(1, Ordering::Relaxed);
    }

    fn link_died(&self, device: &str, link: u64) {
        let mut counted = self.counted.lock().unwrap();
        if counted.get(device).is_none_or(|last| link > *last) {
            counted.insert(device.to_owned(), link);
            self.counter.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Noted when a stream or tunnel ends badly: counts only if the link under
/// it is down, so a dev server hanging up or a browser leaving never counts
/// as network.
#[derive(Clone)]
struct LinkFailures {
    ledger: Arc<Ledger>,
    device: String,
    link: Link,
}

impl LinkFailures {
    fn note(&self) {
        if (self.link.down)() {
            self.ledger.link_died(&self.device, self.link.id);
        }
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
/// accepted too and reduced to origin-form. The listener itself takes
/// nothing else: an origin-form request (`GET /` + `Host: <preview host>`)
/// is refused, so a web page in the phone's browser can't reach the proxy by
/// fetching `<preview host>:<port>` itself. Inside a CONNECT tunnel the
/// requests must be origin-form with exactly the CONNECT's authority as Host.
/// Either way the target host must name a preview service in the signaling
/// room's catalog, at this proxy's own port — anything else is refused, and
/// no code path here ever connects to a socket of this device: tunnel bytes
/// only cross a direct P2P stream to the hosting device.
///
/// Failures of the direct path (pairing/connect failures, a link that died
/// under a stream or tunnel) are counted in `network_failures`: a local-only
/// diagnostic for the relay/TURN decision (plan §11 — preview has no
/// fallback today), never sent anywhere. Application failures (service gone
/// on the host, dev server not answering, the browser leaving) are not
/// counted.
#[derive(Clone)]
pub struct ViewerProxy(Arc<ViewerInner>);

struct ViewerInner {
    catalog: Catalog,
    opener: Arc<dyn ServiceOpener>,
    stop: CancellationToken,
    ledger: Arc<Ledger>,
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
            ledger: Arc::new(Ledger {
                counter: network_failures,
                counted: Default::default(),
            }),
            port: AtomicU16::new(0),
        }))
    }

    /// Bind 127.0.0.1 on a system-picked port and serve until `stop` cancels
    /// or the accept loop gives up. IPv4 loopback only: the webview is
    /// configured with a literal 127.0.0.1 endpoint. Returns the bound port
    /// and a token that is cancelled when the loop has ended (so the owner
    /// can rebind: iOS may take a backgrounded app's listener away).
    pub async fn serve(&self) -> anyhow::Result<(u16, CancellationToken)> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        self.0.port.store(port, Ordering::Relaxed);
        let slots = Arc::new(tokio::sync::Semaphore::new(64));
        let proxy = self.clone();
        let stop = self.0.stop.clone();
        let ended = CancellationToken::new();
        let loop_ended = ended.clone();
        tokio::spawn(async move {
            let _ended = loop_ended.drop_guard();
            let mut failures = 0u32;
            loop {
                let accepted = tokio::select! { _ = stop.cancelled() => break, result = listener.accept() => result };
                let socket = match accepted {
                    Ok((socket, _)) => {
                        failures = 0;
                        socket
                    }
                    Err(error) => {
                        // EMFILE, ECONNABORTED and friends are transient:
                        // back off and keep serving. A listener that keeps
                        // failing is dead; end so the owner can rebind.
                        failures += 1;
                        let Some(delay) = accept_backoff(failures) else {
                            tracing::warn!(%error, "preview proxy listener failed");
                            break;
                        };
                        tokio::select! { _ = stop.cancelled() => break, _ = tokio::time::sleep(delay) => {} }
                        continue;
                    }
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
        Ok((port, ended))
    }

    /// The listener's own requests: CONNECT, or absolute-form HTTP. Origin-form
    /// is refused — see [`ViewerProxy`].
    async fn request(&self, request: Request<Incoming>) -> anyhow::Result<Response<Body>> {
        if request.method() == hyper::Method::CONNECT {
            return self.connect(request).await;
        }
        if request.uri().scheme_str() != Some("http") || request.uri().authority().is_none() {
            return Ok(bad_request(REFUSED_TEXT));
        }
        let authority = request.uri().authority().expect("checked above");
        // Rebuilt from host and port alone: no userinfo reaches Host or the
        // forwarded headers.
        let host = format!(
            "{}:{}",
            authority.host().to_ascii_lowercase(),
            authority.port_u16().unwrap_or(80)
        );
        self.forward_request(request, host).await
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
        let port = authority.port_u16();
        let host = authority.host().to_ascii_lowercase();
        anyhow::ensure!(
            port == Some(self.0.port.load(Ordering::Relaxed))
                && self.0.catalog.by_hostname(&host).is_some(),
            "unknown preview CONNECT target"
        );
        // Every request in this tunnel must carry exactly this authority.
        let tunnel_host = format!("{host}:{}", port.unwrap_or_default());
        let permit = tunnel_slot()?;
        let upgraded = hyper::upgrade::on(&mut request);
        let proxy = self.clone();
        let stop = self.0.stop.clone();
        tokio::spawn(async move {
            let _permit = permit;
            tokio::select! { _ = stop.cancelled() => {}, _ = async {
                if let Ok(browser) = upgraded.await {
                    let service = hyper::service::service_fn(move |request: Request<Incoming>| {
                        let proxy = proxy.clone();
                        let tunnel_host = tunnel_host.clone();
                        async move {
                            Ok::<_, Infallible>(proxy.tunneled(request, tunnel_host).await)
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

    /// One request inside a CONNECT tunnel: origin-form, Host exactly the
    /// tunnel's authority.
    async fn tunneled(&self, request: Request<Incoming>, tunnel_host: String) -> Response<Body> {
        let matches = request.uri().scheme().is_none()
            && request
                .headers()
                .get(header::HOST)
                .and_then(|h| h.to_str().ok())
                .is_some_and(|h| h.eq_ignore_ascii_case(&tunnel_host));
        if !matches {
            return bad_request("request does not match the CONNECT target");
        }
        self.forward_request(request, tunnel_host)
            .await
            .unwrap_or_else(|e| error(e.to_string()))
    }

    /// One validated proxied request. `host` is the authority it is for
    /// (`<hostname>:<port>`, lowercase); the request is reduced to
    /// origin-form. The host must be a catalog preview service at this
    /// proxy's port.
    async fn forward_request(
        &self,
        mut request: Request<Incoming>,
        host: String,
    ) -> anyhow::Result<Response<Body>> {
        if request.uri().scheme().is_some() {
            let path = request
                .uri()
                .path_and_query()
                .map(|pq| pq.as_str())
                .unwrap_or("/")
                .to_owned();
            *request.uri_mut() = path.parse()?;
        }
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
        let opened = match self
            .0
            .opener
            .open(&service.device_id, &service.id, upgrade)
            .await
        {
            Ok(opened) => opened,
            Err(failure) => {
                if failure.network {
                    match failure.link {
                        Some(link) => self.0.ledger.link_died(&service.device_id, link),
                        None => self.0.ledger.connect_failed(),
                    }
                }
                return Err(failure.error);
            }
        };
        forward(
            request,
            upgrade,
            &host,
            &service,
            opened.io,
            self.0.stop.clone().cancelled_owned(),
            Some(LinkFailures {
                ledger: self.0.ledger.clone(),
                device: service.device_id.clone(),
                link: opened.link,
            }),
        )
        .await
    }
}

/// How long to wait after the `failures`-th consecutive accept error;
/// `None` once the listener has failed too often in a row to be alive.
fn accept_backoff(failures: u32) -> Option<Duration> {
    (failures <= 8).then(|| Duration::from_millis(25 << failures.min(6)))
}

/// The 400 body for a request the listener won't take (origin-form); also
/// how the owner recognises this proxy answering on its port.
pub const REFUSED_TEXT: &str = "preview proxy takes CONNECT or absolute-form requests only";

fn bad_request(message: &'static str) -> Response<Body> {
    let mut response = Response::new(
        Full::new(Bytes::from_static(message.as_bytes()))
            .map_err(|never: Infallible| match never {})
            .boxed_unsync(),
    );
    *response.status_mut() = StatusCode::BAD_REQUEST;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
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
        ) -> Result<Opened, OpenError> {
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
            Ok(Opened {
                io: Box::new(phone_side),
                link: Link {
                    id: 1,
                    down: Arc::new(|| false),
                },
            })
        }
    }

    /// Opening fails; `network` says whether the direct path is to blame.
    struct FailingUpstream {
        network: bool,
    }
    #[async_trait::async_trait]
    impl ServiceOpener for FailingUpstream {
        async fn open(&self, _: &str, _: &str, _: bool) -> Result<Opened, OpenError> {
            Err(OpenError {
                network: self.network,
                link: None,
                error: anyhow::anyhow!("open failed"),
            })
        }
    }

    /// The stream opens, then dies before any response; `link_down` says
    /// whether the direct link died with it or the far end just hung up.
    struct DroppedUpstream {
        link_down: bool,
        /// The id of the link the next streams ride.
        link: Arc<AtomicU64>,
    }
    #[async_trait::async_trait]
    impl ServiceOpener for DroppedUpstream {
        async fn open(&self, _: &str, _: &str, _: bool) -> Result<Opened, OpenError> {
            let (phone_side, upstream_side) = tokio::io::duplex(1 << 10);
            drop(upstream_side);
            let link_down = self.link_down;
            Ok(Opened {
                io: Box::new(phone_side),
                link: Link {
                    id: self.link.load(Ordering::Relaxed),
                    down: Arc::new(move || link_down),
                },
            })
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
        let (port, _ended) = proxy.serve().await.unwrap();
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
        let (port, _ended) = proxy.serve().await.unwrap();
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
        let (port, _ended) = proxy.serve().await.unwrap();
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
        let (port, _ended) = proxy.serve().await.unwrap();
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
        // So is a plain request for a stranger host, tunnel-free (400: the
        // listener takes no origin-form at all).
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
        assert!(body.starts_with("HTTP/1.1 400"), "{body}");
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
        let (port, _ended) = proxy.serve().await.unwrap();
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
        let (port, _ended) = proxy.serve().await.unwrap();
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
        let (proxy, failures, _catalog, _temp) = proxy(Arc::new(FailingUpstream { network: true }));
        let (port, _ended) = proxy.serve().await.unwrap();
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
        let (proxy, failures, _catalog, _temp) = proxy(Arc::new(DroppedUpstream {
            link_down: true,
            link: Arc::new(AtomicU64::new(7)),
        }));
        let (port, _ended) = proxy.serve().await.unwrap();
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

    async fn raw(port: u16, request: String) -> String {
        let mut socket = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut body = String::new();
        socket.read_to_string(&mut body).await.unwrap();
        body
    }

    /// Never opens anything: a refused request must not reach the opener.
    struct NeverOpened;
    #[async_trait::async_trait]
    impl ServiceOpener for NeverOpened {
        async fn open(&self, _: &str, _: &str, _: bool) -> Result<Opened, OpenError> {
            panic!("a refused request reached the opener");
        }
    }

    #[tokio::test]
    async fn origin_form_with_a_known_host_is_refused_at_the_listener() {
        // What a web page in the phone's browser could send by fetching
        // `http://<preview host>:<port>/` itself.
        let (proxy, failures, _catalog, _temp) = proxy(Arc::new(NeverOpened));
        let (port, _ended) = proxy.serve().await.unwrap();
        let body = raw(
            port,
            format!(
                "GET / HTTP/1.1\r\nHost: macbook.my-app.localhost:{port}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert!(body.starts_with("HTTP/1.1 400"), "{body}");
        let mut socket = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        socket
            .write_all(
                format!(
                    "GET /hmr HTTP/1.1\r\nHost: macbook.my-app.localhost:{port}\r\nConnection: upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let head = read_head(&mut socket).await;
        assert!(head.starts_with("HTTP/1.1 400"), "{head}");
        assert_eq!(failures.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn a_tunneled_request_must_carry_the_connect_authority() {
        let (proxy, _failures, catalog, _temp) = proxy(Arc::new(NeverOpened));
        let (port, _ended) = proxy.serve().await.unwrap();
        let mut other = service(3001);
        other.id = "svc2".into();
        other.project_name = "other".into();
        other.hostname = "macbook.other.localhost".into();
        catalog
            .set_remote("laptop", vec![service(3000), other])
            .unwrap();
        for host in [
            format!("macbook.other.localhost:{port}"), // another catalog host
            format!("evil.example:{port}"),
            "macbook.my-app.localhost".to_owned(), // right host, no port
        ] {
            let authority = format!("macbook.my-app.localhost:{port}");
            let mut socket = connect_tunnel(port, &authority).await;
            let head = read_head(&mut socket).await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            socket
                .write_all(
                    format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                )
                .await
                .unwrap();
            let mut body = String::new();
            socket.read_to_string(&mut body).await.unwrap();
            assert!(body.starts_with("HTTP/1.1 400"), "{host}: {body}");
        }
        // Nor may a tunnel carry absolute-form to somewhere else.
        let authority = format!("macbook.my-app.localhost:{port}");
        let mut socket = connect_tunnel(port, &authority).await;
        read_head(&mut socket).await;
        socket
            .write_all(
                format!(
                    "GET http://macbook.other.localhost:{port}/ HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut body = String::new();
        socket.read_to_string(&mut body).await.unwrap();
        assert!(body.starts_with("HTTP/1.1 400"), "{body}");
    }

    #[tokio::test]
    async fn absolute_form_userinfo_never_reaches_the_service_host_header() {
        let (proxy, _failures, _catalog, _temp) = proxy(Arc::new(FakeUpstream));
        let (port, _ended) = proxy.serve().await.unwrap();
        let body = raw(
            port,
            format!(
                "GET http://user:secret@Macbook.My-App.localhost:{port}/docs HTTP/1.1\r\nHost: whatever\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert!(
            body.contains(&format!(
                "upstream-body host=macbook.my-app.localhost:{port}"
            )),
            "{body}"
        );
        assert!(!body.contains("secret"), "{body}");
    }

    #[tokio::test]
    async fn application_failures_are_not_network_failures() {
        // The far device answered that the service is gone.
        let (proxy, failures, _catalog, _temp) =
            proxy(Arc::new(FailingUpstream { network: false }));
        let (port, _ended) = proxy.serve().await.unwrap();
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
        assert_eq!(failures.load(Ordering::Relaxed), 0);

        // The dev server hangs up without answering; the link is healthy.
        let (proxy, failures, _catalog, _temp) = proxy_for_service_on(
            Arc::new(DroppedUpstream {
                link_down: false,
                link: Arc::new(AtomicU64::new(7)),
            }),
            3000,
        );
        let (port, _ended) = proxy.serve().await.unwrap();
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
        assert_eq!(failures.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn the_accept_loop_backs_off_through_transient_errors_then_gives_up() {
        assert!(accept_backoff(1).unwrap() < accept_backoff(4).unwrap());
        assert!(accept_backoff(8).unwrap() <= Duration::from_secs(2));
        assert!(accept_backoff(9).is_none());
    }

    #[tokio::test]
    async fn serve_reports_when_it_ends() {
        let (proxy, _failures, _catalog, _temp) = proxy(Arc::new(FakeUpstream));
        let stop = proxy.0.stop.clone();
        let (_port, ended) = proxy.serve().await.unwrap();
        assert!(!ended.is_cancelled());
        stop.cancel();
        tokio::time::timeout(Duration::from_secs(2), ended.cancelled())
            .await
            .expect("the loop reports its end");
    }

    #[tokio::test]
    async fn one_dead_link_counts_once_however_many_requests_it_took_down() {
        let link = Arc::new(AtomicU64::new(7));
        let (proxy, failures, _catalog, _temp) = proxy(Arc::new(DroppedUpstream {
            link_down: true,
            link: link.clone(),
        }));
        let (port, _ended) = proxy.serve().await.unwrap();
        let authority = format!("macbook.my-app.localhost:{port}");
        let mut socket = connect_tunnel(port, &authority).await;
        read_head(&mut socket).await;
        // Several requests on separate streams, all on the one dead link.
        for _ in 0..5 {
            let mut tunnel = connect_tunnel(port, &authority).await;
            read_head(&mut tunnel).await;
            tunnel
                .write_all(
                    format!("GET / HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                )
                .await
                .unwrap();
            let mut body = String::new();
            tunnel.read_to_string(&mut body).await.unwrap();
            assert!(body.starts_with("HTTP/1.1 502"), "{body}");
        }
        assert_eq!(failures.load(Ordering::Relaxed), 1);
        // The device reconnects (a new link) and that one dies too.
        link.store(8, Ordering::Relaxed);
        let mut tunnel = connect_tunnel(port, &authority).await;
        read_head(&mut tunnel).await;
        tunnel
            .write_all(
                format!("GET / HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut body = String::new();
        tunnel.read_to_string(&mut body).await.unwrap();
        assert_eq!(failures.load(Ordering::Relaxed), 2);
    }
}
