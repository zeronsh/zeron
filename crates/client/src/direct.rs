use std::sync::{Arc, RwLock, Weak};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use zeron_doc::RegistryDoc;
use zeron_proto::{Chat, Device, EngineInfo, Session, Space};
use zeron_rpc::direct::{self, Trust};
use zeron_rpc::{RpcClient, RpcSubscription, methods};

use crate::client::ClientInner;
use crate::error::{ClientError, Result};
use crate::{read, write};

const DEADLINE: Duration = Duration::from_secs(12);

#[derive(Clone, PartialEq, Eq)]
pub struct DirectHost {
    endpoint: String,
    token: String,
    certificate: Option<(String, [u8; 32])>,
}

impl std::fmt::Debug for DirectHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectHost").finish_non_exhaustive()
    }
}

impl DirectHost {
    pub fn new(endpoint: String, token: String, pem: Option<String>, fingerprint: Option<String>) -> Result<Self> {
        let certificate = match (pem, fingerprint) {
            (None, None) => None,
            (Some(pem), Some(fingerprint)) => {
                let raw: String = fingerprint
                    .chars()
                    .filter(|c| !matches!(c, ':' | '-' | ' ' | '\t' | '\r' | '\n'))
                    .collect();
                if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(ClientError::InvalidArgument("invalid TLS SHA-256 fingerprint".into()));
                }
                let mut bytes = [0; 32];
                for (index, byte) in bytes.iter_mut().enumerate() {
                    *byte = u8::from_str_radix(&raw[2 * index..2 * index + 2], 16)
                        .map_err(|_| ClientError::InvalidArgument("invalid TLS SHA-256 fingerprint".into()))?;
                }
                Some((pem, bytes))
            }
            _ => return Err(ClientError::InvalidArgument("supply both a TLS certificate and its SHA-256 fingerprint".into())),
        };
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ClientError::InvalidArgument("invalid direct access token".into()));
        }
        if !endpoint.starts_with("wss://") || endpoint.contains(['@', '?', '#']) {
            return Err(ClientError::InvalidArgument("enter a wss:// host and port".into()));
        }
        Ok(Self { endpoint, token, certificate })
    }

    async fn connect(&self) -> Result<RpcClient> {
        let trust = self.certificate.as_ref().map_or(Trust::WebPki, |(pem, sha256)| {
            Trust::ConfirmedCertificate { pem: pem.as_bytes(), sha256: *sha256 }
        });
        direct::connect(&self.endpoint, &self.token, trust).await.map_err(|err| match err {
            direct::ConnectError::Unauthorized => ClientError::Auth(err.to_string()),
            direct::ConnectError::Address | direct::ConnectError::Token | direct::ConnectError::Trust(_) => {
                ClientError::InvalidArgument(err.to_string())
            }
            _ => ClientError::Network(err.to_string()),
        })
    }

    pub async fn verify(&self) -> Result<()> {
        self.connect().await.map(|_| ())
    }
}

#[derive(Default)]
pub(crate) struct DirectBackend {
    connection: RwLock<Option<(String, Arc<RpcClient>)>>,
    failure: RwLock<Option<String>>,
}

impl DirectBackend {
    pub(crate) fn connected(&self) -> bool {
        read(&self.connection).is_some()
    }

    pub(crate) fn failure(&self) -> Option<String> {
        read(&self.failure).clone()
    }

    fn rpc(&self, device: &str) -> Result<Arc<RpcClient>> {
        let current = read(&self.connection);
        match current.as_ref() {
            Some((id, rpc)) if id == device => Ok(rpc.clone()),
            _ => Err(ClientError::HostUnavailable("connect to this session's Engine".into())),
        }
    }

    pub(crate) async fn call(&self, device: &str, method: &str, params: Value) -> Result<Value> {
        deadline(self.rpc(device)?.call(method, params)).await
    }

    pub(crate) async fn subscribe(&self, device: &str, method: &str, params: Value) -> Result<RpcSubscription> {
        deadline(self.rpc(device)?.subscribe_checked(method, params)).await
    }

    pub(crate) fn start(inner: &Arc<ClientInner>, host: DirectHost) {
        let cancel = inner.cancel.clone();
        let weak = Arc::downgrade(inner);
        crate::runtime::shared().spawn(async move {
            let mut identity = None;
            let mut retry = Duration::from_secs(1);
            loop {
                let result: Result<()> = tokio::select! {
                    _ = cancel.cancelled() => break,
                    result = follow(&weak, &host, &mut identity, &mut retry) => result,
                };
                let Some(inner) = weak.upgrade() else { break };
                let Some(backend) = inner.direct() else { break };
                *write(&backend.connection) = None;
                *write(&backend.failure) = result.err().map(|err| err.to_string());
                inner.workspace.replace_presence(Default::default());
                inner.recompute_connectivity();
                inner.recompute_workspace();
                drop(inner);
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(retry) => {}
                }
                retry = (retry * 2).min(Duration::from_secs(30));
            }
        });
    }
}

