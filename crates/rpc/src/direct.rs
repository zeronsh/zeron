use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, rustls};
use tokio_tungstenite::tungstenite::{
    Error as WebSocketError,
    client::IntoClientRequest,
    handshake::server::{ErrorResponse, Request, Response},
    http::{HeaderValue, StatusCode, header},
};
use tokio_tungstenite::{Connector, accept_hdr_async_with_config, connect_async_tls_with_config};
use tokio_util::sync::CancellationToken;

use crate::{RpcClient, RpcError, RpcService, ipc_auth, methods};

pub const CAPABILITY: &str = "direct-rpc-v1";
pub const ISSUE_TOKEN: &str = "IssueDirectToken";
pub const REVOKE_TOKEN: &str = "RevokeDirectToken";

const DIAL_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONNECTIONS: usize = 32;
const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;

type TokenHash = [u8; 32];

struct Credential {
    hash: TokenHash,
    revoked: CancellationToken,
}

impl Credential {
    fn new(hash: TokenHash) -> Self {
        Self {
            hash,
            revoked: CancellationToken::new(),
        }
    }
}

pub struct Access {
    path: PathBuf,
    current: Mutex<Option<Credential>>,
}

impl Access {
    pub fn load(path: PathBuf) -> Result<Self> {
        let current = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => {
                ensure!(
                    metadata.is_file() && metadata.len() <= 65,
                    "invalid direct verifier file"
                );
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    ensure!(
                        metadata.permissions().mode() & 0o077 == 0,
                        "direct verifier must be private (0600)"
                    );
                }
                let mut hash = TokenHash::default();
                let encoded = std::fs::read_to_string(&path).context("read direct verifier")?;
                hex::decode_to_slice(encoded.trim_end(), &mut hash)
                    .context("invalid direct verifier")?;
                Some(Credential::new(hash))
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err).context("inspect direct verifier"),
        };
        Ok(Self {
            path,
            current: Mutex::new(current),
        })
    }

    pub fn issue(&self) -> Result<String> {
        let token = ipc_auth::generate_token().context("generate direct access token")?;
        let hash = Sha256::digest(token.as_bytes()).into();
        let mut current = self.current.lock().unwrap();
        ipc_auth::write_token(&self.path, &hex::encode(hash)).context("store direct verifier")?;
        if let Some(previous) = current.replace(Credential::new(hash)) {
            previous.revoked.cancel();
        }
        Ok(token)
    }

    pub fn revoke(&self) -> Result<()> {
        let mut current = self.current.lock().unwrap();
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err).context("delete direct verifier"),
        }
        if let Some(previous) = current.take() {
            previous.revoked.cancel();
        }
        Ok(())
    }

    fn authorize(&self, request: &Request) -> Option<CancellationToken> {
        let token =
            ipc_auth::strip_bearer(request.headers().get(header::AUTHORIZATION)?.as_bytes())?;
        if token.len() != 64 {
            return None;
        }
        let hash: TokenHash = Sha256::digest(token).into();
        let current = self.current.lock().unwrap();
        let credential = current.as_ref()?;
        bool::from(credential.hash.ct_eq(&hash)).then(|| credential.revoked.clone())
    }
}

pub struct Listener {
    listener: TcpListener,
    tls: TlsAcceptor,
}

impl Listener {
    pub async fn bind(addr: SocketAddr, cert: &Path, key: &Path) -> Result<Self> {
        let tls = server_tls(cert, key)?;
        let listener = TcpListener::bind(addr)
            .await
            .with_context(|| format!("bind direct RPC on {addr}"))?;
        tracing::info!(address = %listener.local_addr()?, "direct RPC listening over TLS");
        Ok(Self { listener, tls })
    }

    pub async fn serve(
        self,
        access: Arc<Access>,
        service: Arc<dyn RpcService>,
        stop: CancellationToken,
    ) {
        serve(self.listener, self.tls, access, service, stop).await;
    }
}

fn server_tls(cert: &Path, key: &Path) -> Result<TlsAcceptor> {
    let certs = CertificateDer::pem_file_iter(cert)
        .context("open direct TLS certificate")?
        .collect::<Result<Vec<_>, _>>()
        .context("read direct TLS certificate chain")?;
    let key = PrivateKeyDer::from_pem_file(key).context("read direct TLS private key")?;
    let config = rustls::ServerConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .context("configure direct TLS identity")?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

async fn serve(
    listener: TcpListener,
    tls: TlsAcceptor,
    access: Arc<Access>,
    service: Arc<dyn RpcService>,
    stop: CancellationToken,
) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => break,
            _ = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                match accepted {
                    Ok((socket, _)) => {
                        connections.spawn(serve_socket(socket, tls.clone(), access.clone(), service.clone(), stop.clone()));
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "direct RPC accept failed");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        }
    }
    while connections.join_next().await.is_some() {}
}

