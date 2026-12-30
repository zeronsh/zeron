use std::time::Duration;

use anyhow::Context;
use futures::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;
use zeron_proto::{Device, HomeFolderSearchResult, Space};
use zeron_rpc::{RpcError, methods};

use super::{ToolDef, Tools, parse};

pub(super) const FIND_FOLDERS: &str = "find_folders";
pub(super) const ADD_PROJECT: &str = "add_project";
pub(super) const NAMES: [&str; 2] = [FIND_FOLDERS, ADD_PROJECT];

const DEFAULT_FOLDERS: u16 = 20;
const MAX_FOLDERS: u16 = 50;
const INDEX_WAIT: Duration = Duration::from_secs(10);
const INDEX_FIRST_RETRY: Duration = Duration::from_millis(500);
const INDEX_LAST_RETRY: Duration = Duration::from_secs(2);
const SYNC_WAIT: Duration = Duration::from_secs(5);
const SYNC_POLL: Duration = Duration::from_millis(200);

fn device_schema() -> Value {
    json!({ "type": "string", "description": "Device id or exact name (see list_devices). Omit for this device." })
}

pub(super) fn catalog() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: FIND_FOLDERS,
            description: "Find folders inside the home folder of this device or of any other of the person's online devices, by name or by the end of their path, best match first. Each has its full `path` there, `isRepo`, and `projectId` when it's already a project. To work in one that isn't, pass its `path` to add_project. `indexing: true` means that device is still reading its folders, so some may be missing: ask again in a few seconds.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 2, "maxLength": 256, "description": "The folder's name or the end of its path, e.g. `comet` or `development/comet`." },
                    "device": device_schema(),
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_FOLDERS, "default": DEFAULT_FOLDERS }
                },
                "required": ["query"]
            }),
        },
        ToolDef {
            name: ADD_PROJECT,
            description: "Add an existing folder on this device or on any other of the person's online devices as a Zeron project, so create_chat can work in it (pass the returned `project.id`). The folder must be inside that device's home folder, and not the home itself; the person adds any other from Zeron. A folder that's already a project comes back as it is, with `created: false`. `ready: false` means the project hasn't reached this device yet: do what `note` says before using it. Zeron tells the person which chat added it, and they can undo it, so add only the folders the work needs. A delegated chat can't add projects.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "The folder's full path on that device, or `~/…` from its home folder there. If you don't know it, look it up with find_folders." },
                    "device": device_schema(),
                    "name": { "type": "string", "description": "The project's name in Zeron. Omit to use the folder's: checkouts of one repository on several devices share their name, so this renames them all." }
                },
                "required": ["path"]
            }),
        },
    ]
}

#[derive(Deserialize)]
struct FindArgs {
    query: String,
    device: Option<String>,
    limit: Option<u16>,
}

#[derive(Deserialize)]
struct AddArgs {
    path: String,
    device: Option<String>,
    name: Option<String>,
}

struct Target {
    id: String,
    name: String,
    local: bool,
    devices: Vec<Device>,
}

impl Target {
    fn params(&self, mut params: Value) -> Value {
        if !self.local {
            params["targetDeviceId"] = json!(self.id);
        }
        params
    }

    fn said(&self, error: RpcError, task: &str) -> anyhow::Error {
        let said = error.to_string();
        let lower = said.to_ascii_lowercase();
        if matches!(error, RpcError::UnknownMethod(_)) {
            return anyhow::anyhow!(
                "{}'s Zeron is too old to {task}: update Zeron there and restart it",
                self.name
            );
        }
        let away = matches!(error, RpcError::Transport(_) | RpcError::Closed)
            || ["offline", "unreachable", "cannot reach", "host_offline", "host_closed", "transport: ", "connection closed"]
                .iter()
                .any(|word| lower.contains(word));
        if away && !self.local {
            return anyhow::anyhow!(
                "{} isn't available: it's off, asleep or not connected ({said}). Try again once it's online with Zeron open",
                self.name
            );
        }
        match error {
            RpcError::Failed(message) => anyhow::anyhow!(message),
            other => anyhow::anyhow!("{other}"),
        }
    }
}

fn same_folder(a: &str, b: &str) -> bool {
    let trimmed = |path: &str| path.trim_end_matches(['/', '\\']).to_owned();
    trimmed(a) == trimmed(b)
}

pub(super) fn summarize(space: &Space, devices: &[Device]) -> Value {
    json!({
        "id": space.id,
        "name": space.display_name(),
        "path": space.path,
        "deviceId": space.device_id,
        "deviceName": devices.iter().find(|d| d.id == space.device_id).map(|d| d.name.clone()),
        "git": space.git_detected,
    })
}

