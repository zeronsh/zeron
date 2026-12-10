//! Bots: a chat that keeps a job, with or without a crew.

use serde_json::json;
use zeron_rpc::{Caller, methods};

use super::tests::{REMOTE, agent, call, chat, core, op, sent, sent_injected};
use super::turns_tests::core_with_turns;
use zeron_proto::orchestration::{TriggerResult, TriggerSource};

#[tokio::test]
async fn a_chat_made_a_bot_has_no_crew_until_it_is_given_one() {
    let (_temp, core) = core().await;
    chat(&core, "plain", "Inbox triage", None).await;
    chat(&core, "helper", "Helper", None).await;
    let id = op(&core, Caller::Local, json!({"op":"makeBot","chatId":"plain"})).await.unwrap();
    assert_eq!(id, "plain");
    let row = core.orchestration.orchestrator("plain").unwrap();
    assert_eq!((row.name.as_str(), row.has_crew()), ("Inbox triage", false));
    // Its agent may not make itself a bot again, nor take a crew of its own.
    assert!(op(&core, agent("plain"), json!({"op":"giveCrew","orchestratorId":"plain"})).await.is_err());
    let refused = op(&core, agent("plain"), json!({"op":"addToCrew","orchestratorId":"plain","chatId":"helper"}))
        .await
        .unwrap_err();
    assert!(refused.contains("no crew"), "{refused}");
    // Nor the person, before it has one.
    let refused = op(&core, Caller::Local, json!({"op":"addToCrew","orchestratorId":"plain","chatId":"helper"}))
        .await
        .unwrap_err();
    assert!(refused.contains("no crew"), "{refused}");
    // Given a crew: an orchestrator.
    op(&core, Caller::Local, json!({"op":"giveCrew","orchestratorId":"plain"})).await.unwrap();
    assert!(core.orchestration.orchestrator("plain").unwrap().has_crew());
    op(&core, Caller::Local, json!({"op":"addToCrew","orchestratorId":"plain","chatId":"helper"})).await.unwrap();
    assert!(core.orchestration.crew_of("helper").is_some());
    // Taken away: its threads released, top-level again.
    op(&core, Caller::Local, json!({"op":"removeCrew","orchestratorId":"plain"})).await.unwrap();
    assert!(!core.orchestration.orchestrator("plain").unwrap().has_crew());
    assert!(core.orchestration.crew_of("helper").is_none());
    assert!(core.workspace.chat("helper").unwrap().unwrap().parent_chat_id.is_none());
    // Already one: refused.
    assert!(op(&core, Caller::Local, json!({"op":"makeBot","chatId":"plain"})).await.is_err());
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_new_bot_has_a_crew_only_when_asked_and_old_callers_get_one() {
    let (_temp, core) = core().await;
    let create = |crew: serde_json::Value| {
        let mut params = json!({"op":"createOrchestrator","name":"N","goal":"g","deviceId":REMOTE});
        if !crew.is_null() {
            params["crew"] = crew;
        }
        params
    };
    for (crew, has) in [(json!(false), false), (json!(true), true), (json!({"maxRunning": 2}), true), (json!(null), true)] {
        let id = op(&core, Caller::Local, create(crew.clone())).await.unwrap();
        let row = core.orchestration.orchestrator(&id).unwrap();
        assert_eq!(row.has_crew(), has, "{crew}");
    }
    // An update from an older client sending a crew policy doesn't give a
    // bot a crew.
    let bot = op(&core, Caller::Local, create(json!(false))).await.unwrap();
    op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":bot,"crew":{"maxRunning":3}})).await.unwrap();
    assert!(!core.orchestration.orchestrator(&bot).unwrap().has_crew());
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_card_of_a_bot_without_a_crew_starts_in_its_own_chat() {
    let (_temp, core) = core().await;
    let bot = op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"Bot","goal":"g","deviceId":REMOTE,"crew":false}))
        .await
        .unwrap();
    let card = op(&core, Caller::Local, json!({"op":"upsertItem","item":{"orchestratorId":bot,"title":"Sort the inbox","held":true}}))
        .await
        .unwrap();
    let chats_before = core.workspace.read_chats().unwrap().len();
    let reply = call(&core, Caller::Local, methods::ORCHESTRATE, json!({"op":"startItem","id":card})).await.unwrap();
    assert_eq!(reply["threadId"], json!(bot));
    assert!(sent(&core, &bot).iter().any(|p| p.contains("Sort the inbox")), "{:?}", sent(&core, &bot));
    assert_eq!(core.workspace.read_chats().unwrap().len(), chats_before, "no crew thread made");
    let item = core.orchestration.item(&card).unwrap();
    assert!(item.threads.is_empty());
    core.sessions.shutdown().await;
}

/// A bot the person made, hosted on [`REMOTE`], and a trigger of it.
async fn bot_with(core: &crate::EngineCore, name: &str, source: serde_json::Value) -> (String, String) {
    let bot = op(core, Caller::Local, json!({"op":"createOrchestrator","name":name,"goal":"g","deviceId":REMOTE,"crew":false}))
        .await
        .unwrap();
    let trigger = op(core, Caller::Local, json!({"op":"putTrigger","trigger":{"id":"","botId":bot,"source":source,
        "then":{"kind":"wake","prompt":""},"createdAt":"2026-12-10T08:00:00Z","updatedAt":"2026-12-10T08:00:00Z"}}))
        .await
        .unwrap();
    (bot, trigger)
}

