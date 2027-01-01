use std::future::Future;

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
        let git = arg.field("git").is_some_and(Value::truthy);
        let repo = field(&arg, "repo");
        let call = |method, params| async move { engine::get().call(method, params).await };
        let id = add(call, &device, &path, git, repo).await?;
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

/// The device that owns the folder adds it, so one folder makes one project whoever adds it.
/// Cloud's projects, and a device whose Zeron doesn't have `AddProject` yet, are written from here.
async fn add<F>(
    call: impl Fn(&'static str, Json) -> F,
    device: &str,
    path: &str,
    git: bool,
    repo: Option<String>,
) -> Result<String, String>
where
    F: Future<Output = Result<Json, String>>,
{
    if repo.is_none() && !zeron_proto::is_cloud_device(device, "") {
        let params = json!({ "path": path, "anywhere": true, "targetDeviceId": device });
        match call("AddProject", params).await {
            Ok(added) => {
                let id = added["space"]["id"].as_str().ok_or("The device didn't say which project it is")?;
                return Ok(id.to_owned());
            }
            Err(error) if error.starts_with("unknown method") => {}
            Err(error) => return Err(refusal(&error, path).map_or(error, str::to_owned)),
        }
    }
    let id = crate::sessions::new_id();
    let mut params = json!({
        "op": "createSpace",
        "spaceId": id,
        "deviceId": device,
        "path": path,
        "gitDetected": git,
    });
    if let Some(repo) = repo {
        params["githubRepo"] = Json::from(repo);
    }
    call("Mutate", params).await?;
    Ok(id)
}

/// `AddProject` words its refusals for agents: the ones a person gets have their own words in add_project.luau.
fn refusal(error: &str, path: &str) -> Option<&'static str> {
    let said = error.replacen(path.trim(), "", 1);
    let has = |words: &str| said.contains(words);
    if has("doesn't exist on that device") {
        Some("missing")
    } else if has("is a file, not a folder") {
        Some("not_folder")
    } else if has("doesn't have access to") {
        Some("no_access")
    } else if has("is outside that device's home") || has("is that device's home folder itself") {
        // It was asked for `anywhere`, so its Zeron has AddProject but not that field.
        Some("home_only")
    } else if engine::outcome(&said) == "offline"
        || ["transport: ", "connection closed", "cannot reach device"].iter().any(|away| said.starts_with(away))
    {
        Some("offline")
    } else {
        None
    }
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
    use std::{cell::RefCell, future::ready};

    use serde_json::{Value as Json, json};

    type Reply = Result<Json, String>;

    fn add(device: &str, repo: Option<&str>, added: Reply) -> (Result<String, String>, Vec<(&'static str, Json)>) {
        let calls = RefCell::new(Vec::new());
        let call = |method: &'static str, params: Json| {
            calls.borrow_mut().push((method, params));
            ready(if method == "AddProject" { added.clone() } else { Ok(json!({})) })
        };
        let future = super::add(call, device, "/srv/comet", true, repo.map(str::to_owned));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        let std::task::Poll::Ready(id) = std::pin::pin!(future).poll(&mut cx) else { panic!("it waited") };
        (id, calls.into_inner())
    }

    fn space(id: &str) -> Reply {
        Ok(json!({ "space": { "id": id }, "created": false }))
    }

    #[test]
    fn the_folders_own_device_adds_it_and_names_the_project() {
        let (id, calls) = add("box", None, space("known"));
        assert_eq!(id.as_deref(), Ok("known"));
        assert_eq!(calls, [("AddProject", json!({ "path": "/srv/comet", "anywhere": true, "targetDeviceId": "box" }))]);
    }

    #[test]
    fn a_device_without_add_project_gets_the_row_written_from_here() {
        let (id, calls) = add("box", None, Err("unknown method: AddProject".into()));
        assert_eq!(calls.len(), 2);
        let row = json!({ "op": "createSpace", "spaceId": id.unwrap(), "deviceId": "box", "path": "/srv/comet", "gitDetected": true });
        assert_eq!(calls[1], ("Mutate", row));
    }

    #[test]
    fn any_other_error_is_said_and_writes_nothing() {
        for (error, said) in [
            ("/srv/comet doesn't exist on that device: check the path, or look the folder up with find_folders", "missing"),
            ("/srv/comet is a file, not a folder: give the folder that holds it", "not_folder"),
            ("Zeron doesn't have access to /srv/comet on that device: the person has to allow it there", "no_access"),
            ("/srv/comet is outside that device's home folder (/home/me). Agents only add folders inside it: ask the person to add this one from Zeron", "home_only"),
            ("/srv/comet is that device's home folder itself. Agents only add folders inside it: ask the person to add this one from Zeron", "home_only"),
            ("transport: peer box: device is offline (no recent presence)", "offline"),
            ("transport: no reply from device box for AddProject within 30s", "offline"),
            ("cannot reach device box: remote routing unavailable (offline)", "offline"),
            ("connection closed", "offline"),
            ("closed", "offline"),
            ("database is locked", "database is locked"),
        ] {
            let (id, calls) = add("box", None, Err(error.into()));
            assert_eq!(id, Err(said.to_owned()), "{error}");
            assert_eq!(calls.len(), 1, "{error}");
        }
        let odd = "/srv/unreachable doesn't exist on that device: check the path";
        assert_eq!(super::refusal(odd, "/srv/unreachable"), Some("missing"));
        let odd = "/srv/unreachable can't be opened on that device: File name too long (os error 36)";
        assert_eq!(super::refusal(odd, "/srv/unreachable"), None);
    }

    #[test]
    fn a_cloud_project_is_written_from_here_with_its_repository() {
        let (id, calls) = add("cloud-org", Some("acme/comet"), space("never"));
        let row = json!({ "op": "createSpace", "spaceId": id.unwrap(), "deviceId": "cloud-org", "path": "/srv/comet",
            "gitDetected": true, "githubRepo": "acme/comet" });
        assert_eq!(calls, [("Mutate", row)]);
    }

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