async fn serve_socket(
    socket: TcpStream,
    tls: TlsAcceptor,
    access: Arc<Access>,
    service: Arc<dyn RpcService>,
    stop: CancellationToken,
) {
    let mut revoked = None;
    let handshake = async {
        socket.set_nodelay(true)?;
        let socket = tls.accept(socket).await?;
        let mut config = crate::ws::config();
        config.max_message_size = Some(MAX_REQUEST_BYTES);
        config.max_frame_size = Some(MAX_REQUEST_BYTES);
        let accept = |request: &Request, response: Response| {
            if request.headers().contains_key(header::ORIGIN)
                || request
                    .uri()
                    .path_and_query()
                    .is_none_or(|path| path.as_str() != "/")
            {
                return Err(refuse(StatusCode::FORBIDDEN));
            }
            revoked = access.authorize(request);
            if revoked.is_none() {
                return Err(refuse(StatusCode::UNAUTHORIZED));
            }
            Ok(response)
        };
        accept_hdr_async_with_config(socket, accept, Some(config)).await
    };
    let websocket = tokio::select! {
        () = stop.cancelled() => return,
        result = timeout(DIAL_TIMEOUT, handshake) => match result {
            Ok(Ok(websocket)) => websocket,
            Ok(Err(err)) => {
                tracing::debug!(error = %err, "direct RPC handshake failed");
                return;
            }
            Err(_) => return,
        },
    };
    if let Some(revoked) = revoked {
        let session = Arc::new(Session {
            service,
            stop,
            revoked,
        });
        let connection = session.clone();
        crate::server::serve_websocket(
            websocket,
            session,
            async move { connection.closed().await },
        )
        .await;
    }
}

struct Session {
    service: Arc<dyn RpcService>,
    stop: CancellationToken,
    revoked: CancellationToken,
}

impl Session {
    async fn closed(&self) {
        tokio::select! {
            () = self.stop.cancelled() => {},
            () = self.revoked.cancelled() => {},
        }
    }
}

