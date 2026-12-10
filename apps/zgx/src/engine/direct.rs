use std::fs;
use std::io::Write;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::rpc::{DialError, Stream};

pub const DIRECT_CAPABILITY: &str = "direct-rpc-v1";
const HOSTS_FILE: &str = "direct-hosts.json";
const CREDENTIALS_DIR: &str = "direct-credentials";
const KEYCHAIN_SERVICE: &str = "sh.zeron.direct";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const INFO_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_WS_MESSAGE: usize = 256 << 20;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirectHost {
    pub id: String,
    pub name: String,
    pub address: String,
    pub credential_ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_cert_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_device_id: Option<String>,
}

impl DirectHost {
    pub fn trust(&self) -> Result<Trust, String> {
        match (&self.tls_cert_pem, &self.tls_fingerprint) {
            (None, None) => Ok(Trust::WebPki),
            (Some(pem), Some(fp)) => Ok(Trust::ConfirmedCertificate {
                pem: pem.clone(),
                fingerprint: normalize_fingerprint(fp)?,
            }),
            _ => Err("Supply both the server TLS certificate PEM and its confirmed SHA-256 fingerprint.".into()),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Trust {
    WebPki,
    ConfirmedCertificate { pem: String, fingerprint: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEngineInfo {
    pub version: String,
    pub device_id: String,
    pub device_name: Option<String>,
    pub platform: Option<String>,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InspectedCertificate {
    pub pem: String,
    pub fingerprint: String,
    pub fingerprint_display: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HostRuntimeState {
    pub status: String,
    pub error: Option<String>,
    pub version: Option<String>,
    pub compatible: Option<bool>,
    pub device_id: Option<String>,
}

pub fn normalize_address(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a host address and port (for example 100.64.0.1:27655).".into());
    }
    let with_scheme = if let Some(rest) = trimmed.strip_prefix("wss://") {
        format!("wss://{rest}")
    } else if trimmed.contains("://") {
        return Err("Remote Engine connections require TLS (use host:port or wss://host:port).".into());
    } else {
        format!("wss://{trimmed}")
    };
    let parsed = url::Url::parse(&with_scheme).map_err(|_| "Enter a valid host and port.".to_owned())?;
    if parsed.scheme() != "wss" {
        return Err("Remote Engine connections require wss://.".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Do not embed credentials in the host address.".into());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("Host address must not include query parameters or fragments.".into());
    }
    if !matches!(parsed.path(), "" | "/") {
        return Err("Host address must be host:port without a path.".into());
    }
    let host = parsed.host_str().ok_or_else(|| "Host address is missing a hostname or IP.".to_owned())?;
    let authority = with_scheme
        .strip_prefix("wss://")
        .unwrap_or("")
        .trim_end_matches('/');
    let port = parsed
        .port()
        .or_else(|| authority.ends_with(":443").then_some(443))
        .filter(|&p| p != 0)
        .ok_or_else(|| "Specify a nonzero port (for example :27655).".to_owned())?;
    Ok(format!("wss://{host}:{port}"))
}

pub fn validate_token(raw: &str) -> Result<String, String> {
    let token = raw.trim();
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Access token must be the 64-character hex token printed by `zeron-engine direct-token issue`.".into());
    }
    Ok(token.to_ascii_lowercase())
}

pub fn normalize_fingerprint(raw: &str) -> Result<String, String> {
    let hex_only: String = raw
        .chars()
        .filter(|c| !matches!(c, ':' | ' ' | '\t' | '\r' | '\n' | '-'))
        .collect();
    if hex_only.len() != 64 || !hex_only.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("TLS SHA-256 fingerprint must be 64 hex characters.".into());
    }
    Ok(hex_only.to_ascii_lowercase())
}

pub fn format_fingerprint(hex_fp: &str) -> String {
    let upper = hex_fp.to_ascii_uppercase();
    upper
        .as_bytes()
        .chunks(2)
        .filter_map(|pair| std::str::from_utf8(pair).ok())
        .collect::<Vec<_>>()
        .join(":")
}

pub fn parse_and_fingerprint_pem(pem: &str) -> Result<(Vec<CertificateDer<'static>>, String), String> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "Invalid TLS certificate PEM.".to_owned())?;
    let leaf = certs.first().ok_or_else(|| "TLS certificate PEM contains no certificates.".to_owned())?;
    let digest = Sha256::digest(leaf.as_ref());
    Ok((certs, hex::encode(digest)))
}

fn der_to_pem(der: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in encoded.as_bytes().chunks(64) {
        if let Ok(line) = std::str::from_utf8(chunk) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

pub fn new_host_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let digest = Sha256::digest(format!("{now}:{seq}:{}", std::process::id()).as_bytes());
    hex::encode(&digest[..8])
}

#[derive(Debug, Clone)]
pub struct HostStore {
    path: PathBuf,
}

impl HostStore {
    pub fn in_data_dir(data_dir: &Path) -> Self {
        Self { path: data_dir.join(HOSTS_FILE) }
    }

    pub fn list(&self) -> Result<Vec<DirectHost>, String> {
        let raw = match fs::read_to_string(&self.path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(format!("Failed to read {}: {err}", self.path.display())),
        };
        serde_json::from_str::<Vec<DirectHost>>(&raw)
            .map_err(|err| format!("Failed to parse {}: {err}", self.path.display()))
    }

    pub fn get(&self, id: &str) -> Result<Option<DirectHost>, String> {
        Ok(self.list()?.into_iter().find(|h| h.id == id))
    }

    pub fn upsert(&self, host: DirectHost) -> Result<Vec<DirectHost>, String> {
        let mut hosts = self.list()?;
        if let Some(existing) = hosts.iter_mut().find(|h| h.id == host.id) {
            *existing = host;
        } else {
            hosts.push(host);
        }
        self.save(&hosts)?;
        Ok(hosts)
    }

    pub fn remove(&self, id: &str) -> Result<(Option<DirectHost>, Vec<DirectHost>), String> {
        let mut hosts = self.list()?;
        let removed = hosts.iter().position(|h| h.id == id).map(|idx| hosts.remove(idx));
        self.save(&hosts)?;
        Ok((removed, hosts))
    }

    pub fn update_device_id(&self, id: &str, device_id: &str) -> Result<(), String> {
        let mut hosts = self.list()?;
        let Some(host) = hosts.iter_mut().find(|h| h.id == id) else {
            return Ok(());
        };
        if host.last_device_id.as_deref() == Some(device_id) {
            return Ok(());
        }
        host.last_device_id = Some(device_id.to_owned());
        self.save(&hosts)
    }

    fn save(&self, hosts: &[DirectHost]) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(hosts).map_err(|e| e.to_string())?;
        write_private_atomic(&self.path, &json)
    }
}

#[derive(Debug, Clone)]
pub struct CredentialStore {
    dir: PathBuf,
    use_system: bool,
}

impl CredentialStore {
    pub fn in_data_dir(data_dir: &Path) -> Self {
        let use_system = std::env::var("ZERON_CREDENTIAL_BACKEND").as_deref() != Ok("file");
        Self { dir: data_dir.join(CREDENTIALS_DIR), use_system }
    }

    #[cfg(test)]
    pub fn file_only(data_dir: &Path) -> Self {
        Self { dir: data_dir.join(CREDENTIALS_DIR), use_system: false }
    }

    pub fn store(&self, cred_ref: &str, token: &str) -> Result<(), String> {
        validate_cred_ref(cred_ref)?;
        let token = validate_token(token)?;
        if self.use_system && self.store_system(cred_ref, &token) {
            // Remove any stale local fallback copy once persisted in the OS keychain.
            let _ = fs::remove_file(self.file_path(cred_ref));
            return Ok(());
        }
        write_private_atomic(&self.file_path(cred_ref), token.as_bytes())
    }

    pub fn load(&self, cred_ref: &str) -> Result<Option<String>, String> {
        validate_cred_ref(cred_ref)?;
        if self.use_system
            && let Some(token) = self.load_system(cred_ref)
        {
            return Ok(Some(token));
        }
        let path = self.file_path(cred_ref);
        match fs::read_to_string(&path) {
            Ok(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(trimmed.to_owned()))
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!("Could not read saved host credential: {err}")),
        }
    }

    pub fn delete(&self, cred_ref: &str) -> Result<(), String> {
        validate_cred_ref(cred_ref)?;
        if self.use_system {
            self.delete_system(cred_ref);
        }
        let path = self.file_path(cred_ref);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("Could not remove saved host credential: {err}")),
        }
    }

    fn file_path(&self, cred_ref: &str) -> PathBuf {
        self.dir.join(format!("{cred_ref}.token"))
    }

    #[cfg(target_os = "macos")]
    fn store_system(&self, cred_ref: &str, token: &str) -> bool {
        use std::process::{Command, Stdio};
        // Pass via `security -i` stdin so the token never appears in process arguments.
        let Ok(mut child) = Command::new("/usr/bin/security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let line = format!(
                "add-generic-password -U -s {KEYCHAIN_SERVICE} -a {cred_ref} -w {token}\n"
            );
            if stdin.write_all(line.as_bytes()).is_err() {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
        child.wait().is_ok_and(|s| s.success())
    }

    #[cfg(target_os = "macos")]
    fn load_system(&self, cred_ref: &str) -> Option<String> {
        let out = std::process::Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-a", cred_ref, "-w"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let token = String::from_utf8(out.stdout).ok()?.trim().to_owned();
        (!token.is_empty()).then_some(token)
    }

    #[cfg(target_os = "macos")]
    fn delete_system(&self, cred_ref: &str) {
        let _ = std::process::Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", KEYCHAIN_SERVICE, "-a", cred_ref])
            .status();
    }

    #[cfg(target_os = "linux")]
    fn store_system(&self, cred_ref: &str, token: &str) -> bool {
        use std::process::{Command, Stdio};
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return false;
        }
        // Clear any existing entry first so rotated tokens never leave stale duplicates behind.
        self.delete_system(cred_ref);
        let Ok(mut child) = Command::new("secret-tool")
            .args(["store", "--label", "Zeron Direct Engine", "service", KEYCHAIN_SERVICE, "account", cred_ref])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take()
            && stdin.write_all(token.as_bytes()).is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        child.wait().is_ok_and(|s| s.success())
    }

    #[cfg(target_os = "linux")]
    fn load_system(&self, cred_ref: &str) -> Option<String> {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return None;
        }
        let out = std::process::Command::new("secret-tool")
            .args(["lookup", "service", KEYCHAIN_SERVICE, "account", cred_ref])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let token = String::from_utf8(out.stdout).ok()?.trim().to_owned();
        (!token.is_empty()).then_some(token)
    }

    #[cfg(target_os = "linux")]
    fn delete_system(&self, cred_ref: &str) {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return;
        }
        let _ = std::process::Command::new("secret-tool")
            .args(["clear", "service", KEYCHAIN_SERVICE, "account", cred_ref])
            .status();
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn store_system(&self, _cred_ref: &str, _token: &str) -> bool {
        false
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn load_system(&self, _cred_ref: &str) -> Option<String> {
        None
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn delete_system(&self, _cred_ref: &str) {}
}

fn validate_cred_ref(cred_ref: &str) -> Result<(), String> {
    if cred_ref.is_empty()
        || cred_ref.len() > 80
        || !cred_ref
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("Invalid credential reference.".into());
    }
    Ok(())
}

fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let tmp = path.with_extension(format!("tmp.{}", new_host_id()));
    let write_res: std::io::Result<()> = (|| {
        #[cfg(unix)]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?
        };
        #[cfg(not(unix))]
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err.to_string());
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

fn ring_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

#[derive(Debug)]
struct ConfirmedCertVerifier {
    pinned_leaf: CertificateDer<'static>,
    ca_verifier: Arc<dyn ServerCertVerifier>,
    algs: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for ConfirmedCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        if end_entity.as_ref() == self.pinned_leaf.as_ref() {
            return Ok(ServerCertVerified::assertion());
        }
        self.ca_verifier.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        )
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

fn build_tls_config(trust: &Trust) -> Result<Arc<ClientConfig>, String> {
    let provider = ring_provider();
    match trust {
        Trust::WebPki => {
            let mut roots = RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| format!("TLS configuration error: {e}"))?
                .with_root_certificates(roots)
                .with_no_client_auth();
            Ok(Arc::new(config))
        }
        Trust::ConfirmedCertificate { pem, fingerprint } => {
            let expected = normalize_fingerprint(fingerprint)?;
            let (certs, actual) = parse_and_fingerprint_pem(pem)?;
            if actual != expected {
                return Err("TLS certificate SHA-256 fingerprint does not match the confirmed fingerprint.".into());
            }
            let pinned_leaf = certs
                .first()
                .cloned()
                .ok_or_else(|| "Confirmed TLS certificate PEM is empty.".to_owned())?;
            let mut roots = RootCertStore::empty();
            for cert in certs {
                roots
                    .add(cert)
                    .map_err(|e| format!("Invalid confirmed TLS certificate: {e}"))?;
            }
            let ca_verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(
                Arc::new(roots),
                provider.clone(),
            )
            .build()
            .map_err(|e| format!("Invalid confirmed TLS verifier: {e}"))?;
            let verifier = Arc::new(ConfirmedCertVerifier {
                pinned_leaf,
                ca_verifier,
                algs: provider.signature_verification_algorithms,
            });
            let config = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| format!("TLS configuration error: {e}"))?
                .dangerous()
                .with_custom_certificate_verifier(verifier)
                .with_no_client_auth();
            Ok(Arc::new(config))
        }
    }
}

