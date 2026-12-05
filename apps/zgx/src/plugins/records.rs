use std::collections::HashMap;

use serde_json::{Map, Value as Json, json};
use zgx_script::{Field, Str, Value};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sources {
    pub sessions: Json,
    pub messages: Json,
    pub profile: Json,
    pub hide_emails: bool,
}

fn pick(from: &Json, keys: &[&str]) -> Json {
    let mut out = Map::new();
    for k in keys {
        if let Some(v) = from.get(*k).filter(|v| !v.is_null()) {
            out.insert((*k).to_string(), v.clone());
        }
    }
    Json::Object(out)
}

/// Every session and project as a plugin reads them: a plugin inside the
/// window is trusted with what the window shows, paths included.
pub fn session_records(list: &Value) -> (Value, Value) {
    let items = |key: &str| -> Vec<Value> {
        match list.field(key) {
            Some(Value::List(items)) => items.to_vec(),
            _ => Vec::new(),
        }
    };
    let text = |v: Option<&Value>| -> Option<Str> {
        match v {
            Some(Value::Str(s)) => Some(s.clone()),
            _ => None,
        }
    };
    let pick = |from: &Value, keys: &[&str]| -> Vec<(Str, Value)> {
        keys.iter()
            .filter_map(|k| from.field(k).filter(|v| !matches!(v, Value::Nil)).map(|v| (Str::from(*k), v.clone())))
            .collect()
    };
    let projects_in = items("projects");
    let folders: HashMap<Str, Str> = projects_in
        .iter()
        .filter_map(|p| Some((text(p.field("id"))?, text(p.field("path"))?)))
        .collect();
    let mut sessions: Vec<(Str, Value)> = Vec::new();
    for chat in items("chats") {
        let Some(id) = text(chat.field("id")) else { continue };
        let mut fields = pick(&chat, &["title", "status", "project", "device", "updated", "created", "branch", "source_branch"]);
        let cwd = text(chat.field("cwd"));
        if let (Some(cwd), Some(path)) = (&cwd, text(chat.field("project")).and_then(|p| folders.get(&p).cloned())) {
            fields.push((Str::from("worktree"), Value::Bool(cwd.trim_end_matches('/') != path.trim_end_matches('/'))));
        }
        if let Some(cwd) = cwd {
            fields.push((Str::from("cwd"), Value::Str(cwd)));
        }
        sessions.push((id, Value::record(fields)));
    }
    let here = text(list.field("here"));
    let mut projects: Vec<(Str, Value)> = Vec::new();
    for project in &projects_in {
        let Some(id) = text(project.field("id")) else { continue };
        let mut fields = pick(project, &["name", "device", "icon"]);
        if let Some(path) = text(project.field("path")) {
            fields.push((Str::from("path"), Value::Str(path)));
        }
        fields.extend(pick(project, &["repository", "created"]));
        let device = text(project.field("device"));
        fields.push((Str::from("here"), Value::Bool(device.is_some() && device == here)));
        projects.push((id, Value::record(fields)));
    }
    (Value::record(sessions), Value::record(projects))
}

/// What a plugin that's on reads: its sessions and projects, your profile
/// (its email unless you hide emails), and files and blocks shown to it.
/// The open chat's messages only go to a plugin whose manifest names
/// "messages.read" (`reads_messages`): it asks nothing, but spares Zeron
/// passing every streamed message to plugins that never read them.
pub fn published(reads_messages: bool, sources: &Sources, list: &Value) -> Value {
    let rest = super::json_value(&Json::Object(beside_sessions(reads_messages, sources)));
    let (sessions, projects) = session_records(list);
    let Value::Map(fields) = &rest else { return rest };
    let mut fields: Vec<Field> = fields.to_vec();
    fields.push(("sessions", sessions).into());
    fields.push(("projects", projects).into());
    Value::record(fields)
}

pub fn records(reads_messages: bool, sources: &Sources) -> Json {
    let mut out = beside_sessions(reads_messages, sources);
    let (sessions, projects) = session_records(&super::json_value(&sources.sessions));
    out.insert("sessions".into(), super::value_json(&sessions));
    out.insert("projects".into(), super::value_json(&projects));
    Json::Object(out)
}

fn beside_sessions(reads_messages: bool, sources: &Sources) -> Map<String, Json> {
    let mut out = Map::new();
    if reads_messages {
        let mut messages = Map::new();
        for message in sources.messages.as_array().into_iter().flatten() {
            if let Some(id) = message["id"].as_str() {
                messages.insert(id.to_string(), pick(message, &["role", "text"]));
            }
        }
        out.insert("messages".into(), Json::Object(messages));
    }
    let mut profile = Map::new();
    if let Json::Object(fields) = pick(&sources.profile, &["id", "name", "username", "avatar"]) {
        profile.extend(fields);
    }
    if !sources.hide_emails
        && let Some(email) = sources.profile["email"].as_str()
    {
        profile.insert("email".into(), json!(email));
    }
    out.insert("profile".into(), Json::Object(profile));
    out.insert("files_read".into(), json!(true));
    out.insert("blocks_read".into(), json!(true));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources(hide: bool) -> Sources {
        Sources {
            sessions: json!({
                "chats": [{ "id": "s1", "title": "Fix the build", "status": "working", "project": "p1", "device": "d1", "updated": 5, "cwd": "/secret/path/.worktrees/fix", "branch": "fix/build" }],
                "here": "d1",
                "projects": [{ "id": "p1", "path": "/secret/path", "name": "Atlas", "device": "d1", "repository": "commit:abc", "created": 7, "icon": { "emoji": "🚀", "hue": "teal" } }],
            }),
            messages: json!([{ "id": "m1", "role": "user", "text": "hello", "attachments": [] }]),
            profile: json!({ "id": "u1", "name": "Ada", "username": "ada", "email": "ada@example.com" }),
            hide_emails: hide,
        }
    }

    #[test]
    fn what_a_plugin_is_given_is_the_same_made_directly() {
        let s = sources(false);
        let list = crate::plugins::json_value(&s.sessions);
        let live = Sources { sessions: Json::Null, ..s.clone() };
        for reads in [false, true] {
            let direct = crate::plugins::value_json(&published(reads, &live, &list));
            assert_eq!(direct, records(reads, &s), "{reads}");
        }
    }

    #[test]
    fn a_plugin_reads_what_the_window_shows_asking_nothing() {
        let r = records(false, &sources(false));
        assert_eq!(
            r["sessions"]["s1"],
            json!({ "title": "Fix the build", "status": "working", "project": "p1", "device": "d1", "updated": 5, "branch": "fix/build", "worktree": true, "cwd": "/secret/path/.worktrees/fix" })
        );
        assert_eq!(
            r["projects"]["p1"],
            json!({ "name": "Atlas", "device": "d1", "icon": { "emoji": "🚀", "hue": "teal" }, "path": "/secret/path", "repository": "commit:abc", "created": 7, "here": true })
        );
        assert_eq!(r["profile"], json!({ "id": "u1", "name": "Ada", "username": "ada", "email": "ada@example.com" }));
        assert_eq!((&r["files_read"], &r["blocks_read"]), (&json!(true), &json!(true)));
        assert!(r.get("messages").is_none(), "messages only to a plugin that reads them");
        let r = records(true, &sources(false));
        assert_eq!(r["messages"]["m1"], json!({ "role": "user", "text": "hello" }));
    }

    #[test]
    fn hiding_emails_hides_them_from_plugins_too() {
        let hidden = records(false, &sources(true));
        assert!(hidden["profile"].get("email").is_none());
        assert_eq!(hidden["profile"]["name"], "Ada");
    }
}
