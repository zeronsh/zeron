//! Goal mutations go through the same command ledger as a prompt. The host
//! creates the round prompts and is the only writer of the goal on the doc.

use super::{CHATS, Chats, Json, Outcome, Rc, Value, command, engine, json, json_value, merged_config, text};
use zeron_proto::{Goal, GoalCommand, capabilities::GOAL_MODE_V1};

pub(super) fn requested(req: &Value) -> Option<&Value> {
    req.field("goal").filter(|goal| !matches!(goal, Value::Nil))
}

pub(super) async fn send(id: &str, action: &Value, first: Option<&Value>) -> Result<(), Outcome> {
    let chats = CHATS.with(Rc::clone);
    let engine = engine::get();
    let ready = prepare(&chats, id, action, first, async |method, params| {
        engine.call(method, params).await.map_err(|e| engine::outcome(&e))
    })
    .await;
    let sent = match ready {
        Ok(payload) => command(id, payload).await,
        Err(why) => Err(why),
    };
    if first.is_some() && sent.is_err() {
        chats.starting.borrow_mut().remove(id);
        chats.publish_views();
    }
    sent
}

async fn prepare(
    chats: &Chats,
    id: &str,
    action: &Value,
    first: Option<&Value>,
    mut call: impl AsyncFnMut(&'static str, Json) -> Result<Json, Outcome>,
) -> Result<Json, Outcome> {
    let action: GoalCommand = serde_json::from_str(&action.to_json()).map_err(|_| "invalid")?;
    match &action {
        GoalCommand::Set { objective, limits, .. } => {
            // A rejected ledger entry doesn't fail the QueueCommand RPC.
            Goal::new("", objective, limits, 0).map_err(|_| "invalid")?;
        }
        _ if first.is_some() => return Err("invalid"),
        _ => {}
    }

    // EngineInfo is local only. Both the engine accepting the command and
    // the chat's host must know its kind. Reuse WatchDevices for peers.
    let chat = chats.chat(id).unwrap_or(Json::Null);
    let host = chats.send_host(id, &chat).ok_or("missing")?;
    let info = call("EngineInfo", json!({})).await?;
    let remote = info["deviceId"].as_str() != Some(host.as_ref());
    if !info["capabilities"]
        .as_array()
        .is_some_and(|caps| caps.iter().any(|c| c == GOAL_MODE_V1))
        || (remote && !crate::sessions::device_supports(&host, GOAL_MODE_V1))
    {
        return Err("unsupported");
    }

    if let Some(req) = first {
        // A goal carries no RunRequest. Persist the selected agent and checkout
        // before the controller can start round one, even on the same harness.
        let config = merged_config(&chat["config"], req);
        if config["harness"].is_null() {
            return Err("missing");
        }
        chats.starts_with(id, config.clone());
        chats.publish_views();
        call(
            "Mutate",
            json!({ "op": "setChatConfig", "chatId": id, "config": config }),
        )
        .await?;
        if req.field("worktree").is_some_and(Value::truthy) {
            let field = |key| req.field(key).map(text).filter(|s| !s.is_empty());
            let mut params = json!({
                "repoPath": field("cwd").ok_or("missing")?,
                "branch": field("branch").unwrap_or_else(|| "HEAD".into()),
                "spaceId": field("project"),
            });
            if remote {
                params["targetDeviceId"] = Json::from(host.into_owned());
            }
            let tree = call("CreateWorktree", params).await?;
            let cwd = tree["path"].as_str().filter(|p| !p.is_empty()).ok_or("failed")?;
            let branch = tree["branch"].as_str().ok_or("failed")?;
            call("Mutate", json!({ "op": "setChatCwd", "chatId": id, "cwd": cwd })).await?;
            call(
                "Mutate",
                json!({ "op": "setChatBranch", "chatId": id, "branch": branch }),
            )
            .await?;
        }
    }
    Ok(json!({ "kind": "goal", "command": action }))
}

/// Only opening frames (reset or since) and changes restate goal metadata.
/// Keep the script table so normal session publishes share all verdicts.
pub(super) fn update(current: &mut Value, frame: &Json) -> bool {
    let next = if let Some(goal) = frame.get("goal").filter(|g| g.is_object()) {
        json_value(goal)
    } else if !matches!(current, Value::Nil)
        && (frame.get("reset").is_some() || frame["since"] == true || frame["goalCleared"] == true)
    {
        Value::Nil
    } else {
        return false;
    };
    if next == *current {
        return false;
    }
    *current = next;
    true
}

pub(super) fn round_label(origin: &Json) -> Option<String> {
    if origin["kind"] != "goal" {
        return None;
    }
    let round = origin["round"].as_u64()?;
    let title = origin["title"].as_str().unwrap_or_default().trim();
    let mut label = format!("Goal · round {round}");
    if !title.is_empty() {
        label.push_str(": ");
        label.push_str(&zeron_proto::truncate_chars(&super::single_line(title), 220));
    }
    Some(label)
}

pub(super) fn marker(id: &str, role: &str, origin: &Json, label: &str) -> Value {
    Value::record([
        ("id", Value::from(id)),
        ("role", Value::from(role)),
        ("text", Value::from(label)),
        ("origin", json_value(origin)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Context, Poll, Waker};

    fn prepared(
        chats: &Chats,
        action: Json,
        first: Option<Json>,
        mut call: impl FnMut(&str, Json) -> Result<Json, Outcome>,
    ) -> Result<Json, Outcome> {
        let action = json_value(&action);
        let first = first.as_ref().map(json_value);
        let result = std::pin::pin!(prepare(chats, "c", &action, first.as_ref(), async |method, params| {
            call(method, params)
        }))
        .poll(&mut Context::from_waker(Waker::noop()));
        let Poll::Ready(result) = result else {
            panic!("all replies were supplied")
        };
        result
    }

    fn local() -> Chats {
        let chats = Chats::default();
        chats.made("c", json!({ "deviceId": "here", "config": { "harness": "codex" } }));
        chats
    }

    fn info() -> Json {
        json!({ "deviceId": "here", "capabilities": [GOAL_MODE_V1] })
    }

    #[test]
    fn goal_commands_have_a_typed_payload_and_no_agent_issuer() {
        for action in [
            json!({ "action": "set", "objective": "Ship it", "replace": true, "verifier": "codex",
                "limits": { "maxRounds": 4, "tokenBudget": 5000, "timeBudgetSeconds": 120 } }),
            json!({ "action": "pause" }),
            json!({ "action": "resume" }),
            json!({ "action": "clear" }),
        ] {
            let payload = prepared(&local(), action.clone(), None, |method, _| {
                assert_eq!(method, "EngineInfo");
                Ok(info())
            })
            .unwrap();
            assert_eq!(payload, json!({ "kind": "goal", "command": action }));
        }
    }

    #[test]
    fn malformed_or_unsupported_goals_never_get_a_payload() {
        for action in [
            json!({ "action": "complete" }),
            json!({ "action": "set", "objective": " " }),
            json!({ "action": "set", "objective": "Fix", "limits": { "maxRounds": 0 } }),
            json!({ "action": "pause" }),
        ] {
            let result = prepared(&local(), action, Some(json!({})), |_, _| panic!("invalid command"));
            assert_eq!(result, Err("invalid"));
        }
        let action = json!({ "action": "resume" });
        let chats = local();
        let old_engine = prepared(&chats, action.clone(), None, |_, _| Ok(json!({ "deviceId": "here" })));
        assert_eq!(old_engine, Err("unsupported"));
        chats.chats.borrow_mut().clear();
        chats.made_hosts.borrow_mut().insert("c".into(), "old-peer".into());
        assert_eq!(prepared(&chats, action, None, |_, _| Ok(info())), Err("unsupported"));
    }

    #[test]
    fn a_registry_agent_can_start_a_goal_before_watch_chats_lists_it() {
        let chats = local();
        chats.chats.borrow_mut().clear();
        let first = json!({ "model": "acp.gemini/provider/model", "access": "edits" });
        let action = json!({ "action": "set", "objective": "Ship it", "limits": {}, "replace": false });
        let mut configured = false;
        let payload = prepared(&chats, action.clone(), Some(first), |method, params| {
            if method == "EngineInfo" {
                return Ok(info());
            }
            assert_eq!(method, "Mutate");
            assert_eq!(params["op"], "setChatConfig");
            let config: zeron_proto::ChatConfig = serde_json::from_value(params["config"].clone()).unwrap();
            assert_eq!(config.harness.as_str(), "acp.gemini");
            assert_eq!(config.model.as_deref(), Some("provider/model"));
            assert_eq!(config.access, zeron_proto::AccessMode::AutoAcceptEdits);
            configured = true;
            Ok(Json::Null)
        })
        .unwrap();
        assert!(configured);
        assert_eq!(payload, json!({ "kind": "goal", "command": action }));
    }

    #[test]
    fn the_first_goal_waits_for_the_picked_config_and_worktree() {
        let action = json!({ "action": "set", "objective": "Ship it" });
        let first = json!({ "text": "/goal Ship it", "harness": "codex", "model": "codex/new",
            "plan": true, "access": "supervised", "worktree": true, "branch": "main", "cwd": "/repo", "project": "p" });
        let mut calls = Vec::new();
        let payload = prepared(&local(), action.clone(), Some(first.clone()), |method, params| {
            calls.push((method.to_owned(), params));
            match method {
                "EngineInfo" => Ok(info()),
                "Mutate" => Ok(Json::Null),
                "CreateWorktree" => Ok(json!({ "path": "/repo2", "branch": "test" })),
                _ => panic!("unexpected {method}"),
            }
        })
        .unwrap();
        assert_eq!(calls.len(), 5);
        assert_eq!(calls[1].1["op"], "setChatConfig");
        let config = &calls[1].1["config"];
        assert_eq!(config["model"], "new");
        assert_eq!(config["plan"], true);
        assert_eq!(config["access"], "supervised");
        assert_eq!(
            calls[2].1,
            json!({ "repoPath": "/repo", "branch": "main", "spaceId": "p" })
        );
        assert_eq!(
            calls[3].1,
            json!({ "op": "setChatCwd", "chatId": "c", "cwd": "/repo2" })
        );
        assert_eq!(
            calls[4].1,
            json!({ "op": "setChatBranch", "chatId": "c", "branch": "test" })
        );
        let expected = json!({ "action": "set", "objective": "Ship it", "limits": {}, "replace": false });
        assert_eq!(payload, json!({ "kind": "goal", "command": expected }));
        let refused = prepared(&local(), action, Some(first), |method, _| match method {
            "EngineInfo" => Ok(info()),
            "Mutate" => Err("offline"),
            _ => panic!("continued after setup failure"),
        });
        assert_eq!(refused, Err("offline"));
    }
}