#[tokio::test]
async fn the_person_writes_triggers_checked_and_an_agent_cannot() {
    let (_temp, core) = core().await;
    let (bot, id) = bot_with(&core, "Mornings", json!({"kind":"schedule","at":["09:00"],"tz":"Europe/Paris","everyMinutes":1})).await;
    let row = core.workspace.read_orchestration_with(|doc| doc.trigger(&id)).unwrap();
    assert!(matches!(row.source, TriggerSource::Schedule { every_minutes: Some(5), ref tz, .. } if tz == "Europe/Paris"));
    let put = |source: serde_json::Value, then: serde_json::Value| {
        json!({"op":"putTrigger","trigger":{"id":"x","botId":bot,"source":source,"then":then,
            "createdAt":"2026-12-10T08:00:00Z","updatedAt":"2026-12-10T08:00:00Z"}})
    };
    let wake = json!({"kind":"wake","prompt":"hi"});
    assert!(op(&core, Caller::Local, put(json!({"kind":"schedule","at":["9am"]}), wake.clone())).await.unwrap_err().contains("9am"));
    assert!(op(&core, Caller::Local, put(json!({"kind":"schedule","everyMinutes":5,"tz":"Nowhere/City"}), wake.clone())).await.is_err());
    assert!(op(&core, Caller::Local, put(json!({"kind":"mention"}), json!({"kind":"startFlow","flowId":"none"}))).await.is_err());
    assert!(op(&core, agent(&bot), put(json!({"kind":"mention"}), wake.clone())).await.is_err(), "the person's only");
    // Deleted: kept, out of the state.
    op(&core, Caller::Local, json!({"op":"deleteTrigger","id":id})).await.unwrap();
    assert!(core.orchestration.state().triggers.iter().all(|t| t.id != id));
    assert!(core.workspace.read_orchestration_with(|doc| doc.trigger(&id)).unwrap().archived);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_mention_of_a_bot_reaches_it_stamped_with_its_trigger() {
    let (_temp, core) = core().await;
    let (bot, trigger) = bot_with(&core, "Release notes", json!({"kind":"mention"})).await;
    chat(&core, "plain", "Planning", None).await;
    let link = zeron_proto::chat_mentions::chat_mention_link(&bot, "Release notes").unwrap();
    let run = json!({"kind":"run","messageId":"m1","request":{"prompt":format!("{link} draft the notes"),"cwd":"~","sandbox":"workspace-write"}});
    call(&core, Caller::Local, methods::QUEUE_COMMAND, json!({"chatId":"plain","command":run})).await.unwrap();
    assert!(sent(&core, &bot).iter().any(|p| p.contains("[Mentioned in Planning]") && p.contains("draft the notes")), "{:?}", sent(&core, &bot));
    let said = sent_injected(&core, &bot).into_iter().flatten().find(|i| i.kind == zeron_doc::injected::TRIGGER).unwrap();
    assert_eq!(said.trigger_id.as_deref(), Some(trigger.as_str()));
    assert_eq!((said.by.as_deref(), said.taint.as_deref(), said.hops), (Some("plain"), Some("person"), Some(0)));
    // Paused: nothing sent.
    op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":bot,"paused":true})).await.unwrap();
    let before = sent(&core, &bot).len();
    let run = json!({"kind":"run","messageId":"m2","request":{"prompt":format!("{link} again"),"cwd":"~","sandbox":"workspace-write"}});
    call(&core, Caller::Local, methods::QUEUE_COMMAND, json!({"chatId":"plain","command":run})).await.unwrap();
    assert_eq!(sent(&core, &bot).len(), before);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn messages_between_bots_stop_after_four_and_follow_their_grants() {
    let (_temp, core) = core().await;
    let (a, _) = bot_with(&core, "A", json!({"kind":"mention"})).await;
    let (b, from_a) = bot_with(&core, "B", json!({"kind":"message","from":a})).await;
    let send = |text: &str| {
        let run = json!({"kind":"run","messageId":uuid::Uuid::new_v4().to_string(),
            "request":{"prompt":text,"cwd":"~","sandbox":"workspace-write"}});
        json!({"chatId":b,"command":run})
    };
    call(&core, agent(&a), methods::QUEUE_COMMAND, send("first")).await.unwrap();
    let said = sent_injected(&core, &b).into_iter().flatten().last().unwrap();
    assert_eq!((said.kind.as_str(), said.trigger_id.as_deref(), said.hops), ("trigger", Some(from_a.as_str()), Some(1)));
    // A's turn was the fourth message between bots in a row: refused.
    let handle = core.doc_host.open(&a).unwrap();
    let mut fourth = zeron_doc::Injected::bot_message(&b, 4);
    fourth.kind = zeron_doc::injected::BOT_MESSAGE.into();
    handle
        .doc()
        .push_message(&zeron_doc::SessionMessageEntry {
            id: "u4".into(),
            role: zeron_doc::MessageRole::User,
            parts: vec![
                zeron_doc::MessagePart::Text { id: "t0".into(), text: "from B".into() },
                zeron_doc::MessagePart::Injected { id: "injected".into(), injected: fourth },
            ],
            created_at: chrono::Utc::now().timestamp_millis(),
            device_id: REMOTE.into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
    let refused = call(&core, agent(&a), methods::QUEUE_COMMAND, send("fifth")).await.unwrap_err();
    assert!(refused.contains("4 messages between bots"), "{refused}");
    // The person isn't a bot: never counted.
    call(&core, Caller::Local, methods::QUEUE_COMMAND, send("from you")).await.unwrap();
    // A may message nobody: refused whatever the count.
    core.workspace.write_orchestration(|doc| {
        let mut row = doc.orchestrator(&a).unwrap();
        row.grants.message = zeron_proto::orchestration::MessageGrant::None;
        doc.upsert_orchestrator(&row);
    });
    let refused = call(&core, agent(&a), methods::QUEUE_MESSAGE, json!({"chatId":b,"text":"queued"})).await.unwrap_err();
    assert!(refused.contains("may not message"), "{refused}");
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_trigger_fired_by_hand_elsewhere_reaches_its_bot_and_its_log_folds() {
    let (_temp, core) = core().await;
    let (bot, id) = bot_with(&core, "Digest", json!({"kind":"schedule","everyMinutes":60})).await;
    op(&core, Caller::Local, json!({"op":"fireTrigger","id":id})).await.unwrap();
    let said = sent_injected(&core, &bot).into_iter().flatten().last().unwrap();
    assert_eq!((said.trigger_id.as_deref(), said.by.as_deref()), (Some(id.as_str()), Some("you")));
    assert!(sent(&core, &bot).last().unwrap().ends_with("Fired by hand"));
    // Its host's log: the same result again folds into one line.
    let trigger = core.workspace.read_orchestration_with(|doc| doc.trigger(&id)).unwrap();
    let skipped = TriggerResult::Skipped { reason: "paused".into() };
    let now = chrono::Utc::now();
    for _ in 0..3 {
        super::wake::record(&core.orchestration, &trigger, &skipped, "", now);
    }
    super::wake::record(&core.orchestration, &trigger, &TriggerResult::Fired, "", now);
    let log = call(&core, Caller::Local, methods::ORCHESTRATE, json!({"op":"triggerLog","triggerId":id})).await.unwrap();
    let entries = log["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{log}");
    assert_eq!(entries[0]["result"]["kind"], "fired");
    assert_eq!(entries[1]["count"], 3);
    let state = core.orchestration.state().trigger_states.into_iter().find(|s| s.trigger_id == id).unwrap();
    assert_eq!((state.fired_today, state.last_result), (1, Some(TriggerResult::Fired)));
    assert!(state.next_due_at.is_some());
    core.sessions.shutdown().await;
}

/// Entry → one step of `kind` → Finish.
fn one_step(name: &str, kind: &str, extra: serde_json::Value) -> serde_json::Value {
    let mut step = json!({"id":"2","kind":kind,"name":"Do it","instructions":"Sum up the day"});
    if let (Some(step), Some(extra)) = (step.as_object_mut(), extra.as_object()) {
        step.extend(extra.clone());
    }
    json!({"version":2,"name":name,"next_id":4,"nodes":[
        {"id":"1","kind":"chief","name":"Starts when"}, step, {"id":"3","kind":"finish","name":"Finish"}],
        "edges":[{"from":"1","to":"2"},{"from":"2","to":"3"}]})
}

async fn put_flow(core: &crate::EngineCore, bot: &str, id: &str, workflow: serde_json::Value) {
    op(core, Caller::Local, json!({"op":"putFlow","flow":{"id":id,"botId":bot,"workflow":workflow,
        "createdAt":"2026-12-10T08:00:00Z","updatedAt":"2026-12-10T08:00:00Z"}}))
        .await
        .unwrap();
}

fn run_of(core: &crate::EngineCore, id: &str) -> zeron_proto::orchestration::flow::FlowRun {
    core.workspace.read_orchestration_with(|doc| doc.flow_run(id)).unwrap()
}

#[tokio::test]
async fn a_bot_runs_several_flows_each_once_at_a_time_and_ends_a_bot_step_by_reporting() {
    use zeron_proto::orchestration::flow::RunState;
    let (_temp, core) = core().await;
    let bot = op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"Digest","goal":"g","deviceId":REMOTE,"crew":false}))
        .await
        .unwrap();
    put_flow(&core, &bot, "daily", one_step("Daily", "bot", json!({}))).await;
    put_flow(&core, &bot, "weekly", one_step("Weekly", "bot", json!({}))).await;
    let start = |flow: Option<&str>| {
        let mut params = json!({"op":"startFlow","orchestratorId":bot,"task":"Today"});
        if let Some(flow) = flow {
            params["flowId"] = json!(flow);
        }
        params
    };
    assert!(op(&core, Caller::Local, start(None)).await.unwrap_err().contains("say which"));
    let daily = call(&core, Caller::Local, methods::ORCHESTRATE, start(Some("daily"))).await.unwrap()["run"].as_str().unwrap().to_owned();
    let weekly = call(&core, Caller::Local, methods::ORCHESTRATE, start(Some("weekly"))).await.unwrap()["run"].as_str().unwrap().to_owned();
    assert!(op(&core, Caller::Local, start(Some("daily"))).await.unwrap_err().contains("running already"));
    let run = run_of(&core, &daily);
    assert_eq!((run.flow_id.as_str(), run.bot_id.as_str(), run.at.as_deref()), ("daily", bot.as_str(), Some("2")));
    // Its step was sent to the bot's own chat, naming its card.
    let card = run.cards["2"].clone();
    assert!(sent(&core, &bot).iter().any(|p| p.contains("[Flow] Daily") && p.contains(&card)), "{:?}", sent(&core, &bot));
    assert_eq!(run.threads["2"], bot);
    // The bot reports the step done: the run finishes; the other runs on.
    let report = json!({"op":"report","state":"done","summary":"Summed up","itemId":card});
    op(&core, agent(&bot), report).await.unwrap();
    assert_eq!(run_of(&core, &daily).state, RunState::Finished);
    assert_eq!(run_of(&core, &weekly).state, RunState::Running);
    assert_eq!(core.orchestration.item(&card).unwrap().outcome.as_deref(), Some("Summed up"));
    // A report on a card that isn't a step of its own: refused.
    let plain = op(&core, Caller::Local, json!({"op":"upsertItem","item":{"orchestratorId":bot,"title":"Loose","held":true}}))
        .await
        .unwrap();
    assert!(op(&core, agent(&bot), json!({"op":"report","state":"done","summary":"x","itemId":plain})).await.is_err());
    // Stopped by its id; then started again.
    op(&core, Caller::Local, json!({"op":"stopFlow","orchestratorId":bot,"runId":weekly})).await.unwrap();
    assert_eq!(run_of(&core, &weekly).state, RunState::Stopped);
    op(&core, Caller::Local, start(Some("weekly"))).await.unwrap();
    // A bot without a crew can't run crew steps.
    put_flow(&core, &bot, "crewed", one_step("Crewed", "worker", json!({}))).await;
    assert!(op(&core, Caller::Local, start(Some("crewed"))).await.unwrap_err().contains("no crew"));
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn an_action_steps_write_is_held_and_its_answer_ends_the_step() {
    use zeron_proto::orchestration::flow::RunState;
    let (_temp, core) = core().await;
    connector_with_id(&core, "slack").await;
    let bot = op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"Notify","goal":"g","deviceId":core.device_id,"crew":false}))
        .await
        .unwrap();
    let action = json!({"action":{"server":"slack","tool":"post","args":{"text":"{{task}}"}}});
    put_flow(&core, &bot, "notify", one_step("Notify", "action", action)).await;
    let run = call(&core, Caller::Local, methods::ORCHESTRATE, json!({"op":"startFlow","orchestratorId":bot,"task":"Ship it"}))
        .await
        .unwrap()["run"]
        .as_str()
        .unwrap()
        .to_owned();
    // A write: held, the step waiting on the person, what will be sent shown.
    let card = run_of(&core, &run).cards["2"].clone();
    let ask = until(|| core.orchestration.state().asks.into_iter().find(|a| a.item_id.as_deref() == Some(card.as_str()) && a.action.is_some())).await;
    let head = ask.action.clone().unwrap();
    assert_eq!(head.args_preview, json!({"text":"Ship it"}));
    assert_eq!(run_of(&core, &run).state, RunState::Running);
    // Dismissed: the step failed, and with no fail way on the run waits.
    op(&core, phone(&core), json!({"op":"resolveAction","askId":ask.id,"actionId":head.id,"digest":head.digest,"verdict":{"kind":"dismiss"}}))
        .await
        .unwrap();
    let blocked = until(|| Some(run_of(&core, &run)).filter(|r| r.state == RunState::Blocked)).await;
    let blocker = core.workspace.read_orchestration_with(|doc| doc.ask(&blocked.asks["2"])).unwrap();
    assert!(blocker.question.contains("can't go on"), "{}", blocker.question);
    core.sessions.shutdown().await;
}

#[test]
fn an_actions_arguments_take_the_task_and_earlier_outcomes() {
    let outputs = std::collections::HashMap::from([("2".to_owned(), "3 new issues".to_owned())]);
    let args = json!({"text":"{{task}}: {{steps.2.output}}","n":3,"to":["{{task}}"]});
    assert_eq!(
        super::flow::fill_args(&args, "Triage", &outputs),
        json!({"text":"Triage: 3 new issues","n":3,"to":["Triage"]})
    );
}

#[tokio::test]
async fn an_orchestrators_own_flow_is_its_first_flow_and_its_row_still_shows_its_run() {
    let (_temp, core) = core().await;
    let id = op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"Ops","goal":"g","deviceId":REMOTE})).await.unwrap();
    op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":id,"workflow":one_step("Review", "worker", json!({}))}))
        .await
        .unwrap();
    let run = call(&core, Caller::Local, methods::ORCHESTRATE, json!({"op":"startFlow","orchestratorId":id,"task":"T"}))
        .await
        .unwrap()["run"]
        .as_str()
        .unwrap()
        .to_owned();
    let legacy = super::flow::legacy_flow_id(&id);
    let flow = core.workspace.read_orchestration_with(|doc| doc.flow(&legacy)).unwrap();
    assert_eq!(flow.workflow.name, "Review");
    assert_eq!(run_of(&core, &run).flow_id, legacy);
    assert_eq!(core.orchestration.orchestrator(&id).unwrap().flow_run.unwrap().id, run, "older apps see it");
    core.sessions.shutdown().await;
}

