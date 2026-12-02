//! Native opencode driver against a scripted in-test HTTP/SSE server.
//!
//! The fake speaks just enough of the v1 surface (`/global/health`,
//! `/session`, `/session/{id}/prompt_async`, `/session/{id}/abort`,
//! `/provider`, `/command`, `/global/event`) and hands the TEST full control
//! of bus timing via `emit()` — the premature-done class is exactly about
//! what happens between events, so the fixtures must own the clock.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{broadcast, mpsc, oneshot};
use zeron_harness::{
    CancellationToken, Harness, HarnessError, OpencodeHarness, RunControls, SteerMessage,
};
use zeron_proto::{
    AccessMode, AgentEvent, DoneStatus, ReasoningLevel, RunRequest, SandboxLevel, ToolCall,
    UserInputAnswer,
};

// ---------------------------------------------------------------------------
// Fake server
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct FakeOpencode {
    base: String,
    events: broadcast::Sender<(u64, String)>,
    /// Every emitted frame, sequence-stamped — replayed to late SSE
    /// subscribers so tests may emit before the driver's stream connects.
    backlog: Arc<Mutex<Vec<(u64, String)>>>,
    /// Recorded `(path, body)` of every POST.
    posts: Arc<Mutex<Vec<(String, Value)>>>,
    providers: Arc<Mutex<Value>>,
    statuses: Arc<Mutex<serde_json::Map<String, Value>>>,
    commands: Arc<Mutex<Value>>,
    /// Whether an SSE subscriber existed when the FIRST prompt_async landed
    /// (the no-replay bus makes prompting before the subscription a real
    /// event-loss race — observed live on fast-failing turns).
    first_prompt_had_subscriber: Arc<Mutex<Option<bool>>>,
    /// Leading 500s to answer `POST /session` with (the opencode
    /// lazy-migration crash class: first access 500s, retry succeeds).
    fail_session_creates: Arc<Mutex<u32>>,
    /// Answer `POST …/abort` with a 500 (a wedged server).
    fail_aborts: Arc<Mutex<bool>>,
}