fn parse_endpoint(address: &str) -> Result<(String, String, u16, ServerName<'static>), String> {
    let normalized = normalize_address(address)?;
    let parsed = url::Url::parse(&normalized).map_err(|_| "Invalid host address.".to_owned())?;
    let host = parsed.host_str().ok_or_else(|| "Missing hostname.".to_owned())?.to_owned();
    let port = parsed
        .port_or_known_default()
        .filter(|&p| p != 0)
        .ok_or_else(|| "Missing port.".to_owned())?;
    let host_unbracketed = host.trim_start_matches('[').trim_end_matches(']').to_owned();
    let server_name = ServerName::try_from(host_unbracketed.clone())
        .map_err(|_| format!("Invalid TLS host name `{host_unbracketed}`."))?;
    Ok((normalized, host_unbracketed, port, server_name))
}

fn connect_tcp(host: &str, port: u16, timeout: Duration) -> Result<TcpStream, DialError> {
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| DialError::Other(format!("Could not resolve `{host}`: {e}")))?
        .collect();
    if addrs.is_empty() {
        return Err(DialError::Other(format!("Could not resolve `{host}`.")));
    }
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                let _ = stream.set_read_timeout(Some(timeout));
                let _ = stream.set_write_timeout(Some(timeout));
                return Ok(stream);
            }
            Err(err) => last_err = Some(err),
        }
    }
    match last_err {
        Some(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::TimedOut
            ) =>
        {
            Err(DialError::Refused)
        }
        Some(err) => Err(DialError::Other(err.to_string())),
        None => Err(DialError::Refused),
    }
}

