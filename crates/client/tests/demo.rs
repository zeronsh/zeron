use std::sync::Arc;
use std::time::{Duration, Instant};

use zeron_client::events::NullListener;
use zeron_client::{
    ChatIndicator, Client, ClientConfig, Credentials, DemoFixture, DemoOptions, MessageRole,
    MessageStatus, SendOutcome, SendRequest, StreamSpeed, TranscriptScale,
};

fn demo(options: DemoOptions) -> (Client, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut config = ClientConfig::new("https://edge.invalid", dir.path());
    config.device_id = "ios-test".into();
    config.device_name = "Test iPhone".into();
    let client = Client::new(config, Credentials::Demo(options), Arc::new(NullListener)).unwrap();
    (client, dir)
}

fn fast() -> DemoOptions {
    DemoOptions {
        stream_speed: StreamSpeed::Fast,
        ..Default::default()
    }
}

fn wait_for(what: &str, timeout: Duration, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < timeout, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn ids(rows: &[Arc<zeron_client::SessionRow>]) -> Vec<&str> {
    rows.iter().map(|r| r.id.as_str()).collect()
}

#[test]
fn front_page_mirrors_the_desktop_sidebar() {
    let (client, _dir) = demo(fast());
    let ws = client.workspace();
    assert!(ws.synced && ws.pins_ready);
    assert_eq!(ids(&ws.front.pinned), ["chat-veil", "chat-picker"]);
    let sections: Vec<(&str, Vec<&str>)> = ws
        .front
        .sections
        .iter()
        .map(|s| (s.name.as_str(), ids(&s.sessions)))
        .collect();
    assert_eq!(
        sections,
        [
            ("P0", vec!["chat-tabs", "chat-errored"]),
            ("Mobile", vec!["chat-ios-scroll", "chat-ios-keyboard"]),
        ]
    );
    assert_eq!(
        ids(&ws.front.recent),
        [
            "chat-visuals",
            "chat-release",
            "chat-cjk",
            "chat-home",
            "chat-deploy",
            "chat-blog"
        ]
    );
    assert_eq!(ids(&ws.archived), ["chat-oklch", "chat-presence"]);
    assert_eq!(
        ids(ws.children("chat-veil")),
        ["chat-side-easing", "chat-side"]
    );

    let veil = ws.session("chat-veil").unwrap();
    assert_eq!(veil.indicator, ChatIndicator::Working);
    assert!(veil.working_since_ms.is_some());
    assert!(veil.pinned);
    assert_eq!(veil.project.as_ref().unwrap().name, "zeron");
    assert_eq!(veil.device_name.as_deref(), Some("MacBook Pro"));
    assert!(veil.device_online);
    assert_eq!(veil.model_label.as_deref(), Some("Fable 5"));
    assert_eq!(veil.branch.as_deref(), Some("veil-fade"));
    assert_eq!(veil.time_label, "now");
    assert_eq!(
        ws.session("chat-picker").unwrap().indicator,
        ChatIndicator::AwaitingInput
    );
    assert_eq!(
        ws.session("chat-errored").unwrap().indicator,
        ChatIndicator::Errored
    );
    assert_eq!(
        ws.session("chat-tabs").unwrap().section_id.as_deref(),
        Some("section-p0")
    );

    let prs = &ws.pull_requests;
    assert_eq!(ids(&prs.open), ["chat-veil", "chat-ios-scroll"]);
    assert_eq!(ids(&prs.merged), ["chat-picker"]);
    assert_eq!(ids(&prs.closed), ["chat-tabs"]);

    let zeron = ws.project("space-zeron").unwrap();
    assert_eq!(zeron.indicator, ChatIndicator::AwaitingInput);
    assert!(zeron.unseen_count >= 2);
    let clone = ws.project("space-zeron-vps").unwrap();
    assert_eq!(clone.group_key, zeron.group_key);
    assert_eq!(clone.group_name, "zeron");
    assert_eq!(clone.color_index, zeron.color_index);
    let cjk = ws.session("chat-cjk").unwrap();
    assert_eq!(cjk.project.as_ref().unwrap().color_index, zeron.color_index);
    assert_ne!(ws.project("space-edge").unwrap().group_key, zeron.group_key);
    assert_eq!(ids(&ws.projectless), ["chat-visuals", "chat-home"]);
    assert!(ws.devices.iter().any(|d| d.is_self && d.id == "ios-test"));
    assert!(!ws.device("dev-studio").unwrap().online);

    let hits = client.search("scroll", 5);
    assert_eq!(hits[0].session.id, "chat-ios-scroll");
}

#[test]
fn sidebar_writes_reorder_the_front_page() {
    let (client, _dir) = demo(fast());
    client.pin_session("chat-home").unwrap();
    assert_eq!(
        ids(&client.workspace().front.pinned),
        ["chat-veil", "chat-picker", "chat-home"]
    );
    client
        .move_pin("chat-home", None, Some("chat-veil".into()))
        .unwrap();
    assert_eq!(
        ids(&client.workspace().front.pinned),
        ["chat-home", "chat-veil", "chat-picker"]
    );
    client.unpin_session("chat-veil").unwrap();
    let section = client.create_section("Later").unwrap();
    client
        .assign_section("chat-deploy", Some(section.clone()))
        .unwrap();
    let ws = client.workspace();
    let later = ws.front.sections.iter().find(|s| s.id == section).unwrap();
    assert_eq!(ids(&later.sessions), ["chat-deploy"]);
    assert!(!ids(&ws.front.recent).contains(&"chat-deploy"));
    let members = |client: &Client| {
        let ws = client.workspace();
        ids(&ws
            .front
            .sections
            .iter()
            .find(|s| s.id == section)
            .unwrap()
            .sessions)
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    };
    client
        .place_session(
            "chat-home",
            Some(section.clone()),
            None,
            Some("chat-deploy".into()),
        )
        .unwrap();
    assert_eq!(members(&client), ["chat-home", "chat-deploy"]);
    assert!(!ids(&client.workspace().front.pinned).contains(&"chat-home"));
    client
        .place_session(
            "chat-home",
            Some(section.clone()),
            Some("chat-deploy".into()),
            None,
        )
        .unwrap();
    assert_eq!(members(&client), ["chat-deploy", "chat-home"]);
    client
        .pin_session_at("chat-home", None, Some("chat-picker".into()))
        .unwrap();
    assert_eq!(
        ids(&client.workspace().front.pinned),
        ["chat-home", "chat-picker"]
    );
    assert_eq!(members(&client), ["chat-deploy"]);
    client.set_section_collapsed(&section, true).unwrap();
    client.rename_section(&section, "Someday").unwrap();
    let ws = client.workspace();
    let later = ws.front.sections.iter().find(|s| s.id == section).unwrap();
    assert!(later.collapsed);
    assert_eq!(later.name, "Someday");
    client.delete_section(&section).unwrap();
    assert!(ids(&client.workspace().front.recent).contains(&"chat-deploy"));

    client.archive_session("chat-cjk").unwrap();
    assert!(ids(&client.workspace().archived).contains(&"chat-cjk"));
    client.unarchive_session("chat-cjk").unwrap();
    client.rename_session("chat-cjk", "Renamed").unwrap();
    assert_eq!(
        client.workspace().session("chat-cjk").unwrap().title,
        "Renamed"
    );
    assert!(client.workspace().session("chat-tabs").unwrap().unseen);
    client.mark_seen("chat-tabs");
    assert!(!client.workspace().session("chat-tabs").unwrap().unseen);
    client.delete_session("chat-blog").unwrap();
    assert!(client.workspace().session("chat-blog").is_none());
}

#[test]
fn send_streams_a_reply_and_adopts_the_echo() {
    let (client, _dir) = demo(fast());
    let session = client.open_session("chat-home").unwrap();
    session.set_view_attached(true);
    let before = session.snapshot();
    assert!(before.hydrated);
    assert_eq!(before.transcript_len, 2);
    let first_message = before.entries[0].message.clone();

    let outcome = session
        .send(SendRequest::text("Explain the pipeline"))
        .unwrap();
    let SendOutcome::Started { message_id } = outcome else {
        panic!("idle chat starts a turn: {outcome:?}");
    };
    let echo = session.snapshot();
    assert_eq!(echo.pending.len(), 1);
    assert_eq!(echo.pending[0].message_id, message_id);
    assert!(echo.entry(&message_id).unwrap().echo.is_some());
    assert!(
        !echo.working,
        "a pending send is not confirmed host activity"
    );

    let (tx, rx) = std::sync::mpsc::channel();
    let _watch = session.watch(move |snap| {
        let _ = tx.send(snap.revision);
    });
    assert!(
        rx.recv_timeout(Duration::from_secs(1)).is_ok(),
        "watch delivers the current snapshot"
    );
    wait_for("adoption", Duration::from_secs(5), || {
        session
            .snapshot()
            .entry(&message_id)
            .is_some_and(|e| e.echo.is_none())
    });
    wait_for("reply completes", Duration::from_secs(20), || {
        let snap = session.snapshot();
        let last = snap.transcript().last().unwrap();
        last.message.role == MessageRole::Assistant
            && last.message.status == Some(MessageStatus::Complete)
            && !snap.working
    });
    let after = session.snapshot();
    assert!(rx.try_iter().count() > 0, "watch follows the stream");
    assert!(after.pending.is_empty());
    assert_eq!(after.transcript_len, 4);
    assert!(Arc::ptr_eq(&after.entries[0].message, &first_message));
    let reply = after.transcript().last().unwrap();
    assert!(reply.message.parts.len() >= 4, "reasoning + text + tools");
    wait_for("row idle", Duration::from_secs(5), || {
        client.workspace().session("chat-home").unwrap().indicator == ChatIndicator::Idle
    });
    let row = client.workspace().session("chat-home").unwrap().clone();
    assert_eq!(row.preview.as_deref(), Some("| Stage | Per token |"));
}

#[test]
fn sends_while_working_park_on_the_queue_and_drain() {
    let (client, _dir) = demo(fast());
    let session = client.open_session("chat-deploy").unwrap();
    session.send(SendRequest::text("first")).unwrap();
    wait_for("working", Duration::from_secs(5), || {
        session.composer().live.indicator == ChatIndicator::Working && session.snapshot().streaming
    });
    let outcome = session.send(SendRequest::text("second")).unwrap();
    let SendOutcome::Queued { queue_id } = outcome else {
        panic!("busy chat queues: {outcome:?}");
    };
    assert_eq!(session.composer().queue.len(), 1);
    assert_eq!(session.composer().queue[0].id, queue_id);
    assert!(session.composer().queue[0].from_this_device);
    wait_for("queue drains into a turn", Duration::from_secs(30), || {
        session.composer().queue.is_empty() && session.snapshot().entry(&queue_id).is_some()
    });
    wait_for("idle", Duration::from_secs(30), || {
        !session.snapshot().working
    });
}

#[test]
fn questions_answer_through_respond_input() {
    let (client, _dir) = demo(fast());
    let session = client.open_session("chat-deploy").unwrap();
    session
        .send(SendRequest::text("please ?ask first"))
        .unwrap();
    wait_for("question", Duration::from_secs(10), || {
        session.composer().open_input.is_some()
    });
    wait_for("awaiting input", Duration::from_secs(5), || {
        client.workspace().session("chat-deploy").unwrap().indicator == ChatIndicator::AwaitingInput
    });
    let input = session.composer().open_input.clone().unwrap();
    session
        .respond_input(
            &input.request_id,
            vec![zeron_proto_answer(&input.questions[0].id, "iOS only")],
        )
        .unwrap();
    wait_for("answered", Duration::from_secs(10), || {
        session.composer().open_input.is_none() && !session.snapshot().working
    });
    let last = session.snapshot().transcript().last().unwrap().clone();
    assert!(format!("{:?}", last.message.parts).contains("iOS only"));
}

fn zeron_proto_answer(question_id: &str, label: &str) -> zeron_client::UserInputAnswer {
    zeron_client::UserInputAnswer {
        question_id: question_id.into(),
        labels: vec![label.into()],
    }
}

#[test]
fn interrupt_aborts_the_live_turn() {
    let (client, _dir) = demo(DemoOptions {
        stream_speed: StreamSpeed::Realistic,
        ..Default::default()
    });
    let session = client.open_session("chat-deploy").unwrap();
    session.send(SendRequest::text("long one")).unwrap();
    wait_for("streaming", Duration::from_secs(5), || {
        session.snapshot().streaming
    });
    session.interrupt().unwrap();
    wait_for("aborted", Duration::from_secs(5), || {
        let snap = session.snapshot();
        snap.transcript().last().unwrap().message.status == Some(MessageStatus::Aborted)
            && !snap.working
    });
}

#[test]
fn opening_the_live_chat_finishes_its_stream() {
    let (client, _dir) = demo(fast());
    let session = client.open_session("chat-veil").unwrap();
    assert!(session.snapshot().streaming);
    wait_for("veil completes", Duration::from_secs(20), || {
        !session.snapshot().streaming && !session.snapshot().working
    });
}

#[test]
fn synthetic_transcripts_scale() {
    let (client, _dir) = demo(DemoOptions {
        transcript_scale: TranscriptScale::Huge,
        ..fast()
    });
    let session = client.open_session("chat-veil").unwrap();
    assert_eq!(session.snapshot().transcript_len, 1200);
}

#[test]
fn empty_fixtures() {
    let (client, _dir) = demo(DemoOptions {
        fixture: DemoFixture::NoProjects,
        ..fast()
    });
    let ws = client.workspace();
    assert!(ws.projects.is_empty() && ws.front.recent.is_empty());
    assert!(ws.devices.iter().any(|d| d.is_execution_host));
    let (client, _dir) = demo(DemoOptions {
        fixture: DemoFixture::IosOnly,
        ..fast()
    });
    assert!(client.workspace().execution_devices().is_empty());
}

#[test]
fn new_sessions_are_born_on_chat2() {
    let (client, _dir) = demo(fast());
    let id = client
        .create_session(zeron_client::NewSession {
            target: zeron_client::SessionTarget::Project {
                space_id: "space-edge".into(),
            },
            config: None,
            branch: None,
            cwd: None,
            title: None,
        })
        .unwrap();
    let row = client.workspace().session(&id).unwrap().clone();
    assert_eq!(row.room_gen, 2);
    assert_eq!(row.title, "New session");
    assert_eq!(client.workspace().front.recent[0].id, id);
    let session = client.open_session(&id).unwrap();
    assert_eq!(session.snapshot().transcript_len, 0);
    session
        .send(SendRequest::text("Deploy the landing page"))
        .unwrap();
    wait_for(
        "titled from the first prompt",
        Duration::from_secs(5),
        || client.workspace().session(&id).unwrap().title == "Deploy the landing page",
    );
}

#[test]
fn warm_sessions_are_capped_and_preload_follows_the_front_page() {
    let (client, _dir) = demo(fast());
    client.preload_sessions();
    let open = client.open_session_ids();
    assert_eq!(open.len(), zeron_client::PRELOAD_CAP);
    for id in ["chat-veil", "chat-picker", "chat-tabs", "chat-errored"] {
        assert!(open.iter().any(|o| o == id), "{id} preloaded");
    }
    let attached = client.open_session("chat-home").unwrap();
    attached.set_view_attached(true);
    for id in [
        "chat-cjk",
        "chat-deploy",
        "chat-blog",
        "chat-ios-scroll",
        "chat-ios-keyboard",
    ] {
        client.open_session(id).unwrap();
        client.close_session(id);
    }
    let open = client.open_session_ids();
    assert!(open.len() <= zeron_client::WARM_SESSION_CAP + 2, "{open:?}");
    assert!(
        open.iter().any(|o| o == "chat-home"),
        "attached sessions stay"
    );
    assert!(
        open.iter().any(|o| o == "chat-veil"),
        "streaming sessions stay"
    );
}

#[test]
fn offline_sends_queue_durably_and_deliver_on_recovery() {
    let (client, _dir) = demo(fast());
    let session = client.open_session("chat-deploy").unwrap();
    client.set_network_online(false);
    wait_for("graced offline", Duration::from_secs(8), || {
        client.connectivity().state == zeron_client::ConnectivityState::Offline
    });
    let SendOutcome::Started { message_id } =
        session.send(SendRequest::text("while offline")).unwrap()
    else {
        panic!("idle chat starts a turn");
    };
    std::thread::sleep(Duration::from_millis(400));
    let composer = session.composer();
    assert_eq!(composer.send_state, Some(zeron_client::SendState::Queued));
    assert!(composer.delivery_degraded);
    assert_eq!(
        client
            .workspace()
            .session("chat-deploy")
            .unwrap()
            .send_state,
        Some(zeron_client::SendState::Queued)
    );
    assert!(
        session
            .snapshot()
            .entry(&message_id)
            .unwrap()
            .echo
            .is_some()
    );
    client.set_network_online(true);
    wait_for("delivered after recovery", Duration::from_secs(5), || {
        session
            .snapshot()
            .entry(&message_id)
            .is_some_and(|e| e.echo.is_none())
    });
    wait_for("send state clears", Duration::from_secs(5), || {
        session.composer().send_state.is_none()
    });
}

#[test]
fn idle_chat_send_completes_and_stops_working() {
    let (client, _dir) = demo(fast());
    let session = client.open_session("chat-deploy").unwrap();
    session.set_view_attached(true);
    assert!(!session.snapshot().working);
    session
        .send(SendRequest::text(
            "Summarize the launch post in three bullets.",
        ))
        .unwrap();
    wait_for("reply streams", Duration::from_secs(5), || {
        session.snapshot().streaming
    });
    wait_for(
        "turn completes, working clears",
        Duration::from_secs(15),
        || {
            let snap = session.snapshot();
            let composer = session.composer();
            !snap.working
                && !snap.streaming
                && !composer.live.turn_running
                && !composer.live.can_interrupt
                && snap.transcript().last().unwrap().message.status == Some(MessageStatus::Complete)
        },
    );
    wait_for("row idle", Duration::from_secs(5), || {
        client.workspace().session("chat-deploy").unwrap().indicator == ChatIndicator::Idle
    });
}

#[test]
fn steering_while_busy_sends_a_steer_not_a_queue_row() {
    let (client, _dir) = demo(DemoOptions::default());
    let session = client.open_session("chat-home").unwrap();
    let host = session.composer().host.device_id.clone();
    zeron_client::runtime::shared().block_on(client.list_harnesses(&host));
    session.send(SendRequest::text("first")).unwrap();
    wait_for("turn running and steerable", Duration::from_secs(5), || {
        let composer = session.composer();
        composer.live.turn_running && composer.host.capabilities.mid_turn_steering == Some(true)
    });
    let outcome = session
        .send(SendRequest {
            busy: zeron_client::BusyPolicy::Steer,
            ..SendRequest::text("also this")
        })
        .unwrap();
    assert!(
        matches!(outcome, SendOutcome::Steered { .. }),
        "steer, not queue: {outcome:?}"
    );
    assert!(session.composer().queue.is_empty());
}

#[test]
fn queueing_while_busy_at_realistic_speed() {
    let (client, _dir) = demo(DemoOptions::default());
    let session = client.open_session("chat-home").unwrap();
    session.send(SendRequest::text("first")).unwrap();
    wait_for("turn running", Duration::from_secs(5), || {
        session.composer().live.turn_running
    });
    let SendOutcome::Queued { queue_id } = session.send(SendRequest::text("second")).unwrap()
    else {
        panic!("a running turn parks the send on the queue");
    };
    assert_eq!(session.composer().queue.len(), 1);
    wait_for("queued row delivered", Duration::from_secs(60), || {
        session.composer().queue.is_empty() && session.snapshot().entry(&queue_id).is_some()
    });
    wait_for("idle again", Duration::from_secs(60), || {
        !session.snapshot().working && !session.composer().live.turn_running
    });
}

#[test]
fn sends_to_an_offline_host_park_as_queued_not_working() {
    let (client, _dir) = demo(fast());
    let session = client.open_session("chat-blog").unwrap();
    assert!(!session.composer().host.online);
    let SendOutcome::Started { message_id } =
        session.send(SendRequest::text("Pick a tone ?ask")).unwrap()
    else {
        panic!("idle chat starts a turn");
    };
    std::thread::sleep(Duration::from_millis(400));
    let snap = session.snapshot();
    let composer = session.composer();
    assert_eq!(snap.pending[0].message_id, message_id);
    assert_eq!(snap.pending[0].state, zeron_client::SendState::Queued);
    assert!(!snap.working, "a parked send is not a running turn");
    assert!(!composer.live.turn_running && !composer.live.can_interrupt);
    assert!(composer.delivery_degraded);
    let row = client.workspace().session("chat-blog").unwrap().clone();
    assert_eq!(row.send_state, Some(zeron_client::SendState::Queued));
    assert_eq!(row.host_indicator, ChatIndicator::Idle);
}

#[test]
fn provider_switch_needs_a_host_that_switches() {
    let (client, _dir) = demo(fast());
    let switched = |chat: &str| {
        let mut config = client
            .session_config(chat)
            .expect("demo chats have a config");
        use zeron_proto::HarnessId;
        config.harness = if config.harness == HarnessId::Codex {
            HarnessId::ClaudeCode
        } else {
            HarnessId::Codex
        };
        config.model = None;
        (client.set_session_config(chat, &config), config.harness)
    };
    let (result, harness) = switched("chat-veil");
    result.expect("a host that switches takes the change");
    assert_eq!(client.session_config("chat-veil").unwrap().harness, harness);
    let before = client.session_config("chat-blog").unwrap();
    let (result, _) = switched("chat-blog");
    let error = result.expect_err("an older host refuses").to_string();
    assert!(error.contains("newer Zeron"), "{error}");
    assert_eq!(client.session_config("chat-blog").unwrap(), before);
    let mut model = before.clone();
    model.model = Some("another-model".into());
    client.set_session_config("chat-blog", &model).unwrap();
}

#[test]
fn activity_sleep_wake_and_stop_waiting() {
    let (client, _dir) = demo(fast());
    let ws = client.workspace();
    let keyboard = ws.session("chat-ios-keyboard").unwrap();
    assert_eq!(keyboard.indicator, ChatIndicator::Waiting);
    assert!(keyboard.waits_on_process);
    let blog = ws.session("chat-blog").unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let until = blog.sleep_until_ms.expect("the demo's sleeper");
    assert!(until > now && blog.woke_at_ms.is_none());
    let scroll = ws.session("chat-ios-scroll").unwrap();
    assert!(scroll.sleep_until_ms.is_none());
    assert!(scroll.woke_at_ms.is_some_and(|at| at < now), "its time came");
    assert!(ws.session("chat-deploy").unwrap().sleep_until_ms.is_none());
    assert!(!ws.session("chat-veil").unwrap().waits_on_process);

    let later = now + 3_600_000;
    client.sleep_session("chat-deploy", Some(later)).unwrap();
    let row = client.workspace().session("chat-deploy").unwrap().clone();
    assert_eq!(row.sleep_until_ms, Some(later));
    assert!(row.revision != ws.session("chat-deploy").unwrap().revision);
    client.sleep_session("chat-deploy", None).unwrap();
    let row = client.workspace().session("chat-deploy").unwrap().clone();
    assert!(row.sleep_until_ms.is_none() && row.woke_at_ms.is_none());
    assert!(client.sleep_session("no-such-chat", Some(later)).is_err());

    client.mark_seen("chat-ios-scroll");
    wait_for("woke settles once seen", Duration::from_secs(5), || {
        client.workspace().session("chat-ios-scroll").unwrap().woke_at_ms.is_none()
    });

    let stopped = zeron_client::runtime::shared().block_on(client.stop_waiting("chat-ios-keyboard")).unwrap();
    assert!(stopped);
    wait_for("the wait ends", Duration::from_secs(5), || {
        let row = client.workspace().session("chat-ios-keyboard").unwrap().clone();
        row.indicator != ChatIndicator::Waiting && !row.waits_on_process
    });
    let again = zeron_client::runtime::shared().block_on(client.stop_waiting("chat-ios-keyboard")).unwrap();
    assert!(!again, "nothing left to stop");
}

#[test]
fn delegation_lists_its_children_as_subagents_and_answers_them_in_their_own_chats() {
    let (client, _dir) = demo(fast());
    let ws = client.workspace();
    let parent = ws.session("chat-release").unwrap().clone();
    assert!(parent.child_asks);
    assert_eq!(parent.indicator, ChatIndicator::AwaitingInput);
    assert_eq!(parent.waiting_on.len(), 3, "{:?}", parent.waiting_on);
    assert!(parent.waiting_on[0].starts_with("Codex · "), "another device, named: {:?}", parent.waiting_on);
    assert!(parent.waiting_on.iter().any(|w| w.ends_with("Draft the release notes")));
    let children = ws.children("chat-release");
    assert_eq!(children.len(), 4);
    assert!(children.iter().all(|c| c.delegated));
    assert!(ws.children("chat-veil").iter().all(|c| !c.delegated));
    assert!(!ws.front.recent.iter().any(|r| r.id.starts_with("chat-release-")));

    let session = client.open_session("chat-release").unwrap();
    let subagents = session.subagents();
    let listed: Vec<(&str, bool)> = subagents
        .iter()
        .filter_map(|s| match &s.origin {
            zeron_client::SubagentOrigin::Delegated { chat_id, asks, .. } => Some((chat_id.as_str(), *asks)),
            zeron_client::SubagentOrigin::Native => None,
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("chat-release-audit", true),
            ("chat-release-notes", false),
            ("chat-release-branch", true),
            ("chat-release-bench", false),
        ]
    );
    assert!(matches!(&subagents[0].origin, zeron_client::SubagentOrigin::Delegated { device_name: Some(_), .. }));
    assert_eq!(subagents[3].state, zeron_client::SubagentState::Done);

    let child = client.open_session("chat-release-audit").unwrap();
    wait_for("the child's ask", Duration::from_secs(10), || child.composer().open_input.is_some());
    let input = child.composer().open_input.clone().unwrap();
    assert!(zeron_proto::is_approval(&input.questions));
    child
        .respond_input(&input.request_id, vec![zeron_proto_answer(&input.questions[0].id, "Yes")])
        .unwrap();
    wait_for("answered", Duration::from_secs(10), || child.composer().open_input.is_none());
    let child = client.open_session("chat-release-branch").unwrap();
    wait_for("the question", Duration::from_secs(10), || child.composer().open_input.is_some());
    let input = child.composer().open_input.clone().unwrap();
    assert!(!zeron_proto::is_approval(&input.questions));
    assert_eq!(input.questions[0].options, ["main", "release/0.3", "next"]);

    assert!(session.composer().live.can_interrupt);
}

/// What the demo host's disk holds, from the phone: a transcript's file
/// links read where they are, in the chat's root or beyond it.
mod files {
    use super::*;
    use zeron_client::{FileError, FileRead, PathKind, PathMeta};

    fn read(client: &Client, chat: &str, path: &str, outside: bool) -> Result<FileRead, FileError> {
        zeron_client::runtime::shared().block_on(client.read_file(chat, path, outside))
    }

    fn meta(client: &Client, chat: &str, paths: &[&str]) -> Result<Vec<Option<PathMeta>>, FileError> {
        let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
        zeron_client::runtime::shared().block_on(client.paths_metadata(chat, &paths))
    }

    fn text(read: Result<FileRead, FileError>) -> String {
        let read = read.expect("a text file");
        assert!(!read.binary && !read.truncated);
        read.text.expect("text")
    }

    const MARKDOWN_RS: &str = "crates/mobile/src/layout/markdown.rs";

    #[test]
    fn a_file_in_the_chats_root_reads_by_relative_or_absolute_path() {
        let (client, _dir) = demo(fast());
        // chat-veil works in /Users/dev/zeron.
        let relative = text(read(&client, "chat-veil", MARKDOWN_RS, false));
        assert!(relative.starts_with("//! Markdown to display rows.\n"), "{relative}");
        assert!(relative.contains("pub fn classify"));
        // `./`, and the layout's flag for an absolute path (always `outside`).
        assert_eq!(text(read(&client, "chat-veil", &format!("./{MARKDOWN_RS}"), false)), relative);
        let absolute = format!("/Users/dev/zeron/{MARKDOWN_RS}");
        assert_eq!(text(read(&client, "chat-veil", &absolute, true)), relative);
        // A projectless chat works in the host's home.
        assert_eq!(
            text(read(&client, "chat-home", "notes/todo.md", false)),
            "# Todo\n\n- [ ] ship the viewer\n- [x] read files from the phone\n"
        );
    }

    #[test]
    fn a_live_symlink_in_the_root_reads_as_its_target() {
        let (client, _dir) = demo(fast());
        // `CLAUDE.md` -> `README.md`: the workspace read refuses a link, the
        // host's read resolves it — by relative path and by absolute path.
        let readme = text(read(&client, "chat-veil", "README.md", false));
        assert_eq!(text(read(&client, "chat-veil", "CLAUDE.md", false)), readme);
        assert_eq!(text(read(&client, "chat-veil", "./CLAUDE.md", false)), readme);
        assert_eq!(text(read(&client, "chat-veil", "/Users/dev/zeron/CLAUDE.md", true)), readme);
        // A link to a folder on the way to the file.
        let lib = text(read(&client, "chat-veil", "crates/mobile/src/lib.rs", false));
        assert_eq!(text(read(&client, "chat-veil", "mobile/src/lib.rs", false)), lib);
        assert_eq!(text(read(&client, "chat-veil", "/Users/dev/zeron/mobile/src/lib.rs", true)), lib);
        // The link to a folder is a folder; a link to nothing is not a file.
        assert_eq!(read(&client, "chat-veil", "mobile", false), Err(FileError::NotAFile));
        assert_eq!(read(&client, "chat-veil", "docs/latest", false), Err(FileError::NotAFile));
        assert_eq!(read(&client, "chat-veil", "/Users/dev/zeron/docs/latest", true), Err(FileError::NotAFile));
        // Metadata says what the read finds.
        let found = meta(&client, "chat-veil", &["CLAUDE.md", "mobile/src/lib.rs", "mobile", "docs/latest"]).unwrap();
        assert_eq!(found[0].as_ref().map(|m| m.kind), Some(PathKind::File));
        assert_eq!(found[0].as_ref().and_then(|m| m.size), Some(readme.len() as u64));
        assert_eq!(found[1].as_ref().map(|m| m.kind), Some(PathKind::File));
        assert_eq!(found[2].as_ref().map(|m| m.kind), Some(PathKind::Directory));
        assert_eq!(found[3], None);
    }

    #[test]
    fn a_file_beyond_the_root_reads_on_the_host() {
        let (client, _dir) = demo(fast());
        let todo = text(read(&client, "chat-veil", "/Users/dev/notes/todo.md", true));
        assert!(todo.starts_with("# Todo"));
        // The three ways a reply points at the same file outside the folder.
        assert_eq!(text(read(&client, "chat-veil", "~/notes/todo.md", true)), todo);
        assert_eq!(text(read(&client, "chat-veil", "../notes/todo.md", true)), todo);
        // A sibling checkout whose name starts like the root's is outside it.
        assert!(text(read(&client, "chat-veil", "/Users/dev/zeron-ios/README.md", true)).contains("Zeron iOS"));
        assert!(text(read(&client, "chat-veil", "/tmp/build.log", true)).contains("E0308"));
    }

    #[test]
    fn what_cannot_be_shown_says_why() {
        let (client, _dir) = demo(fast());
        let missing = |chat, path, outside| read(&client, chat, path, outside);
        // Gone, in the root and beyond it.
        assert_eq!(missing("chat-veil", "src/nope.rs", false), Err(FileError::NotFound));
        assert_eq!(missing("chat-veil", "/tmp/nope.log", true), Err(FileError::NotFound));
        assert_eq!(missing("chat-veil", "../../../nope", true), Err(FileError::NotFound));
        // A binary has no text.
        for (path, outside) in [("assets/logo.png", false), ("/Users/dev/zeron/assets/logo.png", true)] {
            let png = missing("chat-veil", path, outside).unwrap();
            assert!(png.binary && png.text.is_none() && !png.truncated, "{path}");
        }
        // Over the host's preview ceiling — through ReadWorkspaceFile's reply,
        // and (from another checkout) through ReadHostFile's error.
        assert_eq!(missing("chat-veil", "target/debug/zeron", false), Err(FileError::TooLarge));
        assert_eq!(
            missing("chat-ios-scroll", "/Users/dev/zeron/target/debug/zeron", true),
            Err(FileError::TooLarge)
        );
        // Folders and a dangling link are not files, on either path.
        assert_eq!(missing("chat-veil", "crates/mobile", false), Err(FileError::NotAFile));
        assert_eq!(missing("chat-veil", "/tmp", true), Err(FileError::NotAFile));
        assert_eq!(missing("chat-veil", "docs/latest", false), Err(FileError::NotAFile));
        // Zeron's own state and network shares are never served.
        assert_eq!(missing("chat-veil", "~/.zeron/cloud/credentials.json", true), Err(FileError::Blocked));
        assert_eq!(missing("chat-veil", "//server/share/a.txt", true), Err(FileError::NetworkPath));
        // A chat whose computer is away can't read; one that isn't a chat can't either.
        assert_eq!(missing("chat-blog", "draft.md", false), Err(FileError::Offline));
        assert!(matches!(missing("no-such-chat", "a.rs", false), Err(FileError::Other(_))));
        // `..` out of the root is a host read of the parent, not a root read.
        assert_eq!(missing("chat-veil", "../x", false), Err(FileError::NotFound));
        assert!(text(read(&client, "chat-veil", "../zeron-ios/README.md", false)).contains("Zeron iOS"));
    }

    fn bytes(
        client: &Client,
        chat: &str,
        path: &str,
        outside: bool,
    ) -> Result<zeron_client::FileBytes, FileError> {
        zeron_client::runtime::shared().block_on(client.read_file_bytes(chat, path, outside))
    }

    #[test]
    fn a_picture_comes_as_bytes_and_a_binary_that_is_none_says_so() {
        let (client, _dir) = demo(fast());
        // The same picture however it is written.
        let shot = bytes(&client, "chat-veil", "assets/screenshot.png", false).unwrap();
        for (path, outside) in [
            ("/Users/dev/zeron/assets/screenshot.png", true),
            ("./assets/screenshot.png", false),
            ("~/../dev/zeron/assets/screenshot.png", true),
            ("../zeron/assets/screenshot.png", true),
        ] {
            let same = bytes(&client, "chat-veil", path, outside);
            if path.starts_with("~/..") {
                // `~/..` leaves the home folder: no such path.
                assert!(matches!(same, Err(FileError::Other(_))), "{path}");
            } else {
                assert_eq!(same.as_ref(), Ok(&shot), "{path}");
            }
        }
        assert_eq!((shot.name.as_str(), shot.mime.as_str()), ("screenshot.png", "image/png"));
        assert!(shot.is_image());
        assert_eq!(shot.size, shot.bytes.len() as u64);
        // A real PNG: signature, IHDR of 96 × 64, and IEND.
        assert_eq!(&shot.bytes[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&shot.bytes[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes(shot.bytes[16..20].try_into().unwrap()), 96);
        assert_eq!(u32::from_be_bytes(shot.bytes[20..24].try_into().unwrap()), 64);
        assert_eq!(&shot.bytes[shot.bytes.len() - 8..shot.bytes.len() - 4], b"IEND");
        // Its metadata and its text read agree it is a file with no text.
        let found = meta(&client, "chat-veil", &["assets/screenshot.png"]).unwrap();
        assert_eq!(
            found,
            [Some(PathMeta { kind: PathKind::File, size: Some(shot.size) })]
        );
        assert!(read(&client, "chat-veil", "assets/screenshot.png", false).unwrap().binary);

        // `logo.png` is bytes, but no picture.
        let logo = bytes(&client, "chat-veil", "assets/logo.png", false).unwrap();
        assert_eq!(logo.bytes, vec![0; 4096]);
        assert_eq!(logo.mime, "application/octet-stream");
        assert!(!logo.is_image());
        // Text is its bytes too, with its name's type; through a link as well.
        let readme = bytes(&client, "chat-veil", "README.md", false).unwrap();
        assert_eq!((readme.mime.as_str(), readme.name.as_str()), ("text/markdown", "README.md"));
        assert!(readme.bytes.starts_with(b"# Zeron"));
        assert_eq!(bytes(&client, "chat-veil", "CLAUDE.md", false).unwrap().bytes, readme.bytes);
        assert_eq!(bytes(&client, "chat-veil", "/tmp/build.log", true).unwrap().mime, "text/plain");
        assert!(!bytes(&client, "chat-veil", "~/notes/todo.md", true).unwrap().bytes.is_empty());
    }

    #[test]
    fn what_has_no_bytes_to_show_says_why() {
        let (client, _dir) = demo(fast());
        let refused = |chat, path, outside| bytes(&client, chat, path, outside).unwrap_err();
        assert_eq!(refused("chat-veil", "assets/nope.png", false), FileError::NotFound);
        assert_eq!(refused("chat-veil", "/tmp/nope.png", true), FileError::NotFound);
        // Over the host's ceiling (here the 12 MiB binary).
        assert_eq!(refused("chat-veil", "target/debug/zeron", false), FileError::TooLarge);
        // Folders, and a link that leads nowhere, are not files.
        assert_eq!(refused("chat-veil", "crates/mobile", false), FileError::NotAFile);
        assert_eq!(refused("chat-veil", "/tmp", true), FileError::NotAFile);
        assert_eq!(refused("chat-veil", "docs/latest", false), FileError::NotAFile);
        // Zeron's own state and network shares are never served.
        assert_eq!(refused("chat-veil", "~/.zeron/cloud/credentials.json", true), FileError::Blocked);
        assert_eq!(refused("chat-veil", "//server/share/a.png", true), FileError::NetworkPath);
        // Away, or no such chat.
        assert_eq!(refused("chat-blog", "draft.md", false), FileError::Offline);
        assert!(matches!(refused("no-such-chat", "a.png", false), FileError::Other(_)));
    }

    #[test]
    fn metadata_answers_in_order_with_null_for_what_is_not_there() {
        let (client, _dir) = demo(fast());
        let file = |size| Some(PathMeta { kind: PathKind::File, size: Some(size) });
        let folder = Some(PathMeta { kind: PathKind::Directory, size: None });
        let found = meta(
            &client,
            "chat-veil",
            &[
                "README.md",                           // relative to the root
                "nope.rs",                             // missing
                "crates/mobile",                       // a folder
                "/tmp/build.log",                      // absolute, elsewhere
                "~/.zeron/cloud/credentials.json",     // Zeron's own: hidden
                "../notes/todo.md",                    // from the root's parent
                "docs/latest",                         // a dangling link is no file
                "//server/share/x",                    // a network share
                "/Users/dev/zeron/assets/logo.png",    // absolute, inside
                "~/notes/todo.md",
            ],
        )
        .unwrap();
        let size = |text: &str| text.len() as u64;
        let todo = size("# Todo\n\n- [ ] ship the viewer\n- [x] read files from the phone\n");
        assert_eq!(
            found,
            [
                file(size("# Zeron\n\nAgents, from anywhere.\n\n- `crates/mobile`: the phone's core\n")),
                None,
                folder,
                file(size("compiling zeron-mobile\nerror[E0308]: mismatched types\n")),
                None,
                file(todo),
                None,
                None,
                file(4096),
                file(todo),
            ]
        );
    }

    #[test]
    fn metadata_handles_any_number_of_paths_and_none() {
        let (client, _dir) = demo(fast());
        assert_eq!(meta(&client, "chat-veil", &[]).unwrap(), []);
        // The host takes 64 at a time; the client batches and keeps the order.
        let mut paths: Vec<String> = (0..150).map(|i| format!("missing/{i}.rs")).collect();
        paths[0] = "README.md".into();
        paths[70] = "Cargo.toml".into();
        paths[149] = "/tmp/build.log".into();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let found = meta(&client, "chat-veil", &refs).unwrap();
        assert_eq!(found.len(), 150);
        let present: Vec<usize> = found.iter().enumerate().filter(|(_, m)| m.is_some()).map(|(i, _)| i).collect();
        assert_eq!(present, [0, 70, 149]);
        // A chat whose computer is away can't be asked; one that isn't a chat can't either.
        assert_eq!(meta(&client, "chat-blog", &["a.rs"]), Err(FileError::Offline));
        assert!(matches!(meta(&client, "no-such-chat", &["a.rs"]), Err(FileError::Other(_))));
    }
}

/// Where a reply's files really are, asked of the demo host: the desktop's
/// resolver (L0–L6) from the phone — the cases that need more than
/// the path as written (agent `cd`, a name alone, a name in two places, an
/// index still being built, a home folder).
mod links {
    use super::*;
    use zeron_client::FileError;
    use zeron_proto::links::Source;
    use zeron_proto::links::resolve::{Candidate, How, Kind, Place, Resolution};

    fn ask(
        client: &Client,
        chat: &str,
        cmds: &[&str],
        candidates: &[(&str, &str, Source)],
    ) -> Result<Vec<(String, Resolution)>, FileError> {
        let candidates: Vec<Candidate> = candidates
            .iter()
            .map(|(id, text, source)| Candidate {
                id: (*id).to_owned(),
                text: (*text).to_owned(),
                source: *source,
            })
            .collect();
        let cmds: Vec<String> = cmds.iter().map(|c| (*c).to_owned()).collect();
        zeron_client::runtime::shared().block_on(client.resolve_links(chat, &candidates, &cmds))
    }

    /// One candidate's answer.
    fn one(client: &Client, chat: &str, cmds: &[&str], text: &str, source: Source) -> Resolution {
        let mut answers = ask(client, chat, cmds, &[("x", text, source)]).unwrap();
        assert_eq!(answers.len(), 1);
        answers.remove(0).1
    }

    fn place(path: &str) -> Place {
        Place { path: path.into(), outside: false, dir: false }
    }

    #[test]
    fn a_path_in_the_root_is_found_as_written() {
        let (client, _dir) = demo(fast());
        for source in [Source::Href, Source::Code, Source::Tool] {
            let r = one(&client, "chat-veil", &[], "crates/mobile/src/lib.rs:7", source);
            assert_eq!(r.kind, Kind::WorkspaceFile, "{source:?}");
            assert_eq!(r.path.as_deref(), Some("crates/mobile/src/lib.rs"));
            assert_eq!((r.how, r.line), (Some(How::Literal), Some(7)));
        }
        // Written whole, but inside the root.
        let r = one(&client, "chat-veil", &[], "/Users/dev/zeron/README.md", Source::Href);
        assert_eq!((r.kind, r.path.as_deref()), (Kind::WorkspaceFile, Some("README.md")));
    }

    #[test]
    fn a_bare_path_is_looked_for_where_the_agent_went() {
        let (client, _dir) = demo(fast());
        // `src/lib.rs` is not at the root; the agent `cd`'d into crates/mobile.
        let cmds = ["cargo build", "cd crates/mobile && cargo test"];
        for source in [Source::Href, Source::Code] {
            let r = one(&client, "chat-veil", &cmds, "src/lib.rs", source);
            assert_eq!(r.kind, Kind::WorkspaceFile, "{source:?}");
            assert_eq!(r.path.as_deref(), Some("crates/mobile/src/lib.rs"));
            assert_eq!(r.how, Some(How::AgentDir));
        }
        // It takes the folder before a search, which would have found two.
        let none = one(&client, "chat-veil", &[], "src/lib.rs", Source::Href);
        assert_eq!(none.kind, Kind::Ambiguous);
    }

    #[test]
    fn a_name_in_two_places_is_ambiguous_and_one_place_is_taken() {
        let (client, _dir) = demo(fast());
        let r = one(&client, "chat-veil", &[], "lib.rs:3", Source::Href);
        assert_eq!(r.kind, Kind::Ambiguous);
        assert_eq!(
            r.candidates,
            Some(vec![place("crates/mobile/src/lib.rs"), place("crates/client/src/lib.rs")])
        );
        assert_eq!(r.line, Some(3), "the position is the link's, whichever is chosen");
        assert!(!r.pending);
        // A name only one file has: found by search, taken for the person.
        let r = one(&client, "chat-veil", &[], "markdown.rs:12", Source::Code);
        assert_eq!(r.kind, Kind::WorkspaceFile);
        assert_eq!(r.path.as_deref(), Some("crates/mobile/src/layout/markdown.rs"));
        assert_eq!((r.how, r.line), (Some(How::Search), Some(12)));
        // The index leaves out what is ignored: `target/debug/zeron` isn't a place.
        assert_eq!(one(&client, "chat-veil", &[], "zeron", Source::Href).kind, Kind::Missing);
        // A name nowhere.
        let r = one(&client, "chat-veil", &[], "nope.rs", Source::Href);
        assert_eq!((r.kind, r.pending), (Kind::Missing, false));
        // A tool row's path is exact: never searched for.
        assert_eq!(one(&client, "chat-veil", &[], "markdown.rs", Source::Tool).kind, Kind::Missing);
    }

    #[test]
    fn an_index_still_being_built_is_pending_not_missing() {
        let (client, _dir) = demo(fast());
        // chat-ios-scroll works in /Users/dev/zeron-ios, which never finishes its scan.
        let r = one(&client, "chat-ios-scroll", &[], "lib.rs", Source::Href);
        assert_eq!((r.kind, r.pending), (Kind::Missing, true));
        // What the filesystem knows needs no index.
        let r = one(&client, "chat-ios-scroll", &[], "README.md", Source::Href);
        assert_eq!((r.kind, r.path.as_deref(), r.pending), (Kind::WorkspaceFile, Some("README.md"), false));
    }

    #[test]
    fn a_home_folder_is_never_searched() {
        let (client, _dir) = demo(fast());
        // chat-home has no folder of its own: it works in the home folder, where
        // `todo.md` (in notes/) is — a search would find it.
        let r = one(&client, "chat-home", &[], "todo.md", Source::Href);
        assert_eq!((r.kind, r.pending), (Kind::Missing, false));
        let r = one(&client, "chat-home", &[], "notes/todo.md", Source::Href);
        assert_eq!((r.kind, r.path.as_deref(), r.how), (Kind::WorkspaceFile, Some("notes/todo.md"), Some(How::Literal)));
    }

    #[test]
    fn a_reply_is_answered_whole_in_order() {
        let (client, _dir) = demo(fast());
        let answers = ask(
            &client,
            "chat-veil",
            &[],
            &[
                ("a", "/tmp/build.log", Source::Href),
                ("b", "/tmp/nope.log", Source::Code),
                ("c", "zeron-chat:chat-side", Source::Href),
                ("d", "https://example.com/x", Source::Href),
                ("e", "self.state", Source::Code),
                ("f", "~/notes/todo.md:2", Source::Href),
                ("g", "Cargo.toml", Source::Code),
            ],
        )
        .unwrap();
        let ids: Vec<&str> = answers.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c", "d", "e", "f", "g"]);
        let kinds: Vec<Kind> = answers.iter().map(|(_, r)| r.kind).collect();
        assert_eq!(
            kinds,
            [
                Kind::OutsideFile,
                Kind::Missing,
                Kind::Chat,
                Kind::Web,
                Kind::NotLink,
                Kind::OutsideFile,
                Kind::WorkspaceFile,
            ]
        );
        assert_eq!(answers[0].1.path.as_deref(), Some("/tmp/build.log"));
        assert_eq!(answers[5].1.path.as_deref(), Some("/Users/dev/notes/todo.md"));
        assert_eq!(answers[5].1.line, Some(2));
    }

    #[test]
    fn the_whole_call_fails_as_a_file_read_does() {
        let (client, _dir) = demo(fast());
        let c = [("x", "a.rs", Source::Href)];
        // The chat's computer is away; the chat isn't one.
        assert_eq!(ask(&client, "chat-blog", &[], &c).unwrap_err(), FileError::Offline);
        assert!(matches!(ask(&client, "no-such-chat", &[], &c), Err(FileError::Other(_))));
        // More than a reply's worth.
        let many: Vec<(String, &str, Source)> =
            (0..65).map(|i| (format!("c{i}"), "README.md", Source::Href)).collect();
        let many: Vec<(&str, &str, Source)> = many.iter().map(|(i, t, s)| (i.as_str(), *t, *s)).collect();
        assert!(matches!(ask(&client, "chat-veil", &[], &many), Err(FileError::Other(_))));
        assert_eq!(ask(&client, "chat-veil", &[], &many[..64]).unwrap().len(), 64);
        assert_eq!(ask(&client, "chat-veil", &[], &[]).unwrap(), []);
    }
}
