use serde_json::{Map, Value as Json, json};
use zgx_script::{ScriptHost, Value};

use crate::{auth::text, engine};

pub fn install(host: &ScriptHost) {
    host.async_action("home.actions", |arg| async move {
        let space = field(&arg, "space").ok_or("no project")?;
        let snapshot = call("ListProjectActions", json!({ "spaceId": space }), &arg).await?;
        Ok(value(&snapshot_for_script(&snapshot)))
    });
    host.async_action("home.save_action", |arg| { let allowed = crate::plugins::preview::refuse("home.save_action"); async move { allowed?;
        let space = field(&arg, "space").ok_or("no project")?;
        let mut draft = json!({
            "name": field(&arg, "name").unwrap_or_default(),
            "command": field(&arg, "command").unwrap_or_default(),
            "icon": field(&arg, "icon").unwrap_or_else(|| "play".into()),
            "runOnWorktreeCreate": arg.field("setup").is_some_and(Value::truthy),
        });
        // Left out for a device that can't run one, so what it has saved stays.
        if let Some(teardown) = arg.field("teardown").filter(|v| !matches!(v, Value::Nil)) {
            draft["runOnWorktreeDelete"] = Json::Bool(teardown.truthy());
        }
        let params = json!({
            "spaceId": space,
            "actionId": field(&arg, "id").map_or(Json::Null, Json::from),
            "action": draft,
        });
        let snapshot = call("UpsertProjectAction", params, &arg).await?;
        Ok(value(&snapshot_for_script(&snapshot)))
    } });
    host.async_action("home.delete_action", |arg| async move {
        let space = field(&arg, "space").ok_or("no project")?;
        let id = field(&arg, "id").ok_or("no action")?;
        let snapshot = call("DeleteProjectAction", json!({ "spaceId": space, "actionId": id }), &arg).await?;
        Ok(value(&snapshot_for_script(&snapshot)))
    });
    host.async_action("home.run_action", |arg| { let allowed = crate::plugins::preview::refuse("home.run_action"); async move { allowed?;
        let space = field(&arg, "space").ok_or("no project")?;
        let chat = field(&arg, "chat").ok_or("no session")?;
        let id = field(&arg, "id").ok_or("no action")?;
        let params = json!({ "spaceId": space, "chatId": chat, "actionId": id, "cols": 80, "rows": 24 });
        let run = call("RunProjectAction", params, &arg).await?;
        let terminal = run["terminal"]["id"].as_str().ok_or("The action's terminal didn't open.")?;
        Ok(Value::from(terminal))
    } });
    host.async_action("home.delete_worktree", |arg| { let allowed = crate::plugins::preview::refuse("home.delete_worktree"); async move { allowed?;
        let params = json!({
            "spaceId": field(&arg, "space").ok_or("no project")?,
            "repoPath": field(&arg, "repo").ok_or("no project")?,
            "worktreePath": field(&arg, "worktree").ok_or("no worktree")?,
            "skipTeardown": arg.field("skip").is_some_and(Value::truthy),
        });
        let outcome = call("DeleteWorktree", params, &arg).await?;
        Ok(value(&deletion_for_script(&outcome)))
    } });
}

async fn call(method: &str, mut params: Json, arg: &Value) -> Result<Json, String> {
    if let Some(device) = crate::files::route_to(field(arg, "device")).await {
        params["targetDeviceId"] = Json::from(device);
    }
    engine::get().call(method, params).await.map_err(said)
}

fn said(error: String) -> String {
    let lower = error.to_ascii_lowercase();
    if lower.contains("unknown method") || lower.contains("unknownmethod") {
        "unsupported".into()
    } else {
        error
    }
}