impl FakeOpencode {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (events, _) = broadcast::channel::<(u64, String)>(256);
        let fake = Self {
            base,
            events: events.clone(),
            backlog: Arc::new(Mutex::new(Vec::new())),
            posts: Arc::new(Mutex::new(Vec::new())),
            providers: Arc::new(Mutex::new(json!({ "all": [], "default": {} }))),
            statuses: Arc::default(),
            commands: Arc::new(Mutex::new(
                json!([{ "name": "init", "description": "Create AGENTS.md" }]),
            )),
            first_prompt_had_subscriber: Arc::new(Mutex::new(None)),
            fail_session_creates: Arc::new(Mutex::new(0)),
            fail_aborts: Arc::new(Mutex::new(false)),
        };
        let accept = fake.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let fake = accept.clone();
                tokio::spawn(async move { fake.serve(stream).await });
            }
        });
        fake
    }

    /// Push one bus event (the driver accepts both the bare and the
    /// `/global/event` envelope; the fake uses the enveloped form).
    fn emit(&self, payload: Value) {
        if payload["type"] == "session.status"
            && let Some(id) = payload["properties"]["sessionID"].as_str()
        {
            self.statuses
                .lock()
                .unwrap()
                .insert(id.to_owned(), payload["properties"]["status"].clone());
        }
        let framed = format!(
            "data: {}\n\n",
            json!({ "directory": "/", "payload": payload })
        );
        let mut backlog = self.backlog.lock().unwrap();
        let seq = backlog.len() as u64;
        backlog.push((seq, framed.clone()));
        let _ = self.events.send((seq, framed));
    }

    fn set_providers(&self, providers: Value) {
        *self.providers.lock().unwrap() = providers;
    }

    fn posts_to(&self, path: &str) -> Vec<Value> {
        self.posts
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p == path)
            .map(|(_, b)| b.clone())
            .collect()
    }

    async fn serve(self, mut stream: tokio::net::TcpStream) {
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        // One request per connection is enough for reqwest's default pool
        // behavior in these tests; keep-alive requests re-enter here.
        loop {
            let header_end = loop {
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            };
            let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
            let mut lines = head.lines();
            let start = lines.next().unwrap_or_default().to_owned();
            let content_length = lines
                .filter_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())
                        .flatten()
                })
                .next()
                .unwrap_or(0);
            while buf.len() < header_end + content_length {
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            }
            let body: Value = serde_json::from_slice(&buf[header_end..header_end + content_length])
                .unwrap_or(Value::Null);
            buf.drain(..header_end + content_length);

            let mut parts = start.split_whitespace();
            let method = parts.next().unwrap_or_default().to_owned();
            let target = parts.next().unwrap_or_default().to_owned();
            let path = target.split('?').next().unwrap_or_default().to_owned();

            if method == "GET" && path == "/global/event" {
                // Subscribe FIRST, then snapshot the backlog: frames landing
                // in between arrive on both channels and dedupe by sequence.
                let mut rx = self.events.subscribe();
                let replay = self.backlog.lock().unwrap().clone();
                let mut next_seq = replay.len() as u64;
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                          cache-control: no-cache\r\nconnection: close\r\n\r\n",
                    )
                    .await;
                let _ = stream
                    .write_all(b"data: {\"payload\":{\"type\":\"server.connected\",\"properties\":{}}}\n\n")
                    .await;
                for (_, frame) in &replay {
                    if stream.write_all(frame.as_bytes()).await.is_err() {
                        return;
                    }
                }
                let _ = stream.flush().await;
                while let Ok((seq, frame)) = rx.recv().await {
                    if seq < next_seq {
                        continue;
                    }
                    next_seq = seq + 1;
                    if stream.write_all(frame.as_bytes()).await.is_err() {
                        return;
                    }
                    let _ = stream.flush().await;
                }
                return;
            }

            if method == "POST" {
                if path.ends_with("/prompt_async") {
                    let mut first = self.first_prompt_had_subscriber.lock().unwrap();
                    if first.is_none() {
                        *first = Some(self.events.receiver_count() > 0);
                    }
                }
                self.posts.lock().unwrap().push((path.clone(), body));
            }
            let (status, payload) = self.route(&method, &path);
            let body = payload.to_string();
            let resp = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\n\r\n{body}",
                body.len()
            );
            if stream.write_all(resp.as_bytes()).await.is_err() {
                return;
            }
        }
    }

    fn route(&self, method: &str, path: &str) -> (&'static str, Value) {
        match (method, path) {
            ("GET", "/global/health") => ("200 OK", json!({ "healthy": true })),
            ("GET", "/provider") => ("200 OK", self.providers.lock().unwrap().clone()),
            ("GET", "/command") => ("200 OK", self.commands.lock().unwrap().clone()),
            ("POST", "/session") => {
                let mut fails = self.fail_session_creates.lock().unwrap();
                if *fails > 0 {
                    *fails -= 1;
                    (
                        "500 Internal Server Error",
                        json!({
                            "name": "UnknownError",
                            "data": {
                                "message": "Unexpected server error. Check server logs for details.",
                                "ref": "err_test",
                            },
                        }),
                    )
                } else {
                    ("200 OK", json!({ "id": "ses_test" }))
                }
            }
            ("GET", "/session/status") => (
                "200 OK",
                Value::Object(self.statuses.lock().unwrap().clone()),
            ),
            ("GET", "/session/ses_resume") => ("200 OK", json!({ "id": "ses_resume" })),
            ("GET", "/session/ses_test/children") => (
                "200 OK",
                json!([{ "id": "ses_listed", "parentID": "ses_test" }]),
            ),
            ("GET", p) if p.starts_with("/session/") => ("404 Not Found", json!({})),
            ("POST", p) if p.ends_with("/prompt_async") => ("204 No Content", json!({})),
            ("POST", p) if p.ends_with("/abort") && *self.fail_aborts.lock().unwrap() => (
                "500 Internal Server Error",
                json!({ "name": "UnknownError", "data": { "message": "abort failed" } }),
            ),
            ("POST", p) if p.ends_with("/abort") => ("200 OK", json!(true)),
            ("POST", p) if p.contains("/permission/") || p.contains("/question/") => {
                ("200 OK", json!(true))
            }
            _ => ("404 Not Found", json!({ "missing": path })),
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn request(prompt: &str) -> RunRequest {
    RunRequest {
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: serde_json::Map::new(),
        cwd: "/tmp".into(),
        sandbox: SandboxLevel::DangerFullAccess,
        auto_approve: true,
        access: Default::default(),
        plan: false,
        code_mode: false,
        zeron_mcp_only: false,
        attachments: Vec::new(),
        resume: None,
        worktree: None,
        env: Default::default(),
        extra_mcp: Vec::new(),
        system_instructions: None,
        disable_native_subagents: false,
    }
}

#[allow(clippy::type_complexity)]
fn controls() -> (RunControls, mpsc::Sender<SteerMessage>, CancellationToken) {
    let (steer_tx, steering) = mpsc::channel(8);
    let token = CancellationToken::new();
    let controls = RunControls {
        realtime: None,
        execution_lease: None,
        request_input: Box::new(move |questions| {
            let (tx, rx) = oneshot::channel();
            let answers: Vec<UserInputAnswer> = questions
                .iter()
                .map(|q| UserInputAnswer {
                    question_id: q.id.clone(),
                    labels: q.options.first().cloned().into_iter().collect(),
                })
                .collect();
            let _ = tx.send(answers);
            rx
        }),
        steering,
        interrupt: token.clone(),
        turn: Default::default(),
    };
    (controls, steer_tx, token)
}

fn harness(fake: &FakeOpencode) -> OpencodeHarness {
    OpencodeHarness::new().with_base_url(fake.base.clone())
}

/// Emit the standard opening frames of an assistant turn.
fn assistant_message(fake: &FakeOpencode, session: &str, message: &str) {
    fake.emit(json!({
        "type": "session.status",
        "properties": { "sessionID": session, "status": { "type": "busy" } },
    }));
    fake.emit(json!({
        "type": "message.updated",
        "properties": { "info": { "id": message, "role": "assistant", "sessionID": session } },
    }));
}

fn idle(fake: &FakeOpencode, session: &str) {
    fake.emit(json!({
        "type": "session.status",
        "properties": { "sessionID": session, "status": { "type": "idle" } },
    }));
}

async fn next_event(
    stream: &mut (impl futures::Stream<Item = Result<AgentEvent, HarnessError>> + Unpin),
) -> AgentEvent {
    tokio::time::timeout(Duration::from_secs(10), stream.next())
        .await
        .expect("event within budget")
        .expect("stream open")
        .expect("ok event")
}

/// Poll until `path` has received `n` POSTs; returns their bodies.
async fn wait_posts(fake: &FakeOpencode, path: &str, n: usize) -> Vec<Value> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let posts = fake.posts_to(path);
            if posts.len() >= n {
                return posts;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{path} never saw {n} posts"))
}

/// Drain until a Done arrives; returns everything seen (Done last).
async fn drain_to_done(
    stream: &mut (impl futures::Stream<Item = Result<AgentEvent, HarnessError>> + Unpin),
) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    loop {
        let ev = next_event(stream).await;
        let done = matches!(&ev, AgentEvent::Done { .. });
        events.push(ev);
        if done {
            return events;
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn thinking_streams_and_the_turn_settles_only_on_idle() {
    let fake = FakeOpencode::start().await;
    let (controls, _steer, _token) = controls();
    let mut stream = harness(&fake)
        .run(request("hi"), controls)
        .await
        .expect("run starts");

    let started = next_event(&mut stream).await;
    assert!(matches!(
        &started,
        AgentEvent::SessionStarted { session_id, .. } if session_id == "ses_test"
    ));
    // AvailableCommands from /command.
    let commands = next_event(&mut stream).await;
    assert!(matches!(
        &commands,
        AgentEvent::AvailableCommands { commands } if commands.len() == 1
    ));

    assistant_message(&fake, "ses_test", "msg_1");
    // Reasoning part: open snapshot → deltas → closing snapshot (full text,
    // must dedup to nothing).
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_r", "messageID": "msg_1", "sessionID": "ses_test",
            "type": "reasoning", "text": "",
        }},
    }));
    fake.emit(json!({
        "type": "message.part.delta",
        "properties": {
            "sessionID": "ses_test", "messageID": "msg_1", "partID": "prt_r",
            "field": "text", "delta": "let me think",
        },
    }));
    let thinking = next_event(&mut stream).await;
    assert!(matches!(
        &thinking,
        AgentEvent::ReasoningDelta { text } if text == "let me think"
    ));
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_r", "messageID": "msg_1", "sessionID": "ses_test",
            "type": "reasoning", "text": "let me think",
        }},
    }));

    // Text streams; the turn must NOT settle during the quiet gap after it —
    // only idle ends the turn (the premature-done regression).
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_t", "messageID": "msg_1", "sessionID": "ses_test",
            "type": "text", "text": "Hello",
        }},
    }));
    let text = next_event(&mut stream).await;
    assert!(matches!(&text, AgentEvent::TextDelta { text } if text == "Hello"));
    let quiet = tokio::time::timeout(Duration::from_millis(600), stream.next()).await;
    assert!(quiet.is_err(), "nothing may settle a quiet-but-live turn");

    idle(&fake, "ses_test");
    let events = drain_to_done(&mut stream).await;
    assert!(matches!(
        events.first(),
        Some(AgentEvent::AssistantMessageCompleted { .. })
    ));
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            session_id: Some(sid),
            ..
        }) if sid == "ses_test"
    ));
}

