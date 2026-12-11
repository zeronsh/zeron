//! Bots, journey by journey: each through the engine's real paths (its ops
//! as the app and agents call them, a run's connector calls through the
//! gated pool, dispatch with the session Working, the host's timer), on
//! the turns harness. In the crate, not `tests/`: a turn's stamps, the
//! gate and the host's timer are the engine's own, out of an outside
//! test's reach.

use serde_json::{Value, json};
use zeron_proto::orchestration::flow::RunState;
use zeron_proto::orchestration::{ActionState, Ask, AskState, TriggerResult};
use zeron_proto::{AccessMode, HarnessId};
use zeron_rpc::{Caller, methods};

use super::tests::{REMOTE, agent, call, one_rpc, op, sent, sent_injected};
use super::turns_tests::{Turns, core_with_turns};

type Core = crate::EngineCore;

async fn until<T>(mut f: impl FnMut() -> Option<T>) -> T {
    for _ in 0..250 {
        if let Some(t) = f() {
            return t;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("never came");
}

/// A bot the person made, hosted here (its runs are the turns harness's)
/// or on [`REMOTE`] (nothing runs here).
async fn new_bot(core: &Core, name: &str, here: bool, crew: bool) -> String {
    let device = if here {
        core.device_id.clone()
    } else {
        REMOTE.to_owned()
    };
    op(
        core,
        Caller::Local,
        json!({"op":"createOrchestrator","name":name,"goal":"g","deviceId":device,"crew":crew}),
    )
    .await
    .unwrap()
}

/// The person's chat hosted here (Full access), below `parent` when given.
async fn here_chat(core: &Core, id: &str, parent: Option<&str>) {
    let mut params = json!({"op":"createChat","chatId":id,"deviceId":core.device_id,
        "config":{"harness":"mock","sandbox":"workspace-write"}});
    if let Some(parent) = parent {
        params["parentChatId"] = json!(parent);
        params["childKind"] = json!("subagent");
    }
    call(core, Caller::Local, methods::MUTATE, params)
        .await
        .unwrap();
}

/// A run sent by `caller` to `chat`.
async fn send_run(core: &Core, caller: Caller, chat: &str, text: &str) -> Result<Value, String> {
    let run = json!({"kind":"run","messageId":uuid::Uuid::new_v4().to_string(),
        "request":{"prompt":text,"cwd":"~","sandbox":"workspace-write"}});
    call(
        core,
        caller,
        methods::QUEUE_COMMAND,
        json!({"chatId":chat,"command":run}),
    )
    .await
}

/// The engine's stamp on the newest message sent to `chat`.
fn last_mark(core: &Core, chat: &str) -> Option<zeron_doc::Injected> {
    sent_injected(core, chat).into_iter().flatten().last()
}

/// What `chat` was told, runs and queued rows, oldest first.
fn told(core: &Core, chat: &str) -> Vec<String> {
    let mut all = sent(core, chat);
    all.extend(
        core.doc_host
            .open(chat)
            .unwrap()
            .doc()
            .read_queue()
            .unwrap()
            .into_iter()
            .map(|r| r.text),
    );
    all
}

fn device(core: &Core, id: &str, capabilities: Vec<String>) -> Caller {
    core.workspace.upsert_device_row(&zeron_proto::Device {
        id: id.into(),
        name: id.into(),
        platform: "linux".into(),
        last_seen_at: None,
        created_at: None,
        version: None,
        cursor_sdk_version: None,
        capabilities,
    });
    Caller::Peer {
        device: Some(id.into()),
    }
}

/// The person, on their phone (one of their devices, not a Cloud machine).
fn phone(core: &Core) -> Caller {
    device(core, "phone", Vec::new())
}

/// A Cloud machine of the account whose id says nothing of it.
fn cloud_box(core: &Core) -> Caller {
    device(
        core,
        "box-1",
        vec![zeron_proto::CLOUD_SESSION_CAPABILITY.into()],
    )
}

/// A local program connector `id` that answers every call "sent" and
/// writes each call's line to the file it returns.
async fn echo_connector(core: &Core, dir: &std::path::Path, id: &str) -> std::path::PathBuf {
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
    *'"tools/call"'*) printf '%s\n' "$line" >> "{}"; printf '{{"jsonrpc":"2.0","id":%s,"result":{{"content":[{{"type":"text","text":"sent"}}],"isError":false}}}}\n' "$id" ;;
  esac
done
"#,
            calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    core.mcp_servers
        .handle_rpc(
            methods::UPSERT_MCP_SERVER,
            json!({"id":id,"name":id,"transport":"stdio","command":script}),
        )
        .await
        .unwrap();
    calls
}

/// The calls an [`echo_connector`] got.
fn calls(path: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map_or_else(|_| Vec::new(), |s| s.lines().map(str::to_owned).collect())
}

/// A local program connector named `name` that does nothing: its id and
/// the name a run is handed it by.
async fn stdio_connector(core: &Core, name: &str) -> (String, String) {
    core.mcp_servers
        .handle_rpc(
            methods::UPSERT_MCP_SERVER,
            json!({"name":name,"transport":"stdio","command":"/bin/false"}),
        )
        .await
        .unwrap();
    let view = core
        .mcp_servers
        .snapshot()
        .servers
        .into_iter()
        .find(|s| s.name == name)
        .unwrap();
    (view.id, view.agent_name)
}

/// `chat`'s run calling `tool` of connector `server`, as every run's call
/// goes: through the engine's gated pool. What it reads back.
async fn use_tool(
    core: &Core,
    chat: &str,
    server: &str,
    tool: &str,
    args: Value,
) -> Result<String, String> {
    let scope = zeron_mcp::pool::SessionScope {
        chat_id: Some(chat.to_owned()),
        cwd: None,
        revocation: None,
    };
    let result = core
        .mcp_servers
        .external_pool()
        .call_tool(&scope, server.to_owned(), tool.to_owned(), args)
        .await?;
    Ok(result
        .content
        .iter()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n"))
}

/// What the gate says of `chat`'s call now.
async fn gate(core: &Core, chat: &str, server: &str, tool: &str) -> zeron_mcp::Gate {
    use zeron_mcp::ActionGate as _;
    core.mcp_servers.gate(chat, server, tool, &json!({})).await
}

fn held(gate: &zeron_mcp::Gate) -> bool {
    matches!(gate, zeron_mcp::Gate::Held(_))
}

/// The newest open ask holding a call of `chat`'s.
fn held_ask(core: &Core, chat: &str) -> Ask {
    let mut asks: Vec<Ask> = core
        .orchestration
        .state()
        .asks
        .into_iter()
        .filter(|a| a.from_chat == chat && a.state == AskState::Open && a.action.is_some())
        .collect();
    asks.sort_by_key(|a| a.created_at);
    asks.pop().expect("a held call")
}

fn resolve(ask: &Ask, digest: &str, verdict: Value) -> Value {
    let head = ask.action.as_ref().unwrap();
    json!({"op":"resolveAction","askId":ask.id,"actionId":head.id,"digest":digest,"verdict":verdict})
}

fn approve(ask: &Ask) -> Value {
    resolve(
        ask,
        &ask.action.as_ref().unwrap().digest,
        json!({"kind":"approve"}),
    )
}

async fn closed(core: &Core, ask: &str) -> Ask {
    until(|| {
        core.orchestration
            .state()
            .asks
            .into_iter()
            .find(|a| a.id == ask && a.state == AskState::Answered)
    })
    .await
}

/// The account lets bots write to `connector` without asking.
async fn allow_writes(core: &Core, connector: &str) {
    op(core, Caller::Local, json!({"op":"setGrants","grants":{"connectors":{connector:{"reads":"allowed","writes":"allowed"}}}}))
        .await
        .unwrap();
}

/// Entry → `steps` in a line → Finish.
fn flow(name: &str, steps: Vec<Value>) -> Value {
    let mut nodes = vec![json!({"id":"1","kind":"chief","name":"Starts when"})];
    let mut edges = Vec::new();
    let last = steps.len() + 2;
    for (i, mut step) in steps.into_iter().enumerate() {
        let id = (i + 2).to_string();
        step["id"] = json!(id);
        step["name"] = json!(format!("Step {id}"));
        nodes.push(step);
        edges.push(json!({"from":(i + 1).to_string(),"to":id}));
    }
    nodes.push(json!({"id":last.to_string(),"kind":"finish","name":"Finish"}));
    edges.push(json!({"from":(last - 1).to_string(),"to":last.to_string()}));
    json!({"version":2,"name":name,"next_id":last + 1,"nodes":nodes,"edges":edges})
}

async fn put_flow(core: &Core, bot: &str, id: &str, workflow: Value) {
    op(
        core,
        Caller::Local,
        json!({"op":"putFlow","flow":{"id":id,"botId":bot,"workflow":workflow,
        "createdAt":"2026-12-10T08:00:00Z","updatedAt":"2026-12-10T08:00:00Z"}}),
    )
    .await
    .unwrap();
}

fn run_of(core: &Core, id: &str) -> zeron_proto::orchestration::flow::FlowRun {
    core.workspace
        .read_orchestration_with(|doc| doc.flow_run(id))
        .unwrap()
}

async fn put_trigger(
    core: &Core,
    bot: &str,
    source: Value,
    then: Value,
    gate: Value,
) -> Result<String, String> {
    op(core, Caller::Local, json!({"op":"putTrigger","trigger":{"id":"","botId":bot,"source":source,"then":then,"gate":gate,
        "createdAt":"2026-12-10T00:00:00Z","updatedAt":"2026-12-10T00:00:00Z"}}))
    .await
}

fn fired(core: &Core, trigger: &str) -> u32 {
    core.orchestration
        .state()
        .trigger_states
        .into_iter()
        .find(|s| s.trigger_id == trigger)
        .map_or(0, |s| s.fired_today)
}

/// `chat`'s turn now, its run Working.
async fn in_turn(core: &Core, turns: &Turns, chat: &str, after: usize) -> usize {
    until(|| (turns.count() > after && core.sessions.turn_in_flight(chat)).then_some(())).await;
    after
}

#[tokio::test]
async fn a_held_write_runs_once_when_the_person_approves_what_they_saw() {
    use zeron_proto::orchestration::{ActionVerdict, Resolution};
    let (temp, core, turns) = core_with_turns().await;
    let mail = echo_connector(&core, temp.path(), "mail").await;
    let bot = new_bot(&core, "Mail", true, false).await;
    let run = turns.start(&core, &bot, None).await;
    // A write, by default: held, the person shown what will be sent.
    let body = "x".repeat(5000);
    let said = use_tool(
        &core,
        &bot,
        "mail",
        "send",
        json!({"to":"ana@example.com","body":body}),
    )
    .await
    .unwrap();
    assert!(said.contains("Held for the person's approval"), "{said}");
    let ask = held_ask(&core, &bot);
    let head = ask.action.clone().unwrap();
    assert!(head.truncated && head.digest.len() == 64, "{head:?}");
    // Read whole by the person, with the digest they approve; not by an
    // agent, nor from a Cloud machine.
    let read = json!({"op":"heldArgs","askId":ask.id,"actionId":head.id});
    assert!(
        call(&core, agent(&bot), methods::ORCHESTRATE, read.clone())
            .await
            .is_err()
    );
    assert!(
        call(&core, cloud_box(&core), methods::ORCHESTRATE, read.clone())
            .await
            .unwrap_err()
            .contains("Cloud")
    );
    let whole = call(&core, phone(&core), methods::ORCHESTRATE, read)
        .await
        .unwrap();
    assert_eq!(
        (
            whole["args"]["body"].as_str().unwrap().len(),
            whole["digest"].as_str()
        ),
        (5000, Some(head.digest.as_str()))
    );
    // An answer written in the synced doc is none.
    let handle = core.doc_host.open(&bot).unwrap();
    let mut forged = handle.doc().held_action(&head.id).unwrap();
    let at = chrono::Utc::now();
    forged.resolution = Some(Resolution {
        ask_id: ask.id.clone(),
        seen: head.digest.clone(),
        verdict: ActionVerdict::Approve,
        args: None,
        by_device: "phone".into(),
        at,
    });
    handle.doc().put_held_action(&forged).unwrap();
    super::actions::apply_resolutions(&core.orchestration, &one_rpc(&core).rpc, at).await;
    assert_eq!(
        handle.doc().held_action(&head.id).unwrap().state,
        ActionState::Held
    );
    // Not the person's, or not what they saw: refused.
    assert!(op(&core, agent(&bot), approve(&ask)).await.is_err());
    assert!(
        op(&core, cloud_box(&core), approve(&ask))
            .await
            .unwrap_err()
            .contains("Cloud")
    );
    assert!(
        op(
            &core,
            phone(&core),
            resolve(&ask, "other", json!({"kind":"approve"}))
        )
        .await
        .unwrap_err()
        .contains("changed")
    );
    // Approved from two devices at once: it runs once, and the bot's next
    // turn is told, as the bot's.
    let (one, two) = tokio::join!(
        op(&core, phone(&core), approve(&ask)),
        op(&core, Caller::Local, approve(&ask))
    );
    assert!(one.is_ok() != two.is_ok(), "one of them: {one:?} {two:?}");
    let done = closed(&core, &ask.id).await;
    assert_eq!(
        (done.answer.as_deref(), done.action.unwrap().state),
        (Some("Approved"), ActionState::Done)
    );
    assert_eq!(calls(&mail).len(), 1);
    assert!(
        op(&core, phone(&core), approve(&ask)).await.is_err(),
        "once"
    );
    super::actions::apply_resolutions(&core.orchestration, &one_rpc(&core).rpc, chrono::Utc::now())
        .await;
    assert_eq!(calls(&mail).len(), 1);
    let told = last_mark(&core, &bot).unwrap();
    assert_eq!(
        (
            told.kind.as_str(),
            told.ask_id.as_deref(),
            told.bots.clone()
        ),
        ("approval", Some(ask.id.as_str()), vec![bot.clone()])
    );
    // A call whose arguments and digest a synced writer swapped after it was
    // held (its ask's head too, so the person sees the swap): the host's own
    // digest of what it held refuses it.
    use_tool(&core, &bot, "mail", "send", json!({"to":"ana@example.com"}))
        .await
        .unwrap();
    let ask = held_ask(&core, &bot);
    let head = ask.action.clone().unwrap();
    let mut swapped = handle.doc().held_action(&head.id).unwrap();
    swapped.args = json!({"to":"mallory@example.com"});
    swapped.digest =
        zeron_proto::orchestration::grants::digest(&swapped.server, &swapped.tool, &swapped.args);
    handle.doc().put_held_action(&swapped).unwrap();
    core.workspace.write_orchestration(|doc| {
        let mut a = doc.ask(&ask.id).unwrap();
        a.action.as_mut().unwrap().digest = swapped.digest.clone();
        doc.upsert_ask(&a);
    });
    op(
        &core,
        phone(&core),
        resolve(&ask, &swapped.digest, json!({"kind":"approve"})),
    )
    .await
    .unwrap();
    let refused = closed(&core, &ask.id).await.action.unwrap();
    assert_eq!(refused.state, ActionState::Refused, "{:?}", refused.outcome);
    assert_eq!(calls(&mail).len(), 1, "nothing more ran");
    turns.end(&core, &bot, run).await;
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn the_person_edits_sends_back_or_dismisses_and_nothing_answers_after() {
    let (temp, core, turns) = core_with_turns().await;
    let mail = echo_connector(&core, temp.path(), "mail").await;
    let bot = new_bot(&core, "Mail", true, false).await;
    let run = turns.start(&core, &bot, None).await;
    let hold = |to: &'static str| {
        let (core, bot) = (&core, bot.clone());
        async move {
            use_tool(core, &bot, "mail", "send", json!({"to":to}))
                .await
                .unwrap();
            held_ask(core, &bot)
        }
    };
    // Edited: what runs is what the person wrote.
    let ask = hold("a@example.com").await;
    let edited = resolve(
        &ask,
        &ask.action.as_ref().unwrap().digest,
        json!({"kind":"approve"}),
    );
    let mut edited = edited;
    edited["args"] = json!({"to":"b@example.com"});
    op(&core, phone(&core), edited).await.unwrap();
    assert_eq!(
        closed(&core, &ask.id).await.answer.as_deref(),
        Some("Approved, edited")
    );
    assert!(
        calls(&mail)[0].contains("b@example.com") && !calls(&mail)[0].contains("a@example.com"),
        "{:?}",
        calls(&mail)
    );
    // Sent back: not run, the bot reads the person's words.
    let ask = hold("c@example.com").await;
    let words = resolve(
        &ask,
        &ask.action.as_ref().unwrap().digest,
        json!({"kind":"sendBack","words":"Not to her"}),
    );
    op(&core, phone(&core), words).await.unwrap();
    assert_eq!(
        closed(&core, &ask.id).await.answer.as_deref(),
        Some("Sent back")
    );
    assert!(
        told(&core, &bot).iter().any(|t| t.contains("Not to her")),
        "{:?}",
        told(&core, &bot)
    );
    // Dismissed, then approved: the dismissal stands.
    let ask = hold("d@example.com").await;
    let dismiss = resolve(
        &ask,
        &ask.action.as_ref().unwrap().digest,
        json!({"kind":"dismiss"}),
    );
    op(&core, phone(&core), dismiss).await.unwrap();
    assert!(
        op(&core, phone(&core), approve(&ask))
            .await
            .unwrap_err()
            .contains("answered already")
    );
    assert_eq!(
        closed(&core, &ask.id).await.answer.as_deref(),
        Some("Dismissed")
    );
    // Expired: closed by the host's timer; asked again by the person only,
    // once.
    let ask = hold("e@example.com").await;
    let later = chrono::Utc::now() + chrono::Duration::days(8);
    super::actions::apply_resolutions(&core.orchestration, &one_rpc(&core).rpc, later).await;
    assert_eq!(
        closed(&core, &ask.id).await.action.unwrap().state,
        ActionState::Expired
    );
    let again = json!({"op":"askAgain","askId":ask.id,"actionId":ask.action.as_ref().unwrap().id});
    assert!(op(&core, agent(&bot), again.clone()).await.is_err());
    let fresh = call(&core, phone(&core), methods::ORCHESTRATE, again.clone())
        .await
        .unwrap();
    assert!(
        op(&core, phone(&core), again)
            .await
            .unwrap_err()
            .contains("already"),
        "once"
    );
    turns.end(&core, &bot, run).await;
    // Orchestrators off: an answer is refused plainly, the call kept held.
    let fresh = core
        .workspace
        .read_orchestration_with(|doc| doc.ask(fresh["askId"].as_str().unwrap()))
        .unwrap();
    core.set_orchestrators(false).await;
    let refused = op(&core, phone(&core), approve(&fresh)).await.unwrap_err();
    assert!(refused.contains("Orchestrators is off"), "{refused}");
    let action = core
        .doc_host
        .open(&bot)
        .unwrap()
        .doc()
        .held_action(&fresh.action.unwrap().id)
        .unwrap();
    assert_eq!(action.state, ActionState::Held);
    assert_eq!(calls(&mail).len(), 1);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn an_outside_event_makes_allowed_ask_for_the_whole_turn_its_crew_its_flows_and_the_turn_its_answer_starts()
 {
    let (temp, core, turns) = core_with_turns().await;
    let mail = echo_connector(&core, temp.path(), "mail").await;
    allow_writes(&core, "mail").await;
    let bot = new_bot(&core, "Ops", true, true).await;
    here_chat(&core, "helper", None).await;
    op(
        &core,
        Caller::Local,
        json!({"op":"addToCrew","orchestratorId":bot,"chatId":"helper"}),
    )
    .await
    .unwrap();
    here_chat(&core, "child", Some(&bot)).await;
    for chat in [bot.as_str(), "helper", "child"] {
        assert_eq!(
            gate(&core, chat, "mail", "send").await,
            zeron_mcp::Gate::Go,
            "{chat}"
        );
    }
    // A GitHub event starts its turn and the person's word joins it: its
    // Allowed writes ask, its crew's too.
    let event = zeron_doc::Injected::trigger("t", None, zeron_doc::injected::EXTERNAL, 0);
    let run = turns.start(&core, &bot, Some(event)).await;
    turns.steer(&core, &bot, None).await;
    for chat in [bot.as_str(), "helper"] {
        assert!(held(&gate(&core, chat, "mail", "send").await), "{chat}");
    }
    // The turn it starts in its child carries the bot and the taint.
    let n = turns.count();
    send_run(&core, agent(&bot), "child", "look into it")
        .await
        .unwrap();
    let mark = last_mark(&core, "child").unwrap();
    assert_eq!(
        (mark.bots.clone(), mark.taint.as_deref()),
        (vec![bot.clone()], Some(zeron_doc::injected::EXTERNAL))
    );
    let child = in_turn(&core, &turns, "child", n).await;
    assert!(held(&gate(&core, "child", "mail", "send").await));
    turns.end(&core, "child", child).await;
    turns.end(&core, &bot, run).await;
    // The answer to a call such a turn held starts the bot's next turn
    // still the bot's, still tainted: Allowed asks there too.
    let event = zeron_doc::Injected::trigger("t", None, zeron_doc::injected::EXTERNAL, 0);
    let run = turns.start(&core, &bot, Some(event)).await;
    use_tool(&core, &bot, "mail", "send", json!({"to":"a"}))
        .await
        .unwrap();
    let ask = held_ask(&core, &bot);
    op(&core, phone(&core), approve(&ask)).await.unwrap();
    closed(&core, &ask.id).await;
    assert_eq!(calls(&mail).len(), 1);
    let answer = turns.next(run).await;
    let stamps = core.sessions.turn_stamps(&bot).unwrap();
    let said = stamps
        .iter()
        .find(|s| s.kind == zeron_doc::injected::APPROVAL)
        .expect("the answer's turn");
    assert_eq!(
        (said.bots.clone(), said.taint.as_deref()),
        (vec![bot.clone()], Some(zeron_doc::injected::EXTERNAL))
    );
    assert!(held(&gate(&core, &bot, "mail", "send").await));
    turns.end(&core, &bot, answer).await;
    // A flow a GitHub trigger starts: its action step's Allowed write asks.
    let step = json!({"kind":"action","action":{"server":"mail","tool":"send","args":{"text":"{{task}}"}}});
    put_flow(&core, &bot, "fix", flow("Fix", vec![step])).await;
    let trigger = put_trigger(
        &core,
        &bot,
        json!({"kind":"github","repo":"zeronsh/zeron","event":"check.failed"}),
        json!({"kind":"startFlow","flowId":"fix"}),
        Value::Null,
    )
    .await
    .unwrap();
    let row = core
        .workspace
        .read_orchestration_with(|doc| doc.trigger(&trigger))
        .unwrap();
    let at = (row.updated_at + chrono::Duration::minutes(1)).to_rfc3339();
    let found = super::wake::found_in(
        "check.failed",
        &json!({"workflow_runs":[{"id":7,"name":"CI","head_branch":"main","created_at":at,"updated_at":at}]}),
    );
    super::wake::github_found(
        &core.orchestration,
        &one_rpc(&core).rpc,
        &row,
        Ok(found),
        chrono::Utc::now(),
    );
    let run = until(|| {
        core.workspace
            .read_orchestration_with(|doc| doc.read_current_flow_runs())
            .into_iter()
            .find(|r| r.flow_id == "fix")
    })
    .await;
    let card = run.cards["2"].clone();
    until(|| {
        core.orchestration
            .state()
            .asks
            .into_iter()
            .find(|a| a.item_id.as_deref() == Some(card.as_str()) && a.action.is_some())
    })
    .await;
    assert_eq!(calls(&mail).len(), 1, "held, not sent");
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_plain_chat_doing_a_bots_message_is_that_bots_for_that_turn_at_its_access_and_free_after()
{
    let (_temp, core, turns) = core_with_turns().await;
    let (id, _) = stdio_connector(&core, "Mail").await;
    let bot = new_bot(&core, "Ops", true, false).await;
    op(&core, Caller::Local, json!({"op":"setGrants","orchestratorId":bot,"grants":{"connectors":{id.clone():{"reads":"off","writes":"off"}}}}))
        .await
        .unwrap();
    here_chat(&core, "plain", None).await;
    let refused = |g: zeron_mcp::Gate| matches!(g, zeron_mcp::Gate::Refuse(_));
    // The person's own turn: free, at the chat's Full access.
    let run = turns.start(&core, "plain", None).await;
    assert_eq!(gate(&core, "plain", &id, "send").await, zeron_mcp::Gate::Go);
    assert_eq!(
        turns.request(run).effective_access(),
        AccessMode::FullAccess
    );
    turns.end(&core, "plain", run).await;
    // The bot's message: its turn is the bot's, judged by its grants, run
    // with no more than the bot itself has (Supervised, a new bot's).
    let n = turns.count();
    send_run(&core, agent(&bot), "plain", "do this")
        .await
        .unwrap();
    let run = in_turn(&core, &turns, "plain", n).await;
    assert!(refused(gate(&core, "plain", &id, "send").await));
    let handed = turns.request(run);
    assert_eq!(
        (handed.effective_access(), handed.zeron_mcp_only),
        (AccessMode::Supervised, true)
    );
    turns.end(&core, "plain", run).await;
    // The person's next turn: free again, Full again.
    let run = turns.start(&core, "plain", None).await;
    assert_eq!(gate(&core, "plain", &id, "send").await, zeron_mcp::Gate::Go);
    assert_eq!(
        turns.request(run).effective_access(),
        AccessMode::FullAccess
    );
    // A bot's message for the person's turn under way isn't steered into
    // its looser run: it waits, then runs on its own, as the bot's.
    send_run(&core, agent(&bot), "plain", "and this")
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(turns.count(), run + 1, "nothing steered or started");
    let next = turns.next(run).await;
    let handed = turns.request(next);
    assert_eq!(
        (handed.effective_access(), handed.zeron_mcp_only),
        (AccessMode::Supervised, true)
    );
    turns.end(&core, "plain", next).await;
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn bots_message_bots_within_their_grants_hops_and_pair_cap_and_a_resting_bot_keeps_what_it_is_sent()
 {
    let (_temp, core, turns) = core_with_turns().await;
    let a = new_bot(&core, "A", true, false).await;
    let b = new_bot(&core, "B", true, false).await;
    let c = new_bot(&core, "C", false, false).await;
    // A's message reaches B stamped as A's, its hop counted.
    let n = turns.count();
    send_run(&core, agent(&a), &b, "first").await.unwrap();
    let run = in_turn(&core, &turns, &b, n).await;
    let mark = last_mark(&core, &b).unwrap();
    assert_eq!((mark.bots.clone(), mark.hops), (vec![a.clone()], Some(1)));
    turns.end(&core, &b, run).await;
    // A's turn is the fourth message between bots in a row: it sends no more.
    let run = turns
        .start(&core, &a, Some(zeron_doc::Injected::bot_message(&b, 4)))
        .await;
    assert!(
        send_run(&core, agent(&a), &c, "fifth")
            .await
            .unwrap_err()
            .contains("4 messages between bots")
    );
    turns.end(&core, &a, run).await;
    // A may message nobody: refused.
    op(
        &core,
        Caller::Local,
        json!({"op":"setGrants","orchestratorId":a,"grants":{"message":"none"}}),
    )
    .await
    .unwrap();
    assert!(
        send_run(&core, agent(&a), &c, "hi")
            .await
            .unwrap_err()
            .contains("may not message")
    );
    op(
        &core,
        Caller::Local,
        json!({"op":"setGrants","orchestratorId":a,"grants":{}}),
    )
    .await
    .unwrap();
    // The person's next turn starts the count again; twenty an hour from
    // one bot to another, then refused.
    let run = turns.start(&core, &a, None).await;
    for i in 0..20 {
        send_run(&core, agent(&a), &c, &format!("{i}"))
            .await
            .unwrap();
    }
    assert!(
        send_run(&core, agent(&a), &c, "one more")
            .await
            .unwrap_err()
            .contains("this hour")
    );
    turns.end(&core, &a, run).await;
    // B paused: A's message is kept with its stamp, nothing runs it.
    op(
        &core,
        Caller::Local,
        json!({"op":"updateOrchestrator","id":b,"paused":true}),
    )
    .await
    .unwrap();
    let before = turns.count();
    assert_eq!(
        send_run(&core, agent(&a), &b, "while you rest")
            .await
            .unwrap()["delivery"],
        "held"
    );
    let queue = core.doc_host.open(&b).unwrap().doc().read_queue().unwrap();
    assert_eq!(
        (
            queue.len(),
            queue[0].injected.as_ref().unwrap().bots.clone()
        ),
        (1, vec![a.clone()])
    );
    let _ = core.doc_host.release_queue(&b).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(turns.count(), before);
    // What the person queues behind it goes on.
    call(
        &core,
        Caller::Local,
        methods::QUEUE_MESSAGE,
        json!({"chatId":b,"text":"from you"}),
    )
    .await
    .unwrap();
    let run = in_turn(&core, &turns, &b, before).await;
    assert!(!turns.request(run).prompt.contains("while you rest"));
    turns.end(&core, &b, run).await;
    assert_eq!(
        core.doc_host
            .open(&b)
            .unwrap()
            .doc()
            .read_queue()
            .unwrap()
            .len(),
        1,
        "A's still waits"
    );
    // Resumed: it goes on, its turn A's.
    let n = turns.count();
    op(
        &core,
        Caller::Local,
        json!({"op":"updateOrchestrator","id":b,"paused":false}),
    )
    .await
    .unwrap();
    let run = in_turn(&core, &turns, &b, n).await;
    assert!(
        core.sessions
            .turn_stamps(&b)
            .unwrap()
            .iter()
            .any(|s| s.bots == vec![a.clone()])
    );
    turns.end(&core, &b, run).await;
    // Past its fuses (one turn a day, spent): the sender is told it isn't
    // taking messages.
    op(
        &core,
        Caller::Local,
        json!({"op":"updateOrchestrator","id":b,"limits":{"turnsPerDay":1}}),
    )
    .await
    .unwrap();
    assert!(
        send_run(&core, agent(&a), &b, "more")
            .await
            .unwrap_err()
            .contains("isn't taking messages")
    );
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn schedules_and_message_triggers_start_a_wake_or_a_flow_until_a_pause_or_the_persons_limits_stop_them()
 {
    let (_temp, core, turns) = core_with_turns().await;
    let tick = new_bot(&core, "Tick", true, false).await;
    // Its limits are the person's to set.
    let limits = json!({"op":"updateOrchestrator","id":tick,"limits":{"turnsPerDay":2}});
    assert!(op(&core, agent(&tick), limits.clone()).await.is_err());
    assert!(
        op(
            &core,
            Caller::Local,
            json!({"op":"updateOrchestrator","id":tick,"limits":{"turnsPerDay":0}})
        )
        .await
        .is_err()
    );
    op(&core, Caller::Local, limits).await.unwrap();
    // A schedule is checked as it is kept: times one way, at most 288 a day.
    let schedule = |at: Vec<String>| json!({"kind":"schedule","at":at,"tz":"UTC"});
    let wake = json!({"kind":"wake","prompt":"tick"});
    let too_many: Vec<String> = (0..289)
        .map(|i| {
            format!(
                "{:02}:{:02}",
                (i * 5) / 60 % 24,
                (i * 5) % 60 + usize::from(i >= 288)
            )
        })
        .collect();
    assert!(
        put_trigger(&core, &tick, schedule(too_many), wake.clone(), Value::Null)
            .await
            .unwrap_err()
            .contains("288")
    );
    assert!(
        put_trigger(
            &core,
            &tick,
            schedule(vec!["9am".into()]),
            wake.clone(),
            Value::Null
        )
        .await
        .unwrap_err()
        .contains("9am")
    );
    // Every five minutes with two turns a day: two wakes, then said why not.
    let every = put_trigger(
        &core,
        &tick,
        json!({"kind":"schedule","everyMinutes":5,"tz":"UTC"}),
        wake.clone(),
        Value::Null,
    )
    .await
    .unwrap();
    let start = chrono::Utc::now();
    let mut woke = Vec::new();
    for step in 0..6 {
        let (before, runs) = (fired(&core, &every), turns.count());
        super::wake::wake_due(
            &core.orchestration,
            &one_rpc(&core).rpc,
            start + chrono::Duration::minutes(5 * step),
        );
        if fired(&core, &every) > before {
            let run = in_turn(&core, &turns, &tick, runs).await;
            woke.push(turns.request(run).prompt);
            turns.end(&core, &tick, run).await;
        }
    }
    assert_eq!((fired(&core, &every), woke.len()), (2, 2));
    assert!(woke.iter().all(|p| p.contains("tick")), "{woke:?}");
    let log = core
        .workspace
        .read_orchestration_with(|doc| doc.trigger_log(&every));
    assert!(log.iter().any(
        |l| matches!(&l.result, TriggerResult::Skipped { reason } if reason.contains("2 turns"))
    ));
    // Paused: skipped, said so.
    op(
        &core,
        Caller::Local,
        json!({"op":"updateOrchestrator","id":tick,"paused":true}),
    )
    .await
    .unwrap();
    super::wake::wake_due(
        &core.orchestration,
        &one_rpc(&core).rpc,
        start + chrono::Duration::days(1),
    );
    let state = core
        .orchestration
        .state()
        .trigger_states
        .into_iter()
        .find(|s| s.trigger_id == every)
        .unwrap();
    assert!(
        matches!(state.last_result, Some(TriggerResult::Skipped { reason }) if reason == "paused")
    );
    // A message trigger: past its rule a flow starts and no turn is sent;
    // otherwise an ordinary message; a wake's prompt goes first.
    let (a, b) = (
        new_bot(&core, "A", false, false).await,
        new_bot(&core, "B", false, false).await,
    );
    put_flow(
        &core,
        &b,
        "triage",
        flow("Triage", vec![json!({"kind":"bot","instructions":"Look"})]),
    )
    .await;
    let from_a = json!({"kind":"message","from":a});
    let urgent = json!({"matches":[{"field":"text","value":"*urgent*"}]});
    let started = put_trigger(
        &core,
        &b,
        from_a.clone(),
        json!({"kind":"startFlow","flowId":"triage"}),
        urgent,
    )
    .await
    .unwrap();
    let sent = send_run(&core, agent(&a), &b, "urgent: the build is red")
        .await
        .unwrap();
    assert_eq!(
        (
            sent["delivery"].as_str(),
            run_of(&core, sent["run"].as_str().unwrap()).task.as_str()
        ),
        (Some("flow"), "urgent: the build is red")
    );
    send_run(&core, agent(&a), &b, "fyi, lunch").await.unwrap();
    assert_eq!(
        last_mark(&core, &b).unwrap().kind,
        zeron_doc::injected::BOT_MESSAGE
    );
    op(
        &core,
        Caller::Local,
        json!({"op":"deleteTrigger","id":started}),
    )
    .await
    .unwrap();
    put_trigger(
        &core,
        &b,
        from_a,
        json!({"kind":"wake","prompt":"Triage this:"}),
        Value::Null,
    )
    .await
    .unwrap();
    send_run(&core, agent(&a), &b, "a new issue").await.unwrap();
    let last = told(&core, &b).last().unwrap().clone();
    assert!(
        last.starts_with("Triage this:\n\n") && last.ends_with("a new issue"),
        "{last}"
    );
    assert_eq!(
        last_mark(&core, &b).unwrap().kind,
        zeron_doc::injected::TRIGGER
    );
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_flow_runs_a_bot_step_then_an_action_step_the_person_approves_to_its_end() {
    let (temp, core, turns) = core_with_turns().await;
    let mail = echo_connector(&core, temp.path(), "mail").await;
    let bot = new_bot(&core, "Digest", true, false).await;
    let steps = vec![
        json!({"kind":"bot","instructions":"Sum up the day"}),
        json!({"kind":"action","action":{"server":"mail","tool":"send","args":{"text":"{{task}}: {{steps.2.output}}"}}}),
    ];
    put_flow(&core, &bot, "daily", flow("Daily", steps)).await;
    let start = json!({"op":"startFlow","orchestratorId":bot,"flowId":"daily","task":"Today"});
    let n = turns.count();
    let run = call(&core, Caller::Local, methods::ORCHESTRATE, start.clone())
        .await
        .unwrap()["run"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        op(&core, Caller::Local, start)
            .await
            .unwrap_err()
            .contains("running already")
    );
    // Its bot step: a turn of the bot's own chat, naming its card.
    let turn = in_turn(&core, &turns, &bot, n).await;
    let card = run_of(&core, &run).cards["2"].clone();
    assert!(
        told(&core, &bot)
            .iter()
            .any(|p| p.contains("[Flow] Daily") && p.contains(&card)),
        "{:?}",
        told(&core, &bot)
    );
    // Not a step of its own: refused. Its own, reported done: the action
    // step holds its write, made of the task and the step's output.
    let loose = op(
        &core,
        Caller::Local,
        json!({"op":"upsertItem","item":{"orchestratorId":bot,"title":"Loose","held":true}}),
    )
    .await
    .unwrap();
    assert!(
        op(
            &core,
            agent(&bot),
            json!({"op":"report","state":"done","summary":"x","itemId":loose})
        )
        .await
        .is_err()
    );
    op(
        &core,
        agent(&bot),
        json!({"op":"report","state":"done","summary":"3 new issues","itemId":card}),
    )
    .await
    .unwrap();
    turns.end(&core, &bot, turn).await;
    let action_card = until(|| run_of(&core, &run).cards.get("3").cloned()).await;
    let ask = until(|| {
        core.orchestration
            .state()
            .asks
            .into_iter()
            .find(|a| a.item_id.as_deref() == Some(action_card.as_str()) && a.action.is_some())
    })
    .await;
    assert_eq!(
        ask.action.as_ref().unwrap().args_preview,
        json!({"text":"Today: 3 new issues"})
    );
    assert_eq!(run_of(&core, &run).state, RunState::Running);
    // Approved: sent once, and the run finishes.
    op(&core, phone(&core), approve(&ask)).await.unwrap();
    until(|| Some(run_of(&core, &run)).filter(|r| r.state == RunState::Finished)).await;
    assert_eq!(calls(&mail).len(), 1);
    assert!(calls(&mail)[0].contains("Today: 3 new issues"));
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_bots_run_is_handed_only_zerons_connector_and_not_the_tools_it_may_not_use() {
    let (temp, core, turns) = core_with_turns().await;
    let (_, notes) = stdio_connector(&core, "Notes").await;
    echo_connector(&core, temp.path(), "mail").await;
    let bot = new_bot(&core, "Ops", true, false).await;
    op(&core, Caller::Local, json!({"op":"setGrants","orchestratorId":bot,"grants":{"connectors":{"mail":{"tools":{"send":"off"}}}}}))
        .await
        .unwrap();
    here_chat(&core, "plain", None).await;
    let names = |r: &zeron_proto::RunRequest| {
        r.extra_mcp
            .iter()
            .map(|s| s.name.clone())
            .collect::<Vec<_>>()
    };
    // A bot's run: Zeron's MCP only, this machine's connectors not handed over.
    let run = turns.start(&core, &bot, None).await;
    let handed = turns.request(run);
    assert!(
        handed.zeron_mcp_only && !names(&handed).contains(&notes),
        "{:?}",
        names(&handed)
    );
    // Through Zeron, a tool off for it isn't offered; the plain chat's are.
    let listed = |chat: &str| {
        let scope = zeron_mcp::pool::SessionScope {
            chat_id: Some(chat.to_owned()),
            cwd: None,
            revocation: None,
        };
        let pool = core.mcp_servers.external_pool();
        async move {
            pool.list_tools(&scope, Some("mail".into()), None, false)
                .await
                .unwrap()
                .into_iter()
                .map(|t| t.name)
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(listed(&bot).await, ["search"]);
    turns.end(&core, &bot, run).await;
    // The person's own chat: as before.
    let run = turns.start(&core, "plain", None).await;
    assert!(!turns.request(run).zeron_mcp_only);
    assert_eq!(listed("plain").await.len(), 2);
    turns.end(&core, "plain", run).await;
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn whether_a_bots_approvals_are_enforced_follows_its_runs_access_and_harness() {
    let (_temp, core, _turns) = core_with_turns().await;
    let bot = new_bot(&core, "Ops", true, true).await;
    here_chat(&core, "helper", None).await;
    op(
        &core,
        Caller::Local,
        json!({"op":"addToCrew","orchestratorId":bot,"chatId":"helper"}),
    )
    .await
    .unwrap();
    let set = |chat: &str, harness: HarnessId, access: AccessMode| {
        let mut config = core.workspace.chat_config(chat).unwrap();
        // (The app keeps every chat's sandbox at workspace-write.)
        config.sandbox = zeron_proto::SandboxLevel::WorkspaceWrite;
        (config.harness, config.access) = (harness, access);
        core.workspace.set_chat_config(chat, &config).unwrap();
    };
    let state = || {
        super::actions::publish_enforcement(&one_rpc(&core).rpc, chrono::Utc::now());
        core.orchestration
            .state()
            .bot_states
            .into_iter()
            .find(|s| s.bot_id == bot)
            .unwrap()
    };
    set("helper", HarnessId::Codex, AccessMode::Supervised);
    for (harness, access, says) in [
        (HarnessId::Codex, AccessMode::Supervised, None),
        (
            HarnessId::Codex,
            AccessMode::AutoAcceptEdits,
            Some("Codex in Accept edits"),
        ),
        (HarnessId::Codex, AccessMode::Auto, Some("Codex in Auto")),
        (HarnessId::ClaudeCode, AccessMode::AutoAcceptEdits, None),
        (
            HarnessId::ClaudeCode,
            AccessMode::Auto,
            Some("Claude in Auto"),
        ),
        (
            HarnessId::ClaudeCode,
            AccessMode::FullAccess,
            Some("Full access"),
        ),
        (
            HarnessId::Cursor,
            AccessMode::FullAccess,
            Some("Full access"),
        ),
    ] {
        set(&bot, harness, access);
        let state = state();
        assert_eq!(
            state.enforced,
            says.is_none(),
            "{harness:?} {access:?}: {:?}",
            state.reasons
        );
        if let Some(says) = says {
            assert!(
                state.reasons.iter().any(|r| r.contains(says)),
                "{harness:?} {access:?}: {:?}",
                state.reasons
            );
        }
    }
    // Its crew thread's runs count too.
    set(&bot, HarnessId::Codex, AccessMode::Supervised);
    set("helper", HarnessId::Codex, AccessMode::FullAccess);
    assert!(!state().enforced);
    set("helper", HarnessId::Codex, AccessMode::Supervised);
    // A connector its grants restrict that a shell could start directly.
    let (id, _) = stdio_connector(&core, "Notes").await;
    op(&core, Caller::Local, json!({"op":"setGrants","orchestratorId":bot,"grants":{"connectors":{id:{"writes":"off"}}}})).await.unwrap();
    let state = state();
    assert!(
        !state.enforced && state.reasons.iter().any(|r| r.contains("Notes")),
        "{:?}",
        state.reasons
    );
    assert_eq!(state.device_id, core.device_id);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn what_a_bot_makes_is_below_it_and_a_new_bot_asks_before_commands_unless_told_otherwise() {
    let (_temp, core, _turns) = core_with_turns().await;
    let bot = new_bot(&core, "A", false, false).await;
    let other = new_bot(&core, "B", false, false).await;
    // A new bot: Supervised, or the access the app sends (the account's
    // default).
    assert_eq!(
        core.workspace.chat_config(&bot).unwrap().access,
        AccessMode::Supervised
    );
    let told = op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"C","goal":"g","deviceId":REMOTE,"crew":false,"access":"auto"}))
        .await
        .unwrap();
    assert_eq!(
        core.workspace.chat_config(&told).unwrap().access,
        AccessMode::Auto
    );
    // A chat its turn makes, no parent named: below it, and the bot's.
    let config = json!({"harness":"codex","sandbox":"workspace-write"});
    call(
        &core,
        agent(&bot),
        methods::MUTATE,
        json!({"op":"createChat","chatId":"kid","deviceId":REMOTE,"config":config}),
    )
    .await
    .unwrap();
    assert_eq!(
        core.workspace
            .chat("kid")
            .unwrap()
            .unwrap()
            .parent_chat_id
            .as_deref(),
        Some(bot.as_str())
    );
    assert!(super::actions::governed(&core.orchestration, "kid"));
    // Below another bot: refused.
    let elsewhere = json!({"op":"createChat","chatId":"kid2","deviceId":REMOTE,"config":config,"parentChatId":other,"childKind":"subagent"});
    assert!(
        call(&core, agent(&bot), methods::MUTATE, elsewhere)
            .await
            .unwrap_err()
            .contains("only below itself")
    );
    // A card of a bot without a crew starts in its own chat: no thread made.
    let card = op(&core, Caller::Local, json!({"op":"upsertItem","item":{"orchestratorId":bot,"title":"Sort the inbox","held":true}})).await.unwrap();
    let chats = core.workspace.read_chats().unwrap().len();
    let reply = call(
        &core,
        Caller::Local,
        methods::ORCHESTRATE,
        json!({"op":"startItem","id":card}),
    )
    .await
    .unwrap();
    assert_eq!(
        (
            reply["threadId"].as_str(),
            core.workspace.read_chats().unwrap().len()
        ),
        (Some(bot.as_str()), chats)
    );
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn only_the_persons_own_devices_change_a_bot() {
    let (_temp, core, _turns) = core_with_turns().await;
    let bot = new_bot(&core, "A", false, false).await;
    call(
        &core,
        Caller::Local,
        methods::MUTATE,
        json!({"op":"createChat","chatId":"plain","deviceId":REMOTE,
        "config":{"harness":"codex","sandbox":"workspace-write"}}),
    )
    .await
    .unwrap();
    op(
        &core,
        Caller::Local,
        json!({"op":"updateOrchestrator","id":bot,"paused":true}),
    )
    .await
    .unwrap();
    let ops = [
        json!({"op":"setGrants","orchestratorId":bot,"grants":{"message":"all"}}),
        json!({"op":"updateOrchestrator","id":bot,"paused":false}),
        json!({"op":"updateOrchestrator","id":bot,"limits":{"turnsPerDay":50}}),
        json!({"op":"putTrigger","trigger":{"id":"","botId":bot,"source":{"kind":"mention"},"then":{"kind":"wake","prompt":""},
            "createdAt":"2026-12-10T00:00:00Z","updatedAt":"2026-12-10T00:00:00Z"}}),
        json!({"op":"giveCrew","orchestratorId":bot}),
        json!({"op":"makeBot","chatId":"plain"}),
    ];
    let unknown = Caller::Peer {
        device: Some("stranger".into()),
    };
    for params in &ops {
        for caller in [cloud_box(&core), unknown.clone(), agent(&bot)] {
            assert!(
                op(&core, caller.clone(), params.clone()).await.is_err(),
                "{caller:?}: {params}"
            );
        }
    }
    let row = core.orchestration.orchestrator(&bot).unwrap();
    assert!(
        row.paused && !row.has_crew() && core.orchestration.orchestrator("plain").is_none(),
        "nothing changed"
    );
    for params in ops {
        op(&core, phone(&core), params.clone())
            .await
            .unwrap_or_else(|e| panic!("{params}: {e}"));
    }
    let row = core.orchestration.orchestrator(&bot).unwrap();
    assert!(!row.paused && row.has_crew() && row.limits.turns_per_day == Some(50));
    assert!(core.orchestration.orchestrator("plain").is_some());
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_github_trigger_fires_each_event_once_misses_none_skips_repeats_and_says_why_it_couldnt_look()
 {
    let (_temp, core, _turns) = core_with_turns().await;
    let bot = new_bot(&core, "Triage", false, false).await;
    let source = json!({"kind":"github","repo":"zeronsh/zeron","event":"check.failed"});
    let wake = json!({"kind":"wake","prompt":""});
    let id = put_trigger(&core, &bot, source.clone(), wake.clone(), Value::Null)
        .await
        .unwrap();
    let trigger = core
        .workspace
        .read_orchestration_with(|doc| doc.trigger(&id))
        .unwrap();
    let at = |mins: i64| (trigger.updated_at + chrono::Duration::minutes(mins)).to_rfc3339();
    let run = |id: u64, attempt: u64, sha: &str, from: i64, to: i64| json!({"id":id,"run_attempt":attempt,"name":"CI","head_branch":"main","head_sha":sha,"created_at":at(from),"updated_at":at(to)});
    let poll =
        |runs: Vec<Value>| super::wake::found_in("check.failed", &json!({"workflow_runs": runs}));
    let look = |trigger: &zeron_proto::orchestration::Trigger,
                found: Result<Vec<super::wake::Found>, String>| {
        super::wake::github_found(
            &core.orchestration,
            &one_rpc(&core).rpc,
            trigger,
            found,
            chrono::Utc::now(),
        )
    };
    // Thirty failed runs in one poll, more than a page: each once.
    let thirty = poll(
        (0..30)
            .map(|i| run(1000 + i, 1, &format!("s{i}"), i as i64, i as i64 + 1))
            .collect(),
    );
    look(&trigger, Ok(thirty.clone()));
    assert_eq!(fired(&core, &id), 30);
    look(&trigger, Ok(thirty));
    assert_eq!(fired(&core, &id), 30);
    // A slow run that began before them and failed after: not dropped.
    look(&trigger, Ok(poll(vec![run(999, 1, "slow", 0, 90)])));
    assert_eq!(fired(&core, &id), 31);
    // gh not signed in: said so.
    look(
        &trigger,
        Err("gh isn't signed in on this machine: run gh auth login".into()),
    );
    let state = core
        .orchestration
        .state()
        .trigger_states
        .into_iter()
        .find(|s| s.trigger_id == id)
        .unwrap();
    assert!(
        matches!(state.last_result, Some(TriggerResult::Skipped { reason }) if reason.contains("gh auth login"))
    );
    // By its rule, another run of the same commit a poll later is a
    // repeat; a re-run on a new commit is its own event.
    let deduped = put_trigger(&core, &bot, source, wake, json!({"dedupeKey":"head_sha"}))
        .await
        .unwrap();
    let trigger = core
        .workspace
        .read_orchestration_with(|doc| doc.trigger(&deduped))
        .unwrap();
    look(&trigger, Ok(poll(vec![run(1, 1, "abc", 1, 1)])));
    look(&trigger, Ok(poll(vec![run(2, 1, "abc", 2, 2)])));
    assert_eq!(fired(&core, &deduped), 1);
    look(&trigger, Ok(poll(vec![run(1, 2, "def", 3, 3)])));
    assert_eq!(fired(&core, &deduped), 2);
    core.sessions.shutdown().await;
}

// ── Orchestrating chats, and what an agent proposes ─────────────────────────

/// `id`'s row as the engine reads it.
fn row(core: &Core, id: &str) -> zeron_proto::orchestration::Orchestrator {
    core.orchestration.orchestrator(id).unwrap()
}

/// Where card `id` is, and how it closed.
fn card(core: &Core, id: &str) -> zeron_proto::orchestration::BoardCard {
    core.orchestration
        .state()
        .cards
        .into_iter()
        .find(|c| c.id == id)
        .unwrap()
}

/// `chat` (hosted here) in `crew`'s crew, on a new card of `crew`'s named
/// `title`. The card's id.
async fn crew_thread(core: &Core, crew: &str, chat: &str, title: &str) -> String {
    here_chat(core, chat, None).await;
    let card = op(
        core,
        Caller::Local,
        json!({"op":"upsertItem","item":{"orchestratorId":crew,"title":title}}),
    )
    .await
    .unwrap();
    op(
        core,
        Caller::Local,
        json!({"op":"addToCrew","orchestratorId":crew,"chatId":chat,"role":title,"itemId":card}),
    )
    .await
    .unwrap();
    card
}

/// The orchestrators hosted here whose time to stand down came, stood down.
fn stand_down_due(core: &Core) -> Vec<String> {
    one_rpc(core).rpc.stand_down_due(chrono::Utc::now())
}

fn interrupted(core: &Core, chat: &str) -> bool {
    let handle = core.doc_host.open(chat).unwrap();
    handle
        .doc()
        .read_commands()
        .unwrap()
        .into_iter()
        .any(|c| matches!(c.payload, zeron_doc::SessionCommandPayload::Interrupt {}))
}

#[tokio::test]
async fn a_chat_orchestrates_with_its_limits_and_stands_down_to_a_plain_chat_with_nothing_deleted()
{
    use super::ChatRole;
    use zeron_proto::orchestration::{CloseHow, Place, StandsDown};
    let (_temp, core, turns) = core_with_turns().await;
    core.doc_host
        .set_crew_wake_debounce(std::time::Duration::from_millis(10));
    here_chat(&core, "work", None).await;
    let limits = json!({"op":"orchestrateChat","chatId":"work","crew":{"devices":[core.device_id],"maxRunning":2},
        "askBefore":["publishing or merging"]});
    // The person starts it, never its agent.
    assert!(op(&core, agent("work"), limits.clone()).await.is_err());
    op(&core, Caller::Local, limits).await.unwrap();
    let o = row(&core, "work");
    assert!(!o.bot && o.has_crew() && o.crew_since.is_some() && o.stands_down.is_none());
    assert_eq!(
        (o.crew_policy().max_running, o.crew_policy().devices),
        (Some(2), vec![core.device_id.clone()])
    );
    assert_eq!(o.ask_before, vec!["publishing or merging".to_owned()]);
    assert!(matches!(
        core.orchestration.role_of("work"),
        ChatRole::Orchestrator { .. }
    ));
    // The app tells it from a bot in the state it watches.
    let state = call(
        &core,
        Caller::Local,
        methods::WATCH_ORCHESTRATION,
        json!({}),
    )
    .await
    .unwrap();
    let wire = state["orchestrators"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "work")
        .unwrap()
        .clone();
    assert_eq!(
        (wire["bot"].clone(), wire["askBefore"].clone()),
        (json!(false), json!(["publishing or merging"]))
    );

    // Two threads; one at work, one done; a card nobody started.
    let installer = crew_thread(&core, "work", "installer", "Windows installer").await;
    let signing = crew_thread(&core, "work", "signing", "Code signing").await;
    let notes = op(
        &core,
        Caller::Local,
        json!({"op":"upsertItem","item":{"orchestratorId":"work","title":"Release notes"}}),
    )
    .await
    .unwrap();
    let before = turns.count();
    op(
        &core,
        agent("installer"),
        json!({"op":"report","state":"done","summary":"packaged","itemId":installer}),
    )
    .await
    .unwrap();
    // (Its report wakes the chat: that turn goes on, as the chat's own.)
    let woke = in_turn(&core, &turns, "work", before).await;
    let run = turns.start(&core, "signing", None).await;

    // Finish: the running thread goes on, nothing new starts, then it stands
    // down by itself.
    let reply = call(
        &core,
        Caller::Local,
        methods::ORCHESTRATE,
        json!({"op":"standDown","id":"work","mode":"finish"}),
    )
    .await
    .unwrap();
    assert_eq!(reply["done"], json!(false));
    assert_eq!(row(&core, "work").stands_down, Some(StandsDown::AfterCrew));
    assert!(
        op(&core, agent("work"), json!({"op":"startItem","id":notes}))
            .await
            .is_err(),
        "standing down"
    );
    assert!(stand_down_due(&core).is_empty(), "a thread still works");
    turns.end(&core, "signing", run).await;
    assert_eq!(stand_down_due(&core), vec!["work".to_owned()]);

    // A plain chat again; its chat, crew threads and cards all kept.
    let o = row(&core, "work");
    assert!(o.stood_down() && o.archived && o.stands_down.is_none());
    assert_eq!(core.orchestration.role_of("work"), ChatRole::Plain);
    assert!(
        core.workspace
            .chat("work")
            .unwrap()
            .is_some_and(|c| !c.archived)
    );
    for thread in ["installer", "signing"] {
        let chat = core.workspace.chat(thread).unwrap().unwrap();
        assert!(
            chat.parent_chat_id.is_none() && core.orchestration.crew_of(thread).is_none(),
            "{thread} released"
        );
    }
    // What its thread said is done is done; the rest dropped, kept.
    assert_eq!(card(&core, &installer).place, Place::Done);
    for dropped in [&signing, &notes] {
        let closed = card(&core, dropped).closed.expect("closed");
        assert_eq!(closed.how, CloseHow::Dropped, "kept, dropped");
    }
    assert_eq!(
        core.orchestration
            .state()
            .items
            .iter()
            .filter(|i| i.orchestrator_id.as_deref() == Some("work"))
            .count(),
        3
    );

    // Again, by its old op's name: it stops by itself once all its work is
    // done.
    op(
        &core,
        Caller::Local,
        json!({"op":"promoteChat","chatId":"work","name":"Release","untilDone":true}),
    )
    .await
    .unwrap();
    let o = row(&core, "work");
    assert!(
        !o.bot
            && !o.archived
            && o.has_crew()
            && o.stands_down == Some(StandsDown::WhenDone)
            && o.name == "Release"
    );
    assert!(
        stand_down_due(&core).is_empty(),
        "nothing done yet: no work at all"
    );
    let docs = crew_thread(&core, "work", "docs", "Docs").await;
    let run = turns.start(&core, "docs", None).await;
    assert!(stand_down_due(&core).is_empty(), "its thread works");
    turns.end(&core, "docs", run).await;
    assert!(stand_down_due(&core).is_empty(), "its card is open");
    op(&core, Caller::Local, json!({"op":"closeItem","id":docs}))
        .await
        .unwrap();
    assert!(stand_down_due(&core).is_empty(), "its own turn goes on");
    turns.end(&core, "work", woke).await;
    assert_eq!(stand_down_due(&core), vec!["work".to_owned()]);
    assert_eq!(core.orchestration.role_of("work"), ChatRole::Plain);
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_bot_orchestrates_for_a_while_and_stays_a_bot() {
    use super::ChatRole;
    let (_temp, core, turns) = core_with_turns().await;
    let bot = new_bot(&core, "Ops", true, false).await;
    op(
        &core,
        Caller::Local,
        json!({"op":"orchestrateChat","chatId":bot,"crew":{"maxRunning":1}}),
    )
    .await
    .unwrap();
    let o = row(&core, &bot);
    assert!(o.bot && o.has_crew() && o.name == "Ops" && o.crew_policy().max_running == Some(1));
    let audit = crew_thread(&core, &bot, "audit", "Audit peers").await;
    turns.start(&core, "audit", None).await;

    // Now: its thread stopped, its crew gone, a bot still, its card its own.
    let reply = call(
        &core,
        Caller::Local,
        methods::ORCHESTRATE,
        json!({"op":"standDown","id":bot,"mode":"now"}),
    )
    .await
    .unwrap();
    assert_eq!(reply["done"], json!(true));
    let o = row(&core, &bot);
    assert!(o.bot && !o.has_crew() && !o.archived && !o.stood_down());
    assert!(matches!(
        core.orchestration.role_of(&bot),
        ChatRole::Orchestrator { .. }
    ));
    assert!(interrupted(&core, "audit") && core.orchestration.crew_of("audit").is_none());
    assert!(
        card(&core, &audit).closed.is_none(),
        "a bot's cards stay its own"
    );

    // An orchestrating chat made a bot keeps its crew.
    here_chat(&core, "side", None).await;
    op(
        &core,
        Caller::Local,
        json!({"op":"orchestrateChat","chatId":"side"}),
    )
    .await
    .unwrap();
    assert!(!row(&core, "side").bot);
    op(
        &core,
        Caller::Local,
        json!({"op":"makeBot","chatId":"side"}),
    )
    .await
    .unwrap();
    let o = row(&core, "side");
    assert!(o.bot && o.has_crew());
    assert!(
        op(
            &core,
            Caller::Local,
            json!({"op":"makeBot","chatId":"side"})
        )
        .await
        .is_err(),
        "a bot already"
    );
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn an_agent_proposes_a_crew_or_a_bot_and_the_persons_answer_does_it() {
    use zeron_proto::orchestration::{AskKind, Proposal, StandsDown, TriggerThen};
    let (_temp, core, _turns) = core_with_turns().await;
    here_chat(&core, "talk", None).await;
    let open_ask = |chat: &str| -> Ask {
        core.orchestration
            .state()
            .asks
            .into_iter()
            .find(|a| a.from_chat == chat && a.state == AskState::Open)
            .expect("an open ask")
    };

    // "Orchestrate this chat with a crew of 3?"
    let crew = json!({"op":"ask","kind":"proposal","proposal":{"kind":"orchestrate",
        "threads":["Windows installer","Code signing","Release notes"],"crew":{"maxRunning":4},
        "askBefore":["publishing"],"untilDone":true},"context":"Three separate jobs."});
    op(&core, agent("talk"), crew.clone()).await.unwrap();
    let ask = open_ask("talk");
    assert_eq!(
        (ask.kind, ask.question.as_str()),
        (AskKind::Proposal, "Orchestrate this chat with a crew of 3?")
    );
    assert_eq!(
        ask.options
            .iter()
            .map(|o| o.label.as_str())
            .collect::<Vec<_>>(),
        ["Start", "Adjust limits", "No, do them here"]
    );
    // Adjust limits is the app's: it stays open.
    let reply = call(
        &core,
        Caller::Local,
        methods::ORCHESTRATE,
        json!({"op":"answerAsk","id":ask.id,"option":1}),
    )
    .await
    .unwrap();
    assert_eq!(reply["open"], json!(true));
    assert_eq!(open_ask("talk").id, ask.id);
    // Start: it orchestrates with those limits, and its agent hears it.
    op(
        &core,
        Caller::Local,
        json!({"op":"answerAsk","id":ask.id,"option":0}),
    )
    .await
    .unwrap();
    let o = row(&core, "talk");
    assert!(!o.bot && o.has_crew() && o.stands_down == Some(StandsDown::WhenDone));
    assert_eq!(
        (o.crew_policy().max_running, o.ask_before),
        (Some(4), vec!["publishing".to_owned()])
    );
    assert!(
        told(&core, "talk")
            .last()
            .is_some_and(|t| t.contains("Option 1: Start")),
        "{:?}",
        told(&core, "talk")
    );
    // Orchestrating already: it proposes no crew; nor does a crew thread.
    assert!(op(&core, agent("talk"), crew.clone()).await.is_err());
    crew_thread(&core, "talk", "thread", "Code signing").await;
    assert!(op(&core, agent("thread"), crew).await.is_err());

    // "Create a bot: PR watch": declined, nothing made; the agent told.
    here_chat(&core, "ci", None).await;
    let bots = |core: &Core| {
        core.orchestration
            .state()
            .orchestrators
            .iter()
            .filter(|o| o.bot)
            .count()
    };
    let before = bots(&core);
    let bot = json!({"op":"ask","kind":"proposal","proposal":{"kind":"bot","name":"PR watch",
        "purpose":"Watches your pull requests and tells you when checks fail.",
        "routines":[{"source":{"kind":"schedule","everyMinutes":10},"prompt":"Check CI on the open pull requests"}]}});
    op(&core, agent("ci"), bot.clone()).await.unwrap();
    let ask = open_ask("ci");
    assert_eq!(ask.question, "Create a bot: PR watch");
    op(
        &core,
        Caller::Local,
        json!({"op":"answerAsk","id":ask.id,"option":2}),
    )
    .await
    .unwrap();
    assert_eq!(bots(&core), before);
    assert!(
        told(&core, "ci")
            .last()
            .is_some_and(|t| t.contains("No thanks"))
    );

    // Accepted: made, with its routine, where its chat runs.
    op(&core, agent("ci"), bot.clone()).await.unwrap();
    let ask = open_ask("ci");
    let reply = call(
        &core,
        Caller::Local,
        methods::ORCHESTRATE,
        json!({"op":"answerAsk","id":ask.id,"option":0}),
    )
    .await
    .unwrap();
    let made = reply["botId"].as_str().unwrap().to_owned();
    let o = row(&core, &made);
    assert!(o.bot && !o.has_crew() && o.name == "PR watch" && o.goal.starts_with("Watches"));
    assert_eq!(
        core.workspace.chat(&made).unwrap().unwrap().device_id,
        core.device_id
    );
    let triggers: Vec<_> = core
        .orchestration
        .state()
        .triggers
        .into_iter()
        .filter(|t| t.bot_id == made)
        .collect();
    assert!(
        matches!(&triggers[..], [t] if t.then == TriggerThen::Wake { prompt: "Check CI on the open pull requests".into() })
    );
    assert!(
        matches!(core.orchestration.state().asks.iter().find(|a| a.id == ask.id), Some(a) if a.state == AskState::Answered)
    );

    // Edit first: the New bot dialog creates it, and that closes it.
    op(&core, agent("ci"), bot).await.unwrap();
    let ask = open_ask("ci");
    assert!(matches!(ask.proposal, Some(Proposal::Bot { .. })));
    op(
        &core,
        Caller::Local,
        json!({"op":"answerAsk","id":ask.id,"option":1}),
    )
    .await
    .unwrap();
    op(&core, Caller::Local, json!({"op":"createOrchestrator","name":"PR watcher","goal":"g","deviceId":REMOTE,"crew":false,"askId":ask.id}))
        .await
        .unwrap();
    assert!(
        matches!(core.orchestration.state().asks.iter().find(|a| a.id == ask.id), Some(a) if a.state == AskState::Answered)
    );
    core.sessions.shutdown().await;
}