fn deletion_for_script(outcome: &Json) -> Json {
    let failure = &outcome["teardownFailure"];
    if failure.is_null() {
        return json!({ "ok": true });
    }
    let mut said = Map::new();
    said.insert("reason".into(), Json::from(failure["reason"].as_str().unwrap_or("error")));
    said.insert("output".into(), Json::from(failure["output"].as_str().unwrap_or_default()));
    if let Some(name) = failure["actionName"].as_str() {
        said.insert("name".into(), Json::from(name));
    }
    if let Some(code) = failure["exitCode"].as_i64() {
        said.insert("code".into(), Json::from(code));
    }
    json!({ "ok": false, "failure": said })
}

fn snapshot_for_script(snapshot: &Json) -> Json {
    let action = |a: &Json, with_id: bool| {
        let mut out = Map::new();
        if with_id {
            out.insert("id".into(), a["id"].clone());
        }
        out.insert("name".into(), a["name"].clone());
        out.insert("command".into(), a["command"].clone());
        out.insert("icon".into(), a["icon"].clone());
        out.insert("setup".into(), Json::Bool(a["runOnWorktreeCreate"].as_bool().unwrap_or(false)));
        out.insert("teardown".into(), Json::Bool(a["runOnWorktreeDelete"].as_bool().unwrap_or(false)));
        Json::Object(out)
    };
    let list = |key: &str, with_id: bool| -> Vec<Json> { snapshot[key].as_array().into_iter().flatten().map(|a| action(a, with_id)).collect() };
    let mut out = json!({
        "actions": list("actions", true),
        "importable": list("importableActions", false),
    });
    if let Some(issue) = snapshot["projectFileIssue"].as_str() {
        out["issue"] = Json::from(issue);
    }
    out
}

fn field(arg: &Value, key: &str) -> Option<String> {
    arg.field(key).map(text).filter(|s| !s.trim().is_empty())
}

fn value(json: &Json) -> Value {
    Value::from_json(&json.to_string()).unwrap_or(Value::Nil)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_snapshot_reaches_the_script_in_its_words() {
        let snapshot = json!({
            "spaceId": "s",
            "actions": [{ "id": "a1", "name": "Dev", "command": "npm run dev", "icon": "play", "runOnWorktreeCreate": true }],
            "importableActions": [{ "name": "Test", "command": "cargo test", "icon": "test", "runOnWorktreeCreate": false, "runOnWorktreeDelete": true }],
            "projectFileIssue": "zeron.json: bad",
        });
        let out = snapshot_for_script(&snapshot);
        assert_eq!(out["actions"][0]["id"], "a1");
        assert_eq!(out["actions"][0]["setup"], true);
        assert_eq!(out["actions"][0]["teardown"], false, "an engine from before teardown sends no flag");
        assert_eq!(out["importable"][0]["teardown"], true);
        assert!(out["importable"][0].get("id").is_none());
        assert_eq!(out["importable"][0]["icon"], "test");
        assert_eq!(out["issue"], "zeron.json: bad");
        assert!(snapshot_for_script(&json!({ "actions": [], "importableActions": [] })).get("issue").is_none());
    }

    #[test]
    fn a_deletion_reaches_the_script_with_what_the_teardown_said() {
        assert_eq!(deletion_for_script(&json!({ "ok": true })), json!({ "ok": true }));
        let refused = json!({
            "ok": false,
            "teardownFailure": { "actionName": "Down", "reason": "exit", "exitCode": 3, "output": "busy\n" },
        });
        assert_eq!(
            deletion_for_script(&refused),
            json!({ "ok": false, "failure": { "name": "Down", "reason": "exit", "code": 3, "output": "busy\n" } })
        );
        let unread = json!({ "ok": false, "teardownFailure": { "reason": "error", "output": "bad file" } });
        assert_eq!(deletion_for_script(&unread), json!({ "ok": false, "failure": { "reason": "error", "output": "bad file" } }));
    }

    #[test]
    fn an_engine_from_before_actions_says_unsupported() {
        assert_eq!(said("Unknown method: ListProjectActions".into()), "unsupported");
        assert_eq!(said("project not found".into()), "project not found");
    }
}