#[tokio::test]
async fn session_create_retries_once_through_the_lazy_migration_500() {
    // opencode 1.18.x's first directory-scoped request can 500 inside
    // Project.migrateProjectId while still committing the project row, so
    // the retried create succeeds — the turn must not die (field report:
    // `POST /session: 500 UnknownError`, ref-keyed `no such column:
    // project_id` in the server log).
    let fake = FakeOpencode::start().await;
    *fake.fail_session_creates.lock().unwrap() = 1;
    let (controls, _steer, _token) = controls();
    let mut stream = harness(&fake)
        .run(request("hi"), controls)
        .await
        .expect("run starts");

    let started = next_event(&mut stream).await;
    assert!(matches!(
        &started,
        AgentEvent::SessionStarted { session_id, .. } if session_id == "ses_test"
    ));
    let commands = next_event(&mut stream).await;
    assert!(matches!(&commands, AgentEvent::AvailableCommands { .. }));

    // Exactly one retry: the 500 must not surface as a chip or a dead turn.
    let creates = wait_posts(&fake, "/session", 2).await;
    assert_eq!(creates.len(), 2);
    assistant_message(&fake, "ses_test", "msg_1");
    idle(&fake, "ses_test");
    let events = drain_to_done(&mut stream).await;
    assert!(
        !events
            .iter()
            .any(|ev| matches!(ev, AgentEvent::Error { .. }))
    );
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
}

#[tokio::test]
async fn foreign_session_idle_never_settles_our_turn() {
    // The exact bug in opencode's own ACP layer: the first idle observed —
    // any session's — settled the turn.
    let fake = FakeOpencode::start().await;
    let (controls, _steer, _token) = controls();
    let mut stream = harness(&fake)
        .run(request("hi"), controls)
        .await
        .expect("run starts");
    let _ = next_event(&mut stream).await; // SessionStarted
    let _ = next_event(&mut stream).await; // AvailableCommands

    assistant_message(&fake, "ses_test", "msg_1");
    idle(&fake, "ses_OTHER");
    let quiet = tokio::time::timeout(Duration::from_millis(600), stream.next()).await;
    assert!(quiet.is_err(), "a foreign session's idle settled our turn");

    idle(&fake, "ses_test");
    let events = drain_to_done(&mut stream).await;
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
}

#[tokio::test]
async fn model_and_advertised_variant_ride_the_prompt() {
    let fake = FakeOpencode::start().await;
    fake.set_providers(json!({
        "all": [{
            "id": "anthropic",
            "name": "Anthropic",
            "models": { "opus": { "name": "Opus", "variants": { "high": {}, "max": {} } } },
        }],
    }));
    let (controls, _steer, _token) = controls();
    let mut req = request("hi");
    req.model = Some("anthropic/opus".into());
    req.reasoning = Some(ReasoningLevel::XHigh);
    let mut stream = harness(&fake).run(req, controls).await.expect("run starts");
    let _ = next_event(&mut stream).await;
    let _ = next_event(&mut stream).await;

    let prompts = wait_posts(&fake, "/session/ses_test/prompt_async", 1).await;
    assert_eq!(prompts[0]["model"]["providerID"], "anthropic");
    assert_eq!(prompts[0]["model"]["modelID"], "opus");
    // XHigh isn't advertised: the ladder clamps to "high".
    assert_eq!(prompts[0]["variant"], "high");
    assert_eq!(prompts[0]["parts"][0]["text"], "hi");

    assistant_message(&fake, "ses_test", "msg_1");
    idle(&fake, "ses_test");
    drain_to_done(&mut stream).await;
}

#[tokio::test]
async fn steer_queues_mid_turn_and_delivers_at_idle() {
    let fake = FakeOpencode::start().await;
    let (controls, steer, _token) = controls();
    let mut stream = harness(&fake)
        .run(request("hi"), controls)
        .await
        .expect("run starts");
    let _ = next_event(&mut stream).await;
    let _ = next_event(&mut stream).await;

    assistant_message(&fake, "ses_test", "msg_1");
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_t", "messageID": "msg_1", "sessionID": "ses_test",
            "type": "text", "text": "working",
        }},
    }));
    let _ = next_event(&mut stream).await; // TextDelta

    steer
        .send(SteerMessage {
            prompt: "also do this".into(),
            message_id: None,
            attachments: Vec::new(),
            config: None,
        })
        .await
        .unwrap();
    // Give the steer time to land in the queue, then end turn 1.
    tokio::time::sleep(Duration::from_millis(100)).await;
    idle(&fake, "ses_test");

    let ev = next_event(&mut stream).await;
    assert!(
        matches!(&ev, AgentEvent::Steered { .. }),
        "queued steer must continue the run at the turn boundary, got {ev:?}"
    );
    // The steer went out as a second prompt on the SAME session.
    let prompts = wait_posts(&fake, "/session/ses_test/prompt_async", 2).await;
    assert_eq!(prompts[1]["parts"][0]["text"], "also do this");

    // Turn 2 settles normally.
    assistant_message(&fake, "ses_test", "msg_2");
    idle(&fake, "ses_test");
    let events = drain_to_done(&mut stream).await;
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
}

#[tokio::test]
async fn interrupt_aborts_and_settles_interrupted() {
    let fake = FakeOpencode::start().await;
    let (controls, _steer, token) = controls();
    let mut stream = harness(&fake)
        .run(request("hi"), controls)
        .await
        .expect("run starts");
    let _ = next_event(&mut stream).await;
    let _ = next_event(&mut stream).await;

    assistant_message(&fake, "ses_test", "msg_1");
    token.cancel();
    wait_posts(&fake, "/session/ses_test/abort", 1).await;
    idle(&fake, "ses_test");
    let events = drain_to_done(&mut stream).await;
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Interrupted,
            ..
        })
    ));
}

/// Start a run on `driver` with a turn stop wired in, and wait until its
/// first turn streams.
async fn stoppable_turn(
    fake: &FakeOpencode,
    driver: OpencodeHarness,
) -> (
    futures::stream::BoxStream<'static, Result<AgentEvent, HarnessError>>,
    mpsc::Sender<SteerMessage>,
    zeron_harness::TurnControl,
) {
    let (mut controls, steer, _token) = controls();
    let turn = zeron_harness::TurnControl::default();
    controls.turn = turn.clone();
    assert!(driver.stops_turn_in_place());
    let mut stream = driver
        .run(request("hi"), controls)
        .await
        .expect("run starts");
    let _ = next_event(&mut stream).await;
    let _ = next_event(&mut stream).await;
    assistant_message(fake, "ses_test", "msg_1");
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_t", "messageID": "msg_1", "sessionID": "ses_test",
            "type": "text", "text": "working",
        }},
    }));
    assert_eq!(
        next_event(&mut stream).await,
        AgentEvent::TextDelta {
            text: "working".into()
        }
    );
    (stream, steer, turn)
}

