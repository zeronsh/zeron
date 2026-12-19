use super::*;
use zgx_script::testing::TestApp;

fn open_chat() -> (TestApp, Rc<View>) {
    let app = TestApp::new(|runtime| {
        ScriptHost::new(
            runtime,
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/activity_fixture.luau"),
        )
    });
    let view = Rc::new(View {
        session: app.host.shared("test.session", Value::Nil),
        messages: app.host.shared("test.messages", Value::Nil),
        draft: app.host.shared("test.draft", Value::Nil),
        rpc: RefCell::default(),
        open: RefCell::default(),
        pending: RefCell::default(),
        subagents: app.host.shared("test.subagents", Value::Nil),
        generation: Cell::new(0),
        snapshot: Cell::new(false),
    });
    CHATS.with(|chats| chats.made("stream-chat", json!({ "id": "stream-chat" })));
    view.open_chat(Some("stream-chat".into()));
    (app, view)
}

fn json_of(state: &Shared) -> Json {
    state.with_untracked(|value| serde_json::from_str(&value.to_json()).unwrap())
}

fn text_blocks(view: &View) -> Vec<(String, String)> {
    let messages = json_of(&view.messages);
    let reply = messages.as_array().unwrap().iter().find(|m| m["id"] == "a").expect("the reply has a row");
    reply["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["kind"] == "text")
        .map(|b| (b["id"].as_str().unwrap().to_owned(), b["text"].as_str().unwrap().to_owned()))
        .collect()
}

#[test]
fn a_text_part_that_begins_empty_shows_its_words_while_they_stream() {
    let (_app, view) = open_chat();
    let user = json!({ "id": "u", "role": "user", "createdAt": 1000,
        "parts": [{ "id": "p", "kind": "text", "text": "hi" }] });
    let reply = json!({ "id": "a", "role": "assistant", "status": "streaming", "createdAt": 2000, "parts": [
        { "kind": "reasoning", "id": "r0", "text": "Thinking it over." },
        { "kind": "text", "id": "t1", "text": "" },
    ] });
    view.heard_frame(json!({ "reset": [user, reply] }));
    assert!(text_blocks(&view).is_empty(), "an empty text part has no block yet");

    let append = |text: &str, len: usize| {
        json!({ "upsert": [], "remove": [], "append": [{ "entry": "a", "part": "t1", "text": text, "len": len }], "count": 2 })
    };
    view.heard_frame(append("Hello", 5));
    assert_eq!(text_blocks(&view), vec![("t1".to_owned(), "Hello".to_owned())], "its first words make its block");
    let draft = json_of(&view.draft);
    assert_eq!((draft["part"].as_str(), draft["part_text"].as_str()), (Some("t1"), Some("Hello")));

    let before = json_of(&view.messages);
    view.heard_frame(append(" there", 11));
    assert_eq!(json_of(&view.messages), before);
    assert_eq!(json_of(&view.draft)["part_text"], "Hello there");
}

#[test]
fn goal_deltas_update_the_session_without_rebuilding_the_transcript() {
    let (_app, view) = open_chat();
    let goal = json!({
        "id": "g", "objective": "Ship it", "status": "active", "maxRounds": 25,
        "iteration": 2, "pending": { "kind": "turn", "round": 2, "startedAt": 1000 },
        "verdicts": [{ "iteration": 1, "nextAction": "Fix tests", "verifierChatId": "v" }]
    });
    let reply = json!({ "id": "a", "role": "assistant", "status": "streaming", "parts": [
        { "kind": "text", "id": "t", "text": "Hello" }
    ] });
    view.heard_frame(json!({ "reset": [reply], "goal": goal }));
    assert_eq!(json_of(&view.session)["goal"], goal);
    let messages = view.messages.with_untracked(Clone::clone);
    let current_goal = || view.session.with_untracked(|s| s.field("goal").cloned().unwrap_or_default());
    let original = current_goal();
    let append = || json!({ "append": [{ "entry": "a", "part": "t", "text": "!" }], "count": 1 });
    view.heard_frame(append());
    view.publish_session();
    assert!(matches!((&original, current_goal()), (Value::Map(a), Value::Map(b)) if zgx_script::Slice::ptr_eq(a, &b)));

    let mut verifying = goal;
    verifying["status"] = json!("verifying");
    let mut frame = append();
    frame["goal"] = verifying.clone();
    view.heard_frame(frame);
    assert_eq!(json_of(&view.session)["goal"], verifying);
    assert_eq!(json_of(&view.draft)["part_text"], "Hello!!");
    view.heard_frame(json!({ "goal": { "id": "g", "status": "paused" }, "count": 1 }));
    assert_eq!(json_of(&view.session)["goal"]["status"], "paused");
    view.heard_frame(json!({ "goalCleared": true, "count": 1 }));
    assert!(matches!(current_goal(), Value::Nil));
    assert!(matches!((messages, view.messages.with_untracked(Clone::clone)),
        (Value::List(a), Value::List(b)) if zgx_script::Slice::ptr_eq(&a, &b)));
}

#[test]
fn cached_goals_belong_to_their_chat_and_opening_frames_replace_them() {
    let (_app, view) = open_chat();
    let goal = json!({ "id": "g", "objective": "Ship it" });
    view.heard_frame(json!({ "reset": [], "goal": goal }));
    view.open_chat(Some("other".into()));
    assert!(json_of(&view.session)["goal"].is_null());
    view.open_chat(Some("stream-chat".into()));
    assert_eq!(json_of(&view.session)["goal"], goal);
    view.heard_frame(json!({ "reset": [], "historyPending": true, "goal": { "id": "g", "status": "complete" } }));
    assert_eq!(json_of(&view.session)["goal"]["status"], "complete");
    view.heard_frame(json!({ "since": true, "count": 0 }));
    assert!(json_of(&view.session)["goal"].is_null(), "cleared while closed");
    view.heard_frame(json!({ "goal": goal, "count": 0 }));
    view.heard_frame(json!({ "reset": [] }));
    assert!(json_of(&view.session)["goal"].is_null());
}

#[test]
fn goal_origins_keep_round_instructions_out_of_the_queue_and_transcript() {
    let (_app, view) = open_chat();
    let origin = json!({ "kind": "goal", "goalId": "g", "round": 2, "title": "Fix tests" });
    let verdict = json!({ "kind": "goalEvent", "goalId": "g", "round": 1, "event": "notSatisfied", "verifierChatId": "v" });
    let prompt = "Internal controller instructions";
    view.open.borrow_mut().as_mut().unwrap().queue = vec![json!({ "id": "p", "origin": origin, "text": prompt })];
    view.heard_frame(json!({ "reset": [
        { "id": "event", "role": "system", "origin": verdict, "parts": [{ "kind": "text", "text": "Try again" }] },
        { "id": "p", "role": "user", "origin": origin, "parts": [{ "kind": "text", "text": prompt }] },
        { "id": "u", "role": "user", "origin": { "kind": "future" }, "parts": [{ "kind": "text", "text": "Normal message" }] }
    ] }));
    let messages = json_of(&view.messages);
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[0]["origin"], verdict);
    assert_eq!(messages[0]["text"], "Try again");
    assert_eq!(messages[1]["role"], "user");
    assert_eq!(messages[1]["origin"], origin);
    assert_eq!(messages[1]["text"], "Goal · round 2: Fix tests");
    assert_eq!(messages[2]["text"], "Normal message");
    let queue = &json_of(&view.session)["queue"];
    assert_eq!(queue[0]["origin"], origin);
    assert_eq!(queue[0]["text"], messages[1]["text"]);
    assert!(!queue.to_string().contains(prompt));
    assert!(!messages.to_string().contains(prompt));
}

#[test]
fn a_first_goal_never_echoes_or_falls_through_to_an_ordinary_send() {
    use std::task::{Context, Poll, Waker};
    let (_app, view) = open_chat();
    CHATS.with(|c| c.made("stream-chat", json!({ "deviceId": "here" })));
    view.heard_frame(json!({ "reset": [] }));
    for goal in [json!({ "action": "set", "objective": "Fix tests" }), json!(false)] {
        let req = json_value(&json!({
            "session": "stream-chat", "fresh": true, "harness": "codex",
            "text": "/goal Fix tests", "goal": goal, "message_id": "ordinary",
        }));
        let result = std::pin::pin!(view.send(req)).poll(&mut Context::from_waker(Waker::noop()));
        if goal.is_object() {
            assert!(result.is_pending(), "waiting for the engine");
        } else {
            assert_eq!(result, Poll::Ready(Err("invalid")));
        }
        assert!(view.pending.borrow().is_empty());
        assert_eq!(json_of(&view.messages), json!([]));
    }
}
