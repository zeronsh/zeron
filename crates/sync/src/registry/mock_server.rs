//! In-process registry server speaking the same JSON WS protocol as
//! `edge/src/registry-room.ts`, built on the SAME merge fn the client uses
//! (`zeron_doc::apply_op`). Test infrastructure only (`mock-server` feature):
//! zeron-sync's client tests and zeron-engine's two-engine integration tests
//! run against this; TS↔Rust interop is proven separately against a real DO
//! by the `--ignored` live-edge tests and scripts/e2e-smoke.sh.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use zeron_doc::{RegistryRow, RowOp, apply_op};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Shared {
    rows: HashMap<(String, String), RegistryRow>,
    seq: u64,
    gc_floor: u64,
    presence: HashMap<String, i64>,
    /// Pushes accepted per device (assertion surface for tests).
    pushes: HashMap<String, u64>,
    /// Bytes of every push frame received, accepted or not.
    push_bytes: u64,
    /// Pushes refused for an op over the size limit.
    refusals: u64,
    /// Refuse the way the deployed room did before refusals named their
    /// batch: no `batch`, no `permanent`.
    legacy_refusals: bool,
    /// Refuse ops on this row id as the room refuses an invalid id.
    refused_id: Option<String>,
    /// Refuse an upsert of this row id as the room refuses a field it
    /// doesn't know yet: naming no batch, not for good.
    refused_create: Option<String>,
    /// Close every new connection before its upgrade (a network that won't
    /// pass the socket, while plain HTTPS gets through).
    refuse_joins: bool,
}

/// A running mock registry server on a local TCP port.
pub struct MockRegistryServer {
    addr: std::net::SocketAddr,
    state: Arc<Mutex<Shared>>,
    task: tokio::task::JoinHandle<()>,
    /// Bumped to cut every open socket at once (no close handshake).
    drop_all: tokio::sync::watch::Sender<u64>,
    /// Frames to every socket (rows applied by an HTTPS push).
    bcast: broadcast::Sender<Frame>,
}

/// A broadcast frame and the connection it must skip (the DO never echoes
/// a presence beat back to the socket that sent it).
type Frame = (Option<u64>, String);

impl MockRegistryServer {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let state = Arc::new(Mutex::new(Shared::default()));
        let (tx, _) = broadcast::channel::<Frame>(1024);
        let (drop_all, drop_rx) = tokio::sync::watch::channel(0u64);
        let accept_state = state.clone();
        let accept_tx = tx.clone();
        let task = tokio::spawn(async move {
            let mut next_conn = 0u64;
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                if lock(&accept_state).refuse_joins {
                    drop(stream);
                    continue;
                }
                next_conn += 1;
                let conn = next_conn;
                let state = accept_state.clone();
                let bcast = accept_tx.clone();
                let mut cut = drop_rx.clone();
                cut.mark_unchanged();
                tokio::spawn(async move {
                    let Ok(ws) = tokio_tungstenite::accept_async(stream).await else {
                        return;
                    };
                    tokio::select! {
                        () = serve(ws, state, bcast, conn) => {}
                        _ = cut.changed() => {}
                    }
                });
            }
        });
        Self {
            addr,
            state,
            task,
            drop_all,
            bcast: tx,
        }
    }

    /// Cut every open socket at once without a close handshake, as an edge
    /// deploy or network reset does (2026-11-11 03:55 incident). Presence is
    /// memory-only on the DO and survives in this mock the same way.
    pub fn drop_all_connections(&self) {
        self.drop_all.send_modify(|n| *n += 1);
    }

    /// Latest presence beat the room holds for `device` (epoch ms).
    pub fn presence_of(&self, device: &str) -> Option<i64> {
        lock(&self.state).presence.get(device).copied()
    }

    pub fn url(&self) -> String {
        format!("ws://{}", self.addr)
    }

    pub fn seq(&self) -> u64 {
        lock(&self.state).seq
    }

    pub fn row(&self, kind: &str, id: &str) -> Option<RegistryRow> {
        lock(&self.state)
            .rows
            .get(&(kind.to_string(), id.to_string()))
            .cloned()
    }

    pub fn row_count(&self) -> usize {
        lock(&self.state).rows.len()
    }

    pub fn pushes(&self, device: &str) -> u64 {
        lock(&self.state).pushes.get(device).copied().unwrap_or(0)
    }

    /// Bytes of push frames received so far, accepted or refused.
    pub fn push_bytes(&self) -> u64 {
        lock(&self.state).push_bytes
    }

    /// Pushes refused so far for an op over the size limit.
    pub fn refusals(&self) -> u64 {
        lock(&self.state).refusals
    }

    /// Refuse every op on row `id` (as the room refuses an invalid id).
    pub fn refuse_id(&self, id: &str) {
        lock(&self.state).refused_id = Some(id.to_owned());
    }

    /// Refuse every upsert of row `id` (`None`: none) as the room refuses a
    /// field it doesn't know yet: the refusal names no batch and isn't for
    /// good, and an update of the row (missing) is a no-op it acks.
    pub fn refuse_create(&self, id: Option<&str>) {
        lock(&self.state).refused_create = id.map(str::to_owned);
    }

    /// Refuse as the room did before refusals named their batch.
    pub fn set_legacy_refusals(&self, legacy: bool) {
        lock(&self.state).legacy_refusals = legacy;
    }

    /// Refuse (or again accept) socket joins: every new connection is
    /// closed before its upgrade, so a client dials in vain and syncs over
    /// HTTPS. Open sockets stay.
    pub fn set_refuse_joins(&self, refuse: bool) {
        lock(&self.state).refuse_joins = refuse;
    }

    /// `POST /registry/{org}/push?device=` as the room answers it: apply the
    /// batch in `body` (`{batch, ops}`), send its rows to every socket, and
    /// return the ack body, or the refusal's body (the room's 400).
    pub fn apply_push(&self, device: &str, body: &str) -> Result<String, String> {
        let malformed = || json!({"error":"bad_push","message":"malformed push"}).to_string();
        let frame: Value = serde_json::from_str(body).map_err(|_| malformed())?;
        let batch = frame.get("batch").and_then(Value::as_str).ok_or_else(malformed)?;
        let ops = frame.get("ops").cloned().unwrap_or(Value::Null);
        let ops = serde_json::from_value::<Vec<RowOp>>(ops).map_err(|_| malformed())?;
        let mut state = lock(&self.state);
        state.push_bytes += body.len() as u64;
        if let Some((message, permanent)) = refusal(&mut state, &ops) {
            return Err(if state.legacy_refusals || !permanent {
                json!({"error":"invalid_op","message":message})
            } else {
                json!({"error":"invalid_op","message":message,"batch":batch,"permanent":true})
            }
            .to_string());
        }
        let (seq, applied, touched) = apply(&mut state, device, &ops);
        if applied > 0 {
            let _ = self
                .bcast
                .send((None, json!({"t":"rows","seq":seq,"rows":touched}).to_string()));
        }
        Ok(json!({"batch":batch,"seq":seq,"applied":applied}).to_string())
    }

    /// `GET /registry/{org}/rows?since=` as the room answers it: the hello's
    /// delta, as JSON.
    pub fn pull(&self, since: u64) -> String {
        let state = lock(&self.state);
        let mut reply = state_frame(&state, Some(since));
        if let Value::Object(fields) = &mut reply {
            fields.remove("t");
        }
        reply.to_string()
    }

    /// Simulate an operator wipe (`POST /reset`): clients re-seed on rejoin.
    pub fn reset(&self) {
        let mut state = lock(&self.state);
        state.rows.clear();
        state.seq = 0;
        state.gc_floor = 0;
    }

    /// Simulate a tombstone-GC horizon jump: cursors below `floor` full-resync.
    pub fn set_gc_floor(&self, floor: u64) {
        lock(&self.state).gc_floor = floor;
    }
}