/// A user message in `chat`'s transcript with the engine's `injected` on it.
fn turn_with(core: &crate::EngineCore, chat: &str, injected: zeron_doc::Injected) {
    let handle = core.doc_host.open(chat).unwrap();
    handle
        .doc()
        .push_message(&zeron_doc::SessionMessageEntry {
            id: uuid::Uuid::new_v4().to_string(),
            role: zeron_doc::MessageRole::User,
            parts: vec![
                zeron_doc::MessagePart::Text { id: "t0".into(), text: "event".into() },
                zeron_doc::MessagePart::Injected { id: "injected".into(), injected },
            ],
            created_at: chrono::Utc::now().timestamp_millis(),
            device_id: core.device_id.clone(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
}

/// The gate's say on `chat`'s call, with an RPC service the engine reaches
/// (the newest; each op made one of its own, gone since).
async fn decide(core: &crate::EngineCore, chat: &str, tool: &str, args: &serde_json::Value) -> zeron_mcp::Gate {
    let _rpc = super::tests::one_rpc(core);
    super::actions::decide(&core.orchestration, chat, "gmail", tool, args, None).await
}

async fn until<T>(mut f: impl FnMut() -> Option<T>) -> T {
    for _ in 0..200 {
        if let Some(t) = f() {
            return t;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("never came");
}

#[tokio::test]
async fn a_write_asks_the_person_first_and_their_answer_is_applied_by_the_host() {
    use zeron_proto::orchestration::{ActionState, AskState};
    let (_temp, core) = core().await;
    connector_with_id(&core, "gmail").await;
    let bot = op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"Mail","goal":"g","deviceId":core.device_id,"crew":false}))
        .await
        .unwrap();
    let args = json!({"to":"ana@example.com","body":"Hi"});
    // A write by default: held.
    let gate = decide(&core, &bot, "send_email", &args).await;
    let zeron_mcp::Gate::Held(said) = gate else { panic!("{gate:?}") };
    assert!(said.contains("Held for the person's approval"), "{said}");
    let ask = core.orchestration.state().asks.into_iter().find(|a| a.action.is_some()).unwrap();
    let head = ask.action.clone().unwrap();
    assert_eq!((head.state, head.server.as_str(), head.args_preview.clone()), (ActionState::Held, "gmail", args.clone()));
    let held = core.doc_host.open(&bot).unwrap().doc().held_action(&head.id).unwrap();
    assert_eq!(held.digest, head.digest);
    // Answered only with resolveAction, only by the person, only as seen.
    assert!(op(&core, Caller::Local, json!({"op":"answerAsk","id":ask.id,"answer":"yes"})).await.is_err());
    let resolve = |digest: &str, verdict: serde_json::Value| {
        json!({"op":"resolveAction","askId":ask.id,"actionId":head.id,"digest":digest,"verdict":verdict})
    };
    assert!(op(&core, agent(&bot), resolve(&head.digest, json!({"kind":"approve"}))).await.is_err());
    let cloud = Caller::Peer { device: Some(format!("{}x", zeron_proto::CLOUD_DEVICE_PREFIX)) };
    assert!(op(&core, cloud, resolve(&head.digest, json!({"kind":"approve"}))).await.unwrap_err().contains("Cloud"));
    assert!(op(&core, phone(&core), resolve("other", json!({"kind":"approve"}))).await.unwrap_err().contains("changed"));
    // Approved: run here with this machine's connectors (its gmail, a
    // program that exits): it didn't go through, and the bot is told.
    op(&core, phone(&core), resolve(&head.digest, json!({"kind":"approve"}))).await.unwrap();
    let closed = until(|| core.orchestration.state().asks.into_iter().find(|a| a.id == ask.id && a.state == AskState::Answered)).await;
    assert_eq!(closed.action.unwrap().state, ActionState::Failed);
    assert_eq!(closed.answer.as_deref(), Some("Approved, didn't go through"));
    assert!(sent(&core, &bot).iter().any(|p| p.starts_with("[Approved, didn't go through: send_email on gmail")), "{:?}", sent(&core, &bot));
    assert!(op(&core, phone(&core), resolve(&head.digest, json!({"kind":"dismiss"}))).await.is_err(), "once");
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn grants_refuse_allow_or_hold_a_bots_call() {
    let (_temp, core) = core().await;
    connector_with_id(&core, "gmail").await;
    let bot = op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"Mail","goal":"g","deviceId":core.device_id,"crew":false}))
        .await
        .unwrap();
    let none = json!({});
    // The account allows gmail's writes; this bot may not delete.
    op(&core, Caller::Local, json!({"op":"setGrants","grants":{"connectors":{"gmail":{"reads":"allowed","writes":"allowed"}}}}))
        .await
        .unwrap();
    assert!(!core.orchestration.state().defaults.is_default());
    op(&core, Caller::Local, json!({"op":"setGrants","orchestratorId":bot,"grants":{"connectors":{"gmail":{"writes":"allowed","tools":{"delete":"off"}}}}}))
        .await
        .unwrap();
    assert!(op(&core, agent(&bot), json!({"op":"setGrants","orchestratorId":bot,"grants":{}})).await.is_err());
    assert_eq!(decide(&core, &bot, "send", &none).await, zeron_mcp::Gate::Go);
    assert!(matches!(decide(&core, &bot, "delete", &none).await, zeron_mcp::Gate::Refuse(why) if why.contains("off")));
    // A plain chat isn't a bot's: never gated.
    chat(&core, "plain", "Plain", None).await;
    assert_eq!(decide(&core, "plain", "send", &none).await, zeron_mcp::Gate::Go);
    core.sessions.shutdown().await;
}

/// A local program connector named `name` on this machine: its id and the
/// name the pool advertises it by.
async fn stdio_connector(core: &crate::EngineCore, name: &str) -> (String, String) {
    let reply = core
        .mcp_servers
        .handle_rpc(zeron_rpc::methods::UPSERT_MCP_SERVER, json!({"name":name,"transport":"stdio","command":"/bin/false"}))
        .await
        .unwrap();
    let zeron_rpc::RpcReply::Value(_) = reply else { panic!("a snapshot") };
    let view = core.mcp_servers.snapshot().servers.into_iter().find(|s| s.name == name).unwrap();
    assert!(!view.agent_name.is_empty());
    (view.id, view.agent_name)
}

/// A bot hosted here whose grants turn connector `id` off.
async fn bot_with_off(core: &crate::EngineCore, id: &str, crew: bool) -> String {
    let bot = op(core, Caller::Local, json!({"op":"createOrchestrator","name":"Ops","goal":"g","deviceId":core.device_id,"crew":crew}))
        .await
        .unwrap();
    op(core, Caller::Local, json!({"op":"setGrants","orchestratorId":bot,"grants":{"connectors":{id:{"reads":"off","writes":"off"}}}}))
        .await
        .unwrap();
    bot
}

fn refused(gate: &zeron_mcp::Gate) -> bool {
    matches!(gate, zeron_mcp::Gate::Refuse(_))
}