#[derive(Default)]
struct Workspace {
    chats: Vec<Chat>,
    devices: Vec<Device>,
    spaces: Vec<Space>,
    sessions: Vec<Session>,
}

impl Workspace {
    fn publish(&self, inner: &ClientInner, id: &str) -> Result<()> {
        let mut doc = RegistryDoc::new(inner.config.device_id.clone());
        doc.set_local_only(true);
        for device in self.devices.iter().filter(|device| device.id == id) {
            doc.upsert_device(device)?;
        }
        for space in self.spaces.iter().filter(|space| space.device_id == id) {
            doc.upsert_space(space)?;
        }
        for chat in self.chats.iter().filter(|chat| chat.device_id == id) {
            doc.upsert_chat(chat)?;
        }
        for session in self.sessions.iter().filter(|session| session.device_id == id) {
            doc.upsert_session(session)?;
        }
        inner.workspace.replace_registry(doc);
        inner.workspace.set_presence(id, crate::now_ms());
        Ok(())
    }
}

async fn deadline<T>(future: impl std::future::Future<Output = std::result::Result<T, zeron_rpc::RpcError>>) -> Result<T> {
    tokio::time::timeout(DEADLINE, future).await
        .map_err(|_| ClientError::Network("Engine request timed out".into()))?
        .map_err(|err| ClientError::HostError(err.to_string()))
}

async fn next<T: DeserializeOwned>(stream: &mut RpcSubscription) -> Result<T> {
    let value = stream.recv().await.ok_or_else(|| ClientError::Network("Engine disconnected".into()))?;
    serde_json::from_value(value).map_err(|err| ClientError::HostError(err.to_string()))
}

async fn follow(
    weak: &Weak<ClientInner>, host: &DirectHost, identity: &mut Option<String>, retry: &mut Duration,
) -> Result<()> {
    let rpc = Arc::new(host.connect().await?);
    let info: EngineInfo = deadline(rpc.call_as(methods::ENGINE_INFO, json!({}))).await?;
    let id = info.device_id;
    if identity.as_ref().is_some_and(|known| *known != id) {
        return Err(ClientError::Auth("Engine identity changed. Reconnect to the intended host.".into()));
    }
    let (mut chats, mut devices, mut spaces, mut sessions) = tokio::try_join!(
        deadline(rpc.subscribe_checked(methods::WATCH_CHATS, json!({}))),
        deadline(rpc.subscribe_checked(methods::WATCH_DEVICES, json!({}))),
        deadline(rpc.subscribe_checked(methods::WATCH_SPACES, json!({}))),
        deadline(rpc.subscribe_checked(methods::WATCH_SESSIONS, json!({}))),
    )?;
    let mut workspace = tokio::time::timeout(DEADLINE, async {
        let (chats, devices, spaces, sessions) = tokio::try_join!(
            next(&mut chats), next(&mut devices), next(&mut spaces), next(&mut sessions),
        )?;
        Ok::<_, ClientError>(Workspace { chats, devices, spaces, sessions })
    }).await.map_err(|_| ClientError::Network("Engine did not send its workspace".into()))??;
    *identity = Some(id.clone());
    *retry = Duration::from_secs(1);
    let inner = weak.upgrade().ok_or(ClientError::Closed)?;
    let backend = inner.direct().ok_or(ClientError::Closed)?;
    workspace.publish(&inner, &id)?;
    *write(&backend.connection) = Some((id.clone(), rpc));
    *write(&backend.failure) = None;
    inner.direct_ready();
    drop(inner);
    let mut presence = tokio::time::interval(Duration::from_secs(15));
    loop {
        tokio::select! {
            value = next(&mut chats) => workspace.chats = value?,
            value = next(&mut devices) => workspace.devices = value?,
            value = next(&mut spaces) => workspace.spaces = value?,
            value = next(&mut sessions) => workspace.sessions = value?,
            _ = presence.tick() => {
                let inner = weak.upgrade().ok_or(ClientError::Closed)?;
                inner.workspace.set_presence(&id, crate::now_ms());
                continue;
            }
        }
        let inner = weak.upgrade().ok_or(ClientError::Closed)?;
        workspace.publish(&inner, &id)?;
        inner.recompute_workspace();
    }
}