impl Drop for MockRegistryServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The hello's answer to `cursor`: every row past it, or all of them when
/// it can't be served a delta.
fn state_frame(state: &Shared, cursor: Option<u64>) -> Value {
    let full = match cursor {
        None => true,
        Some(c) => c < state.gc_floor || c > state.seq,
    };
    let rows: Vec<&RegistryRow> = state
        .rows
        .values()
        .filter(|r| full || r.seq > cursor.unwrap_or(0))
        .collect();
    json!({
        "t": "state",
        "seq": state.seq,
        "full": full,
        "gcFloor": state.gc_floor,
        "rows": rows,
        "presence": state.presence,
    })
}

/// Why the room refuses `ops`, if it does, and whether for good: the room's
/// size check (`validateOp`: the op as JSON.stringify measures it, in
/// UTF-16), or the row id set to refuse (for good), or the create set to
/// refuse (not).
fn refusal(state: &mut Shared, ops: &[RowOp]) -> Option<(String, bool)> {
    let refused = ops.iter().find_map(|op| {
        let too_large = serde_json::to_string(op).is_ok_and(|s| {
            s.chars().map(char::len_utf16).sum::<usize>() > zeron_doc::MAX_OP_BYTES
        });
        if too_large {
            Some((op, "op too large", true))
        } else if state.refused_id.as_deref() == Some(op.id.as_str()) {
            Some((op, "bad id", true))
        } else if op.op == zeron_doc::OpKind::Upsert
            && state.refused_create.as_deref() == Some(op.id.as_str())
        {
            Some((op, "unknown field", false))
        } else {
            None
        }
    })?;
    let (op, why, permanent) = refused;
    state.refusals += 1;
    Some((format!("{}/{}: {why}", op.kind, op.id), permanent))
}