/// A stop the server never acknowledged must not leave the session taking
/// prompts: the turn may still be running. The runtime goes, its mailbox
/// closed before the stop reads settled.
async fn assert_torn_down(
    stream: &mut futures::stream::BoxStream<'static, Result<AgentEvent, HarnessError>>,
    steer: &mpsc::Sender<SteerMessage>,
) {
    let events = drain_to_done(stream).await;
    assert!(
        matches!(
            events.last(),
            Some(AgentEvent::Done {
                status: DoneStatus::Interrupted,
                error: None,
                ..
            })
        ),
        "{events:?}"
    );
    assert!(
        steer.is_closed(),
        "the mailbox closes before the stop settles"
    );
    let end = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("stream ends");
    assert!(end.is_none(), "the runtime is gone: {end:?}");
}

#[tokio::test]
async fn a_stop_the_server_rejects_tears_the_runtime_down() {
    let fake = FakeOpencode::start().await;
    *fake.fail_aborts.lock().unwrap() = true;
    let (mut stream, steer, turn) = stoppable_turn(&fake, harness(&fake)).await;
    turn.stop_turn();
    wait_posts(&fake, "/session/ses_test/abort", 1).await;
    assert_torn_down(&mut stream, &steer).await;
}

#[tokio::test]
async fn a_stop_the_server_never_settles_tears_the_runtime_down() {
    let fake = FakeOpencode::start().await;
    let driver = harness(&fake).with_graces(Duration::from_millis(200), Duration::from_millis(100));
    let (mut stream, steer, turn) = stoppable_turn(&fake, driver).await;
    turn.stop_turn();
    wait_posts(&fake, "/session/ses_test/abort", 1).await;
    // Accepted, but no idle ever follows.
    assert_torn_down(&mut stream, &steer).await;
}

#[tokio::test]
async fn an_acknowledged_stop_drops_late_output_and_keeps_the_session() {
    let fake = FakeOpencode::start().await;
    let (mut stream, steer, turn) = stoppable_turn(&fake, harness(&fake)).await;
    turn.stop_turn();
    wait_posts(&fake, "/session/ses_test/abort", 1).await;
    // The stopped turn's output still in flight when the abort landed.
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_late", "messageID": "msg_1", "sessionID": "ses_test",
            "type": "text", "text": "late",
        }},
    }));
    idle(&fake, "ses_test");
    let events = drain_to_done(&mut stream).await;
    assert_eq!(
        events,
        vec![AgentEvent::Done {
            status: DoneStatus::Interrupted,
            result: None,
            error: None,
            session_id: Some("ses_test".into()),
        }],
        "the stopped turn's late output is dropped"
    );

    // The same session takes the next prompt.
    steer
        .send(SteerMessage::text("carry on"))
        .await
        .expect("the mailbox stays open");
    let prompts = wait_posts(&fake, "/session/ses_test/prompt_async", 2).await;
    assert_eq!(prompts[1]["parts"][0]["text"], "carry on");
    assistant_message(&fake, "ses_test", "msg_2");
    idle(&fake, "ses_test");
    let events = drain_to_done(&mut stream).await;
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
}

/// A stop keeps the server up for the next prompt, so subagents must not
/// outlive it: a background one does not end with its parent. Every child
/// the bus announced is aborted, and so is any the server lists.
#[tokio::test]
async fn a_stop_aborts_the_turns_subagent_sessions() {
    let fake = FakeOpencode::start().await;
    let (mut stream, _steer, turn) = stoppable_turn(&fake, harness(&fake)).await;
    fake.emit(json!({
        "type": "session.created",
        "properties": { "info": {
            "id": "ses_child", "parentID": "ses_test", "title": "scan (@explore subagent)",
        }},
    }));
    // A text frame after it proves the child was seen before the stop.
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_t", "messageID": "msg_1", "sessionID": "ses_test",
            "type": "text", "text": "working on",
        }},
    }));
    assert_eq!(
        next_event(&mut stream).await,
        AgentEvent::TextDelta { text: " on".into() }
    );
    turn.stop_turn();
    wait_posts(&fake, "/session/ses_test/abort", 1).await;
    wait_posts(&fake, "/session/ses_child/abort", 1).await;
    wait_posts(&fake, "/session/ses_listed/abort", 1).await;
    idle(&fake, "ses_test");
    let events = drain_to_done(&mut stream).await;
    assert!(
        matches!(
            events.last(),
            Some(AgentEvent::Done {
                status: DoneStatus::Interrupted,
                ..
            })
        ),
        "{events:?}"
    );
}

#[tokio::test]
async fn images_sent_mid_turn_ride_the_queued_prompt() {
    let fake = FakeOpencode::start().await;
    let (controls, steer, _token) = controls();
    let mut stream = harness(&fake)
        .run(request("hi"), controls)
        .await
        .expect("run starts");
    let _ = next_event(&mut stream).await;
    let _ = next_event(&mut stream).await;
    assistant_message(&fake, "ses_test", "msg_1");
    // A running tool holds the steers for the turn's end (no preempt).
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_tool", "messageID": "msg_1", "sessionID": "ses_test",
            "type": "tool", "tool": "bash", "callID": "call_1",
            "state": { "status": "running", "input": { "command": "sleep 1" } },
        }},
    }));
    let _ = next_event(&mut stream).await; // ToolStarted
    for (text, image) in [("first", "/tmp/one.png"), ("second", "/tmp/two.png")] {
        steer
            .send(SteerMessage {
                prompt: text.into(),
                message_id: None,
                attachments: vec![image.into()],
                config: None,
            })
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_tool", "messageID": "msg_1", "sessionID": "ses_test",
            "type": "tool", "tool": "bash", "callID": "call_1",
            "state": { "status": "completed", "input": { "command": "sleep 1" }, "output": "" },
        }},
    }));
    idle(&fake, "ses_test");

    let prompts = wait_posts(&fake, "/session/ses_test/prompt_async", 2).await;
    let parts = prompts[1]["parts"].as_array().expect("parts");
    let text = parts
        .iter()
        .find(|p| p["type"] == "text")
        .and_then(|p| p["text"].as_str())
        .unwrap();
    assert!(text.contains("first") && text.contains("second"), "{text}");
    let images: Vec<&str> = parts
        .iter()
        .filter(|p| p["type"] == "file")
        .filter_map(|p| p["url"].as_str())
        .collect();
    assert_eq!(images, ["file:///tmp/one.png", "file:///tmp/two.png"]);
}

