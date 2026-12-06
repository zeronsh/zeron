use super::*;
use serde_json::json;
use std::{net::TcpListener, rc::Rc, sync::mpsc, thread, time::Duration};
use zgx_script::{ScriptHost, Value, testing::TestApp};

struct LocalRpc {
    rpc: Rpc,
    requests: mpsc::Receiver<Json>,
    server: thread::JoinHandle<()>,
}

impl LocalRpc {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (send, requests) = mpsc::channel();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            loop {
                match socket.read() {
                    Ok(tungstenite::Message::Text(text)) => {
                        if send
                            .send(serde_json::from_str::<Json>(&text).unwrap())
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(tungstenite::Message::Close(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let rpc = runtime.block_on(engine::rpc::connect(port, None)).unwrap();
        Self {
            rpc,
            requests,
            server,
        }
    }

    fn before_barrier(&self) -> Vec<Json> {
        drop(self.rpc.call("TestBarrier", json!({})));
        let mut frames = Vec::new();
        loop {
            let frame = self
                .requests
                .recv_timeout(Duration::from_secs(2))
                .expect("the RPC server receives the barrier");
            if frame["method"] == "TestBarrier" {
                return frames;
            }
            frames.push(frame);
        }
    }

    fn shutdown(self) {
        drop(self.rpc);
        self.server.join().unwrap();
    }
}

fn method_frames(frames: &[Json]) -> Vec<Json> {
    frames
        .iter()
        .filter(|frame| frame["method"].is_string())
        .cloned()
        .collect()
}

fn methods(frames: &[Json]) -> Vec<&str> {
    frames
        .iter()
        .filter_map(|frame| frame["method"].as_str())
        .collect()
}

fn test_view(app: &TestApp) -> Rc<View> {
    Rc::new(View {
        session: app.host.shared("test.chat.session", Value::Nil),
        messages: app
            .host
            .shared("test.chat.messages", Value::List(Rc::from([]))),
        subagents: app
            .host
            .shared("test.chat.subagents", Value::List(Rc::from([]))),
        draft: app.host.shared("test.chat.draft", draft_value("", "")),
        rpc: RefCell::default(),
        open: RefCell::default(),
        pending: RefCell::default(),
        generation: Cell::new(0),
        snapshot: Cell::new(false),
        focus_pending: Cell::new(false),
    })
}

fn test_app() -> TestApp {
    TestApp::new(|runtime| ScriptHost::inline(runtime, "app", "return ui.text { \"x\" }"))
}

fn cached_chat(chats: &Rc<Chats>, id: &str) {
    chats.keep_let_go(Some(Open {
        id: id.into(),
        entries: vec![Entry::new(json!({
            "id": "cached-message",
            "role": "user",
            "parts": [{ "id": "cached-part", "kind": "text", "text": "cached row" }],
            "createdAt": 1_762_000_000_000_i64
        }))],
        heard: true,
        ..Open::default()
    }));
}

#[test]
fn connected_open_focuses_before_watching_without_waiting_to_paint() {
    let app = test_app();
    let view = test_view(&app);
    cached_chat(&CHATS.with(Rc::clone), "chat-a");
    let fixture = LocalRpc::new();
    view.connected(&fixture.rpc);
    assert!(fixture.before_barrier().is_empty());

    view.open_chat(Some("chat-a".into()));

    assert!(
        format!("{:?}", view.messages.signal().with_untracked(Clone::clone)).contains("cached row")
    );
    assert_eq!(
        view.session
            .signal()
            .with_untracked(Clone::clone)
            .field("id"),
        Some(&Value::from("chat-a"))
    );
    let calls = method_frames(&fixture.before_barrier());
    assert_eq!(
        methods(&calls),
        [
            "FocusChat",
            "WatchDocMessages",
            "WatchQueue",
            "WatchWaitingMessages"
        ]
    );
    assert_eq!(calls[0]["params"], json!({ "chatId": "chat-a" }));
    assert_eq!(calls[1]["params"]["chatId"], "chat-a");

    drop(view);
    fixture.shutdown();
}

#[test]
fn reopening_resubscribing_reconnecting_and_clearing_do_not_refocus() {
    let app = test_app();
    let view = test_view(&app);
    let fixture = LocalRpc::new();
    view.connected(&fixture.rpc);
    view.open_chat(Some("chat-a".into()));
    fixture.before_barrier();

    view.open_chat(Some("chat-a".into()));
    view.resubscribe();
    view.connected(&fixture.rpc);
    view.open_chat(None);

    let calls = method_frames(&fixture.before_barrier());
    assert_eq!(
        calls
            .iter()
            .filter(|frame| frame["method"] == "FocusChat")
            .count(),
        0
    );
    assert_eq!(
        calls
            .iter()
            .filter(|frame| frame["method"] == "WatchDocMessages")
            .count(),
        2
    );

    drop(view);
    fixture.shutdown();
}

#[test]
fn switching_chats_focuses_the_new_chat_before_its_watch() {
    let app = test_app();
    let view = test_view(&app);
    let fixture = LocalRpc::new();
    view.connected(&fixture.rpc);
    view.open_chat(Some("chat-a".into()));
    fixture.before_barrier();

    view.open_chat(Some("chat-b".into()));

    let calls = method_frames(&fixture.before_barrier());
    assert_eq!(
        methods(&calls),
        [
            "FocusChat",
            "WatchDocMessages",
            "WatchQueue",
            "WatchWaitingMessages"
        ]
    );
    assert_eq!(calls[0]["params"], json!({ "chatId": "chat-b" }));
    assert_eq!(calls[1]["params"]["chatId"], "chat-b");

    drop(view);
    fixture.shutdown();
}

#[test]
fn preconnect_switch_focuses_only_the_current_chat_before_its_watch() {
    let app = test_app();
    let view = test_view(&app);
    view.open_chat(Some("chat-a".into()));
    view.open_chat(Some("chat-b".into()));
    let fixture = LocalRpc::new();

    view.connected(&fixture.rpc);
    let first = method_frames(&fixture.before_barrier());
    assert_eq!(
        methods(&first),
        [
            "FocusChat",
            "WatchDocMessages",
            "WatchQueue",
            "WatchWaitingMessages"
        ]
    );
    assert_eq!(first[0]["params"], json!({ "chatId": "chat-b" }));
    assert_eq!(first[1]["params"]["chatId"], "chat-b");

    view.connected(&fixture.rpc);
    let second = method_frames(&fixture.before_barrier());
    assert_eq!(
        second
            .iter()
            .filter(|frame| frame["method"] == "FocusChat")
            .count(),
        0
    );
    assert_eq!(
        second
            .iter()
            .filter(|frame| frame["method"] == "WatchDocMessages")
            .count(),
        1
    );

    drop(view);
    fixture.shutdown();
}

#[test]
fn frozen_same_id_keeps_pending_focus_but_frozen_and_creating_chats_do_not_focus() {
    let fixture = LocalRpc::new();

    let same_app = test_app();
    let same_view = test_view(&same_app);
    same_view.open_chat(Some("chat-a".into()));
    same_view.open_frozen("chat-a".into(), None);
    same_view.connected(&fixture.rpc);
    let same_calls = method_frames(&fixture.before_barrier());
    assert_eq!(same_calls[0]["method"], "FocusChat");
    assert_eq!(same_calls[0]["params"], json!({ "chatId": "chat-a" }));
    assert_eq!(same_calls[1]["method"], "WatchDocMessages");
    assert_eq!(same_calls[1]["params"]["chatId"], "chat-a");
    drop(same_view);
    fixture.before_barrier();

    let frozen_app = test_app();
    let frozen_view = test_view(&frozen_app);
    frozen_view.open_chat(Some("chat-a".into()));
    frozen_view.open_frozen("snapshot".into(), None);
    frozen_view.connected(&fixture.rpc);
    let frozen_calls = method_frames(&fixture.before_barrier());
    assert!(frozen_calls.is_empty());
    drop(frozen_view);

    let creating_app = test_app();
    let creating_view = test_view(&creating_app);
    CHATS.with(|chats| {
        chats
            .creating
            .borrow_mut()
            .insert("creating".into(), json!({ "id": "creating" }));
    });
    creating_view.open_chat(Some("creating".into()));
    creating_view.connected(&fixture.rpc);
    CHATS.with(|chats| {
        chats.creating.borrow_mut().remove("creating");
    });
    assert!(method_frames(&fixture.before_barrier()).is_empty());

    drop(creating_view);
    fixture.shutdown();
}