/// Apply `ops` from `device` as one batch: the room's seq after it, how
/// many ops changed a row, and the rows they changed.
fn apply(state: &mut Shared, device: &str, ops: &[RowOp]) -> (u64, u64, Vec<RegistryRow>) {
    let next_seq = state.seq + 1;
    let mut touched: Vec<RegistryRow> = Vec::new();
    let mut applied = 0u64;
    for op in ops {
        let key = (op.kind.clone(), op.id.clone());
        let before = touched
            .iter()
            .find(|r| r.kind == op.kind && r.id == op.id)
            .or_else(|| state.rows.get(&key));
        let (next, changed) = apply_op(before, op);
        let Some(mut next) = next else { continue };
        if !changed {
            continue;
        }
        applied += 1;
        next.seq = next_seq;
        touched.retain(|r| !(r.kind == next.kind && r.id == next.id));
        touched.push(next);
    }
    if applied > 0 {
        for row in &touched {
            state
                .rows
                .insert((row.kind.clone(), row.id.clone()), row.clone());
        }
        state.seq = next_seq;
    }
    *state.pushes.entry(device.to_owned()).or_default() += 1;
    (state.seq, applied, touched)
}

async fn serve(
    ws: tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    state: Arc<Mutex<Shared>>,
    bcast: broadcast::Sender<Frame>,
    conn: u64,
) {
    let (mut sink, mut stream) = ws.split();
    let mut rx = bcast.subscribe();
    let mut device = String::new();
    let mut ready = false;
    loop {
        tokio::select! {
            frame = stream.next() => {
                let text = match frame {
                    Some(Ok(WsMessage::Text(text))) => text.to_string(),
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => return,
                    Some(Ok(_)) => continue,
                };
                if text == "ping" {
                    if sink.send(WsMessage::Text("pong".into())).await.is_err() {
                        return;
                    }
                    continue;
                }
                let Ok(frame) = serde_json::from_str::<Value>(&text) else {
                    return;
                };
                match frame.get("t").and_then(Value::as_str) {
                    Some("hello") => {
                        let cursor = frame.get("cursor").and_then(Value::as_u64);
                        device = frame
                            .get("device")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        ready = true;
                        let reply = state_frame(&lock(&state), cursor).to_string();
                        if sink.send(WsMessage::Text(reply)).await.is_err() {
                            return;
                        }
                    }
                    Some("push") if ready => {
                        let batch = frame
                            .get("batch")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let Ok(ops) = serde_json::from_value::<Vec<RowOp>>(
                            frame.get("ops").cloned().unwrap_or(Value::Null),
                        ) else {
                            let _ = sink
                                .send(WsMessage::Text(
                                    json!({"t":"error","code":"invalid_op","message":"bad ops"})
                                        .to_string(),
                                ))
                                .await;
                            continue;
                        };
                        let refusal = {
                            let mut state = lock(&state);
                            state.push_bytes += text.len() as u64;
                            refusal(&mut state, &ops).map(|(message, permanent)| {
                                if state.legacy_refusals || !permanent {
                                    json!({"t":"error","code":"invalid_op","message":message})
                                } else {
                                    json!({"t":"error","code":"invalid_op","message":message,
                                        "batch":batch,"permanent":true})
                                }
                                .to_string()
                            })
                        };
                        if let Some(refusal) = refusal {
                            if sink.send(WsMessage::Text(refusal.into())).await.is_err() {
                                return;
                            }
                            continue;
                        }
                        let (ack, rows_frame) = {
                            let (seq, applied, touched) =
                                apply(&mut lock(&state), &device, &ops);
                            let ack =
                                json!({"t":"ack","batch":batch,"seq":seq,"applied":applied})
                                    .to_string();
                            let rows_frame = (applied > 0)
                                .then(|| json!({"t":"rows","seq":seq,"rows":touched}).to_string());
                            (ack, rows_frame)
                        };
                        // Same ordering as the DO: rows to everyone (this
                        // socket included, via the broadcast), then the ack.
                        if let Some(rows) = rows_frame {
                            let _ = bcast.send((None, rows));
                            // Drain our own broadcast copy first so ordering
                            // matches (rows before ack) on this socket too.
                            while let Ok((skip, text)) = rx.try_recv() {
                                if skip == Some(conn) {
                                    continue;
                                }
                                if sink.send(WsMessage::Text(text.into())).await.is_err() {
                                    return;
                                }
                            }
                        }
                        if sink.send(WsMessage::Text(ack)).await.is_err() {
                            return;
                        }
                    }
                    Some("presence") if ready => {
                        let at = frame.get("at").and_then(Value::as_i64).unwrap_or(0);
                        lock(&state).presence.insert(device.clone(), at);
                        // Every OTHER socket, as the DO's handlePresence.
                        let _ = bcast.send((
                            Some(conn),
                            json!({"t":"presence","device":device,"at":at}).to_string(),
                        ));
                    }
                    Some("probe") => {
                        let seq = lock(&state).seq;
                        if sink
                            .send(WsMessage::Text(
                                json!({"t":"probe-ok","seq":seq}).to_string(),
                            ))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    _ => {
                        let _ = sink
                            .send(WsMessage::Text(
                                json!({"t":"error","code":"bad_frame","message":"unknown"})
                                    .to_string(),
                            ))
                            .await;
                    }
                }
            }
            text = rx.recv() => {
                match text {
                    Ok((skip, text)) => {
                        if skip == Some(conn) {
                            continue;
                        }
                        if ready && sink.send(WsMessage::Text(text.into())).await.is_err() {
                            return;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        }
    }
}
