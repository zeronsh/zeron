use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use crate::process::{ChildStdin, ChildStdout};
use crate::{CancellationToken, HarnessError};

#[derive(Debug)]
pub(crate) enum Incoming {
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Eof,
}

type StdoutObserver = Box<dyn Fn(&str) + Send>;

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, String>>>>>;
type Reply = futures::future::BoxFuture<'static, Result<Value, HarnessError>>;

pub(crate) struct PreparedRequest {
    id: i64,
    method: String,
    line: String,
}

struct Outgoing {
    line: String,
    cancellation: Option<(i64, CancellationToken)>,
}

#[derive(Clone, Copy)]
enum Envelope {
    Plain,
    Factory,
}

impl Envelope {
    fn frame(self, mut frame: Value, kind: &str) -> Value {
        if matches!(self, Self::Factory) {
            frame["type"] = json!(kind);
            frame["factoryApiVersion"] = json!("1.0.0");
            if let Some(id) = frame.get_mut("id")
                && !id.is_string()
            {
                *id = json!(id.to_string());
            }
        }
        frame
    }
}

const EXITED: &str = "app-server exited before responding";
const STDIN_CLOSED: &str = "app-server stdin closed";
const CANCELLED: &str = "request cancelled before writing to stdin";

pub(crate) fn transport_lost(error: &HarnessError) -> bool {
    let HarnessError::Protocol(message) = error else {
        return false;
    };
    message
        .split_once(": ")
        .is_some_and(|(_, reason)| reason.starts_with(EXITED) || reason.starts_with(STDIN_CLOSED))
}

struct VoiceRouter {
    sender: mpsc::Sender<Incoming>,
    overflow: Arc<AtomicBool>,
    abort_media: Box<dyn Fn() + Send + Sync>,
}

#[derive(Clone)]
pub(crate) struct RpcClient {
    envelope: Envelope,
    next_id: Arc<AtomicI64>,
    pending: Pending,
    writer: mpsc::UnboundedSender<Outgoing>,
    closed: Arc<AtomicBool>,
    voice_router: Arc<Mutex<Option<VoiceRouter>>>,
    close_stdin: Arc<tokio::sync::Notify>,
}

impl RpcClient {
    pub fn new(stdin: ChildStdin, stdout: ChildStdout) -> (Self, mpsc::Receiver<Incoming>) {
        Self::spawn(stdin, stdout, None, Envelope::Plain)
    }

    pub fn factory(stdin: ChildStdin, stdout: ChildStdout) -> (Self, mpsc::Receiver<Incoming>) {
        Self::spawn(stdin, stdout, None, Envelope::Factory)
    }

    pub(crate) fn with_stdout_observer(
        stdin: ChildStdin,
        stdout: ChildStdout,
        observer: Option<StdoutObserver>,
    ) -> (Self, mpsc::Receiver<Incoming>) {
        Self::spawn(stdin, stdout, observer, Envelope::Plain)
    }

    fn spawn(
        stdin: ChildStdin,
        stdout: ChildStdout,
        observer: Option<StdoutObserver>,
        envelope: Envelope,
    ) -> (Self, mpsc::Receiver<Incoming>) {
        let (writer_tx, writer_rx) = mpsc::unbounded_channel();
        let pending: Pending = Arc::default();
        let (incoming_tx, incoming_rx) = mpsc::channel(256);
        let closed = Arc::new(AtomicBool::new(false));
        let close_stdin = Arc::new(tokio::sync::Notify::new());
        tokio::spawn(write_loop(
            stdin,
            writer_rx,
            Arc::clone(&pending),
            closed.clone(),
            close_stdin.clone(),
        ));
        let voice_router = Arc::default();
        tokio::spawn(read_loop(
            stdout,
            Arc::clone(&pending),
            incoming_tx,
            closed.clone(),
            observer,
            Arc::clone(&voice_router),
        ));
        (
            Self {
                envelope,
                next_id: Arc::new(AtomicI64::new(0)),
                pending,
                writer: writer_tx,
                closed,
                voice_router,
                close_stdin,
            },
            incoming_rx,
        )
    }

    pub fn subscribe_voice(
        &self,
        abort_media: impl Fn() + Send + Sync + 'static,
    ) -> (mpsc::Receiver<Incoming>, Arc<AtomicBool>) {
        let (tx, rx) = mpsc::channel(32);
        let overflow = Arc::new(AtomicBool::new(false));
        *self.voice_router.lock().expect("voice router") = Some(VoiceRouter {
            sender: tx,
            overflow: overflow.clone(),
            abort_media: Box::new(abort_media),
        });
        (rx, overflow)
    }