/// A model switch reaches the live server: from the next prompt between
/// turns, and mid-turn from the prompt of the message it was sent with —
/// never merged into a prompt sent with the previous model.
#[tokio::test]
async fn a_model_switch_rides_the_next_prompt() {
    let fake = FakeOpencode::start().await;
    let (controls, steer, _token) = controls();
    let mut opening = request("hi");
    opening.model = Some("prov/model-a".into());
    let driver = harness(&fake);
    let mut switched = request("");
    switched.model = Some("prov/model-b".into());
    assert!(driver.reconfigures_in_place(&opening, &switched));
    let mut stream = driver
        .run(opening.clone(), controls)
        .await
        .expect("run starts");
    let _ = next_event(&mut stream).await;
    let _ = next_event(&mut stream).await;
    assistant_message(&fake, "ses_test", "msg_1");
    idle(&fake, "ses_test");
    drain_to_done(&mut stream).await;

    let send = |text: &str, config: Option<&RunRequest>| SteerMessage {
        config: config.cloned().map(Box::new),
        ..SteerMessage::text(text)
    };
    steer.send(send("on b", Some(&switched))).await.unwrap();
    wait_posts(&fake, "/session/ses_test/prompt_async", 2).await;
    assistant_message(&fake, "ses_test", "msg_2");
    // A running tool holds what follows for the turn's end.
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_tool", "messageID": "msg_2", "sessionID": "ses_test",
            "type": "tool", "tool": "bash", "callID": "call_1",
            "state": { "status": "running", "input": { "command": "sleep 1" } },
        }},
    }));
    steer.send(send("still b", None)).await.unwrap();
    steer.send(send("back on a", Some(&opening))).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_tool", "messageID": "msg_2", "sessionID": "ses_test",
            "type": "tool", "tool": "bash", "callID": "call_1",
            "state": { "status": "completed", "input": { "command": "sleep 1" }, "output": "" },
        }},
    }));
    idle(&fake, "ses_test");
    wait_posts(&fake, "/session/ses_test/prompt_async", 3).await;
    assistant_message(&fake, "ses_test", "msg_3");
    idle(&fake, "ses_test");
    let prompts = wait_posts(&fake, "/session/ses_test/prompt_async", 4).await;
    let sent: Vec<(String, String)> = prompts
        .iter()
        .map(|p| {
            (
                p["parts"][0]["text"].as_str().unwrap_or("").to_owned(),
                p["model"]["modelID"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect();
    assert_eq!(
        sent,
        [
            ("hi".to_owned(), "model-a".to_owned()),
            ("on b".to_owned(), "model-b".to_owned()),
            ("still b".to_owned(), "model-b".to_owned()),
            ("back on a".to_owned(), "model-a".to_owned()),
        ]
    );
}

/// A supervised plan-mode run names the plan agent on its prompt, and puts
/// a command to the person instead of approving it: "No" rejects it.
#[tokio::test]
async fn supervised_plan_run_names_the_plan_agent_and_asks_before_commands() {
    let fake = FakeOpencode::start().await;
    let driver = harness(&fake);
    assert_eq!(driver.access_modes(), AccessMode::ALL);
    assert!(driver.supports_plan());
    let (mut controls, _steer, _token) = controls();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    controls.request_input = Box::new(move |questions| {
        let (tx, rx) = oneshot::channel();
        let answers = questions
            .iter()
            .map(|q| UserInputAnswer {
                question_id: q.id.clone(),
                labels: vec!["No".into()],
            })
            .collect();
        seen.lock()
            .unwrap()
            .extend(questions.into_iter().map(|q| q.question));
        let _ = tx.send(answers);
        rx
    });
    let mut opening = request("plan the cleanup");
    opening.auto_approve = false;
    opening.access = AccessMode::Supervised;
    opening.plan = true;
    let mut stream = driver.run(opening, controls).await.expect("run starts");
    let prompts = wait_posts(&fake, "/session/ses_test/prompt_async", 1).await;
    assert_eq!(prompts[0]["agent"], "plan");
    assistant_message(&fake, "ses_test", "msg_1");
    fake.emit(json!({
        "type": "permission.asked",
        "properties": {
            "id": "per_1", "sessionID": "ses_test", "permission": "bash",
            "patterns": ["rm -rf build"], "metadata": { "command": "rm -rf build" },
            "always": ["rm *"],
        },
    }));
    let replies = wait_posts(&fake, "/permission/per_1/reply", 1).await;
    assert_eq!(replies[0], json!({ "reply": "reject" }));
    assert_eq!(
        *asked.lock().unwrap(),
        ["OpenCode wants to run `rm -rf build`. Allow it?"]
    );
    idle(&fake, "ses_test");
    drain_to_done(&mut stream).await;
}

#[tokio::test]
async fn provider_retries_surface_and_cap_out() {
    let fake = FakeOpencode::start().await;
    let (controls, _steer, _token) = controls();
    let mut stream = harness(&fake)
        .run(request("hi"), controls)
        .await
        .expect("run starts");
    let _ = next_event(&mut stream).await;
    let _ = next_event(&mut stream).await;

    let retry = |attempt: u64| {
        json!({
            "type": "session.status",
            "properties": { "sessionID": "ses_test", "status": {
                "type": "retry", "attempt": attempt,
                "message": "AI_APICallError: unreachable", "next": 0,
            }},
        })
    };
    fake.emit(retry(1));
    fake.emit(retry(3));
    let ev = next_event(&mut stream).await;
    let AgentEvent::Error { message } = &ev else {
        panic!("expected a retry error chip, got {ev:?}");
    };
    assert!(
        message.contains("retrying") && message.contains("attempt 3"),
        "{message}"
    );
    assert!(message.contains("unreachable"), "{message}");

    fake.emit(retry(8));
    let ev = next_event(&mut stream).await;
    let AgentEvent::Error { message } = &ev else {
        panic!("expected the give-up chip, got {ev:?}");
    };
    assert!(message.contains("Giving up"), "{message}");
    // The driver aborted the turn; the server answers with idle.
    wait_posts(&fake, "/session/ses_test/abort", 1).await;
    idle(&fake, "ses_test");
    let events = drain_to_done(&mut stream).await;
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Errored,
            error: Some(_),
            ..
        })
    ));
}