#[async_trait::async_trait]
impl RpcService for Session {
    async fn handle(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<crate::RpcReply, RpcError> {
        // Frames already queued in serve_connection can outlive the socket.
        tokio::select! {
            biased;
            () = self.closed() => Err(RpcError::Closed),
            reply = self.service.handle(method, params) => reply,
        }
    }
}

fn refuse(status: StatusCode) -> ErrorResponse {
    let mut response = ErrorResponse::new(None);
    *response.status_mut() = status;
    response
}

fn crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub enum Trust<'a> {
    WebPki,
    ConfirmedCertificate { pem: &'a [u8], sha256: [u8; 32] },
}

impl Trust<'_> {
    fn connector(&self) -> Result<Option<Connector>> {
        let Self::ConfirmedCertificate { pem, sha256 } = self else {
            return Ok(None);
        };
        let cert = CertificateDer::from_pem_slice(pem).context("read direct trust certificate")?;
        let fingerprint: [u8; 32] = Sha256::digest(cert.as_ref()).into();
        ensure!(
            &fingerprint == sha256,
            "direct TLS certificate fingerprint mismatch"
        );
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(cert)
            .context("invalid direct trust certificate")?;
        let config = rustls::ClientConfig::builder_with_provider(crypto_provider())
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Some(Connector::Rustls(Arc::new(config))))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("direct RPC requires a wss:// host and port, without URL credentials or parameters")]
    Address,
    #[error("invalid direct access token")]
    Token,
    #[error("direct TLS trust configuration: {0}")]
    Trust(#[source] anyhow::Error),
    #[error("direct RPC rejected the access token")]
    Unauthorized,
    #[error("remote Engine does not support {CAPABILITY}; update the remote Engine")]
    Incompatible,
    #[error("direct RPC connection timed out")]
    Timeout,
    #[error("direct RPC connection failed: {0}")]
    Handshake(#[source] WebSocketError),
    #[error("direct EngineInfo failed: {0}")]
    EngineInfo(#[source] RpcError),
}

pub async fn connect(
    endpoint: &str,
    token: &str,
    trust: Trust<'_>,
) -> Result<RpcClient, ConnectError> {
    if !endpoint.starts_with("wss://") || endpoint.contains(['@', '?', '#']) {
        return Err(ConnectError::Address);
    }
    let mut request = endpoint
        .into_client_request()
        .map_err(|_| ConnectError::Address)?;
    if request.uri().port_u16().is_none() || request.uri().path() != "/" {
        return Err(ConnectError::Address);
    }
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ConnectError::Token);
    }
    let mut value =
        HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| ConnectError::Token)?;
    value.set_sensitive(true);
    request.headers_mut().insert(header::AUTHORIZATION, value);
    let connector = trust.connector().map_err(ConnectError::Trust)?;
    let (socket, _) = timeout(
        DIAL_TIMEOUT,
        connect_async_tls_with_config(request, Some(crate::ws::config()), true, connector),
    )
    .await
    .map_err(|_| ConnectError::Timeout)?
    .map_err(|err| match err {
        WebSocketError::Http(ref response) if response.status() == StatusCode::UNAUTHORIZED => {
            ConnectError::Unauthorized
        }
        _ => ConnectError::Handshake(err),
    })?;
    let client = crate::client::from_websocket(socket, endpoint.to_owned());
    let info: zeron_proto::EngineInfo = timeout(
        DIAL_TIMEOUT,
        client.call_as(methods::ENGINE_INFO, serde_json::json!({})),
    )
    .await
    .map_err(|_| ConnectError::Timeout)?
    .map_err(ConnectError::EngineInfo)?;
    if !info.supports(CAPABILITY) {
        return Err(ConnectError::Incompatible);
    }
    Ok(client)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RpcReply;
    use serde_json::{Value, json};

    struct LegacyEngine;

    #[async_trait::async_trait]
    impl RpcService for LegacyEngine {
        async fn handle(&self, method: &str, _: Value) -> Result<RpcReply, RpcError> {
            assert_eq!(method, methods::ENGINE_INFO);
            RpcReply::value(&json!({ "deviceId": "legacy", "workspaceScope": "local" }))
        }
    }

    #[tokio::test]
    async fn direct_upgrade_requires_authentication_and_client_checks_identity_and_version() {
        let dir = tempfile::tempdir().unwrap();
        let pair = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        let cert = dir.path().join("cert.pem");
        let key = dir.path().join("key.pem");
        let pem = pair.cert.pem();
        std::fs::write(&cert, &pem).unwrap();
        std::fs::write(&key, pair.signing_key.serialize_pem()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let endpoint = format!("wss://127.0.0.1:{port}");
        let access = Arc::new(Access::load(dir.path().join("verifier")).unwrap());
        let token = access.issue().unwrap();
        let stop = CancellationToken::new();
        let server = tokio::spawn(serve(
            listener,
            server_tls(&cert, &key).unwrap(),
            access,
            Arc::new(LegacyEngine),
            stop.clone(),
        ));
        let sha256 = Sha256::digest(pair.cert.der().as_ref()).into();
        let trust = || Trust::ConfirmedCertificate {
            pem: pem.as_bytes(),
            sha256,
        };

        let missing = connect_async_tls_with_config(
            endpoint.as_str(),
            None,
            true,
            trust().connector().unwrap(),
        )
        .await;
        assert!(
            matches!(missing, Err(WebSocketError::Http(response)) if response.status() == StatusCode::UNAUTHORIZED)
        );
        let mut browser = endpoint.as_str().into_client_request().unwrap();
        browser.headers_mut().insert(
            header::ORIGIN,
            HeaderValue::from_static("https://localhost"),
        );
        browser.headers_mut().insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        let blocked =
            connect_async_tls_with_config(browser, None, true, trust().connector().unwrap()).await;
        assert!(
            matches!(blocked, Err(WebSocketError::Http(response)) if response.status() == StatusCode::FORBIDDEN)
        );
        assert!(matches!(
            connect(&endpoint, &token, Trust::WebPki).await,
            Err(ConnectError::Handshake(_))
        ));
        assert!(matches!(
            connect(&format!("wss://localhost:{port}"), &token, trust()).await,
            Err(ConnectError::Handshake(_))
        ));
        let unconfirmed = Trust::ConfirmedCertificate {
            pem: pem.as_bytes(),
            sha256: [0; 32],
        };
        assert!(matches!(
            connect(&endpoint, &token, unconfirmed).await,
            Err(ConnectError::Trust(_))
        ));
        for endpoint in [
            format!("ws://127.0.0.1:{port}"),
            format!("{endpoint}?token=test"),
        ] {
            assert!(matches!(
                connect(&endpoint, &token, trust()).await,
                Err(ConnectError::Address)
            ));
        }
        assert!(matches!(
            connect(&endpoint, &token, trust()).await,
            Err(ConnectError::Incompatible)
        ));
        stop.cancel();
        server.await.unwrap();
    }
}