    pub fn unsubscribe_voice(&self, overflow: &Arc<AtomicBool>) {
        let mut router = self.voice_router.lock().expect("voice router");
        if router
            .as_ref()
            .is_some_and(|r| Arc::ptr_eq(&r.overflow, overflow))
        {
            *router = None;
        }
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn close_stdin_for_teardown(&self) {
        #[cfg(windows)]
        self.close_stdin();
    }

    pub(crate) fn close_stdin(&self) {
        self.close_stdin.notify_one();
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, HarnessError> {
        self.request_now(method, params).await
    }

    pub fn request_now(&self, method: &str, params: Value) -> Reply {
        self.request_with_id(method, params).1
    }

    pub fn request_with_id(&self, method: &str, params: Value) -> (String, Reply) {
        self.send_prepared(self.prepare_request(method, params), None)
    }

    pub fn prepare_request(&self, method: &str, params: Value) -> PreparedRequest {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let line = self.envelope.frame(
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
            "request",
        );
        PreparedRequest {
            id,
            method: method.to_owned(),
            line: line.to_string(),
        }
    }

    pub fn send_prepared(
        &self,
        request: PreparedRequest,
        interrupt: Option<CancellationToken>,
    ) -> (String, Reply) {
        let PreparedRequest { id, method, line } = request;
        let response = self.enqueue(id, method, line, interrupt);
        (id.to_string(), response)
    }

    fn enqueue(
        &self,
        id: i64,
        method: String,
        line: String,
        interrupt: Option<CancellationToken>,
    ) -> Reply {
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().expect("pending lock");
            if self.is_closed() {
                return Box::pin(async move {
                    Err(HarnessError::Protocol(format!("{method}: {EXITED}")))
                });
            }
            pending.insert(id, tx);
        }
        let frame = Outgoing {
            line,
            cancellation: interrupt.map(|token| (id, token)),
        };
        if self.writer.send(frame).is_err() {
            self.pending.lock().expect("pending lock").remove(&id);
            return Box::pin(async move {
                Err(HarnessError::Protocol(format!("{method}: {STDIN_CLOSED}")))
            });
        }
        Box::pin(async move {
            match rx.await {
                Ok(Ok(result)) => Ok(result),
                Ok(Err(message)) => Err(HarnessError::Protocol(format!("{method}: {message}"))),
                Err(_) => Err(HarnessError::Protocol(format!("{method}: {EXITED}"))),
            }
        })
    }

    pub fn notify(&self, method: &str, params: Option<Value>) {
        let line = match params {
            Some(params) => json!({ "jsonrpc": "2.0", "method": method, "params": params }),
            None => json!({ "jsonrpc": "2.0", "method": method }),
        };
        self.send_frame(line, "notification");
    }

    pub fn respond(&self, id: &Value, result: Value) {
        let line = json!({ "jsonrpc": "2.0", "id": id, "result": result });
        self.send_frame(line, "response");
    }

    pub fn respond_error(&self, id: &Value, code: i64, message: &str) {
        let line = json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        });
        self.send_frame(line, "response");
    }

    fn send_frame(&self, line: Value, kind: &str) {
        let _ = self.writer.send(Outgoing {
            line: self.envelope.frame(line, kind).to_string(),
            cancellation: None,
        });
    }
}

async fn write_loop(
    mut stdin: impl AsyncWrite + Unpin,
    mut rx: mpsc::UnboundedReceiver<Outgoing>,
    pending: Pending,
    closed: Arc<AtomicBool>,
    close: Arc<tokio::sync::Notify>,
) {
    loop {
        let frame = tokio::select! {
            biased;
            frame = rx.recv() => frame,
            () = close.notified() => None,
        };
        let Some(Outgoing { line, cancellation }) = frame else {
            return;
        };
        let write = async {
            let mut bytes = line.as_bytes();
            if let Some((id, token)) = cancellation {
                let written = tokio::select! {
                    biased;
                    _ = token.cancelled() => {
                        if let Some(sender) = pending.lock().expect("pending lock").remove(&id) {
                            let _ = sender.send(Err(CANCELLED.into()));
                        }
                        return Ok(());
                    }
                    written = stdin.write(bytes) => written?,
                };
                if written == 0 {
                    return Err(std::io::ErrorKind::WriteZero.into());
                }
                bytes = &bytes[written..];
            }
            stdin.write_all(bytes).await?;
            stdin.write_all(b"\n").await?;
            stdin.flush().await
        };
        if let Err(e) = write.await {
            tracing::debug!(target: "zeron_harness::rpc", "stdin write failed (tolerated): {e}");
            fail_pending(&pending, &closed, &format!("{STDIN_CLOSED} ({e})"));
            return;
        }
    }
}