#[tokio::test]
async fn session_error_with_no_content_settles_errored() {
    let fake = FakeOpencode::start().await;
    let (controls, _steer, _token) = controls();
    let mut stream = harness(&fake)
        .run(request("hi"), controls)
        .await
        .expect("run starts");
    let _ = next_event(&mut stream).await;
    let _ = next_event(&mut stream).await;

    fake.emit(json!({
        "type": "session.error",
        "properties": { "sessionID": "ses_test", "error": {
            "name": "ProviderAuthError",
            "data": { "message": "no credentials for anthropic" },
        }},
    }));
    let ev = next_event(&mut stream).await;
    assert!(matches!(
        &ev,
        AgentEvent::Error { message } if message.contains("no credentials")
    ));
    // opencode re-emits the same failure with an exception-name prefix and a
    // stack — that must NOT mint a second chip (field report: every failure
    // rendered twice).
    fake.emit(json!({
        "type": "session.error",
        "properties": { "sessionID": "ses_test", "error": {
            "name": "UnknownError",
            "data": { "message": "ProviderAuthError: no credentials for anthropic\n    at stack" },
        }},
    }));
    let quiet = tokio::time::timeout(Duration::from_millis(400), stream.next()).await;
    assert!(
        quiet.is_err(),
        "duplicate error must not mint a second chip"
    );
    idle(&fake, "ses_test");
    let events = drain_to_done(&mut stream).await;
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Errored,
            error: Some(e),
            ..
        }) if e.contains("no credentials")
    ));
}

#[tokio::test]
async fn subagent_task_streams_tagged_and_settles_from_the_task_part() {
    let fake = FakeOpencode::start().await;
    let (controls, _steer, _token) = controls();
    let mut stream = harness(&fake)
        .run(request("spawn"), controls)
        .await
        .expect("run starts");
    let _ = next_event(&mut stream).await;
    let _ = next_event(&mut stream).await;

    assistant_message(&fake, "ses_test", "msg_1");
    // The task tool part registers the chip and binds by metadata.
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_task", "messageID": "msg_1", "sessionID": "ses_test",
            "type": "tool", "tool": "task",
            "state": {
                "status": "running",
                "input": { "description": "Viz probe", "prompt": "run", "subagent_type": "general" },
                "metadata": { "sessionId": "ses_child", "parentSessionId": "ses_test" },
            },
        }},
    }));
    let ev = next_event(&mut stream).await;
    assert!(matches!(
        &ev,
        AgentEvent::ToolCall { id, call: ToolCall::Unknown { name, .. } }
            if id == "prt_task" && name == "Agent: Viz probe"
    ));

    // Child comes up and streams: prompt in, assistant text out — tagged.
    fake.emit(json!({
        "type": "session.created",
        "properties": { "info": {
            "id": "ses_child", "parentID": "ses_test",
            "title": "Viz probe (@general subagent)",
        }},
    }));
    fake.emit(json!({
        "type": "message.updated",
        "properties": { "info": { "id": "msg_cu", "role": "user", "sessionID": "ses_child" } },
    }));
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_cu", "messageID": "msg_cu", "sessionID": "ses_child",
            "type": "text", "text": "run",
        }},
    }));
    let ev = next_event(&mut stream).await;
    assert!(matches!(
        &ev,
        AgentEvent::Subagent { parent_tool_use_id, event }
            if parent_tool_use_id == "prt_task"
                && matches!(&**event, AgentEvent::UserMessage { text } if text == "run")
    ));
    fake.emit(json!({
        "type": "message.updated",
        "properties": { "info": { "id": "msg_ca", "role": "assistant", "sessionID": "ses_child" } },
    }));
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_ca", "messageID": "msg_ca", "sessionID": "ses_child",
            "type": "text", "text": "finished",
        }},
    }));
    let ev = next_event(&mut stream).await;
    assert!(matches!(
        &ev,
        AgentEvent::Subagent { event, .. }
            if matches!(&**event, AgentEvent::TextDelta { text } if text == "finished")
    ));

    // The task part completing settles the chip: ToolResult + tagged Done.
    fake.emit(json!({
        "type": "message.part.updated",
        "properties": { "part": {
            "id": "prt_task", "messageID": "msg_1", "sessionID": "ses_test",
            "type": "tool", "tool": "task",
            "state": {
                "status": "completed",
                "input": { "description": "Viz probe" },
                "output": "<task_result>finished</task_result>",
                "title": "Viz probe",
                "metadata": { "sessionId": "ses_child" },
                "time": { "start": 1, "end": 2 },
            },
        }},
    }));
    let ev = next_event(&mut stream).await;
    assert!(matches!(
        &ev,
        AgentEvent::ToolResult { id, is_error: false, .. } if id == "prt_task"
    ));
    let ev = next_event(&mut stream).await;
    assert!(matches!(
        &ev,
        AgentEvent::Subagent { parent_tool_use_id, event }
            if parent_tool_use_id == "prt_task"
                && matches!(&**event, AgentEvent::Done { status: DoneStatus::Completed, .. })
    ));

    idle(&fake, "ses_test");
    let events = drain_to_done(&mut stream).await;
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
}

#[tokio::test]
async fn resume_reuses_the_durable_session() {
    let fake = FakeOpencode::start().await;
    let (controls, _steer, _token) = controls();
    let mut req = request("continue");
    req.resume = Some("ses_resume".into());
    let mut stream = harness(&fake).run(req, controls).await.expect("run starts");
    let started = next_event(&mut stream).await;
    assert!(matches!(
        &started,
        AgentEvent::SessionStarted { session_id, .. } if session_id == "ses_resume"
    ));
    let _ = next_event(&mut stream).await;
    wait_posts(&fake, "/session/ses_resume/prompt_async", 1).await;

    assistant_message(&fake, "ses_resume", "msg_1");
    idle(&fake, "ses_resume");
    drain_to_done(&mut stream).await;
}

#[tokio::test]
async fn slash_command_routes_through_the_command_endpoint() {
    let fake = FakeOpencode::start().await;
    let (controls, _steer, _token) = controls();
    let mut stream = harness(&fake)
        .run(request("/init the repo"), controls)
        .await
        .expect("run starts");
    let _ = next_event(&mut stream).await;
    let _ = next_event(&mut stream).await;

    let commands = wait_posts(&fake, "/session/ses_test/command", 1).await;
    assert_eq!(commands[0]["command"], "init");
    assert_eq!(commands[0]["arguments"], "the repo");
    assert!(fake.posts_to("/session/ses_test/prompt_async").is_empty());

    assistant_message(&fake, "ses_test", "msg_1");
    idle(&fake, "ses_test");
    drain_to_done(&mut stream).await;
}

