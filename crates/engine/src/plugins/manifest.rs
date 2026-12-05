use std::collections::BTreeMap;

use serde::Serialize;

pub const MANIFEST_FILE: &str = "zeron-plugin.json";

pub const RESERVED_IDS: &[&str] = &["templates", "zeron", "app"];

pub const RESERVED_ID_ERROR: &str = "Zeron already uses that name";

pub fn check_id(id: &str) -> Result<(), String> {
    let bytes = id.as_bytes();
    let valid = (2..=40).contains(&bytes.len())
        && matches!(bytes[0], b'a'..=b'z' | b'0'..=b'9')
        && bytes[1..]
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'));
    if !valid {
        return Err(format!(
            "\"{id}\" can't be a plugin's id: use 2 to 40 lowercase letters, digits and dashes, starting with a letter or digit"
        ));
    }
    if RESERVED_IDS.contains(&id) {
        return Err(RESERVED_ID_ERROR.into());
    }
    Ok(())
}

pub fn valid_service_path(path: &str) -> bool {
    path.ends_with(".luau")
        && !path.starts_with('/')
        && !path.contains('\\')
        && path
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.'))
}

pub fn change_target_problem(target: &str) -> Option<String> {
    let refuse = |why: &str| Some(format!("It can't change \"{target}\": {why}"));
    if target.len() > 200 || target.chars().any(char::is_control) {
        return refuse("a selector is one short line");
    }
    if target.trim_start().starts_with('@') {
        return refuse("\"ui.change\" names parts of the screen, not modules (that's \"ui.replace\")");
    }
    for piece in target.split(">>") {
        let mut rest = piece.trim();
        if rest.is_empty() {
            return refuse("it isn't a selector (#id, .class, hook:name, role:name or \"name\")");
        }
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix('"') {
                let Some(end) = after.find('"') else {
                    return refuse("an unclosed quote");
                };
                rest = after[end + 1..].trim_start();
                continue;
            }
            let (class, prefix) = match rest {
                r if r.starts_with('.') => (true, 1),
                r if r.starts_with('#') => (false, 1),
                r if r.starts_with("hook:") || r.starts_with("role:") => (false, 5),
                _ => (false, 0),
            };
            let name_end = rest[prefix..]
                .find(|c: char| c.is_whitespace() || (class && c == '.'))
                .map_or(rest.len(), |at| at + prefix);
            let name = &rest[prefix..name_end];
            rest = rest[name_end..].trim_start();
            if name.is_empty() || name.contains(['@', '*', '[', ']', '~', '"', '#']) || name == "row" {
                return refuse("it isn't a selector (#id, .class, hook:name, role:name or \"name\")");
            }
            if class && name.starts_with("plugin-") {
                return refuse("plugins' tabs, pages and badges are their own and Zeron's");
            }
        }
    }
    None
}

pub fn valid_tool_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=41).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
        && !name.contains("__")
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct UiSpec {
    pub change: Vec<String>,
    pub replace: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct McpSpec {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SignatureSpec {
    pub key: String,
    pub files: BTreeMap<String, String>,
    pub sig: String,
}

#[derive(Debug, Clone)]
pub struct Manifest {
    pub raw: serde_json::Value,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub entry: String,
    pub author: Option<String>,
    /// What it asks of you: of "internet", "files" and "programs", sorted.
    /// Older names in its manifest map onto these (see
    /// `zeron_plugin_guard::permissions`); an MCP server or a service runs
    /// programs.
    pub permissions: Vec<String>,
    /// It names "messages.read": the open chat's messages come in its records.
    /// That asks nothing; it saves every other plugin the work.
    pub reads_messages: bool,
    pub ui: UiSpec,
    pub tools: Vec<ToolSpec>,
    pub mcp: Option<McpSpec>,
    pub service: Option<String>,
    pub signature: Option<Result<SignatureSpec, ()>>,
    problem: Option<String>,
}

fn string_list(value: Option<&serde_json::Value>, what: &str) -> Result<Vec<String>, String> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(Vec::new()),
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("Its {what} must be a list of text"))
            })
            .collect(),
        Some(_) => Err(format!("Its {what} must be a list of text")),
    }
}