fn fail_pending(pending: &Pending, closed: &AtomicBool, reason: &str) {
    let mut pending = pending.lock().expect("pending lock");
    closed.store(true, Ordering::Release);
    for (_, sender) in pending.drain() {
        let _ = sender.send(Err(reason.to_owned()));
    }
}

fn response_id(id: &Value) -> Option<i64> {
    if let Some(n) = id.as_i64() {
        return Some(n);
    }
    if let Some(s) = id.as_str() {
        return s.parse().ok();
    }
    id.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)
}

fn response_error(error: &Value) -> String {
    let Some(message) = error.get("message").and_then(Value::as_str) else {
        return error.to_string();
    };
    let mut rendered = message.to_owned();
    if let Some(code) = error.get("code").and_then(Value::as_i64) {
        rendered.push_str(&format!(" (code {code})"));
    }
    if let Some(data) = error.get("data").filter(|v| !v.is_null()) {
        let detail = data
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| data.to_string());
        if !detail.is_empty() {
            rendered.push_str(": ");
            rendered.push_str(&detail);
        }
    }
    rendered
}

async fn read_loop(
    stdout: ChildStdout,
    pending: Pending,
    tx: mpsc::Sender<Incoming>,
    closed: Arc<AtomicBool>,
    observer: Option<StdoutObserver>,
    voice_router: Arc<Mutex<Option<VoiceRouter>>>,
) {
    let mut lines = crate::lossy_lines::lossy_lines(stdout);
    while let Ok(Some(line)) = lines.next_line().await {
        let line = line.trim();
        if let Some(url) =
            line.strip_prefix("Open the following link to authenticate the ACP server: ")
        {
            if let Some(observer) = &observer {
                observer(url);
            }
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let Ok(mut msg) = serde_json::from_str::<Value>(line) else {
            tracing::debug!(target: "zeron_harness::rpc", "non-JSON stdout line (skipped)");
            continue;
        };
        if !msg.is_object() || msg.get("jsonrpc").is_some_and(|version| version != "2.0") {
            continue;
        }
        let method = msg.get("method").and_then(Value::as_str);
        let id = msg.get("id");
        match (method, id) {
            (None, Some(id)) => {
                let bare = msg
                    .as_object()
                    .is_some_and(|frame| frame.keys().all(|k| k == "jsonrpc" || k == "id"));
                if msg.get("result").is_none() && msg.get("error").is_none() && !bare {
                    continue;
                }
                let Some(id) = response_id(id) else { continue };
                let Some(sender) = pending.lock().expect("pending lock").remove(&id) else {
                    continue;
                };
                let outcome = match msg.get("error") {
                    Some(err) => Err(response_error(err)),
                    None => Ok(msg
                        .get_mut("result")
                        .map(Value::take)
                        .unwrap_or(Value::Null)),
                };
                let _ = sender.send(outcome);
            }
            (Some(method), Some(id)) => {
                let incoming = Incoming::Request {
                    id: id.clone(),
                    method: method.to_owned(),
                    params: msg
                        .get_mut("params")
                        .map(Value::take)
                        .unwrap_or(Value::Null),
                };
                if tx.send(incoming).await.is_err() {
                    return;
                }
            }
            (Some(method), None) => {
                let realtime = method.starts_with("thread/realtime/");
                let account_updated = method == "account/updated";
                let incoming = Incoming::Notification {
                    method: method.to_owned(),
                    params: msg
                        .get_mut("params")
                        .map(Value::take)
                        .unwrap_or(Value::Null),
                };
                if let Some(router) = voice_router.lock().expect("voice router").as_ref() {
                    if account_updated {
                        (router.abort_media)();
                        if let Incoming::Notification { method, params } = &incoming {
                            let copy = Incoming::Notification {
                                method: method.clone(),
                                params: params.clone(),
                            };
                            if router.sender.try_send(copy).is_err() {
                                router.overflow.store(true, Ordering::Release);
                            }
                        }
                    } else if realtime {
                        if router.sender.try_send(incoming).is_err() {
                            router.overflow.store(true, Ordering::Release);
                            (router.abort_media)();
                        }
                        continue;
                    }
                }
                if tx.send(incoming).await.is_err() {
                    return;
                }
            }
            (None, None) => {}
        }
    }
    closed.store(true, Ordering::Release);
    pending.lock().expect("pending lock").clear();
    if let Some(router) = voice_router.lock().expect("voice router").as_ref() {
        (router.abort_media)();
    }
    let _ = tx.send(Incoming::Eof).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn droid_factory_envelope_is_opt_in_and_plain_frames_stay_identical() {
        let request = json!({"jsonrpc":"2.0","id":7,"method":"example","params":{}});
        assert_eq!(Envelope::Plain.frame(request.clone(), "request"), request);
        assert_eq!(
            Envelope::Factory.frame(request, "request"),
            json!({"jsonrpc":"2.0","factoryApiVersion":"1.0.0","type":"request","id":"7","method":"example","params":{}})
        );
        let response = json!({"jsonrpc":"2.0","id":"native-id","result":{}});
        assert_eq!(
            Envelope::Factory.frame(response, "response")["id"],
            "native-id"
        );
    }

    #[test]
    fn cancel_notification_wire_has_no_id() {
        let (writer, mut receiver) = mpsc::unbounded_channel();
        let client = RpcClient {
            envelope: Envelope::Plain,
            next_id: Arc::new(AtomicI64::new(0)),
            pending: Arc::default(),
            writer,
            closed: Arc::new(AtomicBool::new(false)),
            voice_router: Arc::default(),
            close_stdin: Arc::default(),
        };
        client.notify("session/cancel", Some(json!({"sessionId": "parent"})));
        let frame: Value = serde_json::from_str(&receiver.try_recv().unwrap().line).unwrap();
        assert_eq!(
            frame,
            json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "parent"}})
        );
        assert!(frame.get("id").is_none());
        assert!(client.pending.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn droid_cancelled_serialized_prompt_never_reaches_stdin() {
        use tokio::io::{AsyncBufReadExt, BufReader};

        let (writer, receiver) = mpsc::unbounded_channel();
        let client = RpcClient {
            envelope: Envelope::Factory,
            next_id: Arc::new(AtomicI64::new(0)),
            pending: Arc::default(),
            writer,
            closed: Arc::new(AtomicBool::new(false)),
            voice_router: Arc::default(),
            close_stdin: Arc::default(),
        };
        let token = CancellationToken::new();
        let prompt = client.prepare_request("droid.add_user_message", json!({"text":"never sent"}));
        let (_, reply) = client.send_prepared(prompt, Some(token.clone()));
        let (mut stdin, peer) = tokio::io::duplex(8);
        stdin.write_all(b"blocked\n").await.unwrap();
        let writer = write_loop(
            stdin,
            receiver,
            client.pending.clone(),
            client.closed.clone(),
            client.close_stdin.clone(),
        );
        tokio::pin!(writer);
        assert!(futures::poll!(&mut writer).is_pending());
        token.cancel();
        drop(client.request_now("droid.interrupt_session", json!({})));
        client.respond(&json!("input"), json!({"cancelled":true}));
        client.close_stdin();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(writer, async {
                let mut lines = BufReader::new(peer).lines();
                assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("blocked"));
                let mut frame = async || -> Value {
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
                };
                assert_eq!(frame().await["method"], "droid.interrupt_session");
                assert_eq!(frame().await["id"], "input");
                assert!(lines.next_line().await.unwrap().is_none());
            });
            assert!(reply.await.unwrap_err().to_string().ends_with(CANCELLED));
            assert!(!client.pending.lock().unwrap().contains_key(&1));
        })
        .await
        .unwrap();
    }

    #[test]
    fn stale_voice_unsubscribe_keeps_the_newer_subscription() {
        let client = RpcClient {
            envelope: Envelope::Plain,
            next_id: Arc::new(AtomicI64::new(0)),
            pending: Arc::default(),
            writer: mpsc::unbounded_channel().0,
            closed: Arc::new(AtomicBool::new(false)),
            voice_router: Arc::default(),
            close_stdin: Arc::default(),
        };
        let (_old_rx, old) = client.subscribe_voice(|| {});
        let (_new_rx, new) = client.subscribe_voice(|| {});
        client.unsubscribe_voice(&old);
        assert!(client.voice_router.lock().unwrap().is_some());
        client.unsubscribe_voice(&new);
        assert!(client.voice_router.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn requests_after_eof_fail_without_entering_pending_map() {
        let (writer, mut receiver) = mpsc::unbounded_channel();
        let client = RpcClient {
            envelope: Envelope::Plain,
            next_id: Arc::new(AtomicI64::new(0)),
            pending: Arc::default(),
            writer,
            closed: Arc::new(AtomicBool::new(true)),
            voice_router: Arc::default(),
            close_stdin: Arc::default(),
        };
        let result = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            client.request("session/prompt", json!({})),
        )
        .await
        .expect("a request after EOF cannot wait for another EOF");
        assert!(result.unwrap_err().to_string().contains("exited"));
        assert!(client.pending.lock().unwrap().is_empty());
        assert!(receiver.try_recv().is_err());
    }

    #[cfg(unix)]
    fn scripted_child(
        script: &str,
    ) -> (tokio::process::Child, RpcClient, mpsc::Receiver<Incoming>) {
        let mut child = tokio::process::Command::new("sh")
            .args(["-c", script])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, incoming) =
            RpcClient::new(child.stdin.take().unwrap(), child.stdout.take().unwrap());
        (child, client, incoming)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn void_response_resolves_its_caller_with_null() {
        let (_child, client, _incoming) =
            scripted_child(r#"read line; echo '{"jsonrpc":"2.0","id":1}'; sleep 5"#);
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            client.request("session/set_mode", json!({})),
        )
        .await
        .expect("a void response must not strand its caller");
        assert_eq!(result.unwrap(), Value::Null);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_write_fails_pending_requests_while_stdout_stays_open() {
        let (_child, client, _incoming) = scripted_child("exec 0<&-; sleep 5");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            client.request("session/prompt", json!({})),
        )
        .await
        .expect("a failed write must fail the request without waiting for EOF");
        let error = result.unwrap_err();
        assert!(error.to_string().contains("stdin closed"));
        assert!(transport_lost(&error), "{error}");
        assert!(client.is_closed());
        assert!(client.pending.lock().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_lost_answer_reads_as_transport_lost() {
        let (_child, client, _incoming) = scripted_child("read line");
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            client.request("thread/start", json!({})),
        )
        .await
        .expect("EOF fails the request")
        .unwrap_err();
        assert!(transport_lost(&error), "{error}");
        let error = client.request("turn/start", json!({})).await.unwrap_err();
        assert!(transport_lost(&error), "{error}");
        for refused in [
            HarnessError::Protocol("thread/start: bad request (code -32600)".into()),
            HarnessError::Protocol(EXITED.into()),
            HarnessError::Io(std::io::Error::other(EXITED)),
        ] {
            assert!(!transport_lost(&refused), "{refused}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn closing_stdin_writes_what_was_queued_then_sends_eof() {
        let (mut child, client, mut incoming) = scripted_child("cat");
        let clone = client.clone();
        client.notify("one", None);
        client.notify("two", None);
        client.close_stdin();
        let status = tokio::time::timeout(std::time::Duration::from_secs(3), child.wait())
            .await
            .expect("stdin EOF ends the child")
            .unwrap();
        assert!(status.success());
        for method in ["one", "two"] {
            match incoming.recv().await {
                Some(Incoming::Notification { method: got, .. }) => assert_eq!(got, method),
                other => panic!("expected {method}, got {other:?}"),
            }
        }
        drop(clone);
    }

    #[test]
    fn rpc_error_preserves_string_and_structured_details() {
        for data in [
            json!("A prompt is already running"),
            json!({"reason": "A prompt is already running"}),
            json!(["busy", 7]),
        ] {
            let rendered = response_error(
                &json!({"code": -32600, "message": "Invalid request", "data": data}),
            );
            assert!(rendered.starts_with("Invalid request (code -32600): "));
            assert!(rendered.ends_with(data.as_str().unwrap_or(&data.to_string())));
        }
    }

    #[test]
    fn rpc_error_handles_missing_null_and_unstructured_fields() {
        for error in [
            json!({"message": "busy"}),
            json!({"message": "busy", "data": null}),
            json!({"message": "busy", "data": ""}),
        ] {
            assert_eq!(response_error(&error), "busy");
        }
        for error in [
            json!({"code": -32600, "data": {"reason": "busy"}}),
            json!("unstructured error"),
        ] {
            assert_eq!(response_error(&error), error.to_string());
        }
    }
}