impl Tools {
    pub(super) fn projects<'a>(&'a self, tool: &'a str, args: Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let result = match tool {
                FIND_FOLDERS => self.find_folders(parse(args)?).await,
                _ => self.add_project(parse(args)?).await,
            };
            result.map_err(|e| format!("{e:#}"))
        })
    }

    async fn project_device(&self, key: Option<&str>) -> anyhow::Result<Target> {
        let (devices, here) =
            tokio::try_join!(self.zeron.devices(), self.zeron.local_device_id())?;
        let id = self.zeron.resolve_device_id(key).await?;
        let device = devices.iter().find(|d| d.id == id);
        let name = device.map_or_else(|| "This device".to_owned(), |d| d.name.clone());
        anyhow::ensure!(
            !zeron_proto::is_cloud_device(&id, device.map_or("", |d| &d.platform)),
            "{name} is a Cloud machine: its projects come from GitHub repositories, not folders. Ask the person to add the repository from Zeron, or choose another device"
        );
        Ok(Target { local: id == here, id, name, devices })
    }

    async fn find_folders(&self, args: FindArgs) -> anyhow::Result<Value> {
        let query = args.query.trim();
        anyhow::ensure!(
            (2..=256).contains(&query.chars().count()),
            "query must have 2 to 256 characters: give the folder's name or the end of its path"
        );
        let target = self.project_device(args.device.as_deref()).await?;
        let limit = args.limit.unwrap_or(DEFAULT_FOLDERS).clamp(1, MAX_FOLDERS);
        let params = target.params(json!({ "query": query, "limit": limit }));
        let deadline = Instant::now() + INDEX_WAIT;
        let mut wait = INDEX_FIRST_RETRY;
        let found = loop {
            let reply = self
                .zeron
                .call_rpc(methods::SEARCH_HOME_FOLDERS, params.clone())
                .await
                .map_err(|e| target.said(e, "find folders"))?;
            let found: HomeFolderSearchResult =
                serde_json::from_value(reply).context("SearchHomeFolders: unexpected reply")?;
            if !found.indexing || Instant::now() + wait > deadline {
                break found;
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(INDEX_LAST_RETRY);
        };
        let spaces = self.zeron.spaces().await?;
        let project = |path: &str| {
            spaces
                .iter()
                .find(|s| s.device_id == target.id && same_folder(&s.path, path))
                .map(|s| s.id.clone())
        };
        Ok(json!({
            "device": { "id": target.id, "name": target.name, "local": target.local },
            "folders": found.matches.iter().map(|folder| json!({
                "path": folder.path,
                "relative": folder.relative,
                "isRepo": folder.is_repo,
                "projectId": project(&folder.path),
            })).collect::<Vec<_>>(),
            "indexing": found.indexing,
        }))
    }

    async fn add_project(&self, args: AddArgs) -> anyhow::Result<Value> {
        let path = args.path.trim();
        anyhow::ensure!(!path.is_empty(), "path is empty: name the folder to add");
        let target = self.project_device(args.device.as_deref()).await?;
        let mut params = target.params(json!({ "path": path }));
        if let Some(name) = args.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            params["name"] = json!(name);
        }
        if let Some(chat) = &self.zeron.origin().chat_id {
            params["createdByChatId"] = json!(chat);
        }
        let reply = self
            .zeron
            .call_rpc(methods::ADD_PROJECT, params)
            .await
            .map_err(|e| target.said(e, "add projects for agents"))?;
        let space: Space =
            serde_json::from_value(reply["space"].clone()).context("AddProject: unexpected reply")?;
        let ready = target.local || self.project_arrives(&space.id).await;
        let mut added = json!({
            "project": summarize(&space, &target.devices),
            "created": reply["created"].as_bool().unwrap_or(false),
            "ready": ready,
        });
        if !ready {
            added["note"] = json!(format!(
                "The project is on {}, but it hasn't reached this device yet, so create_chat can't use it. Wait a few seconds and check that list_projects shows it before you call create_chat.",
                target.name
            ));
        }
        Ok(added)
    }

    async fn project_arrives(&self, id: &str) -> bool {
        let deadline = Instant::now() + SYNC_WAIT;
        loop {
            if self.zeron.spaces().await.is_ok_and(|spaces| spaces.iter().any(|s| s.id == id)) {
                return true;
            }
            if Instant::now() + SYNC_POLL > deadline {
                return false;
            }
            tokio::time::sleep(SYNC_POLL).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use futures::StreamExt;
    use zeron_rpc::RpcReply;

    use super::*;
    use crate::zeron::{Origin, Zeron};

    #[derive(Default)]
    struct Engine {
        calls: Mutex<Vec<(String, Value)>>,
        remote_error: Option<fn() -> RpcError>,
        indexing_for: usize,
        never_syncs: bool,
    }

    impl Engine {
        fn asked(&self, method: &str) -> Vec<Value> {
            let calls = self.calls.lock().unwrap();
            calls.iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
        }
    }

    fn space(id: &str, device: &str, path: &str) -> Value {
        json!({ "id": id, "deviceId": device, "path": path, "gitDetected": true, "createdAt": "2026-09-01T00:00:00Z" })
    }

    #[async_trait::async_trait]
    impl zeron_rpc::RpcService for Engine {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            let stream = |item: Value| RpcReply::Stream(futures::stream::iter(vec![item]).boxed());
            if matches!(method, methods::SEARCH_HOME_FOLDERS | methods::ADD_PROJECT) {
                self.calls.lock().unwrap().push((method.to_owned(), params.clone()));
                if let Some(error) = self.remote_error.filter(|_| params["targetDeviceId"].is_string()) {
                    return Err(error());
                }
            }
            Ok(match method {
                methods::LOCAL_DEVICE => RpcReply::Value(json!({ "deviceId": "dev-local" })),
                methods::WATCH_DEVICES => stream(json!([
                    { "id": "dev-local", "name": "Laptop", "platform": "linux", "lastSeenAt": null },
                    { "id": "dev-remote", "name": "Worker", "platform": "macos", "lastSeenAt": null },
                    { "id": "cloud-1", "name": "Cloud box", "platform": "linux", "lastSeenAt": null },
                    { "id": "dev-3", "name": "Hosted", "platform": "cloud", "lastSeenAt": null }
                ])),
                methods::WATCH_SPACES => {
                    let mut spaces = vec![
                        space("here", "dev-local", "/home/me/comet"),
                        space("there", "dev-remote", "/Users/me/dev/comet/"),
                    ];
                    if !self.never_syncs && self.asked(methods::ADD_PROJECT).len() > 0 {
                        spaces.push(space("added", "dev-remote", "/Users/me/new"));
                    }
                    stream(json!(spaces))
                }
                methods::SEARCH_HOME_FOLDERS => RpcReply::Value(json!({
                    "matches": [
                        { "path": "/Users/me/dev/comet", "relative": "dev/comet", "isRepo": true },
                        { "path": "/home/me/comet", "relative": "comet", "isRepo": false }
                    ],
                    "indexing": self.asked(method).len() <= self.indexing_for
                })),
                methods::ADD_PROJECT => {
                    let device = params["targetDeviceId"].as_str().unwrap_or("dev-local");
                    RpcReply::Value(json!({ "space": space("added", device, "/Users/me/new"), "created": true }))
                }
                other => return Err(RpcError::UnknownMethod(other.into())),
            })
        }
    }

    fn tools(engine: &Arc<Engine>, chat: Option<&str>) -> Tools {
        let origin = Origin { chat_id: chat.map(str::to_owned), ..Default::default() };
        Tools::new(Arc::new(Zeron::with_client(zeron_rpc::memory_client(engine.clone()), origin)))
    }

    #[tokio::test]
    async fn folders_are_found_on_the_device_named_with_the_projects_they_are() {
        let engine = Arc::new(Engine::default());
        let tools = tools(&engine, Some("chat-1"));
        let found = tools
            .call(FIND_FOLDERS, json!({ "query": " comet ", "device": "worker" }))
            .await
            .unwrap();
        assert_eq!(
            found,
            json!({
                "device": { "id": "dev-remote", "name": "Worker", "local": false },
                "folders": [
                    { "path": "/Users/me/dev/comet", "relative": "dev/comet", "isRepo": true, "projectId": "there" },
                    { "path": "/home/me/comet", "relative": "comet", "isRepo": false, "projectId": null }
                ],
                "indexing": false
            })
        );
        let here = tools.call(FIND_FOLDERS, json!({ "query": "comet", "limit": 500 })).await.unwrap();
        assert_eq!(here["device"]["local"], true);
        assert_eq!(here["folders"][1]["projectId"], "here");
        assert_eq!(
            engine.asked(methods::SEARCH_HOME_FOLDERS),
            [
                json!({ "query": "comet", "limit": 20, "targetDeviceId": "dev-remote" }),
                json!({ "query": "comet", "limit": 50 }),
            ]
        );
        for query in [" c ".to_owned(), "c".repeat(257)] {
            let error = tools.call(FIND_FOLDERS, json!({ "query": query })).await.unwrap_err();
            assert!(error.contains("2 to 256"), "{error}");
        }
        assert_eq!(engine.asked(methods::SEARCH_HOME_FOLDERS).len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_search_waits_for_the_index_but_not_past_ten_seconds() {
        let engine = Arc::new(Engine { indexing_for: 2, ..Default::default() });
        let began = Instant::now();
        let found = tools(&engine, None).call(FIND_FOLDERS, json!({ "query": "comet" })).await.unwrap();
        assert_eq!(found["indexing"], false);
        assert_eq!(engine.asked(methods::SEARCH_HOME_FOLDERS).len(), 3);
        assert_eq!(began.elapsed().as_millis() / 100, 15);

        let engine = Arc::new(Engine { indexing_for: usize::MAX, ..Default::default() });
        let began = Instant::now();
        let found = tools(&engine, None).call(FIND_FOLDERS, json!({ "query": "comet" })).await.unwrap();
        assert_eq!(found["indexing"], true);
        assert_eq!(found["folders"].as_array().unwrap().len(), 2, "what it has so far");
        assert_eq!(engine.asked(methods::SEARCH_HOME_FOLDERS).len(), 7);
        assert!(began.elapsed() > Duration::from_secs(9) && began.elapsed() <= INDEX_WAIT);
    }

    #[tokio::test]
    async fn a_project_is_added_where_its_folder_is() {
        let engine = Arc::new(Engine::default());
        let chat = tools(&engine, Some("chat-1"));
        let here = chat
            .call(ADD_PROJECT, json!({ "path": " ~/new ", "name": " New " }))
            .await
            .unwrap();
        assert_eq!((&here["created"], &here["ready"]), (&json!(true), &json!(true)));
        assert_eq!(here["project"]["deviceName"], "Laptop");
        let there = tools(&engine, None)
            .call(ADD_PROJECT, json!({ "path": "/Users/me/new", "device": "Worker", "name": " " }))
            .await
            .unwrap();
        assert_eq!(
            there,
            json!({
                "project": { "id": "added", "name": "new", "path": "/Users/me/new", "deviceId": "dev-remote", "deviceName": "Worker", "git": true },
                "created": true,
                "ready": true
            })
        );
        assert_eq!(
            engine.asked(methods::ADD_PROJECT),
            [
                json!({ "path": "~/new", "name": "New", "createdByChatId": "chat-1" }),
                json!({ "path": "/Users/me/new", "targetDeviceId": "dev-remote" }),
            ]
        );
        assert!(chat.call(ADD_PROJECT, json!({ "path": " " })).await.unwrap_err().contains("empty"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_project_that_hasnt_synced_here_says_to_wait() {
        let engine = Arc::new(Engine { never_syncs: true, ..Default::default() });
        let began = Instant::now();
        let added = tools(&engine, None)
            .call(ADD_PROJECT, json!({ "path": "~/new", "device": "Worker" }))
            .await
            .unwrap();
        assert_eq!((&added["created"], &added["ready"]), (&json!(true), &json!(false)));
        let note = added["note"].as_str().unwrap();
        assert!(note.contains("Worker") && note.contains("list_projects"), "{note}");
        assert!(began.elapsed() <= SYNC_WAIT);
    }

    #[tokio::test]
    async fn a_device_that_cant_answer_is_named_with_what_to_do() {
        for (error, said) in [
            ((|| RpcError::UnknownMethod("AddProject".into())) as fn() -> RpcError, "Worker's Zeron is too old"),
            (|| RpcError::Failed("cannot reach device dev-remote (offline)".into()), "Worker isn't available"),
            (|| RpcError::Transport("no reply from device".into()), "Worker isn't available"),
            (|| RpcError::Failed("~/x is a file, not a folder".into()), "~/x is a file"),
        ] {
            let engine = Arc::new(Engine { remote_error: Some(error), ..Default::default() });
            let tools = tools(&engine, None);
            for (tool, args) in [
                (ADD_PROJECT, json!({ "path": "~/x", "device": "Worker" })),
                (FIND_FOLDERS, json!({ "query": "comet", "device": "Worker" })),
            ] {
                let error = tools.call(tool, args).await.unwrap_err();
                assert!(error.starts_with(said), "{tool}: {error}");
            }
        }
    }

    #[tokio::test]
    async fn a_cloud_machine_is_refused_without_asking_it() {
        let engine = Arc::new(Engine::default());
        let tools = tools(&engine, None);
        for device in ["cloud-1", "Hosted"] {
            for (tool, args) in [
                (ADD_PROJECT, json!({ "path": "~/x", "device": device })),
                (FIND_FOLDERS, json!({ "query": "comet", "device": device })),
            ] {
                let error = tools.call(tool, args).await.unwrap_err();
                assert!(error.contains("Cloud machine") && error.contains("Ask the person"), "{error}");
            }
        }
        assert!(engine.calls.lock().unwrap().is_empty());
    }
}