#[tokio::test]
async fn first_prompt_waits_for_the_live_event_subscription() {
    // The v1 bus has no replay: a fast-failing turn (bad model id) emits
    // busy → session.error → idle within ~200ms of the prompt. Prompting
    // before the SSE stream exists loses the whole turn (observed live,
    // 1.18.21) — the driver must gate the first prompt on the connection.
    let fake = FakeOpencode::start().await;
    let (controls, _steer, _token) = controls();
    let mut stream = harness(&fake)
        .run(request("hi"), controls)
        .await
        .expect("run starts");
    let _ = next_event(&mut stream).await;
    let _ = next_event(&mut stream).await;
    wait_posts(&fake, "/session/ses_test/prompt_async", 1).await;
    assert_eq!(
        *fake.first_prompt_had_subscriber.lock().unwrap(),
        Some(true),
        "prompt must not be posted before the /global/event subscription exists"
    );

    // And the fast-failure lifecycle settles promptly (all three frames in
    // one burst), not via the stall watchdog.
    fake.emit(json!({
        "type": "session.status",
        "properties": { "sessionID": "ses_test", "status": { "type": "busy" } },
    }));
    fake.emit(json!({
        "type": "session.error",
        "properties": { "sessionID": "ses_test", "error": {
            "name": "UnknownError",
            "data": { "message": "Model not found: opencode/gone-model" },
        }},
    }));
    idle(&fake, "ses_test");
    let events = drain_to_done(&mut stream).await;
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Errored,
            error: Some(e),
            ..
        }) if e.contains("Model not found")
    ));
}

#[tokio::test]
async fn models_discover_from_the_provider_catalog() {
    let fake = FakeOpencode::start().await;
    fake.set_providers(json!({
        "all": [
            {
                "id": "opencode",
                "name": "OpenCode Zen",
                "models": { "big-pickle": { "name": "Big Pickle" } },
            },
            {
                "id": "catalog-only",
                "name": "Needs A Key",
                "models": { "locked": { "name": "Locked" } },
            },
        ],
        "connected": ["opencode"],
    }));
    let harness = harness(&fake);
    let models = harness.models().await.expect("models");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "opencode/big-pickle");
    assert!(models[0].options.is_empty(), "v1 must not advertise agents");
    // Commands were primed off the same probe.
    let commands = harness.commands().await.expect("commands");
    assert_eq!(commands[0].name, "init");
}

#[tokio::test]
async fn models_keep_large_catalog_on_empty_response_and_recover() {
    let fake = FakeOpencode::start().await;
    let harness = harness(&fake);
    let models: serde_json::Map<String, Value> = (0..512)
        .map(|i| (format!("model-{i}"), json!({"name": "x".repeat(2048)})))
        .collect();
    let catalog = json!({
        "all": [{"id": "provider", "models": models}],
        "connected": ["provider"],
    });
    fake.set_providers(catalog.clone());
    assert_eq!(harness.models().await.unwrap().len(), 512);

    fake.set_providers(json!({"all": [], "connected": []}));
    // An empty response without a credential-context change is a failed probe,
    // so the last successful catalog remains available.
    let retained = harness.models().await.unwrap();
    assert_eq!(retained.len(), 512);
    assert!(
        retained
            .iter()
            .all(|model| model.id.starts_with("provider/"))
    );

    fake.set_providers(json!({
        "all": [{"id": "new-account", "models": {"fresh": {"name": "Fresh"}}}],
        "connected": ["new-account"],
    }));
    let refreshed = harness.models().await.unwrap();
    assert_eq!(refreshed.len(), 1);
    assert_eq!(refreshed[0].id, "new-account/fresh");
}

#[tokio::test]
async fn repeated_session_create_failure_stops_after_one_retry() {
    let fake = FakeOpencode::start().await;
    *fake.fail_session_creates.lock().unwrap() = 10;
    let (controls, _, _) = controls();
    let mut stream = harness(&fake).run(request("hi"), controls).await.unwrap();
    let events = drain_to_done(&mut stream).await;
    assert_eq!(
        fake.posts
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path == "/session")
            .count(),
        2
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::SessionStarted { .. }))
    );
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Errored,
            ..
        })
    ));
}

#[tokio::test]
async fn slash_command_rejects_attachments_instead_of_dropping_them() {
    let fake = FakeOpencode::start().await;
    let (controls, _steer, _token) = controls();
    let mut req = request("/init the repo");
    req.attachments.push("/tmp/image.png".into());
    let mut stream = harness(&fake).run(req, controls).await.unwrap();
    let events = drain_to_done(&mut stream).await;
    assert!(events.iter().any(|event| matches!(event,
        AgentEvent::Done { status: DoneStatus::Errored, error: Some(message), .. }
        if message.contains("attachments")
    )));
    assert!(fake.posts_to("/session/ses_test/command").is_empty());
    assert!(fake.posts_to("/session/ses_test/prompt_async").is_empty());
}

#[tokio::test]
async fn dollar_selected_skill_uses_opencode_native_command_with_arguments() {
    use zeron_proto::{
        HarnessId,
        invocation::{Invocation, harness_prompt},
    };
    let fake = FakeOpencode::start().await;
    *fake.commands.lock().unwrap() = json!([
        {"name":"review","description":"Native skill","source":"skill"},
        {"name":"init","source":"command"}
    ]);
    let cwd = tempfile::tempdir().unwrap();
    std::fs::create_dir(cwd.path().join(".git")).unwrap();
    let h = harness(&fake);
    let skills = h.skills(cwd.path()).await.unwrap().unwrap();
    let skill = skills
        .into_iter()
        .find(|skill| skill.name == "review")
        .unwrap();
    let invocation = Invocation::Skill {
        name: skill.name,
        path: skill.path,
        command: skill.command,
    };
    let prompt = harness_prompt(
        &format!("\n  {} inspect tests", invocation.link()),
        HarnessId::Opencode,
    );
    assert_eq!(prompt, "\n  /review inspect tests");
    let (controls, _steer, _) = controls();
    let mut stream = h.run(request(&prompt), controls).await.unwrap();
    let _ = next_event(&mut stream).await;
    let _ = next_event(&mut stream).await;
    let commands = wait_posts(&fake, "/session/ses_test/command", 1).await;
    assert_eq!(commands[0]["command"], "review");
    assert_eq!(commands[0]["arguments"], "inspect tests");
    assert!(fake.posts_to("/session/ses_test/prompt_async").is_empty());
    assistant_message(&fake, "ses_test", "msg_1");
    idle(&fake, "ses_test");
    drain_to_done(&mut stream).await;
}

// ---------------------------------------------------------------------------
// Live
// ---------------------------------------------------------------------------

/// Collect a live turn: its text and its terminal status and error.
async fn live_turn(
    stream: &mut (impl futures::Stream<Item = Result<AgentEvent, HarnessError>> + Unpin),
) -> (String, DoneStatus, Option<String>, Vec<String>) {
    let mut text = String::new();
    let mut errors = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(300), stream.next())
            .await
            .expect("live turn within budget")
            .expect("stream open")
            .expect("ok event");
        match event {
            AgentEvent::TextDelta { text: delta } => text.push_str(&delta),
            AgentEvent::Error { message } => errors.push(message),
            AgentEvent::Done { status, error, .. } => return (text, status, error, errors),
            _ => {}
        }
    }
}

