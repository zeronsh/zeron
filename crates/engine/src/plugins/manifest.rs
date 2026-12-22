use std::collections::BTreeMap;

use serde::Serialize;

pub const MANIFEST_FILE: &str = "zeron-plugin.json";

pub const KNOWN_PERMISSIONS: &[&str] = &[
    "ui.add",
    "ui.change",
    "ui.replace",
    "profile.read",
    "sessions.read",
    "messages.read",
    "account.email",
    "files.read",
    // A service writing files in its Documents folder or a chat's or
    // project's (`zeron.write_file`, service/files.rs).
    "files.write",
    "panel.tabs",
    "pages.add",
    "github",
    "github.write",
    "links.open",
    "notifications",
    "navigate",
    "compose",
    "draft",
    "network",
    "clipboard",
    "files",
    "web",
    "windows",
    "fonts",
    "scene3d",
    "tools",
    "devices",
    "native",
    "commands",
    "service",
    "eval",
    "usage.read",
    "accounts.read",
    "accounts.switch",
    "accounts.pin",
    "models.read",
    "models.set",
    "messages.send",
];

pub const MAX_SERVICE_MEMORY_MB: u32 = 512;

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

pub fn valid_command(name: &str) -> bool {
    zeron_plugin_guard::commands::valid_name(name)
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct SwitchSpec {
    pub default_off: bool,
    pub account: bool,
}

impl SwitchSpec {
    fn parse(value: Option<&serde_json::Value>) -> Result<Self, String> {
        let object = match value {
            None | Some(serde_json::Value::Null) => return Ok(Self::default()),
            Some(serde_json::Value::Object(object)) => object,
            Some(_) => return Err("Its \"switch\" must be an object".into()),
        };
        let pick = |key: &str, values: [&str; 2]| -> Result<bool, String> {
            match object.get(key) {
                None | Some(serde_json::Value::Null) => Ok(false),
                Some(serde_json::Value::String(value)) if value == values[0] => Ok(false),
                Some(serde_json::Value::String(value)) if value == values[1] => Ok(true),
                Some(_) => Err(format!(
                    "Its \"switch.{key}\" must be \"{}\" or \"{}\"",
                    values[0], values[1]
                )),
            }
        };
        Ok(Self {
            default_off: pick("default", ["on", "off"])?,
            account: pick("scope", ["device", "account"])?,
        })
    }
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
    pub permissions: Vec<String>,
    pub ui: UiSpec,
    pub tools: Vec<ToolSpec>,
    pub mcp: Option<McpSpec>,
    pub commands: Vec<String>,
    pub service: Option<String>,
    pub network_hosts: Vec<String>,
    pub switch: SwitchSpec,
    pub memory_mb: Option<u32>,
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
        let commands = string_list(object.get("commands"), "\"commands\"").unwrap_or_else(|e| {
            problems.push(e);
            Vec::new()
        });
        let service = match object.get("service") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(path)) => Some(path.clone()),
            Some(_) => {
                problems.push("Its \"service\" must be the path of a .luau file in it".into());
                None
            }
        };
        let network_hosts = match object.get("network") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(serde_json::Value::Object(network)) => {
                string_list(network.get("hosts"), "network.hosts").unwrap_or_else(|e| {
                    problems.push(e);
                    Vec::new()
                })
            }
            Some(_) => {
                problems.push("Its \"network\" must be an object (\"hosts\": [\"api.example.com\"])".into());
                Vec::new()
            }
        };
        let switch = SwitchSpec::parse(object.get("switch")).unwrap_or_else(|e| {
            problems.push(e);
            SwitchSpec::default()
        });
        let memory_mb = match object.get("limits") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Object(limits)) => match limits.get("memory_mb") {
                None | Some(serde_json::Value::Null) => None,
                Some(mb) => match mb.as_u64() {
                    Some(mb) if (1..=u64::from(MAX_SERVICE_MEMORY_MB)).contains(&mb) => {
                        Some(mb as u32)
                    }
                    _ => {
                        problems.push(format!(
                            "Its \"limits.memory_mb\" must be a whole number from 1 to {MAX_SERVICE_MEMORY_MB}"
                        ));
                        None
                    }
                },
            },
            Some(_) => {
                problems.push("Its \"limits\" must be an object (\"memory_mb\": 256)".into());
                None
            }
        };
        let signature = object.get("signature").map(parse_signature);
        let mut manifest = Manifest {
            raw: raw.clone(),
            id,
            name,
            version,
            description,
            entry,
            author,
            permissions,
            ui,
            tools,
            mcp,
            commands,
            service,
            network_hosts,
            switch,
            memory_mb,
            signature,
            problem: None,
        };
        manifest.problem = problems.into_iter().next().or_else(|| manifest.rules());
        Ok(manifest)
    }

    fn rules(&self) -> Option<String> {
        if let Some(unknown) = self
            .permissions
            .iter()
            .find(|p| !KNOWN_PERMISSIONS.contains(&p.as_str()))
        {
            return Some(format!(
                "It asks for \"{unknown}\", which isn't a permission Zeron knows"
            ));
        }
        let asks = |p: &str| self.permissions.iter().any(|have| have == p);
        if !self.network_hosts.is_empty() && !asks("network") {
            return Some("It names hosts to reach but doesn't ask for \"network\"".into());
        }
        if let Err(problem) = zeron_plugin_guard::net::Policy::new(&self.network_hosts) {
            return Some(problem);
        }
        if !self.tools.is_empty() && !asks("tools") {
            return Some("It lists tools but doesn't ask for the \"tools\" permission".into());
        }
        if self.mcp.is_some() && !asks("native") {
            return Some(
                "It has an MCP server but doesn't ask for the \"native\" permission".into(),
            );
        }
        if !self.commands.is_empty() && !asks("commands") {
            return Some("It names programs to run but doesn't ask for \"commands\"".into());
        }
        if asks("commands") && self.commands.is_empty() {
            return Some("It asks for \"commands\" but names no program to run".into());
        }
        if let Some(bad) = self.commands.iter().find(|c| !valid_command(c)) {
            return Some(format!("\"{bad}\" isn't a program's name: name it as it's found on the PATH"));
        }
        match &self.service {
            Some(_) if !asks("service") => {
                return Some("It has a service but doesn't ask for \"service\"".into());
            }
            None if asks("service") => {
                return Some("It asks for \"service\" but has none (\"service\": \"service.luau\")".into());
            }
            Some(path) if !valid_service_path(path) => {
                return Some(format!(
                    "Its service \"{path}\" must be a .luau file inside it, by a relative path"
                ));
            }
            _ => {}
        }
        if self.memory_mb.is_some() && self.service.is_none() {
            return Some(
                "It asks for service memory (\"limits.memory_mb\") but has no service".into(),
            );
        }
        if asks("eval") && self.service.is_none() {
            return Some("It asks for \"eval\" but has no service to run scripts in".into());
        }
        if !self.ui.change.is_empty() && !asks("ui.change") {
            return Some("It changes parts of Zeron but doesn't ask for \"ui.change\"".into());
        }
        if let Some(problem) = self.ui.change.iter().find_map(|t| change_target_problem(t)) {
            return Some(problem);
        }
        if !self.ui.replace.is_empty() && !asks("ui.replace") {
            return Some("It replaces screens but doesn't ask for \"ui.replace\"".into());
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

    pub fn asks(&self, permission: &str) -> bool {
        self.permissions.iter().any(|p| p == permission)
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
    fn a_plugin_runs_only_the_programs_it_names_with_the_permission() {
        let with = |permissions: serde_json::Value, commands: serde_json::Value| {
            let mut m = base();
            m["permissions"] = permissions;
            if !commands.is_null() {
                m["commands"] = commands;
            }
            m
        };
        let ok = Manifest::from_value(with(serde_json::json!(["commands"]), serde_json::json!(["gh", "git"]))).unwrap();
        assert_eq!((ok.problem(), ok.commands.clone()), (None, vec!["gh".to_string(), "git".to_string()]));
        assert!(problem(with(serde_json::json!([]), serde_json::json!(["gh"]))).unwrap().contains("doesn't ask for \"commands\""));
        assert!(problem(with(serde_json::json!(["commands"]), serde_json::Value::Null)).unwrap().contains("names no program"));
        for bad in ["/usr/bin/gh", "../gh", "gh git", "", "-rf"] {
            assert!(problem(with(serde_json::json!(["commands"]), serde_json::json!([bad]))).is_some(), "{bad}");
        }
    }

    #[test]
    fn a_plugin_may_ask_for_fonts() {
        assert_eq!(problem(with("permissions", serde_json::json!(["fonts"]))), None);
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
    fn plugins_manifest_a_service_may_ask_for_more_memory_up_to_the_cap() {
        let limits = |limits: serde_json::Value| {
            let mut m = with("limits", limits);
            m["permissions"] = serde_json::json!(["service"]);
            m["service"] = serde_json::json!("service.luau");
            Manifest::from_value(m).unwrap()
        };
        let none = limits(serde_json::Value::Null);
        assert_eq!((none.problem(), none.memory_mb), (None, None), "not asked: the default");
        let asked = limits(serde_json::json!({ "memory_mb": 256 }));
        assert_eq!((asked.problem(), asked.memory_mb), (None, Some(256)));
        let most = limits(serde_json::json!({ "memory_mb": MAX_SERVICE_MEMORY_MB }));
        assert_eq!((most.problem(), most.memory_mb), (None, Some(MAX_SERVICE_MEMORY_MB)));
        // Past the cap is refused, never cut down to it.
        for bad in [serde_json::json!(513), serde_json::json!(0), serde_json::json!(-1), serde_json::json!(256.5), serde_json::json!("256")] {
            let m = limits(serde_json::json!({ "memory_mb": bad }));
            assert!(m.problem().unwrap().contains("limits.memory_mb"), "{bad}");
            assert_eq!(m.memory_mb, None);
        }
        assert!(limits(serde_json::json!(256)).problem().is_some(), "not an object");
        let no_service = with("limits", serde_json::json!({ "memory_mb": 256 }));
        assert!(problem(no_service).unwrap().contains("has no service"));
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
        assert!(problem(with("permissions", serde_json::json!(["root"]))).is_some());
        assert!(problem(with("tools", serde_json::json!([{ "name": "count" }]))).is_some());
        assert!(problem(with("mcp", serde_json::json!({ "command": "./bin/x" }))).is_some());
        let mut ui = with("ui", serde_json::json!({ "change": ["hook:sidebar"] }));
        assert!(problem(ui.clone()).is_some());
        ui["permissions"] = serde_json::json!(["ui.change"]);
        assert_eq!(problem(ui), None);
        // Scripts run in a service: "eval" without one is broken.
        let mut eval = with("permissions", serde_json::json!(["eval"]));
        assert!(problem(eval.clone()).is_some());
        eval["permissions"] = serde_json::json!(["service", "eval"]);
        eval["service"] = serde_json::json!("service.luau");
        assert_eq!(problem(eval), None);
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
        assert!(replace("@app/screens/sidebar").is_none());
        let mut ui = with(
            "ui",
            serde_json::json!({ "replace": ["@app/screens/sidebar"] }),
        );
        assert!(problem(ui.clone()).is_some(), "replace without ui.replace");
        ui["permissions"] = serde_json::json!(["ui.replace"]);
        assert_eq!(problem(ui), None);
        let mut tools = with("tools", serde_json::json!([{ "name": "Count" }]));
        tools["permissions"] = serde_json::json!(["tools"]);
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

    #[test]
    fn plugins_manifest_switch_says_its_default_and_scope() {
        let read = |value: serde_json::Value| Manifest::from_value(with("switch", value)).unwrap();
        assert_eq!(Manifest::from_value(base()).unwrap().switch, SwitchSpec::default());
        assert_eq!(
            read(serde_json::json!({ "default": "off", "scope": "account" })).switch,
            SwitchSpec { default_off: true, account: true }
        );
        assert_eq!(read(serde_json::json!({ "default": "on", "scope": "device" })).switch, SwitchSpec::default());
        assert_eq!(read(serde_json::json!({ "default": "off" })).switch, SwitchSpec { default_off: true, account: false });
        assert_eq!(read(serde_json::json!({})).problem(), None);
        for bad in [
            serde_json::json!("off"),
            serde_json::json!({ "default": false }),
            serde_json::json!({ "scope": "everywhere" }),
        ] {
            assert!(read(bad.clone()).problem().is_some_and(|p| p.contains("switch")), "{bad}");
        }
    }

    /// What the app ships in `plugins-builtin/` reads with no problem, and
    /// Orchestrators' switch is the account's, off until it's turned on.
    #[test]
    fn plugins_manifest_shipped_built_ins_read() {
        let shipped = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/zgx/plugins-builtin");
        let mut seen = 0;
        for entry in std::fs::read_dir(&shipped).unwrap() {
            let path = entry.unwrap().path().join("zeron-plugin.json");
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let manifest = Manifest::parse(&bytes).unwrap();
            assert_eq!(manifest.problem(), None, "{}", path.display());
            if manifest.id == "orchestrators" {
                assert_eq!(manifest.switch, SwitchSpec { default_off: true, account: true });
            }
            seen += 1;
        }
        assert!(seen > 0);
    }
}