pub fn dial_wss(
    address: &str,
    token: &str,
    trust: &Trust,
    expected_device_id: Option<&str>,
) -> Result<(tungstenite::WebSocket<Stream>, RemoteEngineInfo), DialError> {
    use tungstenite::client::IntoClientRequest;

    let (normalized, host, port, server_name) =
        parse_endpoint(address).map_err(DialError::Other)?;
    let token = validate_token(token).map_err(|_| DialError::Unauthorized)?;
    let tls_config = build_tls_config(trust).map_err(DialError::Tls)?;
    let tcp = connect_tcp(&host, port, CONNECT_TIMEOUT)?;

    let mut conn = ClientConnection::new(tls_config, server_name)
        .map_err(|e| DialError::Tls(format!("TLS setup failed: {e}")))?;
    let mut tls_stream = rustls::StreamOwned::new(conn, tcp);
    // Complete TLS handshake before sending the WebSocket upgrade request + Bearer token.
    while tls_stream.conn.is_handshaking() {
        tls_stream.conn.complete_io(&mut tls_stream.sock).map_err(|err| {
            DialError::Tls(describe_tls_io_error(&err))
        })?;
    }
    conn = tls_stream.conn;
    let tcp = tls_stream.sock;
    let stream = Stream::Tls(Box::new(rustls::StreamOwned::new(conn, tcp)));

    let mut request = normalized
        .into_client_request()
        .map_err(|e| DialError::Other(e.to_string()))?;
    let auth_header = tungstenite::http::HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| DialError::Unauthorized)?;
    request
        .headers_mut()
        .insert(tungstenite::http::header::AUTHORIZATION, auth_header);

    let ws_config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_MESSAGE))
        .max_frame_size(Some(MAX_WS_MESSAGE));
    let (mut socket, _) = match tungstenite::client::client_with_config(request, stream, Some(ws_config)) {
        Ok(pair) => pair,
        Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response)))
            if response.status().as_u16() == 401 =>
        {
            return Err(DialError::Unauthorized);
        }
        Err(error) => return Err(DialError::Other(error.to_string())),
    };

    let info = verify_engine_compatibility(&mut socket, expected_device_id, INFO_TIMEOUT)?;
    Ok((socket, info))
}