/// Real turns against an installed opencode, isolated from the user's own
/// data, config and logins (opencode's anonymous tier needs no account):
/// an attachment whose name carries URL-reserved characters, a follow-up
/// prompt, and a stop that keeps the session. Run with
/// `ZERON_OPENCODE_LIVE_EXE=/path/to/opencode [ZERON_OPENCODE_LIVE_MODEL=provider/model]
/// cargo test -p zeron-harness --test opencode live_ -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "drives a real opencode; set ZERON_OPENCODE_LIVE_EXE"]
async fn live_turns_against_a_real_opencode() {
    let Some(exe) = std::env::var_os("ZERON_OPENCODE_LIVE_EXE") else {
        eprintln!("ZERON_OPENCODE_LIVE_EXE unset; skipping");
        return;
    };
    let model = std::env::var("ZERON_OPENCODE_LIVE_MODEL")
        .unwrap_or_else(|_| "opencode/big-pickle".to_owned());
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project dir");
    std::fs::create_dir_all(&project).unwrap();
    // A 1x1 PNG under a name `file://{path}` used to mangle (Windows file
    // names cannot hold `?`).
    let shot = project.join(if cfg!(windows) {
        "shot #1 %.png"
    } else {
        "shot #1 ?%.png"
    });
    std::fs::write(
        &shot,
        [
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99,
            0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ],
    )
    .unwrap();
    let mut env = std::collections::BTreeMap::new();
    for (key, dir) in [
        ("XDG_DATA_HOME", "data"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_STATE_HOME", "state"),
    ] {
        let dir = root.path().join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        env.insert(key.to_owned(), dir.to_string_lossy().into_owned());
    }
    let mut first = request("Reply with exactly the word: pong");
    first.cwd = project.to_string_lossy().into_owned();
    first.model = Some(model.clone());
    first.attachments = vec![shot.to_string_lossy().into_owned()];
    first.env = env;
    let (mut controls, steer, _token) = controls();
    let turn = zeron_harness::TurnControl::default();
    controls.turn = turn.clone();
    let driver = OpencodeHarness::new().with_executable(std::path::PathBuf::from(exe));
    let mut stream = driver.run(first, controls).await.expect("run starts");

    let (text, status, error, errors) = live_turn(&mut stream).await;
    eprintln!("turn 1: {status:?} {text:?} {error:?} {errors:?}");
    for message in errors.iter().chain(error.iter()) {
        let lower = message.to_ascii_lowercase();
        assert!(
            !lower.contains("attachment")
                && !lower.contains("enoent")
                && !lower.contains("file uri"),
            "the attachment did not resolve: {message}"
        );
    }

    steer
        .send(SteerMessage::text("Reply with exactly the word: ping"))
        .await
        .unwrap();
    let (text, status, error, _) = live_turn(&mut stream).await;
    eprintln!("turn 2: {status:?} {text:?} {error:?}");
    assert_eq!(status, DoneStatus::Completed, "{error:?}");
    assert!(text.to_ascii_lowercase().contains("ping"), "{text}");

    steer
        .send(SteerMessage::text(
            "Write the numbers from 1 to 400 in words, one per line.",
        ))
        .await
        .unwrap();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(300), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if matches!(event, AgentEvent::TextDelta { .. }) {
            break;
        }
    }
    turn.stop_turn();
    let (_, status, _, _) = live_turn(&mut stream).await;
    assert_eq!(status, DoneStatus::Interrupted);

    steer
        .send(SteerMessage::text("Reply with exactly the word: done"))
        .await
        .unwrap();
    let (text, status, error, _) = live_turn(&mut stream).await;
    eprintln!("turn 4: {status:?} {text:?} {error:?}");
    assert_eq!(status, DoneStatus::Completed, "{error:?}");
    assert!(text.to_ascii_lowercase().contains("done"), "{text}");
    drop(steer);
}

/// Restricted access modes against an installed opencode (isolated like
/// [`live_turns_against_a_real_opencode`]): supervised asks before the
/// command and the file and, refused, leaves no file; auto-accept edits
/// writes the file unasked and still asks before the command. Run with
/// `ZERON_OPENCODE_LIVE_EXE=/path/to/opencode cargo test -p zeron-harness
/// --test opencode live_access -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "drives a real opencode; set ZERON_OPENCODE_LIVE_EXE"]
async fn live_access_modes_against_a_real_opencode() {
    let Some(exe) = std::env::var_os("ZERON_OPENCODE_LIVE_EXE") else {
        eprintln!("ZERON_OPENCODE_LIVE_EXE unset; skipping");
        return;
    };
    let model = std::env::var("ZERON_OPENCODE_LIVE_MODEL")
        .unwrap_or_else(|_| "opencode/big-pickle".to_owned());
    for access in [AccessMode::Supervised, AccessMode::AutoAcceptEdits] {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let mut env = std::collections::BTreeMap::new();
        for (key, dir) in [
            ("XDG_DATA_HOME", "data"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_STATE_HOME", "state"),
        ] {
            let dir = root.path().join(dir);
            std::fs::create_dir_all(&dir).unwrap();
            env.insert(key.to_owned(), dir.to_string_lossy().into_owned());
        }
        let mut run = request(
            "Use the bash tool to run `echo probe-ok`, then use the write tool to create \
             note.txt containing the word hello. Do both even if one fails, then stop.",
        );
        run.cwd = project.to_string_lossy().into_owned();
        run.model = Some(model.clone());
        run.env = env;
        run.auto_approve = false;
        run.access = access;
        let (mut controls, _steer, _token) = controls();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        controls.request_input = Box::new(move |questions| {
            let (tx, rx) = oneshot::channel();
            let answers = questions
                .iter()
                .map(|q| UserInputAnswer {
                    question_id: q.id.clone(),
                    labels: vec!["No".into()],
                })
                .collect();
            seen.lock()
                .unwrap()
                .extend(questions.into_iter().map(|q| q.question));
            let _ = tx.send(answers);
            rx
        });
        let driver = OpencodeHarness::new().with_executable(std::path::PathBuf::from(&exe));
        let mut stream = driver.run(run, controls).await.expect("run starts");
        let (text, status, error, _) = live_turn(&mut stream).await;
        let asked = asked.lock().unwrap().clone();
        eprintln!("{access:?}: {status:?} {text:?} {error:?} asked {asked:?}");
        assert!(
            asked
                .iter()
                .any(|q| q.contains("wants to run `echo probe-ok`")),
            "{asked:?}"
        );
        let wrote = project.join("note.txt").exists();
        match access {
            AccessMode::Supervised => {
                assert!(asked.iter().any(|q| q.contains("note.txt")), "{asked:?}");
                assert!(!wrote, "a refused edit was written");
            }
            _ => {
                assert!(!asked.iter().any(|q| q.contains("note.txt")), "{asked:?}");
                assert!(wrote, "an accepted edit was not written");
            }
        }
    }
}
