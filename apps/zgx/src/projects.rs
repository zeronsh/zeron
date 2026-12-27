use serde_json::{Value as Json, json};
use zgx_script::{ScriptHost, Value};

use crate::{auth::text, engine};

pub fn install(host: &ScriptHost) {
    host.async_action("projects.folders", |arg| async move {
        let mut params = json!({});
        if let Some(path) = field(&arg, "path") {
            params["path"] = Json::from(path);
        }
        let found = call("ListFolders", params, &arg).await?;
        let entries: Vec<Json> = found["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| {
                json!({
                    "name": e["name"],
                    "is_dir": e["isDir"].as_bool().unwrap_or(false),
                    "is_repo": e["isRepo"].as_bool().unwrap_or(false),
                })
            })
            .collect();
        Ok(value(&json!({ "path": found["path"], "entries": entries, "truncated": found["truncated"].as_bool().unwrap_or(false) })))
    });
    host.async_action("projects.drives", |arg| async move {
        let found = call("ListDrives", json!({}), &arg).await?;
        Ok(value(&found["drives"]))
    });
    host.async_action("projects.search_home", |arg| async move {
        let query = field(&arg, "query").unwrap_or_default();
        let found = call("SearchHomeFolders", json!({ "query": query, "limit": 20 }), &arg).await?;
        let matches: Vec<Json> = found["matches"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| json!({ "path": m["path"], "relative": m["relative"], "is_repo": m["isRepo"].as_bool().unwrap_or(false) }))
            .collect();
        Ok(value(&json!({ "matches": matches, "indexing": found["indexing"].as_bool().unwrap_or(false) })))
    });
    host.async_action("projects.release_home", |arg| async move {
        let _ = call("ReleaseHomeFolderSearch", json!({}), &arg).await;
        Ok(Value::Nil)
    });
    host.async_action("projects.clone", |arg| { let allowed = crate::plugins::preview::refuse("projects.clone"); async move { allowed?;
        let url = field(&arg, "url").ok_or("Type the repository's address")?;
        let parent = field(&arg, "parent").ok_or("Choose where to clone it")?;
        let repo = call("CloneRepo", json!({ "url": url, "parent": parent }), &arg).await?;
        Ok(value(&json!({ "path": repo["path"], "name": repo["name"] })))
    } });
    host.async_action("projects.create_folder", |arg| { let allowed = crate::plugins::preview::refuse("projects.create_folder"); async move { allowed?;
        let parent = field(&arg, "parent").ok_or("Choose where to create it")?;
        let name = field(&arg, "name").ok_or("Type the folder's name")?;
        let made = call("CreateFolder", json!({ "parent": parent, "name": name }), &arg).await?;
        Ok(value(&json!({ "path": made["path"] })))
    } });
    host.async_action("projects.create", |arg| async move {
        let device = field(&arg, "device").ok_or("Choose a device")?;
        let path = field(&arg, "path").ok_or("Choose a folder")?;
        let id = crate::sessions::new_id();
        let mut params = json!({
            "op": "createSpace",
            "spaceId": id,
            "deviceId": device,
            "path": path,
            "gitDetected": arg.field("git").is_some_and(Value::truthy),
        });
        if let Some(repo) = field(&arg, "repo") {
            params["githubRepo"] = Json::from(repo);
        }
        engine::get().call("Mutate", params).await?;
        Ok(Value::from(id.as_str()))
    });
    host.async_action("projects.delete", |id| { let allowed = crate::plugins::preview::refuse("projects.delete"); async move {
        allowed?;
        let id = text(&id);
        if id.is_empty() {
            return Err("no project".into());
        }
        engine::get().call("Mutate", json!({ "op": "deleteSpace", "spaceId": id })).await?;
        Ok(Value::Nil)
    } });
}

async fn call(method: &str, mut params: Json, arg: &Value) -> Result<Json, String> {
    if arg.field("remote").is_some_and(Value::truthy)
        && let Some(device) = field(arg, "device")
    {
        params["targetDeviceId"] = Json::from(device);
    }
    engine::get().call(method, params).await
}

fn field(arg: &Value, key: &str) -> Option<String> {
    arg.field(key).map(text).filter(|s| !s.trim().is_empty())
}

fn value(json: &Json) -> Value {
    Value::from_json(&json.to_string()).unwrap_or(Value::Nil)
}

#[cfg(test)]
mod tests {
    #[test]
    fn another_devices_calls_name_it() {
        let arg = |remote: bool| zgx_script::Value::from_json(&format!(r#"{{"device":"box","remote":{remote}}}"#)).unwrap();
        let target = |arg: &zgx_script::Value| {
            let mut params = serde_json::json!({});
            if arg.field("remote").is_some_and(zgx_script::Value::truthy)
                && let Some(device) = super::field(arg, "device")
            {
                params["targetDeviceId"] = serde_json::Value::from(device);
            }
            params
        };
        assert_eq!(target(&arg(true))["targetDeviceId"], "box");
        assert!(target(&arg(false)).get("targetDeviceId").is_none());
    }
}
