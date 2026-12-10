//! Bots: a chat that keeps a job, with or without a crew.

use serde_json::json;
use zeron_rpc::{Caller, methods};

use super::tests::{REMOTE, agent, call, chat, core, op, sent};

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