fn describe_tls_io_error(err: &std::io::Error) -> String {
    let text = err.to_string();
    if text.contains("UnknownIssuer") || text.contains("unknown issuer") || text.contains("InvalidCertificate") {
        format!("Untrusted server certificate ({text}). Inspect and confirm its SHA-256 fingerprint to trust a self-signed certificate.")
    } else if text.contains("NotValidForName") {
        format!("Server certificate does not match this host address ({text}).")
    } else {
        format!("TLS handshake failed: {text}")
    }
}

fn verify_engine_compatibility(
    socket: &mut tungstenite::WebSocket<Stream>,
    expected_device_id: Option<&str>,
    within: Duration,
) -> Result<RemoteEngineInfo, DialError> {
    let _ = socket.get_mut().set_read_timeout(Some(within));
    let req = json!({ "id": 0, "method": "EngineInfo", "params": {} }).to_string();
    socket
        .send(tungstenite::Message::text(req))
        .map_err(|e| DialError::Other(e.to_string()))?;
    let deadline = std::time::Instant::now() + within;
    while std::time::Instant::now() < deadline {
        match socket.read() {
            Ok(tungstenite::Message::Text(text)) => {
                for line in text.as_str().lines().filter(|l| !l.trim().is_empty()) {
                    let Ok(frame) = serde_json::from_str::<Value>(line) else {
                        continue;
                    };
                    if frame.get("id").and_then(Value::as_u64) != Some(0) {
                        continue;
                    }
                    if let Some(err) = frame.get("err").and_then(Value::as_str) {
                        let _ = socket.close(None);
                        return Err(DialError::Other(err.to_owned()));
                    }
                    let ok = &frame["ok"];
                    let capabilities: Vec<String> = ok["capabilities"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect();
                    let version = ok["version"].as_str().unwrap_or("unknown").to_owned();
                    let device_id = ok["deviceId"].as_str().unwrap_or_default().to_owned();
                    let device_name = ok["deviceName"].as_str().map(str::to_owned);
                    let platform = ok["platform"].as_str().map(str::to_owned);
                    if !capabilities.iter().any(|c| c == DIRECT_CAPABILITY) {
                        let _ = socket.close(None);
                        return Err(DialError::Incompatible(format!(
                            "Remote Engine (v{version}) does not support `{DIRECT_CAPABILITY}`. Update the remote Engine or client."
                        )));
                    }
                    if let Some(expected) = expected_device_id
                        && !expected.is_empty()
                        && !device_id.is_empty()
                        && expected != device_id
                    {
                        let _ = socket.close(None);
                        return Err(DialError::Other(
                            "Remote Engine device identity changed unexpectedly. Verify the host address and reconnect.".into(),
                        ));
                    }
                    return Ok(RemoteEngineInfo {
                        version,
                        device_id,
                        device_name,
                        platform,
                        capabilities,
                    });
                }
            }
            Ok(tungstenite::Message::Close(_)) => return Err(DialError::Other("closed".into())),
            Ok(_) => {}
            Err(err) => return Err(DialError::Other(err.to_string())),
        }
    }
    let _ = socket.close(None);
    Err(DialError::Other("Remote Engine did not respond to EngineInfo in time.".into()))
}

pub fn probe_host(
    address: &str,
    token: &str,
    trust: &Trust,
) -> Result<RemoteEngineInfo, String> {
    let (mut socket, info) = dial_wss(address, token, trust, None).map_err(|e| e.describe())?;
    let _ = socket.close(None);
    let _ = socket.flush();
    Ok(info)
}

#[derive(Debug)]
struct CertCaptureVerifier {
    captured: Arc<Mutex<Option<Vec<u8>>>>,
}

impl ServerCertVerifier for CertCaptureVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        *self.captured.lock().unwrap() = Some(end_entity.as_ref().to_vec());
        // Always abort immediately after capturing the leaf certificate so no application data is ever sent.
        Err(TlsError::General("certificate captured for user confirmation".into()))
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Err(TlsError::General("inspection only".into()))
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Err(TlsError::General("inspection only".into()))
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        ring_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Fetches the server's presented leaf TLS certificate and SHA-256 fingerprint for explicit user confirmation.
/// Never sends any access token or RPC bytes.
pub fn inspect_server_certificate(address: &str) -> Result<InspectedCertificate, String> {
    let (_normalized, host, port, server_name) = parse_endpoint(address)?;
    let captured = Arc::new(Mutex::new(None));
    let verifier = Arc::new(CertCaptureVerifier { captured: captured.clone() });
    let config = ClientConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();

    let mut tcp = connect_tcp(&host, port, CONNECT_TIMEOUT).map_err(|e| e.describe())?;
    let mut conn = ClientConnection::new(Arc::new(config), server_name)
        .map_err(|e| format!("TLS setup failed: {e}"))?;
    let _ = conn.complete_io(&mut tcp);
    let der = captured
        .lock()
        .unwrap()
        .take()
        .ok_or_else(|| "Server did not present a TLS certificate.".to_owned())?;
    let fingerprint = hex::encode(Sha256::digest(&der));
    let fingerprint_display = format_fingerprint(&fingerprint);
    let pem = der_to_pem(&der);
    Ok(InspectedCertificate { pem, fingerprint, fingerprint_display })
}

pub fn load_host_credentials(
    data_dir: &Path,
    host_id: &str,
) -> Result<(DirectHost, String, Trust), String> {
    let hosts = HostStore::in_data_dir(data_dir);
    let host = hosts
        .get(host_id)?
        .ok_or_else(|| format!("Remote host `{host_id}` was not found."))?;
    let trust = host.trust()?;
    let creds = CredentialStore::in_data_dir(data_dir);
    let token = creds
        .load(&host.credential_ref)?
        .ok_or_else(|| format!("No access token is saved for host `{}`.", host.name))?;
    Ok((host, token, trust))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_normalization_handles_ipv4_ipv6_dns_and_rejects_insecure_schemes() {
        assert_eq!(normalize_address("192.168.1.100:27655").unwrap(), "wss://192.168.1.100:27655");
        assert_eq!(normalize_address("100.64.0.1:27655").unwrap(), "wss://100.64.0.1:27655");
        assert_eq!(normalize_address("nas.example.ts.net:27655").unwrap(), "wss://nas.example.ts.net:27655");
        assert_eq!(normalize_address("[::1]:27655").unwrap(), "wss://[::1]:27655");
        assert_eq!(normalize_address("wss://box.local:9443").unwrap(), "wss://box.local:9443");
        assert_eq!(normalize_address("wss://proxy.example.com:443").unwrap(), "wss://proxy.example.com:443");
        assert_eq!(normalize_address("proxy.example.com:443").unwrap(), "wss://proxy.example.com:443");
        assert_eq!(normalize_address("[::1]:443").unwrap(), "wss://[::1]:443");
        let (_, host, port, _) = parse_endpoint("wss://proxy.example.com:443").unwrap();
        assert_eq!((host.as_str(), port), ("proxy.example.com", 443));

        assert!(normalize_address("ws://192.168.1.100:27655").is_err());
        assert!(normalize_address("http://192.168.1.100:27655").is_err());
        assert!(normalize_address("wss://user:pass@192.168.1.100:27655").is_err());
        assert!(normalize_address("wss://192.168.1.100:27655?token=abc").is_err());
        assert!(normalize_address("192.168.1.100").is_err());
        assert!(normalize_address("192.168.1.100:0").is_err());
    }

    #[test]
    fn host_and_credential_stores_persist_separately_without_leaking_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let hosts = HostStore::in_data_dir(dir.path());
        let creds = CredentialStore::file_only(dir.path());
        let token = "a".repeat(64);
        let host = DirectHost {
            id: "nas-1".into(),
            name: "Home NAS".into(),
            address: "wss://100.64.0.10:27655".into(),
            credential_ref: "host-nas-1".into(),
            tls_cert_pem: None,
            tls_fingerprint: None,
            last_device_id: None,
        };
        creds.store(&host.credential_ref, &token).unwrap();
        hosts.upsert(host.clone()).unwrap();

        let hosts_raw = fs::read_to_string(dir.path().join(HOSTS_FILE)).unwrap();
        assert!(!hosts_raw.contains(&token), "token must never be saved inside direct-hosts.json");
        assert_eq!(hosts.get("nas-1").unwrap().unwrap(), host);
        assert_eq!(creds.load(&host.credential_ref).unwrap().as_deref(), Some(token.as_str()));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join(CREDENTIALS_DIR).join("host-nas-1.token"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        creds.delete(&host.credential_ref).unwrap();
        assert_eq!(creds.load(&host.credential_ref).unwrap(), None);
        let (removed, remaining) = hosts.remove("nas-1").unwrap();
        assert_eq!(removed.unwrap().id, "nas-1");
        assert!(remaining.is_empty());

        // Corrupted direct-hosts.json must fail rather than being overwritten with an empty list.
        fs::write(dir.path().join(HOSTS_FILE), "{corrupted json").unwrap();
        assert!(hosts.list().is_err());
        assert!(hosts.upsert(host).is_err());
        assert_eq!(fs::read_to_string(dir.path().join(HOSTS_FILE)).unwrap(), "{corrupted json");
    }

    #[test]
    fn fingerprint_normalization_and_formatting() {
        let raw = "aa:bb:cc:dd:ee:ff:00:11:22:33:44:55:66:77:88:99:aa:bb:cc:dd:ee:ff:00:11:22:33:44:55:66:77:88:99";
        let norm = normalize_fingerprint(raw).unwrap();
        assert_eq!(norm.len(), 64);
        assert!(format_fingerprint(&norm).starts_with("AA:BB:CC:DD"));
        assert!(normalize_fingerprint("short").is_err());
    }

    fn generate_test_self_signed_cert() -> (String, String, Vec<CertificateDer<'static>>, rustls::pki_types::PrivateKeyDer<'static>) {
        use rustls::pki_types::{PrivateKeyDer, pem::PemObject};

        let dir = tempfile::tempdir().unwrap();
        let cert_path = dir.path().join("cert.pem");
        let key_path = dir.path().join("key.pem");
        let cfg_path = dir.path().join("openssl.cnf");
        fs::write(
            &cfg_path,
            "[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n\
             [dn]\nCN=127.0.0.1\n\
             [ext]\nbasicConstraints=CA:TRUE\nkeyUsage=digitalSignature,keyCertSign\n\
             extendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1,DNS:localhost\n",
        )
        .unwrap();
        let status = std::process::Command::new("openssl")
            .args([
                "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
                "-nodes", "-days", "2",
                "-keyout", key_path.to_str().unwrap(),
                "-out", cert_path.to_str().unwrap(),
                "-config", cfg_path.to_str().unwrap(),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("openssl must be available for TLS tests");
        assert!(status.success(), "openssl cert generation failed");

        let cert_pem = fs::read_to_string(&cert_path).unwrap();
        let key_pem = fs::read_to_string(&key_path).unwrap();
        let certs: Vec<CertificateDer<'static>> =
            CertificateDer::pem_slice_iter(cert_pem.as_bytes()).map(|r| r.unwrap()).collect();
        let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).unwrap();
        let fp = hex::encode(Sha256::digest(certs[0].as_ref()));
        (cert_pem, fp, certs, key)
    }

    fn spawn_mock_wss_engine(
        certs: Vec<CertificateDer<'static>>,
        key: rustls::pki_types::PrivateKeyDer<'static>,
        expected_token: String,
        device_id: String,
        capabilities: Vec<String>,
        max_conns: usize,
    ) -> (u16, Arc<std::sync::atomic::AtomicUsize>, std::thread::JoinHandle<()>) {
        let server_cfg = Arc::new(
            rustls::ServerConfig::builder_with_provider(ring_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(certs, key)
                .unwrap(),
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let authed_http_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits = authed_http_hits.clone();

        let handle = std::thread::spawn(move || {
            for _ in 0..max_conns {
                let Ok((tcp, _)) = listener.accept() else { break };
                let _ = tcp.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = tcp.set_write_timeout(Some(Duration::from_secs(5)));
                let mut conn = rustls::ServerConnection::new(server_cfg.clone()).unwrap();
                let mut stream = rustls::StreamOwned::new(conn, tcp);
                let mut handshake_ok = true;
                while stream.conn.is_handshaking() {
                    if stream.conn.complete_io(&mut stream.sock).is_err() {
                        handshake_ok = false;
                        break;
                    }
                }
                if !handshake_ok {
                    continue;
                }
                conn = stream.conn;
                let tcp = stream.sock;
                let tls = rustls::StreamOwned::new(conn, tcp);
                let token_clone = expected_token.clone();
                let hits_clone = hits.clone();
                let ws = tungstenite::accept_hdr(
                    tls,
                    move |req: &tungstenite::handshake::server::Request,
                          resp: tungstenite::handshake::server::Response| {
                        hits_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let expected_hdr = format!("Bearer {token_clone}");
                        let actual = req
                            .headers()
                            .get("authorization")
                            .and_then(|v| v.to_str().ok());
                        if actual != Some(expected_hdr.as_str()) {
                            let err = tungstenite::http::Response::builder()
                                .status(401)
                                .body(Some("Unauthorized".into()))
                                .unwrap();
                            return Err(err);
                        }
                        Ok(resp)
                    },
                );
                let Ok(mut ws) = ws else { continue };
                while let Ok(msg) = ws.read() {
                    let tungstenite::Message::Text(text) = msg else { continue };
                    let Ok(req) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
                        continue;
                    };
                    let id = req.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
                    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
                    match method {
                        "EngineInfo" => {
                            let reply = json!({
                                "id": id,
                                "ok": {
                                    "deviceId": device_id,
                                    "version": "0.3.29-direct-test",
                                    "capabilities": capabilities,
                                }
                            });
                            let _ = ws.send(tungstenite::Message::text(reply.to_string()));
                        }
                        "Echo" => {
                            let reply = json!({
                                "id": id,
                                "ok": { "echo": req.get("params").cloned().unwrap_or_default() }
                            });
                            let _ = ws.send(tungstenite::Message::text(reply.to_string()));
                        }
                        "WatchDemo" => {
                            let ev1 = json!({ "id": id, "item": { "seq": 1, "msg": "hello-wss" } });
                            let _ = ws.send(tungstenite::Message::text(ev1.to_string()));
                            let done = json!({ "id": id, "done": true });
                            let _ = ws.send(tungstenite::Message::text(done.to_string()));
                        }
                        _ => {
                            let reply = json!({
                                "id": id,
                                "err": format!("unknown method: {method}")
                            });
                            let _ = ws.send(tungstenite::Message::text(reply.to_string()));
                        }
                    }
                }
            }
        });

        (port, authed_http_hits, handle)
    }

    #[test]
    fn desktop_wss_enforces_tls_certificate_auth_capabilities_and_rpc_streaming() {
        let (cert_pem, fp, certs, key) = generate_test_self_signed_cert();
        let token = "b".repeat(64);
        let wrong_token = "c".repeat(64);
        let (port, http_hits, server) = spawn_mock_wss_engine(
            certs.clone(),
            key.clone_key(),
            token.clone(),
            "dev-remote-a".into(),
            vec![DIRECT_CAPABILITY.into()],
            6,
        );
        let addr = format!("wss://127.0.0.1:{port}");

        // 1. Default WebPKI rejects self-signed cert before any HTTP upgrade or token is sent.
        let err = dial_wss(&addr, &token, &Trust::WebPki, None).unwrap_err();
        assert!(matches!(err, DialError::Tls(_)), "expected Tls error, got {err:?}");
        assert_eq!(
            http_hits.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "token/HTTP request must never be sent before TLS verification succeeds"
        );

        // 2. Inspecting the certificate captures the PEM & SHA-256 without sending any HTTP request.
        let inspected = inspect_server_certificate(&addr).unwrap();
        assert_eq!(inspected.fingerprint, fp);
        assert_eq!(
            http_hits.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "inspect_server_certificate must abort TLS before sending HTTP bytes"
        );

        // 3. Mismatched confirmed fingerprint fails before opening a socket.
        let bad_trust = Trust::ConfirmedCertificate {
            pem: inspected.pem.clone(),
            fingerprint: "0".repeat(64),
        };
        assert!(matches!(
            dial_wss(&addr, &token, &bad_trust, None),
            Err(DialError::Tls(_))
        ));

        let good_trust = Trust::ConfirmedCertificate {
            pem: cert_pem,
            fingerprint: fp.clone(),
        };

        // 4. Wrong token is rejected with Unauthorized.
        let auth_err = dial_wss(&addr, &wrong_token, &good_trust, None).unwrap_err();
        assert!(matches!(auth_err, DialError::Unauthorized), "got {auth_err:?}");

        // 5. Expected device_id mismatch is rejected.
        let dev_err = dial_wss(&addr, &token, &good_trust, Some("dev-other")).unwrap_err();
        assert!(
            matches!(dev_err, DialError::Other(ref msg) if msg.contains("identity changed")),
            "got {dev_err:?}"
        );

        // 6. Confirmed cert + valid token succeeds on probe_host AND rpc::connect_direct (call + watch).
        let info = probe_host(&addr, &token, &good_trust).unwrap();
        assert_eq!(info.device_id, "dev-remote-a");
        assert!(info.capabilities.iter().any(|c| c == DIRECT_CAPABILITY));

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async {
            let (rpc, info) = crate::engine::rpc::connect_direct(
                addr.clone(),
                token.clone(),
                good_trust.clone(),
                Some("dev-remote-a".into()),
            )
            .await
            .unwrap();
            assert_eq!(info.device_id, "dev-remote-a");

            let rpc_pump = rpc.clone();
            let pump_task = tokio::task::spawn_local(async move {
                let _ = rpc_pump.pump().await;
            });

            let echoed = rpc.call("Echo", json!({ "k": "v" })).await.unwrap();
            assert_eq!(echoed["echo"]["k"], "v");

            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let _watch = rpc.watch("WatchDemo", json!({}), move |ev| {
                let _ = tx.send(ev);
            });
            let first = tokio::time::timeout(Duration::from_secs(3), rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(first["msg"], "hello-wss");
            rpc.close();
            let _ = tokio::time::timeout(Duration::from_secs(2), pump_task).await;
        });

        let _ = server.join();

        // 7. Missing direct-rpc-v1 capability is rejected as Incompatible.
        let (port2, _, server2) = spawn_mock_wss_engine(
            certs,
            key,
            token.clone(),
            "dev-legacy".into(),
            vec![],
            1,
        );
        let cap_err = dial_wss(&format!("wss://127.0.0.1:{port2}"), &token, &good_trust, None).unwrap_err();
        assert!(matches!(cap_err, DialError::Incompatible(_)), "got {cap_err:?}");
        let _ = server2.join();
    }
}