fn parse_signature(value: &serde_json::Value) -> Result<SignatureSpec, ()> {
    let object = value.as_object().ok_or(())?;
    let key = object.get("key").and_then(|v| v.as_str()).ok_or(())?;
    let sig = object.get("sig").and_then(|v| v.as_str()).ok_or(())?;
    let files = object
        .get("files")
        .and_then(|v| v.as_object())
        .ok_or(())?
        .iter()
        .map(|(path, hash)| {
            hash.as_str()
                .map(|h| (path.clone(), h.to_owned()))
                .ok_or(())
        })
        .collect::<Result<BTreeMap<_, _>, ()>>()?;
    Ok(SignatureSpec {
        key: key.to_owned(),
        files,
        sig: sig.to_owned(),
    })
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let raw: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|_| "Its zeron-plugin.json isn't valid JSON".to_string())?;
        Self::from_value(raw)
    }

    pub fn from_value(raw: serde_json::Value) -> Result<Self, String> {
        let Some(object) = raw.as_object() else {
            return Err("Its zeron-plugin.json isn't a JSON object".into());
        };
        let mut problems: Vec<String> = Vec::new();
        let text = |key: &str, problems: &mut Vec<String>, required: bool| -> String {
            match object.get(key) {
                Some(serde_json::Value::String(s)) if !s.trim().is_empty() || !required => {
                    s.clone()
                }
                None | Some(serde_json::Value::Null) if !required => String::new(),
                _ => {
                    problems.push(if required {
                        format!("Its manifest is missing \"{key}\"")
                    } else {
                        format!("Its \"{key}\" must be text")
                    });
                    String::new()
                }
            }
        };
        let id = text("id", &mut problems, true);
        let name = text("name", &mut problems, true);
        let version = text("version", &mut problems, true);
        let entry = text("entry", &mut problems, true);
        let description = text("description", &mut problems, false);
        let author = object
            .get("author")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let permissions =
            string_list(object.get("permissions"), "permissions").unwrap_or_else(|e| {
                problems.push(e);
                Vec::new()
            });
        let ui = match object.get("ui") {
            None | Some(serde_json::Value::Null) => UiSpec::default(),
            Some(serde_json::Value::Object(ui)) => UiSpec {
                change: string_list(ui.get("change"), "ui.change").unwrap_or_else(|e| {
                    problems.push(e);
                    Vec::new()
                }),
                replace: string_list(ui.get("replace"), "ui.replace").unwrap_or_else(|e| {
                    problems.push(e);
                    Vec::new()
                }),
            },
            Some(_) => {
                problems.push("Its \"ui\" must be an object".into());
                UiSpec::default()
            }
        };
        let tools = match object.get("tools") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(serde_json::Value::Array(items)) => items
                .iter()
                .filter_map(|item| {
                    let tool = item.as_object();
                    let name = tool.and_then(|t| t.get("name")).and_then(|v| v.as_str());
                    match (tool, name) {
                        (Some(tool), Some(name)) => Some(ToolSpec {
                            name: name.to_owned(),
                            description: tool
                                .get("description")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_owned(),
                            input: tool
                                .get("input")
                                .cloned()
                                .unwrap_or_else(|| serde_json::json!({ "type": "object" })),
                        }),
                        _ => {
                            problems.push("Each of its tools needs a \"name\"".into());
                            None
                        }
                    }
                })
                .collect(),
            Some(_) => {
                problems.push("Its \"tools\" must be a list".into());
                Vec::new()
            }
        };
        let mcp = match object.get("mcp") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Object(mcp)) => {
                match mcp.get("command").and_then(|v| v.as_str()) {
                    Some(command) if !command.trim().is_empty() => Some(McpSpec {
                        command: command.to_owned(),
                        args: string_list(mcp.get("args"), "mcp.args").unwrap_or_else(|e| {
                            problems.push(e);
                            Vec::new()
                        }),
                        env: mcp
                            .get("env")
                            .and_then(|v| v.as_object())
                            .map(|env| {
                                env.iter()
                                    .filter_map(|(k, v)| {
                                        v.as_str().map(|v| (k.clone(), v.to_owned()))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    }),
                    _ => {
                        problems.push("Its \"mcp\" needs a \"command\"".into());
                        None
                    }
                }
            }
            Some(_) => {
                problems.push("Its \"mcp\" must be an object".into());
                None
            }
        };
        let service = match object.get("service") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(path)) => Some(path.clone()),
            Some(_) => {
                problems.push("Its \"service\" must be the path of a .luau file in it".into());
                None
            }
        };
        let signature = object.get("signature").map(parse_signature);
        let unknown = permissions.iter().find(|p| !zeron_plugin_guard::permissions::known(p)).cloned();
        let reads_messages = permissions.iter().any(|p| p == "messages.read");
        let mut asked = permissions;
        if mcp.is_some() || service.is_some() {
            asked.push(zeron_plugin_guard::permissions::PROGRAMS.to_owned());
        }
        let permissions = zeron_plugin_guard::permissions::mapped(&asked);
        let mut manifest = Manifest {
            raw: raw.clone(),
            id,
            name,
            version,
            description,
            entry,
            author,
            permissions,
            reads_messages,
            ui,
            tools,
            mcp,
            service,
            signature,
            problem: None,
        };
        let unknown = unknown.map(|name| format!("It asks for \"{name}\", which isn't a permission Zeron knows"));
        manifest.problem = problems.into_iter().next().or(unknown).or_else(|| manifest.rules());
        Ok(manifest)
    }

    fn rules(&self) -> Option<String> {
        if let Some(path) = self.service.as_ref().filter(|path| !valid_service_path(path)) {
            return Some(format!(
                "Its service \"{path}\" must be a .luau file inside it, by a relative path"
            ));
        }
        if let Some(problem) = self.ui.change.iter().find_map(|t| change_target_problem(t)) {
            return Some(problem);
        }
        for screen in &self.ui.replace {
            if !screen.starts_with("@app/screens/") {
                return Some(format!(
                    "It can only replace Zeron's screens, not \"{screen}\""
                ));
            }
            let protected = ["@app/screens/plugins", "@app/screens/shell/settings"];
            if protected
                .iter()
                .any(|p| screen == p || screen.starts_with(&format!("{p}/")))
            {
                return Some(format!("\"{screen}\" can't be replaced by a plugin"));
            }
        }
        if let Some(tool) = self.tools.iter().find(|t| !valid_tool_name(&t.name)) {
            return Some(format!(
                "Its tool \"{}\" needs a name of lowercase letters, digits and underscores",
                tool.name
            ));
        }
        None
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub fn unsigned_value(&self) -> serde_json::Value {
        let mut value = self.raw.clone();
        if let Some(object) = value.as_object_mut() {
            object.remove("signature");
        }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(value: serde_json::Value) -> Option<String> {
        Manifest::from_value(value)
            .unwrap()
            .problem()
            .map(str::to_owned)
    }

    fn base() -> serde_json::Value {
        serde_json::json!({ "id": "focus", "name": "Focus", "version": "1.0.0", "entry": "init.luau" })
    }

    #[test]
    fn plugins_manifest_old_permissions_map_to_the_three() {
        let asks = |permissions: serde_json::Value, extra: serde_json::Value| {
            let mut m = base();
            m["permissions"] = permissions;
            for (k, v) in extra.as_object().unwrap() {
                m[k] = v.clone();
            }
            let m = Manifest::from_value(m).unwrap();
            assert_eq!(m.problem(), None);
            m.permissions
        };
        let none = serde_json::json!({});
        let git = serde_json::json!(["ui.add", "sessions.read", "files.read", "panel.tabs", "service", "commands", "clipboard", "compose"]);
        assert_eq!(asks(git, serde_json::json!({ "commands": ["git"], "service": "service.luau" })), ["files", "programs"]);
        let github = serde_json::json!(["ui.add", "navigate", "links.open", "pages.add", "notifications", "network", "github", "commands"]);
        assert_eq!(asks(github, serde_json::json!({ "commands": ["gh", "git"], "network": { "hosts": ["api.github.com"] } })), ["internet", "programs"]);
        assert_eq!(asks(serde_json::json!(["web", "github.write", "files"]), none.clone()), ["files", "internet"]);
        assert_eq!(asks(serde_json::json!(["native"]), serde_json::json!({ "mcp": { "command": "gh" } })), ["programs"]);
        let ignored = serde_json::json!(["ui.change", "ui.replace", "profile.read", "messages.read", "account.email", "draft", "clipboard", "windows",
            "scene3d", "tools", "devices", "usage.read", "accounts.read", "accounts.switch", "accounts.pin", "models.read", "models.set", "messages.send"]);
        assert!(asks(ignored, none.clone()).is_empty());
        assert_eq!(asks(serde_json::json!(["internet", "files", "programs", "programs"]), none.clone()), ["files", "internet", "programs"]);
    }

    #[test]
    fn plugins_manifest_lists_no_longer_need_their_permission() {
        let ok = |extra: serde_json::Value| {
            let mut m = base();
            for (k, v) in extra.as_object().unwrap() {
                m[k] = v.clone();
            }
            let m = Manifest::from_value(m).unwrap();
            assert_eq!(m.problem(), None, "{extra}");
            m.permissions
        };
        assert!(ok(serde_json::json!({ "commands": ["gh", "/usr/bin/x", ""] })).is_empty(), "a program list limits nothing and asks nothing");
        assert!(ok(serde_json::json!({ "network": { "hosts": ["api.example.com", "*"] }, "permissions": [] })).is_empty());
        assert!(ok(serde_json::json!({ "tools": [{ "name": "count" }] })).is_empty());
        assert!(ok(serde_json::json!({ "ui": { "change": ["#sidebar"], "replace": ["@app/screens/sidebar"] } })).is_empty());
        assert_eq!(ok(serde_json::json!({ "service": "service.luau" })), ["programs"], "a service runs programs");
        assert_eq!(ok(serde_json::json!({ "mcp": { "command": "./bin/x" } })), ["programs"], "so does an MCP server");
        let messages = Manifest::from_value(with("permissions", serde_json::json!(["messages.read"]))).unwrap();
        assert!(messages.reads_messages && messages.permissions.is_empty());
    }

    fn with(key: &str, value: serde_json::Value) -> serde_json::Value {
        let mut manifest = base();
        manifest[key] = value;
        manifest
    }

    #[test]
    fn plugins_manifest_change_names_elements_never_modules() {
        let change = |target: &str| {
            let mut m = with("ui", serde_json::json!({ "change": [target] }));
            m["permissions"] = serde_json::json!(["ui.change"]);
            problem(m)
        };
        for good in [
            "#chat-composer",
            ".session-row",
            "hook:sidebar.sessions",
            "role:toolbar",
            "\"Send\"",
            "#sidebar >> .session-row",
            "titlebar-actions",
        ] {
            assert_eq!(change(good), None, "{good}");
        }
        for bad in [
            "@app/screens/plugins/state",
            " @app/screens/shell/settings",
            "@1",
            "*",
            "",
            "#a >> ",
            ".row[2]",
            "~\"Allow\"",
            "#x >> @app/screens/chat",
            ".plugin-tab.plugin-github",
            ".plugin-unverified",
            "\"open",
        ] {
            assert!(change(bad).is_some(), "{bad:?}");
        }
    }

    #[test]
    fn plugins_manifest_minimal_is_fine() {
        assert_eq!(problem(base()), None);
        let manifest = Manifest::from_value(base()).unwrap();
        assert_eq!(manifest.description, "");
        assert!(manifest.permissions.is_empty());
        assert!(manifest.signature.is_none());
    }

    #[test]
    fn plugins_manifest_broken_rules() {
        assert!(
            problem(serde_json::json!({ "id": "focus", "name": "F", "version": "1" })).is_some(),
            "no entry"
        );
        assert!(problem(with("permissions", serde_json::json!(["root"]))).unwrap().contains("\"root\""));
        assert!(problem(with("service", serde_json::json!("../service.luau"))).is_some());
        assert!(problem(with("ui", serde_json::json!({ "change": ["*"] }))).is_some());
        let replace = |screen: &str| {
            let mut m = with("ui", serde_json::json!({ "replace": [screen] }));
            m["permissions"] = serde_json::json!(["ui.replace"]);
            problem(m)
        };
        assert!(replace("@app/ds/button").is_some());
        assert!(replace("@app/screens/plugins").is_some());
        assert!(replace("@app/screens/plugins/review").is_some());
        assert!(replace("@app/screens/shell/settings").is_some());
        assert_eq!(replace("@app/screens/sidebar"), None);
        let mut tools = with("tools", serde_json::json!([{ "name": "Count" }]));
        assert!(problem(tools.clone()).is_some(), "bad tool name");
        tools["tools"] = serde_json::json!([{ "name": "count_words" }]);
        assert_eq!(problem(tools), None);
    }

    #[test]
    fn plugins_ids() {
        assert!(check_id("focus").is_ok());
        assert!(check_id("compact-sidebar").is_ok());
        assert!(check_id("0x").is_ok());
        assert!(check_id("a").is_err());
        assert!(check_id("-a").is_err());
        assert!(check_id("Focus").is_err());
        assert!(check_id(&"a".repeat(41)).is_err());
        assert_eq!(check_id("zeron").unwrap_err(), RESERVED_ID_ERROR);
        assert_eq!(check_id("app").unwrap_err(), RESERVED_ID_ERROR);
        assert_eq!(check_id("templates").unwrap_err(), RESERVED_ID_ERROR);
        assert!(valid_tool_name("count_words"));
        assert!(!valid_tool_name("_x"));
        assert!(!valid_tool_name(&format!("a{}", "b".repeat(41))));
        assert!(!valid_tool_name("b__c"));
        assert_ne!(crate::plugins::mcp_name("a--b", "c"), crate::plugins::mcp_name("a", "b_c"));
    }
}