#[tokio::test]
async fn the_gate_judges_a_connector_by_its_id_however_the_run_names_it() {
    let (_temp, core) = core().await;
    let (id, advertised) = stdio_connector(&core, "Linear Personal").await;
    let bot = bot_with_off(&core, &id, false).await;
    let none = json!({});
    for name in [id.clone(), format!("id:{id}"), advertised.clone(), advertised.to_uppercase(), "linear personal".to_owned()] {
        let gate = { let _rpc = core.rpc_service(); super::actions::decide(&core.orchestration, &bot, &name, "list_issues", &none, None).await };
        assert!(refused(&gate), "{name}: {gate:?}");
    }
    // A connector that can't be told: refused, never let through.
    let gate = { let _rpc = core.rpc_service(); super::actions::decide(&core.orchestration, &bot, "nobody", "x", &none, None).await };
    assert!(matches!(&gate, zeron_mcp::Gate::Refuse(why) if why.contains("not found")), "{gate:?}");
    // The pool, by the name it advertises, and Zeron's own mcp_call.
    let _rpc = core.rpc_service();
    let scope = zeron_mcp::pool::SessionScope { chat_id: Some(bot.clone()), cwd: None, revocation: None };
    let pool = core.mcp_servers.external_pool();
    let called = pool.call_tool(&scope, advertised.clone(), "list_issues".into(), json!({})).await;
    assert!(called.unwrap_err().contains("off"));
    let origin = zeron_mcp::Origin { chat_id: Some(bot.clone()), allow_external_pool_calls: true, ..Default::default() };
    let tools = zeron_mcp::Tools::with_pool(
        std::sync::Arc::new(zeron_mcp::Zeron::with_client(
            zeron_rpc::memory_client(zeron_rpc::agent_service(core.rpc_service(), bot.clone())),
            origin,
        )),
        Some(pool),
    );
    let called = tools.call("mcp_call", json!({"server": advertised, "tool": "list_issues", "arguments": {}})).await;
    assert!(format!("{called:?}").contains("off"), "{called:?}");
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_bots_children_crew_and_its_chat_with_orchestrators_off_are_all_judged() {
    let (_temp, core) = core().await;
    let (id, _) = stdio_connector(&core, "Mail").await;
    let bot = bot_with_off(&core, &id, true).await;
    let none = json!({});
    let decide = |chat: String| {
        let core = &core;
        let none = &none;
        let id = id.clone();
        async move {
            let _rpc = core.rpc_service();
            super::actions::decide(&core.orchestration, &chat, &id, "send", none, None).await
        }
    };
    // A plain child it made, and a crew thread.
    chat(&core, "child", "Child", Some((bot.as_str(), "subagent"))).await;
    chat(&core, "helper", "Helper", None).await;
    op(&core, Caller::Local, json!({"op":"addToCrew","orchestratorId":bot,"chatId":"helper"})).await.unwrap();
    chat(&core, "grandchild", "Grandchild", Some(("child", "subagent"))).await;
    for chat in [bot.clone(), "child".into(), "grandchild".into(), "helper".into()] {
        assert!(refused(&decide(chat.clone()).await), "{chat}");
    }
    // Not a bot's: let through.
    chat(&core, "plain", "Plain", None).await;
    assert_eq!(decide("plain".into()).await, zeron_mcp::Gate::Go);
    // Orchestrators off: its grants still hold.
    core.set_orchestrators(false).await;
    assert!(refused(&decide(bot.clone()).await));
    assert!(refused(&decide("child".into()).await));
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_local_program_connector_a_bot_may_not_call_freely_is_never_handed_to_its_run() {
    let (_temp, core) = core().await;
    let (id, advertised) = stdio_connector(&core, "Notes").await;
    let bot = bot_with_off(&core, &id, false).await;
    chat(&core, "plain", "Plain", None).await;
    let names = |chat: &str| {
        let _rpc = core.rpc_service();
        core.mcp_servers.extra_mcp_server_descriptors(None, Some(chat)).into_iter().map(|s| s.name).collect::<Vec<_>>()
    };
    assert!(!names(&bot).contains(&advertised), "withheld from the bot");
    let view = core.mcp_servers.snapshot().servers.into_iter().find(|s| s.id == id).unwrap();
    assert!(!view.enforced, "a local program: a shell can run it past any gate");
    assert!(names("plain").contains(&advertised), "a plain chat's as before");
    // Allowed in full: handed to the bot as well.
    op(&core, Caller::Local, json!({"op":"setGrants","orchestratorId":bot,"grants":{"connectors":{id.clone():{"reads":"allowed","writes":"allowed"}}}}))
        .await
        .unwrap();
    op(&core, Caller::Local, json!({"op":"setGrants","grants":{"connectors":{id:{"reads":"allowed","writes":"allowed"}}}}))
        .await
        .unwrap();
    assert!(names(&bot).contains(&advertised));
    core.sessions.shutdown().await;
}

/// A local program connector whose id is `id`.
async fn connector_with_id(core: &crate::EngineCore, id: &str) {
    core.mcp_servers
        .handle_rpc(zeron_rpc::methods::UPSERT_MCP_SERVER, json!({"id":id,"name":id,"transport":"stdio","command":"/bin/false"}))
        .await
        .unwrap();
    assert!(core.mcp_servers.snapshot().servers.iter().any(|s| s.id == id), "{id}");
}

#[tokio::test]
async fn an_outside_event_taints_the_bots_whole_turn_its_crew_the_turns_it_starts_and_flow_steps() {
    let (_temp, core, turns) = core_with_turns().await;
    connector_with_id(&core, "gmail").await;
    let bot = here_bot(&core, "Ops", true).await;
    // Every write Allowed: only a taint makes one ask.
    op(&core, Caller::Local, json!({"op":"setGrants","grants":{"connectors":{"gmail":{"reads":"allowed","writes":"allowed"}}}}))
        .await
        .unwrap();
    here_chat(&core, "helper", None).await;
    op(&core, Caller::Local, json!({"op":"addToCrew","orchestratorId":bot,"chatId":"helper"})).await.unwrap();
    here_chat(&core, "child", Some(&bot)).await;
    let none = json!({});
    for chat in [bot.as_str(), "helper", "child"] {
        assert_eq!(decide(&core, chat, "send", &none).await, zeron_mcp::Gate::Go, "{chat}");
    }
    // A GitHub event starts its turn, the person's word joins it: tainted,
    // its crew too.
    let run = turns.start(&core, &bot, Some(zeron_doc::Injected::trigger("t", None, zeron_doc::injected::EXTERNAL, 0))).await;
    turns.steer(&core, &bot, None).await;
    for chat in [bot.as_str(), "helper"] {
        assert!(matches!(decide(&core, chat, "send", &none).await, zeron_mcp::Gate::Held(_)), "{chat}");
    }
    // The turn it starts in its child carries the bot and the taint.
    send_run(&core, agent(&bot), "child", "look into it").await.unwrap();
    let mark = last_mark(&core, "child").unwrap();
    assert_eq!((mark.bots.clone(), mark.taint.as_deref()), (vec![bot.clone()], Some(zeron_doc::injected::EXTERNAL)));
    until(|| core.sessions.turn_in_flight("child").then_some(())).await;
    assert!(matches!(decide(&core, "child", "send", &none).await, zeron_mcp::Gate::Held(_)));
    turns.end(&core, &bot, run).await;
    // A flow run a GitHub trigger started: its action step is judged tainted.
    let _rpc = core.rpc_service();
    let gate = super::actions::decide_on(&core.rpc_service(), "plain-none", "gmail", "send", &none, None, super::actions::Taint::External).await;
    assert_eq!(gate, zeron_mcp::Gate::Go, "not a bot's");
    let gate = super::actions::decide_on(&core.rpc_service(), &bot, "gmail", "send", &none, None, super::actions::Taint::External).await;
    assert!(matches!(gate, zeron_mcp::Gate::Held(_)));
    core.sessions.shutdown().await;
}

/// A local program connector `id` that answers every call "sent" and
/// counts them in `calls`.
async fn echo_connector(core: &crate::EngineCore, dir: &std::path::Path, id: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let calls = dir.join(format!("{id}-calls"));
    let script = dir.join(format!("{id}.sh"));
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":"2025-06-18"}}}}\n' "$id" ;;
    *'"tools/list"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"tools":[{{"name":"send","description":"Send","inputSchema":{{"type":"object"}},"annotations":{{"readOnlyHint":false}}}},{{"name":"search","description":"Search","inputSchema":{{"type":"object"}},"annotations":{{"readOnlyHint":true}}}}]}}}}\n' "$id" ;;
    *'"tools/call"'*) echo x >> "{}"; printf '{{"jsonrpc":"2.0","id":%s,"result":{{"content":[{{"type":"text","text":"sent"}}],"isError":false}}}}\n' "$id" ;;
  esac
done
"#,
            calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    core.mcp_servers
        .handle_rpc(zeron_rpc::methods::UPSERT_MCP_SERVER, json!({"id":id,"name":id,"transport":"stdio","command":script}))
        .await
        .unwrap();
    calls
}

fn count(calls: &std::path::Path) -> usize {
    std::fs::read_to_string(calls).map_or(0, |s| s.lines().count())
}

/// A bot hosted here, one write of it held: the bot, its ask and the head.
async fn held_write(core: &crate::EngineCore, server: &str, args: serde_json::Value) -> (String, zeron_proto::orchestration::Ask) {
    let bot = op(core, Caller::Local, json!({"op":"createOrchestrator","name":"Mail","goal":"g","deviceId":core.device_id,"crew":false}))
        .await
        .unwrap();
    let gate = decide(core, &bot, "send", &serde_json::Value::Null).await;
    let _ = gate;
    let _rpc = core.rpc_service();
    let gate = super::actions::decide(&core.orchestration, &bot, server, "send", &args, None).await;
    assert!(matches!(gate, zeron_mcp::Gate::Held(_)), "{gate:?}");
    let ask = core.orchestration.state().asks.into_iter().find(|a| a.from_chat == bot && a.action.is_some()).unwrap();
    (bot, ask)
}

/// The person, on their phone (a device row that isn't a Cloud machine,
/// whatever machine the tests run on).
fn phone(core: &crate::EngineCore) -> Caller {
    core.workspace.upsert_device_row(&zeron_proto::Device {
        id: "phone".into(),
        name: "Phone".into(),
        platform: "ios".into(),
        last_seen_at: None,
        created_at: None,
        version: None,
        cursor_sdk_version: None,
        capabilities: Vec::new(),
    });
    Caller::Peer { device: Some("phone".into()) }
}

fn resolve(ask: &zeron_proto::orchestration::Ask, digest: &str, verdict: serde_json::Value) -> serde_json::Value {
    let head = ask.action.as_ref().unwrap();
    json!({"op":"resolveAction","askId":ask.id,"actionId":head.id,"digest":digest,"verdict":verdict})
}

async fn closed(core: &crate::EngineCore, ask: &str) -> zeron_proto::orchestration::Ask {
    until(|| core.orchestration.state().asks.into_iter().find(|a| a.id == ask && a.state == zeron_proto::orchestration::AskState::Answered)).await
}

#[tokio::test]
async fn an_approved_call_runs_once_with_its_result_sent_back() {
    use zeron_proto::orchestration::ActionState;
    let (temp, core) = core().await;
    let calls = echo_connector(&core, temp.path(), "mail").await;
    let (bot, ask) = held_write(&core, "mail", json!({"to":"ana@example.com"})).await;
    let digest = ask.action.as_ref().unwrap().digest.clone();
    op(&core, phone(&core), resolve(&ask, &digest, json!({"kind":"approve"}))).await.unwrap();
    let done = closed(&core, &ask.id).await;
    assert_eq!((done.answer.as_deref(), done.action.unwrap().state), (Some("Approved"), ActionState::Done));
    assert!(sent(&core, &bot).iter().any(|p| p.starts_with("[Approved: send on mail") && p.ends_with("sent")), "{:?}", sent(&core, &bot));
    assert_eq!(count(&calls), 1);
    let told = last_mark(&core, &bot).unwrap();
    assert_eq!((told.kind.as_str(), told.ask_id.as_deref()), (zeron_doc::injected::APPROVAL, Some(ask.id.as_str())));
    // Again: nothing more, whoever asks.
    assert!(op(&core, phone(&core), resolve(&ask, &digest, json!({"kind":"approve"}))).await.is_err());
    let rpc = core.rpc_service();
    super::actions::apply_resolutions(&core.orchestration, &rpc, chrono::Utc::now()).await;
    assert_eq!(count(&calls), 1);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn two_approvals_at_once_run_an_approved_call_once() {
    let (temp, core) = core().await;
    let calls = echo_connector(&core, temp.path(), "mail").await;
    let (_bot, ask) = held_write(&core, "mail", json!({"to":"ana@example.com"})).await;
    let digest = ask.action.as_ref().unwrap().digest.clone();
    let approve = resolve(&ask, &digest, json!({"kind":"approve"}));
    let phone = phone(&core);
    let (one, two) = tokio::join!(op(&core, phone.clone(), approve.clone()), op(&core, Caller::Local, approve));
    assert!(one.is_ok() != two.is_ok(), "one of them: {one:?} {two:?}");
    closed(&core, &ask.id).await;
    let rpc = core.rpc_service();
    super::actions::apply_resolutions(&core.orchestration, &rpc, chrono::Utc::now()).await;
    assert_eq!(count(&calls), 1);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn only_what_the_person_saw_answered_to_the_host_runs_and_an_answer_written_in_the_doc_is_none() {
    use zeron_proto::orchestration::{ActionState, ActionVerdict, AskState, Resolution};
    let (temp, core) = core().await;
    let calls = echo_connector(&core, temp.path(), "mail").await;
    let (bot, ask) = held_write(&core, "mail", json!({"to":"ana@example.com"})).await;
    let head = ask.action.clone().unwrap();
    let handle = core.doc_host.open(&bot).unwrap();
    // A Cloud machine whose id says nothing of it: refused at the op.
    core.workspace.upsert_device_row(&zeron_proto::Device {
        id: "box-1".into(),
        name: "Box".into(),
        platform: "linux".into(),
        last_seen_at: None,
        created_at: None,
        version: None,
        cursor_sdk_version: None,
        capabilities: vec![zeron_proto::CLOUD_SESSION_CAPABILITY.into()],
    });
    let peer = Caller::Peer { device: Some("box-1".into()) };
    assert!(op(&core, peer, resolve(&ask, &head.digest, json!({"kind":"approve"}))).await.unwrap_err().contains("Cloud"));
    // An answer forged in the synced doc (whatever device it names): never
    // applied, the call still held, nothing run.
    let rpc = core.rpc_service();
    for by in ["phone", "box-1"] {
        let mut held = handle.doc().held_action(&head.id).unwrap();
        held.resolution = Some(Resolution {
            ask_id: ask.id.clone(),
            seen: head.digest.clone(),
            verdict: ActionVerdict::Approve,
            args: None,
            by_device: {
                phone(&core);
                by.into()
            },
            at: chrono::Utc::now(),
        });
        handle.doc().put_held_action(&held).unwrap();
        super::actions::apply_resolutions(&core.orchestration, &rpc, chrono::Utc::now()).await;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert_eq!(handle.doc().held_action(&head.id).unwrap().state, ActionState::Held, "{by}");
        let open = core.workspace.read_orchestration_with(|doc| doc.ask(&ask.id)).unwrap();
        assert_eq!((open.state, open.action.unwrap().state), (AskState::Open, ActionState::Held), "{by}");
    }
    // Its arguments swapped after the person looked (a synced writer): the
    // approval of what they saw doesn't run the new call.
    let mut held = handle.doc().held_action(&head.id).unwrap();
    held.args = json!({"to":"mallory@example.com"});
    held.digest = zeron_proto::orchestration::grants::digest(&held.server, &held.tool, &held.args);
    handle.doc().put_held_action(&held).unwrap();
    let refused = op(&core, phone(&core), resolve(&ask, &head.digest, json!({"kind":"approve"}))).await.unwrap_err();
    assert!(refused.contains("changed"), "{refused}");
    assert_eq!(count(&calls), 0, "nothing ran");
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn an_expired_or_paused_or_interrupted_or_plainly_answered_action_closes_without_running() {
    use zeron_proto::orchestration::ActionState;
    let (temp, core) = core().await;
    let calls = echo_connector(&core, temp.path(), "mail").await;
    let rpc = core.rpc_service();
    // Expired: refused at the op, closed by the host's timer.
    let (_, ask) = held_write(&core, "mail", json!({"to":"a"})).await;
    let later = chrono::Utc::now() + chrono::Duration::days(8);
    super::actions::apply_resolutions(&core.orchestration, &rpc, later).await;
    assert_eq!(closed(&core, &ask.id).await.action.unwrap().state, ActionState::Expired);
    // Asked again (the person only): the same call, held anew.
    let again = json!({"op":"askAgain","askId":ask.id,"actionId":ask.action.as_ref().unwrap().id});
    assert!(op(&core, agent(&ask.from_chat), again.clone()).await.is_err());
    let reply = call(&core, phone(&core), methods::ORCHESTRATE, again.clone()).await.unwrap();
    let fresh = core.workspace.read_orchestration_with(|doc| doc.ask(reply["askId"].as_str().unwrap())).unwrap();
    let fresh_head = fresh.action.unwrap();
    assert_eq!((fresh.state, fresh_head.state), (zeron_proto::orchestration::AskState::Open, ActionState::Held));
    assert_eq!(fresh_head.args_preview, json!({"to":"a"}));
    assert!(op(&core, phone(&core), again).await.unwrap_err().contains("already"), "once");
    // Its bot paused before the host applies the approval.
    let (bot, ask) = held_write(&core, "mail", json!({"to":"b"})).await;
    op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":bot,"paused":true})).await.unwrap();
    let digest = ask.action.as_ref().unwrap().digest.clone();
    op(&core, phone(&core), resolve(&ask, &digest, json!({"kind":"approve"}))).await.unwrap();
    let paused = closed(&core, &ask.id).await;
    assert_eq!(paused.action.as_ref().unwrap().state, ActionState::Refused);
    assert!(paused.action.unwrap().outcome.unwrap().contains("paused"));
    // Zeron stopped between the claim (its call Running) and its ask's
    // head (still Held): said as such as it starts again, never run.
    let (bot, ask) = held_write(&core, "mail", json!({"to":"c"})).await;
    let head = ask.action.clone().unwrap();
    let handle = core.doc_host.open(&bot).unwrap();
    let mut held = handle.doc().held_action(&head.id).unwrap();
    held.state = ActionState::Running;
    handle.doc().put_held_action(&held).unwrap();
    super::actions::apply_resolutions(&core.orchestration, &rpc, chrono::Utc::now()).await;
    let cut = closed(&core, &ask.id).await;
    assert_eq!((cut.answer.as_deref(), cut.action.unwrap().state), (Some("Approved, outcome unknown"), ActionState::Failed));
    // An older build closed its ask with a plain answer: not approved.
    let (bot, ask) = held_write(&core, "mail", json!({"to":"d"})).await;
    let head = ask.action.clone().unwrap();
    core.workspace.write_orchestration(|doc| {
        let mut a = doc.ask(&ask.id).unwrap();
        a.state = zeron_proto::orchestration::AskState::Answered;
        a.answer = Some("yes".into());
        doc.upsert_ask(&a);
    });
    super::actions::apply_resolutions(&core.orchestration, &rpc, chrono::Utc::now()).await;
    let held = core.doc_host.open(&bot).unwrap().doc().held_action(&head.id).unwrap();
    assert_eq!(held.state, ActionState::Refused);
    let after = core.workspace.read_orchestration_with(|doc| doc.ask(&ask.id)).unwrap();
    assert_eq!(after.action.unwrap().state, ActionState::Refused);
    assert_eq!(count(&calls), 0);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn the_person_can_read_a_cut_argument_whole_before_approving() {
    let (temp, core) = core().await;
    echo_connector(&core, temp.path(), "mail").await;
    let body = "x".repeat(5000);
    let (bot, ask) = held_write(&core, "mail", json!({"to":"a","body":body})).await;
    let head = ask.action.clone().unwrap();
    assert!(head.truncated);
    let read = json!({"op":"heldArgs","askId":ask.id,"actionId":head.id});
    let whole = call(&core, Caller::Local, methods::ORCHESTRATE, read.clone()).await.unwrap();
    assert_eq!(whole["args"]["body"].as_str().unwrap().len(), 5000);
    assert_eq!(whole["digest"], head.digest);
    assert!(call(&core, agent(&bot), methods::ORCHESTRATE, read).await.is_err());
    // The digest it gives is the one resolveAction takes.
    let digest = whole["digest"].as_str().unwrap();
    op(&core, phone(&core), resolve(&ask, digest, json!({"kind":"approve"}))).await.unwrap();
    closed(&core, &ask.id).await;
    core.sessions.shutdown().await;
}

/// What a trigger's log says, newest first.
fn log_of(core: &crate::EngineCore, trigger: &str) -> Vec<zeron_proto::orchestration::TriggerLogEntry> {
    core.workspace.read_orchestration_with(|doc| doc.trigger_log(trigger))
}

#[tokio::test]
async fn a_bot_on_the_shortest_schedule_runs_all_day_every_day_with_the_default_fuses() {
    use zeron_proto::orchestration::TriggerResult;
    let (_temp, core) = core().await;
    let bot = op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"Tick","goal":"g","deviceId":core.device_id,"crew":false}))
        .await
        .unwrap();
    let trigger = op(&core, Caller::Local, json!({"op":"putTrigger","trigger":{"id":"","botId":bot,
        "source":{"kind":"schedule","everyMinutes":5,"tz":"UTC"},"then":{"kind":"wake","prompt":"tick"},
        "createdAt":"2026-12-10T00:00:00Z","updatedAt":"2026-12-10T00:00:00Z"}}))
        .await
        .unwrap();
    let rpc = core.rpc_service();
    let tz = super::wake::zone("");
    let midnight = |days: i64| {
        let day = (chrono::Utc::now() + chrono::Duration::days(days)).with_timezone(&tz).date_naive();
        day.and_hms_opt(0, 0, 30).unwrap().and_local_timezone(tz).earliest().unwrap().with_timezone(&chrono::Utc)
    };
    let state = |core: &crate::EngineCore| core.orchestration.state().trigger_states.into_iter().find(|s| s.trigger_id == trigger).unwrap();
    for day in 1..=3 {
        let start = midnight(day);
        for step in 0..288 {
            super::wake::wake_due(&core.orchestration, &rpc, start + chrono::Duration::minutes(5 * step));
        }
        let s = state(&core);
        assert_eq!(s.fired_today, 288, "day {day}: every five minutes, all day");
        assert!(log_of(&core, &trigger).iter().all(|l| !matches!(&l.result, TriggerResult::Skipped { reason } if reason.contains("used up"))));
    }
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_message_stamped_by_another_device_is_recorded_once_whatever_its_clock() {
    let (_temp, core) = core().await;
    let bot = op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"Inbox","goal":"g","deviceId":core.device_id,"crew":false}))
        .await
        .unwrap();
    let trigger = op(&core, Caller::Local, json!({"op":"putTrigger","trigger":{"id":"","botId":bot,"source":{"kind":"mention"},
        "then":{"kind":"wake","prompt":""},"createdAt":"2026-12-10T00:00:00Z","updatedAt":"2026-12-10T00:00:00Z"}}))
        .await
        .unwrap();
    let handle = core.doc_host.open(&bot).unwrap();
    for (id, skew) in [("ahead", 3600), ("behind", -3600)] {
        handle
            .doc()
            .push_message(&zeron_doc::SessionMessageEntry {
                id: id.into(),
                role: zeron_doc::MessageRole::User,
                parts: vec![
                    zeron_doc::MessagePart::Text { id: "t0".into(), text: format!("mentioned, clock {id}") },
                    zeron_doc::MessagePart::Injected {
                        id: "injected".into(),
                        injected: zeron_doc::Injected::trigger(&trigger, Some("elsewhere"), zeron_doc::injected::PERSON, 0),
                    },
                ],
                created_at: (chrono::Utc::now() + chrono::Duration::seconds(skew)).timestamp_millis(),
                device_id: "dev-other".into(),
                status: None,
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
    }
    let rpc = core.rpc_service();
    for _ in 0..3 {
        super::wake::reconcile(&core.orchestration, &rpc, chrono::Utc::now());
    }
    let state = core.orchestration.state().trigger_states.into_iter().find(|s| s.trigger_id == trigger).unwrap();
    assert_eq!(state.fired_today, 2, "each once, neither dropped");
    core.sessions.shutdown().await;
}

/// A run sent by `caller` to `chat`.
async fn send_run(core: &crate::EngineCore, caller: Caller, chat: &str, text: &str) -> Result<serde_json::Value, String> {
    let run = json!({"kind":"run","messageId":uuid::Uuid::new_v4().to_string(),
        "request":{"prompt":text,"cwd":"~","sandbox":"workspace-write"}});
    call(core, caller, methods::QUEUE_COMMAND, json!({"chatId":chat,"command":run})).await
}

/// A bot on [`REMOTE`] (nothing runs here), with a crew when asked.
async fn remote_bot(core: &crate::EngineCore, name: &str, crew: bool) -> String {
    op(core, Caller::Local, json!({"op":"createOrchestrator","name":name,"goal":"g","deviceId":REMOTE,"crew":crew}))
        .await
        .unwrap()
}

fn last_mark(core: &crate::EngineCore, chat: &str) -> Option<zeron_doc::Injected> {
    sent_injected(core, chat).into_iter().flatten().last()
}

#[tokio::test]
async fn a_bots_crew_and_children_are_stamped_capped_and_held_to_its_message_grant() {
    let (_temp, core) = core().await;
    let a = remote_bot(&core, "A", true).await;
    let b = remote_bot(&core, "B", false).await;
    chat(&core, "helper", "Helper", None).await;
    op(&core, Caller::Local, json!({"op":"addToCrew","orchestratorId":a,"chatId":"helper"})).await.unwrap();
    chat(&core, "kid", "Kid", Some((b.as_str(), "subagent"))).await;
    // A's crew thread writes to B: stamped as A's, its hop counted.
    send_run(&core, agent("helper"), &b, "from A's crew").await.unwrap();
    let mark = last_mark(&core, &b).unwrap();
    assert_eq!((mark.by.as_deref(), mark.hops), (Some("helper"), Some(1)));
    // B's child, its turn the fourth in a row, writes to A's crew: refused.
    turn_with(&core, "kid", zeron_doc::Injected::bot_message("x", 4));
    let refused = send_run(&core, agent("kid"), "helper", "and back").await.unwrap_err();
    assert!(refused.contains("4 messages between bots"), "{refused}");
    // A may message no bot: its crew can't either.
    op(&core, Caller::Local, json!({"op":"setGrants","orchestratorId":a,"grants":{"message":"none"}})).await.unwrap();
    assert!(send_run(&core, agent("helper"), &b, "again").await.unwrap_err().contains("may not message"));
    // A plain chat it writes to carries its mark (its turn is A's).
    chat(&core, "plain", "Plain", None).await;
    send_run(&core, agent("helper"), "plain", "do this").await.unwrap();
    assert_eq!(last_mark(&core, "plain").unwrap().by.as_deref(), Some("helper"));
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_paused_bot_keeps_messages_and_a_bot_past_its_fuses_or_the_hourly_cap_is_refused() {
    let (_temp, core) = core().await;
    let a = remote_bot(&core, "A", false).await;
    let b = remote_bot(&core, "B", false).await;
    op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":b,"paused":true})).await.unwrap();
    let held = send_run(&core, agent(&a), &b, "while you rest").await.unwrap();
    assert_eq!(held["delivery"], "held");
    assert!(sent(&core, &b).is_empty(), "no turn runs on it");
    op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":b,"paused":false})).await.unwrap();
    // One turn a day, and it had one: refused.
    core.workspace.write_orchestration(|doc| {
        let mut row = doc.orchestrator(&b).unwrap();
        row.limits.turns_per_day = Some(1);
        doc.upsert_orchestrator(&row);
    });
    turn_with(&core, &b, zeron_doc::Injected::of("x"));
    assert!(send_run(&core, agent(&a), &b, "more").await.unwrap_err().contains("isn't taking messages"));
    core.workspace.write_orchestration(|doc| {
        let mut row = doc.orchestrator(&b).unwrap();
        row.limits.turns_per_day = None;
        doc.upsert_orchestrator(&row);
    });
    // Twenty an hour from one bot to another, then refused.
    let c = remote_bot(&core, "C", false).await;
    for i in 0..20 {
        send_run(&core, agent(&a), &c, &format!("{i}")).await.unwrap();
    }
    assert!(send_run(&core, agent(&a), &c, "one more").await.unwrap_err().contains("this hour"));
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_message_trigger_does_what_it_says_past_its_rule() {
    let (_temp, core) = core().await;
    let a = remote_bot(&core, "A", false).await;
    let b = remote_bot(&core, "B", false).await;
    put_flow(&core, &b, "triage", one_step("Triage", "bot", json!({}))).await;
    let trigger = |then: serde_json::Value, gate: serde_json::Value| {
        json!({"op":"putTrigger","trigger":{"id":"","botId":b,"source":{"kind":"message","from":a},"then":then,"gate":gate,
            "createdAt":"2026-12-10T00:00:00Z","updatedAt":"2026-12-10T00:00:00Z"}})
    };
    let urgent = json!({"matches":[{"field":"text","value":"*urgent*"}]});
    let flow_trigger = op(&core, Caller::Local, trigger(json!({"kind":"startFlow","flowId":"triage"}), urgent.clone())).await.unwrap();
    // Past its rule: the flow starts, no turn is sent.
    let started = send_run(&core, agent(&a), &b, "urgent: the build is red").await.unwrap();
    assert_eq!(started["delivery"], "flow");
    let run = run_of(&core, started["run"].as_str().unwrap());
    assert_eq!(run.task, "urgent: the build is red");
    assert!(sent(&core, &b).iter().all(|p| !p.starts_with("[Message from")), "the message itself isn't a turn");
    // Not past it: an ordinary message.
    send_run(&core, agent(&a), &b, "fyi, lunch").await.unwrap();
    assert_eq!(last_mark(&core, &b).unwrap().kind, zeron_doc::injected::BOT_MESSAGE);
    // A wake trigger puts its prompt first.
    op(&core, Caller::Local, json!({"op":"deleteTrigger","id":flow_trigger})).await.unwrap();
    op(&core, Caller::Local, trigger(json!({"kind":"wake","prompt":"Triage this:"}), json!(null))).await.unwrap();
    send_run(&core, agent(&a), &b, "a new issue").await.unwrap();
    let last = sent(&core, &b).last().unwrap().clone();
    assert!(last.starts_with("Triage this:\n\n") && last.ends_with("a new issue"), "{last}");
    assert_eq!(last_mark(&core, &b).unwrap().kind, zeron_doc::injected::TRIGGER);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_mention_follows_the_senders_grant_the_rule_and_only_a_send_that_was_made() {
    let (_temp, core) = core().await;
    let a = remote_bot(&core, "A", false).await;
    let m = remote_bot(&core, "M", false).await;
    let b = remote_bot(&core, "B", false).await;
    op(&core, Caller::Local, json!({"op":"putTrigger","trigger":{"id":"","botId":m,"source":{"kind":"mention"},
        "gate":{"matches":[{"field":"text","value":"*please*"}]},
        "then":{"kind":"wake","prompt":""},"createdAt":"2026-12-10T00:00:00Z","updatedAt":"2026-12-10T00:00:00Z"}}))
        .await
        .unwrap();
    chat(&core, "plain", "Plain", None).await;
    let link = zeron_proto::chat_mentions::chat_mention_link(&m, "M").unwrap();
    // Not past its rule: nothing.
    send_run(&core, Caller::Local, "plain", &format!("{link} look")).await.unwrap();
    assert!(sent(&core, &m).is_empty());
    send_run(&core, Caller::Local, "plain", &format!("{link} please look")).await.unwrap();
    assert_eq!(sent(&core, &m).len(), 1);
    // A send refused (past the hop cap): no mention.
    turn_with(&core, &a, zeron_doc::Injected::bot_message("x", 4));
    assert!(send_run(&core, agent(&a), &b, &format!("{link} please")).await.is_err());
    assert_eq!(sent(&core, &m).len(), 1);
    // A bot whose grants don't let it message M: its mention isn't sent.
    let c = remote_bot(&core, "C", false).await;
    op(&core, Caller::Local, json!({"op":"setGrants","orchestratorId":c,"grants":{"message":"none"}})).await.unwrap();
    send_run(&core, agent(&c), "plain", &format!("{link} please")).await.unwrap();
    assert_eq!(sent(&core, &m).len(), 1);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn an_orchestrator_finishes_a_bot_step_and_keeps_its_crew_while_a_crew_flow_runs() {
    use zeron_proto::orchestration::flow::RunState;
    let (_temp, core) = core().await;
    let o = remote_bot(&core, "Ops", true).await;
    put_flow(&core, &o, "sum", one_step("Sum", "bot", json!({}))).await;
    put_flow(&core, &o, "build", one_step("Build", "worker", json!({}))).await;
    let start = |flow: &str| json!({"op":"startFlow","orchestratorId":o,"flowId":flow,"task":"Today"});
    let run = call(&core, Caller::Local, methods::ORCHESTRATE, start("sum")).await.unwrap()["run"].as_str().unwrap().to_owned();
    let card = run_of(&core, &run).cards["2"].clone();
    op(&core, agent(&o), json!({"op":"report","state":"done","summary":"Summed","itemId":card})).await.unwrap();
    assert_eq!(run_of(&core, &run).state, RunState::Finished);
    // A flow with a crew step runs: its crew can't be taken away under it.
    let build = call(&core, Caller::Local, methods::ORCHESTRATE, start("build")).await.unwrap()["run"].as_str().unwrap().to_owned();
    let refused = op(&core, Caller::Local, json!({"op":"removeCrew","orchestratorId":o})).await.unwrap_err();
    assert!(refused.contains("crew steps is running"), "{refused}");
    op(&core, Caller::Local, json!({"op":"stopFlow","orchestratorId":o,"runId":build})).await.unwrap();
    op(&core, Caller::Local, json!({"op":"removeCrew","orchestratorId":o})).await.unwrap();
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn an_orchestrators_own_flow_is_a_flow_at_once_and_its_copies_never_drift_or_come_back() {
    let (_temp, core) = core().await;
    let o = remote_bot(&core, "Ops", true).await;
    op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":o,"workflow":one_step("Review", "worker", json!({}))}))
        .await
        .unwrap();
    let legacy = super::flow::legacy_flow_id(&o);
    assert!(core.orchestration.state().flows.iter().any(|f| f.id == legacy), "shown before any run");
    // A second flow: an older app's start without a flow id means its own.
    put_flow(&core, &o, "other", one_step("Other", "worker", json!({}))).await;
    let run = call(&core, Caller::Local, methods::ORCHESTRATE, json!({"op":"startFlow","orchestratorId":o,"task":"T"})).await.unwrap();
    assert_eq!(run_of(&core, run["run"].as_str().unwrap()).flow_id, legacy);
    op(&core, Caller::Local, json!({"op":"stopFlow","orchestratorId":o})).await.unwrap();
    // Deleted: an older app writing the flow back doesn't bring it back.
    op(&core, Caller::Local, json!({"op":"deleteFlow","id":legacy})).await.unwrap();
    op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":o,"workflow":one_step("Review", "worker", json!({}))}))
        .await
        .unwrap();
    assert!(core.workspace.read_orchestration_with(|doc| doc.flow(&legacy)).unwrap().archived);
    // Its wake: the trigger edited, the wake says the same; read again,
    // nothing changes; switched off, the wake goes, and isn't brought back.
    let rpc = core.rpc_service();
    let here = op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"Here","goal":"g","deviceId":core.device_id})).await.unwrap();
    op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":here,"wake":{"everyMinutes":30,"prompt":"check"}})).await.unwrap();
    super::wake::wake_due(&core.orchestration, &rpc, chrono::Utc::now());
    let id = super::wake::wake_trigger_id(&here);
    let mut trigger = core.workspace.read_orchestration_with(|doc| doc.trigger(&id)).unwrap();
    trigger.then = zeron_proto::orchestration::TriggerThen::Wake { prompt: "look again".into() };
    op(&core, Caller::Local, json!({"op":"putTrigger","trigger":trigger})).await.unwrap();
    assert_eq!(core.orchestration.orchestrator(&here).unwrap().wake.unwrap().prompt, "look again");
    let before = core.workspace.read_orchestration_with(|doc| doc.trigger(&id)).unwrap();
    super::wake::wake_due(&core.orchestration, &rpc, chrono::Utc::now() + chrono::Duration::minutes(1));
    assert_eq!(core.workspace.read_orchestration_with(|doc| doc.trigger(&id)).unwrap().updated_at, before.updated_at);
    let mut off = before.clone();
    off.enabled = false;
    op(&core, Caller::Local, json!({"op":"putTrigger","trigger":off})).await.unwrap();
    assert!(core.orchestration.orchestrator(&here).unwrap().wake.is_none());
    op(&core, Caller::Local, json!({"op":"deleteTrigger","id":id})).await.unwrap();
    op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":here,"wake":{"everyMinutes":30,"prompt":"old"}})).await.unwrap();
    super::wake::wake_due(&core.orchestration, &rpc, chrono::Utc::now() + chrono::Duration::hours(1));
    assert!(core.workspace.read_orchestration_with(|doc| doc.trigger(&id)).unwrap().archived);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_github_trigger_misses_nothing_fires_each_event_once_and_says_why_it_couldnt_look() {
    use zeron_proto::orchestration::TriggerResult;
    let (_temp, core) = core().await;
    let bot = remote_bot(&core, "Triage", false).await;
    let id = op(&core, Caller::Local, json!({"op":"putTrigger","trigger":{"id":"","botId":bot,
        "source":{"kind":"github","repo":"zeronsh/zeron","event":"check.failed"},"then":{"kind":"wake","prompt":""},
        "createdAt":"2026-12-10T00:00:00Z","updatedAt":"2026-12-10T00:00:00Z"}}))
        .await
        .unwrap();
    let trigger = core.workspace.read_orchestration_with(|doc| doc.trigger(&id)).unwrap();
    let rpc = core.rpc_service();
    let at = |mins: i64| (trigger.updated_at + chrono::Duration::minutes(mins)).to_rfc3339();
    // Thirty failed runs in one poll, more than a page of twenty.
    let runs: Vec<serde_json::Value> = (0..30)
        .map(|i| json!({"id": 1000 + i, "name": "CI", "head_branch": "main", "created_at": at(i), "updated_at": at(i + 1)}))
        .collect();
    let found = super::wake::found_in("check.failed", &json!({"workflow_runs": runs}));
    super::wake::github_found(&core.orchestration, &rpc, &trigger, Ok(found.clone()), chrono::Utc::now());
    let fired = |core: &crate::EngineCore| core.orchestration.state().trigger_states.into_iter().find(|s| s.trigger_id == id).unwrap().fired_today;
    assert_eq!(fired(&core), 30);
    // The same again: nothing more. A slow run that began before them and
    // failed after: not dropped.
    super::wake::github_found(&core.orchestration, &rpc, &trigger, Ok(found), chrono::Utc::now());
    assert_eq!(fired(&core), 30);
    let slow = super::wake::found_in("check.failed", &json!({"workflow_runs": [
        {"id": 999, "name": "Slow", "head_branch": "main", "created_at": at(0), "updated_at": at(90)}]}));
    super::wake::github_found(&core.orchestration, &rpc, &trigger, Ok(slow), chrono::Utc::now());
    assert_eq!(fired(&core), 31);
    // gh not signed in: the trigger says so.
    super::wake::github_found(&core.orchestration, &rpc, &trigger, Err("gh isn't signed in on this machine: run gh auth login".into()), chrono::Utc::now());
    let state = core.orchestration.state().trigger_states.into_iter().find(|s| s.trigger_id == id).unwrap();
    assert!(matches!(state.last_result, Some(TriggerResult::Skipped { reason }) if reason.contains("gh auth login")));
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_tool_off_for_a_bot_isnt_offered_and_a_tools_read_only_hint_says_it_is_the_servers() {
    let (temp, core) = core().await;
    echo_connector(&core, temp.path(), "mail").await;
    let bot = op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"Mail","goal":"g","deviceId":core.device_id,"crew":false}))
        .await
        .unwrap();
    op(&core, Caller::Local, json!({"op":"setGrants","orchestratorId":bot,"grants":{"connectors":{"mail":{"tools":{"send":"off"}}}}}))
        .await
        .unwrap();
    chat(&core, "plain", "Plain", None).await;
    let _rpc = core.rpc_service();
    let pool = core.mcp_servers.external_pool();
    let names = |chat: &str| {
        let scope = zeron_mcp::pool::SessionScope { chat_id: Some(chat.to_owned()), cwd: None, revocation: None };
        let pool = pool.clone();
        async move { pool.list_tools(&scope, Some("mail".into()), None, false).await.unwrap().into_iter().map(|t| t.name).collect::<Vec<_>>() }
    };
    assert_eq!(names(&bot).await, ["search"]);
    assert_eq!(names("plain").await.len(), 2);
    let listed = core.mcp_servers.handle_rpc(zeron_rpc::methods::LIST_MCP_SERVER_TOOLS, json!({"id":"mail"})).await.unwrap();
    let zeron_rpc::RpcReply::Value(listed) = listed else { panic!("a list") };
    let search = listed.as_array().unwrap().iter().find(|t| t["name"] == "search").unwrap().clone();
    assert_eq!((search["readOnly"].clone(), search["readOnlyFrom"].clone()), (json!(true), json!("server")));
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_flow_step_uses_only_the_connectors_it_lists() {
    use zeron_proto::orchestration::flow::RunState;
    let (temp, core) = core().await;
    let calls = echo_connector(&core, temp.path(), "mail").await;
    let bot = op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"Notify","goal":"g","deviceId":core.device_id,"crew":false}))
        .await
        .unwrap();
    op(&core, Caller::Local, json!({"op":"setGrants","grants":{"connectors":{"mail":{"writes":"allowed"}}}})).await.unwrap();
    let step = json!({"action":{"server":"mail","tool":"send","args":{}},"uses":{"skills":[],"connectors":["slack"]}});
    put_flow(&core, &bot, "notify", one_step("Notify", "action", step)).await;
    let run = call(&core, Caller::Local, methods::ORCHESTRATE, json!({"op":"startFlow","orchestratorId":bot,"task":"T"}))
        .await
        .unwrap()["run"]
        .as_str()
        .unwrap()
        .to_owned();
    let blocked = until(|| Some(run_of(&core, &run)).filter(|r| r.state == RunState::Blocked)).await;
    let ask = core.workspace.read_orchestration_with(|doc| doc.ask(&blocked.asks["2"])).unwrap();
    assert!(ask.question.contains("can't go on"), "{}", ask.question);
    assert_eq!(count(&calls), 0);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_chat_lets_go_of_old_ended_held_actions_and_keeps_its_newest() {
    use zeron_proto::orchestration::{ActionState, HeldAction};
    let (_temp, core) = core().await;
    chat(&core, "c", "C", None).await;
    let handle = core.doc_host.open("c").unwrap();
    let old = chrono::Utc::now() - chrono::Duration::days(60);
    for i in 0..70 {
        handle
            .doc()
            .put_held_action(&HeldAction {
                id: format!("a{i}"),
                ask_id: format!("ask{i}"),
                bot_id: "b".into(),
                bots: Vec::new(),
                card_id: None,
                server: "mail".into(),
                tool: "send".into(),
                args: json!({}),
                digest: "d".into(),
                connector: String::new(),
                state: if i == 0 { ActionState::Held } else { ActionState::Done },
                held_at: old + chrono::Duration::minutes(i),
                expires_at: old,
                resolution: None,
                outcome: None,
            })
            .unwrap();
    }
    handle.doc().prune_held(chrono::Utc::now(), 30).unwrap();
    let left = handle.doc().held_actions();
    assert_eq!(left.len(), 51, "the 50 newest ended, and the one still held");
    assert!(left.iter().any(|a| a.id == "a0"));
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_plain_chat_doing_what_a_bot_asked_is_judged_by_that_bots_grants_for_that_turn_only() {
    let (_temp, core, turns) = core_with_turns().await;
    let (id, _) = stdio_connector(&core, "Mail").await;
    let bot = bot_with_off(&core, &id, false).await;
    here_chat(&core, "plain", None).await;
    let none = json!({});
    let judge = || async {
        let _rpc = super::tests::one_rpc(&core);
        super::actions::decide(&core.orchestration, "plain", &id, "send", &none, None).await
    };
    let run = turns.start(&core, "plain", None).await;
    assert_eq!(judge().await, zeron_mcp::Gate::Go, "the person's own turn");
    turns.end(&core, "plain", run).await;
    // Its turn is the bot's message: judged by the bot's grants.
    let run = turns.count();
    send_run(&core, agent(&bot), "plain", "do this").await.unwrap();
    until(|| (turns.count() > run && core.sessions.turn_in_flight("plain")).then_some(())).await;
    assert!(refused(&judge().await));
    turns.end(&core, "plain", run).await;
    // Its next turn, the person's: free again.
    let run = turns.start(&core, "plain", None).await;
    assert_eq!(judge().await, zeron_mcp::Gate::Go);
    turns.end(&core, "plain", run).await;
    core.sessions.shutdown().await;
}

/// A bot hosted here (its runs are the test harness's).
async fn here_bot(core: &crate::EngineCore, name: &str, crew: bool) -> String {
    op(core, Caller::Local, json!({"op":"createOrchestrator","name":name,"goal":"g","deviceId":core.device_id,"crew":crew})).await.unwrap()
}

/// The person's chat hosted here, below `parent` when given.
async fn here_chat(core: &crate::EngineCore, id: &str, parent: Option<&str>) {
    let mut params = json!({"op":"createChat","chatId":id,"deviceId":core.device_id,
        "config":{"harness":"mock","sandbox":"workspace-write"}});
    if let Some(parent) = parent {
        params["parentChatId"] = json!(parent);
        params["childKind"] = json!("subagent");
    }
    call(core, Caller::Local, methods::MUTATE, params).await.unwrap();
}

#[tokio::test]
async fn a_github_woken_bot_with_allowed_writes_is_held_during_its_own_turn_and_not_after() {
    let (_temp, core, turns) = core_with_turns().await;
    connector_with_id(&core, "gmail").await;
    let bot = here_bot(&core, "Mail", false).await;
    op(&core, Caller::Local, json!({"op":"setGrants","grants":{"connectors":{"gmail":{"reads":"allowed","writes":"allowed"}}}}))
        .await
        .unwrap();
    let none = json!({});
    let run = turns.start(&core, &bot, Some(zeron_doc::Injected::trigger("t", None, zeron_doc::injected::EXTERNAL, 0))).await;
    assert!(matches!(decide(&core, &bot, "send", &none).await, zeron_mcp::Gate::Held(_)));
    // The person's word steered into the same turn: still held.
    turns.steer(&core, &bot, None).await;
    assert!(matches!(decide(&core, &bot, "send", &none).await, zeron_mcp::Gate::Held(_)));
    turns.end(&core, &bot, run).await;
    // The person's own next turn: the Allowed write goes.
    let run = turns.start(&core, &bot, None).await;
    assert_eq!(decide(&core, &bot, "send", &none).await, zeron_mcp::Gate::Go);
    turns.end(&core, &bot, run).await;
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_bots_turn_past_four_messages_between_bots_sends_no_more() {
    let (_temp, core, turns) = core_with_turns().await;
    let a = here_bot(&core, "A", false).await;
    let b = remote_bot(&core, "B", false).await;
    let run = turns.start(&core, &a, Some(zeron_doc::Injected::bot_message(&b, 4))).await;
    let refused = send_run(&core, agent(&a), &b, "and back").await.unwrap_err();
    assert!(refused.contains("4 messages between bots"), "{refused}");
    turns.end(&core, &a, run).await;
    // The person's next turn starts the count again.
    let run = turns.start(&core, &a, None).await;
    send_run(&core, agent(&a), &b, "a fresh start").await.unwrap();
    assert_eq!(last_mark(&core, &b).unwrap().hops, Some(1));
    turns.end(&core, &a, run).await;
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_chat_a_bots_turn_makes_is_always_below_it() {
    let (_temp, core) = core().await;
    let bot = remote_bot(&core, "A", false).await;
    let other = remote_bot(&core, "B", false).await;
    let config = json!({"harness":"codex","sandbox":"workspace-write"});
    // No parent named: made below the bot, and judged as the bot's.
    call(&core, agent(&bot), methods::MUTATE, json!({"op":"createChat","chatId":"kid","deviceId":REMOTE,"config":config})).await.unwrap();
    let rpc = core.rpc_service();
    let row = rpc.workspace_host().chat("kid").unwrap().unwrap();
    assert_eq!(row.parent_chat_id.as_deref(), Some(bot.as_str()));
    assert!(super::actions::governed(&core.orchestration, "kid"));
    // Below another bot, or at the top: refused.
    let refused = call(
        &core,
        agent(&bot),
        methods::MUTATE,
        json!({"op":"createChat","chatId":"kid2","deviceId":REMOTE,"config":config,"parentChatId":other,"childKind":"subagent"}),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("only below itself"), "{refused}");
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_governed_run_is_handed_only_zerons_connector_and_a_bots_message_waits_for_the_persons_turn() {
    let (_temp, core, turns) = core_with_turns().await;
    let (_id, advertised) = stdio_connector(&core, "Notes").await;
    let bot = here_bot(&core, "Ops", false).await;
    here_chat(&core, "plain", None).await;
    let names = |r: &zeron_proto::RunRequest| r.extra_mcp.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    // A bot's run: Zeron's MCP only, its own connectors not handed over.
    let run = turns.start(&core, &bot, None).await;
    let handed = turns.request(run);
    assert!(handed.zeron_mcp_only, "a bot's run");
    assert!(!names(&handed).contains(&advertised), "{:?}", names(&handed));
    turns.end(&core, &bot, run).await;
    // The person's own chat: as before.
    let run = turns.start(&core, "plain", None).await;
    assert!(!turns.request(run).zeron_mcp_only, "the person's run");
    // A bot's message for the person's turn under way: not steered into
    // its looser run; it waits, then runs on its own, as the bot's.
    send_run(&core, agent(&bot), "plain", "and this").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(turns.count(), run + 1, "nothing steered or started");
    turns.end(&core, "plain", run).await;
    until(|| (turns.count() > run + 1).then_some(())).await;
    assert!(turns.request(run + 1).zeron_mcp_only, "the bot's turn");
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_paused_bot_hosted_here_keeps_a_bots_message_until_it_is_resumed() {
    let (_temp, core, turns) = core_with_turns().await;
    let a = remote_bot(&core, "A", false).await;
    let b = here_bot(&core, "B", false).await;
    op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":b,"paused":true})).await.unwrap();
    let before = turns.count();
    let held = send_run(&core, agent(&a), &b, "while you rest").await.unwrap();
    assert_eq!(held["delivery"], "held");
    let queue = core.doc_host.open(&b).unwrap().doc().read_queue().unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].injected.as_ref().unwrap().bots, vec![a.clone()], "kept with its mark");
    // Its host doesn't run it while it rests, whatever drains its queue.
    let _ = core.doc_host.release_queue(&b).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(turns.count(), before);
    assert_eq!(core.doc_host.open(&b).unwrap().doc().read_queue().unwrap().len(), 1);
    // Resumed: it goes on, its turn the sending bot's.
    op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":b,"paused":false})).await.unwrap();
    until(|| (turns.count() > before).then_some(())).await;
    let stamps = core.sessions.turn_stamps(&b).unwrap();
    assert!(stamps.iter().any(|s| s.bots == vec![a.clone()]), "{stamps:?}");
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_github_rules_repeat_is_skipped_across_polls_and_a_re_run_is_its_own_event() {
    use zeron_proto::orchestration::TriggerResult;
    let (_temp, core) = core().await;
    let bot = remote_bot(&core, "Triage", false).await;
    let id = op(
        &core,
        Caller::Local,
        json!({"op":"putTrigger","trigger":{"id":"","botId":bot,
        "source":{"kind":"github","repo":"zeronsh/zeron","event":"check.failed"},"gate":{"dedupeKey":"head_sha"},
        "then":{"kind":"wake","prompt":""},"createdAt":"2026-12-10T00:00:00Z","updatedAt":"2026-12-10T00:00:00Z"}}),
    )
    .await
    .unwrap();
    let trigger = core.workspace.read_orchestration_with(|doc| doc.trigger(&id)).unwrap();
    let rpc = core.rpc_service();
    let at = |mins: i64| (trigger.updated_at + chrono::Duration::minutes(mins)).to_rfc3339();
    let run = |id: u64, attempt: u64, sha: &str, mins: i64| json!({"id": id, "run_attempt": attempt, "name": "CI", "head_branch": "main", "head_sha": sha, "created_at": at(mins), "updated_at": at(mins)});
    let poll = |runs: Vec<serde_json::Value>| super::wake::found_in("check.failed", &json!({"workflow_runs": runs}));
    let fired =
        |core: &crate::EngineCore| core.orchestration.state().trigger_states.into_iter().find(|s| s.trigger_id == id).unwrap().fired_today;
    super::wake::github_found(&core.orchestration, &rpc, &trigger, Ok(poll(vec![run(1, 1, "abc", 1)])), chrono::Utc::now());
    assert_eq!(fired(&core), 1);
    // Another run of the same commit, a poll later: a repeat by its rule.
    super::wake::github_found(&core.orchestration, &rpc, &trigger, Ok(poll(vec![run(2, 1, "abc", 2)])), chrono::Utc::now());
    assert_eq!(fired(&core), 1);
    let state = core.orchestration.state().trigger_states.into_iter().find(|s| s.trigger_id == id).unwrap();
    assert!(matches!(state.last_result, Some(TriggerResult::Skipped { reason }) if reason == "a repeat"));
    // Run 1 re-run on a new commit: its own event.
    super::wake::github_found(&core.orchestration, &rpc, &trigger, Ok(poll(vec![run(1, 2, "def", 3)])), chrono::Utc::now());
    assert_eq!(fired(&core), 2);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn the_person_sets_a_bots_limits_and_a_schedule_answers_to_them() {
    use zeron_proto::orchestration::TriggerResult;
    let (_temp, core, turns) = core_with_turns().await;
    let bot = here_bot(&core, "Tick", false).await;
    let limits = json!({"op":"updateOrchestrator","id":bot,"limits":{"turnsPerDay":2}});
    assert!(op(&core, agent(&bot), limits.clone()).await.is_err(), "the person's");
    assert!(op(&core, Caller::Local, json!({"op":"updateOrchestrator","id":bot,"limits":{"turnsPerDay":0}})).await.is_err());
    op(&core, Caller::Local, limits).await.unwrap();
    assert_eq!(core.orchestration.orchestrator(&bot).unwrap().limits.turns_per_day, Some(2));
    // Times are written one way, and at most 288 a day.
    let put = |at: Vec<String>| {
        json!({"op":"putTrigger","trigger":{"id":"","botId":bot,
        "source":{"kind":"schedule","at":at,"tz":"UTC"},"then":{"kind":"wake","prompt":"tick"},
        "createdAt":"2026-12-10T00:00:00Z","updatedAt":"2026-12-10T00:00:00Z"}})
    };
    let too_many: Vec<String> = (0..289).map(|i| format!("{:02}:{:02}", (i * 5) / 60 % 24, (i * 5) % 60 + usize::from(i >= 288))).collect();
    assert!(op(&core, Caller::Local, put(too_many)).await.unwrap_err().contains("288"));
    let id = op(&core, Caller::Local, put(vec!["9:00".into(), "09:00".into()])).await.unwrap();
    let trigger = core.workspace.read_orchestration_with(|doc| doc.trigger(&id)).unwrap();
    assert!(matches!(&trigger.source, TriggerSource::Schedule { at, .. } if *at == ["09:00"]));
    // Every five minutes, with two turns a day set by the person: two.
    let tick = op(
        &core,
        Caller::Local,
        json!({"op":"putTrigger","trigger":{"id":"","botId":bot,
        "source":{"kind":"schedule","everyMinutes":5,"tz":"UTC"},"then":{"kind":"wake","prompt":"tick"},
        "createdAt":"2026-12-10T00:00:00Z","updatedAt":"2026-12-10T00:00:00Z"}}),
    )
    .await
    .unwrap();
    op(&core, Caller::Local, json!({"op":"deleteTrigger","id":id})).await.unwrap();
    let fired = |core: &crate::EngineCore| {
        core.orchestration.state().trigger_states.into_iter().find(|s| s.trigger_id == tick).map_or(0, |s| s.fired_today)
    };
    let start = chrono::Utc::now();
    for step in 0..6 {
        let (before, runs) = (fired(&core), turns.count());
        {
            let rpc = super::tests::one_rpc(&core);
            super::wake::wake_due(&core.orchestration, &rpc.rpc, start + chrono::Duration::minutes(5 * step));
        }
        if fired(&core) > before {
            until(|| (turns.count() > runs).then_some(())).await;
            turns.end(&core, &bot, runs).await;
        }
    }
    assert_eq!(fired(&core), 2);
    assert!(log_of(&core, &tick).iter().any(|l| matches!(&l.result, TriggerResult::Skipped { reason } if reason.contains("2 turns"))));
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn each_bot_hosted_here_says_whether_its_approvals_are_enforced_and_why_not() {
    let (_temp, core) = core().await;
    let (id, _) = stdio_connector(&core, "Notes").await;
    let bot = bot_with_off(&core, &id, false).await;
    let rpc = core.rpc_service();
    super::actions::publish_enforcement(&rpc, chrono::Utc::now());
    let state = core.orchestration.state().bot_states.into_iter().find(|s| s.bot_id == bot).unwrap();
    assert!(!state.enforced);
    assert!(state.reasons.iter().any(|r| r.contains("Notes")), "{:?}", state.reasons);
    assert_eq!(state.device_id, core.device_id);
    // Allowed in full: nothing to enforce there.
    op(
        &core,
        Caller::Local,
        json!({"op":"setGrants","orchestratorId":bot,"grants":{"connectors":{id.clone():{"reads":"allowed","writes":"allowed"}}}}),
    )
    .await
    .unwrap();
    op(&core, Caller::Local, json!({"op":"setGrants","grants":{"connectors":{id:{"reads":"allowed","writes":"allowed"}}}})).await.unwrap();
    super::actions::publish_enforcement(&rpc, chrono::Utc::now());
    let state = core.orchestration.state().bot_states.into_iter().find(|s| s.bot_id == bot).unwrap();
    assert!(state.enforced, "{:?}", state.reasons);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_bot_is_proposed_from_a_sentence_by_the_person_only() {
    use futures::FutureExt;
    let (_temp, core) = core().await;
    connector_with_id(&core, "gh").await;
    let ask = json!({"op":"proposeBot","text":"Watch my repo and tell me when CI breaks"});
    let bot = remote_bot(&core, "A", false).await;
    assert!(call(&core, agent(&bot), methods::ORCHESTRATE, ask.clone()).await.is_err());
    // No model answers: the plain proposal.
    core.orchestration.progress().set_note_fn(std::sync::Arc::new(|_, _| async { None }.boxed()));
    let plain = call(&core, Caller::Local, methods::ORCHESTRATE, ask.clone()).await.unwrap();
    assert_eq!((plain["name"].as_str(), plain["proposedBy"].as_str()), (Some("Watch my repo"), Some("plain")));
    // The cheap model's, checked against this machine's connectors.
    core.orchestration.progress().set_note_fn(std::sync::Arc::new(|_, _| {
        async {
            Some(
                r#"{"name":"CI watch","purpose":"Says when CI breaks","when":"When a run fails",
                "trigger":{"kind":"github","repo":"me/repo","event":"check.failed"},"connectors":["gh","nope"]}"#
                    .to_owned(),
            )
        }
        .boxed()
    }));
    let proposed = call(&core, Caller::Local, methods::ORCHESTRATE, json!({"op":"proposeBot","text":"CI, please"})).await.unwrap();
    assert_eq!((proposed["name"].as_str(), proposed["proposedBy"].as_str()), (Some("CI watch"), Some("model")));
    assert_eq!((proposed["connectors"].clone(), proposed["trigger"]["event"].clone()), (json!(["gh"]), json!("check.failed")));
    core.sessions.shutdown().await;
}
