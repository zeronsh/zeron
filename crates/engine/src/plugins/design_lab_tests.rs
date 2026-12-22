//! Engine-level integration test for the Design plugin (Vu Design lab).
//!
//! It drives the real plugin through the real engine: `Plugins::dispatch`
//! scans it, `SIGN_PLUGIN` signs it with a key made for this test, the
//! consent window's review is minted and `DECIDE_PLUGIN` approves it, then the
//! plugin's own Luau service boots in the engine's VM and answers
//! `CALL_PLUGIN_TOOL` (design_library, design_guide, design_execute,
//! design_state) and `CALL_PLUGIN_SERVICE` (designs, tabs, undo, redo,
//! history, export, delete). No window, no real profile: the data dir, the
//! signing key, the approvals and every Design live in a temp dir that is
//! dropped at the end. The source plugin folder is copied, never written.
//!
//! Ignored by default; it needs the plugin to test:
//!
//! ```text
//! DESIGN_LAB_PLUGIN=/abs/path/to/generated/plugin \
//!   cargo test -p zeron-engine --lib plugins::design_lab_tests -- --ignored --nocapture --test-threads=1
//! ```
include!("../../../../design-lab/saved_names.rs");

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;

const ENV: &str = "DESIGN_LAB_PLUGIN";
/// The first service call boots ~20k lines of Luau and the fonts: generous.
const BOOT_TIMEOUT_SECS: u64 = 120;
const CHAT: &str = "design-lab-chat-1";
const OTHER_CHAT: &str = "design-lab-chat-2";
/// Library and topic-guide calls: kept apart so CHAT's first design_execute
/// still carries the core guide.
const LIBRARY_CHAT: &str = "design-lab-library";

// ── fixture ─────────────────────────────────────────────────────────────────

struct Lab {
    /// The whole profile: data dir, plugins dir, key, approvals, Designs.
    dir: tempfile::TempDir,
    plugins: Plugins,
    id: String,
    source: PathBuf,
    source_manifest: Vec<u8>,
}

fn plugin_source() -> PathBuf {
    let raw = std::env::var(ENV).unwrap_or_else(|_| {
        panic!("{ENV} is not set: point it at the generated Design plugin folder (absolute path)")
    });
    let path = PathBuf::from(raw.trim());
    assert!(
        path.is_absolute(),
        "{ENV} must be an absolute path, got {}",
        path.display()
    );
    assert!(
        path.join(MANIFEST_FILE).is_file(),
        "{ENV}={} has no {MANIFEST_FILE}",
        path.display()
    );
    path
}

/// Copies a plugin folder: regular files and folders only, no dotfiles (VCS,
/// editor and OS litter), no symlinks (the engine refuses them anyway).
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let kind = entry.file_type().unwrap();
        let (src, dst) = (entry.path(), to.join(&name));
        if kind.is_dir() {
            copy_tree(&src, &dst);
        } else if kind.is_file() {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

async fn call(plugins: &Plugins, method: &str, params: Value) -> Value {
    let params = super::authority_tests::as_consent_window(plugins, method, params).await;
    match plugins.dispatch(method, params).await {
        Ok(RpcReply::Value(value)) => value,
        Ok(RpcReply::Stream(_)) => panic!("{method} streamed"),
        Err(error) => json!({ "rpc_error": error.to_string() }),
    }
}

/// Installs a copy of the plugin into a fresh temp profile and signs it with
/// that profile's own key (whatever signature it shipped with is dropped: a
/// plugin signed by someone else can't be made yours). `approve` also allows
/// it, as the person would in the consent window.
async fn lab(approve: bool) -> Lab {
    let source = plugin_source();
    let source_manifest = std::fs::read(source.join(MANIFEST_FILE)).unwrap();
    let mut doc: Value = serde_json::from_slice(&source_manifest)
        .unwrap_or_else(|e| panic!("{}: not JSON: {e}", source.join(MANIFEST_FILE).display()));
    let id = doc["id"]
        .as_str()
        .expect("the manifest has an id")
        .to_owned();
    manifest::check_id(&id).unwrap_or_else(|e| panic!("manifest id {id:?}: {e}"));
    assert!(
        doc["service"].is_string(),
        "the Design plugin runs a service: {doc}"
    );

    let dir = tempfile::tempdir().unwrap();
    let plugins = Plugins::new(dir.path(), "dev-1");
    std::fs::create_dir_all(plugins.plugins_dir()).unwrap();
    assert!(
        plugins.plugins_dir().starts_with(dir.path()),
        "the plugins folder must be inside the temp profile"
    );
    let to = plugins.plugins_dir().join(&id);
    copy_tree(&source, &to);
    if let Some(obj) = doc.as_object_mut() {
        obj.remove("signature");
    }
    std::fs::write(to.join(MANIFEST_FILE), signing::pretty(&doc)).unwrap();

    let signed = call(&plugins, methods::SIGN_PLUGIN, json!({ "id": id })).await;
    assert!(signed.get("rpc_error").is_none(), "signing: {signed}");
    assert_eq!(signed["id"], json!(id), "{signed}");
    let lab = Lab {
        dir,
        plugins,
        id,
        source,
        source_manifest,
    };
    if approve {
        lab.approve(&signed["hash"]).await;
    }
    lab
}

impl Lab {
    async fn approve(&self, hash: &Value) {
        let decided = call(
            &self.plugins,
            methods::DECIDE_PLUGIN,
            json!({ "id": self.id, "allow": true, "hash": hash }),
        )
        .await;
        assert_eq!(decided["status"], "on", "approving: {decided}");
    }

    async fn item(&self) -> Value {
        let list = call(&self.plugins, methods::LIST_PLUGINS, json!({})).await;
        list["plugins"]
            .as_array()
            .and_then(|all| all.iter().find(|p| p["id"] == json!(self.id)).cloned())
            .unwrap_or_else(|| panic!("{} isn't listed: {list}", self.id))
    }

    /// The raw reply: `{ ok, value }` or `{ rpc_error }`.
    async fn tool(&self, tool: &str, args: Value, chat: Option<&str>) -> Value {
        let mut params = json!({ "plugin": self.id, "tool": tool, "args": args });
        if let Some(chat) = chat {
            params["chatId"] = json!(chat);
        }
        call(&self.plugins, methods::CALL_PLUGIN_TOOL, params).await
    }

    /// A tool call that must reach the plugin and come back; its value.
    async fn tool_ok(&self, tool: &str, args: Value, chat: Option<&str>) -> Value {
        let reply = self.tool(tool, args.clone(), chat).await;
        assert_eq!(reply["ok"], true, "{tool}({args}): {reply}");
        reply["value"].clone()
    }

    /// The raw service reply: `{ ok, value }` or a refusal `{ ok: false, reason, message }`.
    async fn service(&self, method: &str, args: Value) -> Value {
        call(
            &self.plugins,
            methods::CALL_PLUGIN_SERVICE,
            json!({ "plugin": self.id, "method": method, "args": args, "timeout": BOOT_TIMEOUT_SECS }),
        )
        .await
    }

    async fn service_ok(&self, method: &str, args: Value) -> Value {
        let reply = self.service(method, args.clone()).await;
        assert_eq!(reply["ok"], true, "{method}({args}): {reply}");
        reply["value"].clone()
    }

    /// A service call the plugin must refuse; its message.
    async fn service_refused(&self, method: &str, args: Value, words: &str) -> String {
        let reply = self.service(method, args.clone()).await;
        assert_ne!(reply["ok"], true, "{method}({args}) should fail: {reply}");
        assert_eq!(reply["reason"], reason::FAILED, "{method}({args}): {reply}");
        let message = reply["message"].as_str().unwrap_or_default().to_owned();
        assert!(
            message.contains(words),
            "{method}({args}): wanted {words:?} in {reply}"
        );
        message
    }

    /// Boots the service with a long timeout, so tool calls (30 s each) don't
    /// pay for the boot. A fresh profile has no Designs.
    async fn boot(&self) {
        // The plugin VM encodes an empty Luau table as a JSON object.
        let started = std::time::Instant::now();
        let designs = self.service_ok("designs", json!({})).await;
        assert_eq!(
            designs["designs"],
            json!({}),
            "a fresh profile has no Designs: {designs}"
        );
        eprintln!("design service booted in {:?}", started.elapsed());
        let status = call(
            &self.plugins,
            methods::PLUGIN_STATUS,
            json!({ "id": self.id }),
        )
        .await;
        assert_eq!(status["service"]["running"], true, "{status}");
    }

    async fn execute(&self, args: Value, chat: Option<&str>) -> Value {
        self.tool_ok("design_execute", args, chat).await
    }

    /// A design_execute that must succeed: no `error`, the Design it changed.
    async fn execute_ok(&self, args: Value, chat: Option<&str>) -> Value {
        let value = self.execute(args.clone(), chat).await;
        assert!(
            value.get("error").is_none(),
            "design_execute({args}): {value}"
        );
        assert!(
            value["design"]["did"].is_string(),
            "design_execute({args}): {value}"
        );
        value
    }

    /// A design_execute the plugin answers with an error (not an RPC failure).
    async fn execute_err(&self, args: Value, chat: Option<&str>) -> Value {
        let value = self.execute(args.clone(), chat).await;
        assert!(
            value["error"].is_string(),
            "design_execute({args}) should fail: {value}"
        );
        value
    }

    async fn version_of(&self, did: &str) -> i64 {
        let designs = self.service_ok("designs", json!({})).await;
        designs["designs"]
            .as_array()
            .and_then(|all| all.iter().find(|d| d["did"] == json!(did)))
            .and_then(|d| d["version"].as_i64())
            .unwrap_or_else(|| panic!("no Design {did}: {designs}"))
    }

    /// The fill of a node, read back through design_execute (a read only).
    async fn fill_of(&self, did: &str, node: &str) -> String {
        let read = self
            .execute_ok(
                json!({ "did": did, "description": "Read fill", "snippet": format!("return Get({node:?}).fill") }),
                Some(CHAT),
            )
            .await;
        read["returned"]
            .as_str()
            .unwrap_or_else(|| panic!("no fill: {read}"))
            .to_owned()
    }

    fn assert_source_untouched(&self) {
        let now = std::fs::read(self.source.join(MANIFEST_FILE)).unwrap();
        assert!(
            now == self.source_manifest,
            "the source plugin's manifest was changed by the test"
        );
    }
}

fn printed(value: &Value) -> String {
    value["printed"].to_string()
}

fn same_color(a: &str, b: &str) -> bool {
    a.to_ascii_lowercase().starts_with(&b.to_ascii_lowercase())
}

// ── tests ───────────────────────────────────────────────────────────────────

/// Signed but not approved: no tools, its service refuses; approved: both
/// answer; turned off: gone again; unknown tools and methods are refused.
#[tokio::test]
#[ignore = "needs DESIGN_LAB_PLUGIN=/abs/path/to/plugin"]
async fn design_lab_is_gated_by_approval() {
    let lab = lab(false).await;
    let item = lab.item().await;
    assert_eq!(item["status"], "pending", "{item}");
    assert!(
        item["ask"]
            .as_array()
            .is_some_and(|a| a.contains(&json!("service"))),
        "{item}"
    );

    let tools = call(&lab.plugins, methods::LIST_PLUGIN_TOOLS, json!({})).await;
    assert!(
        !tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["plugin"] == json!(lab.id)),
        "an unapproved plugin offers no tools: {tools}"
    );
    let refused = lab.tool("design_guide", json!({}), None).await;
    assert!(
        refused["rpc_error"]
            .as_str()
            .unwrap_or_default()
            .contains("no tool"),
        "{refused}"
    );
    let refused = lab.service("designs", json!({})).await;
    assert_eq!(refused["reason"], reason::NOT_APPROVED, "{refused}");

    lab.approve(&item["hash"]).await;
    lab.boot().await;
    let guide = lab.tool_ok("design_guide", json!({}), None).await;
    assert!(
        guide["guide"].as_str().is_some_and(|g| !g.is_empty()),
        "{guide}"
    );

    let unknown = lab.tool("design_nope", json!({}), None).await;
    assert!(
        unknown["rpc_error"]
            .as_str()
            .unwrap_or_default()
            .contains("no tool"),
        "{unknown}"
    );
    let unknown = lab.service("no_such_method", json!({})).await;
    assert_eq!(unknown["reason"], reason::UNKNOWN_METHOD, "{unknown}");

    let off = call(
        &lab.plugins,
        methods::SET_PLUGIN_OFF,
        json!({ "id": lab.id, "off": true }),
    )
    .await;
    assert!(off.get("rpc_error").is_none(), "{off}");
    let refused = lab.tool("design_guide", json!({}), None).await;
    assert!(
        refused.get("rpc_error").is_some(),
        "a plugin turned off answers no tools: {refused}"
    );
    assert_eq!(
        lab.service("designs", json!({})).await["reason"],
        reason::OFF
    );
    call(
        &lab.plugins,
        methods::SET_PLUGIN_OFF,
        json!({ "id": lab.id, "off": false }),
    )
    .await;
    lab.tool_ok("design_guide", json!({}), None).await;
    lab.assert_source_untouched();
}

/// The whole agent loop on an ephemeral Design: library, guides, create,
/// edit, read back, state, undo/redo/history, retries, every error path, and
/// delete, all through the engine.
#[tokio::test]
#[ignore = "needs DESIGN_LAB_PLUGIN=/abs/path/to/plugin"]
async fn design_lab_runs_through_the_engine() {
    let lab = lab(true).await;

    // ── the tools the engine lists, from the manifest ──
    let tools = call(&lab.plugins, methods::LIST_PLUGIN_TOOLS, json!({})).await;
    let ours: Vec<&Value> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["plugin"] == json!(lab.id))
        .collect();
    for name in [
        "design_execute",
        "design_import_file",
        "design_state",
        "design_guide",
        "design_library",
    ] {
        let tool = ours
            .iter()
            .find(|t| t["tool"] == json!(name))
            .unwrap_or_else(|| panic!("{name} isn't among the plugin's tools: {tools}"));
        assert_eq!(
            tool["open"], true,
            "a service tool answers with no window: {tool}"
        );
        assert_eq!(tool["mcp_name"], json!(mcp_name(&lab.id, name)), "{tool}");
    }
    lab.boot().await;

    // ── design_library ──
    let all = lab
        .tool_ok("design_library", json!({ "query": "" }), Some(LIBRARY_CHAT))
        .await;
    let items = all["items"]
        .as_array()
        .unwrap_or_else(|| panic!("design_library returns {{ items = [...] }}: {all}"));
    assert!(
        !items.is_empty(),
        "an empty query lists the whole library: {all}"
    );
    assert!(
        items.iter().all(Value::is_object),
        "each item is a table: {all}"
    );
    let none = lab
        .tool_ok(
            "design_library",
            json!({ "query": "zz-no-such-thing-9f3c1e7a" }),
            Some(LIBRARY_CHAT),
        )
        .await;
    assert_eq!(none["items"], json!({}), "{none}");
    assert_eq!(none["total"].as_f64(), Some(0.0));
    // A query that isn't text: answered, or refused with words; never a dead service.
    let odd = lab
        .tool("design_library", json!({ "query": 42 }), Some(LIBRARY_CHAT))
        .await;
    assert!(odd["ok"] == true || odd["rpc_error"].is_string(), "{odd}");

    // ── design_guide ──
    let core = lab
        .tool_ok("design_guide", json!({}), Some(OTHER_CHAT))
        .await;
    assert!(
        core["guide"].as_str().is_some_and(|g| g.len() > 200),
        "the core guide: {core}"
    );
    assert!(core["topics"].is_array(), "{core}");
    let doc_file = lab
        .tool_ok(
            "design_guide",
            json!({ "topic": "lab" }),
            Some(LIBRARY_CHAT),
        )
        .await;
    assert!(
        doc_file.get("error").is_none(),
        "the lab topic exists: {doc_file}"
    );
    assert_eq!(doc_file["topic"], "lab", "{doc_file}");
    assert!(
        doc_file["guide"].as_str().is_some_and(|g| !g.is_empty()),
        "{doc_file}"
    );
    let missing = lab
        .tool_ok(
            "design_guide",
            json!({ "topic": "no-such-topic" }),
            Some(LIBRARY_CHAT),
        )
        .await;
    assert!(
        missing["error"]
            .as_str()
            .is_some_and(|e| e.contains("no topic")),
        "{missing}"
    );

    // ── create: a new Design by name, a Screen with a text in it ──
    let made = lab
        .execute_ok(
            json!({
                "name": "Lab Design",
                "description": "Make home",
                "snippet": r##"
G.screen = Insert({ type = "frame", name = "Home", x = 0, y = 0, width = 390, height = 844, fill = "#FAFAF9",
  layout = "vertical", gap = 12, padding = 24,
  children = { { type = "text", name = "Title", content = "Hello lab", fill = "#111111", fontSize = 24 } } })
Print("made", G.screen)
return G.screen
"##,
            }),
            Some(CHAT),
        )
        .await;
    let did = made["design"]["did"].as_str().unwrap().to_owned();
    assert_eq!(made["design"]["name"], "Lab Design", "{made}");
    let screen = made["ids"]["Home"]
        .as_str()
        .unwrap_or_else(|| panic!("ids names the Screen: {made}"))
        .to_owned();
    assert_eq!(made["returned"], json!(screen), "{made}");
    assert!(printed(&made).contains("made"), "{made}");
    assert!(
        made["guide"].is_string(),
        "the first call in a chat carries the core guide: {made}"
    );
    let v1 = lab.version_of(&did).await;

    // ── edit by did; G carries ids between calls in one chat ──
    let edited = lab
        .execute_ok(
            json!({ "did": did, "description": "Recolor", "snippet": r##"Update(G.screen, { fill = "#112233" }) return G.screen"## }),
            Some(CHAT),
        )
        .await;
    assert_eq!(edited["design"]["did"], json!(did), "{edited}");
    assert!(
        edited.get("guide").is_none(),
        "the core guide comes once per chat: {edited}"
    );
    let v2 = lab.version_of(&did).await;
    assert!(v2 > v1, "an edit moves the version: {v1} -> {v2}");
    assert!(same_color(&lab.fill_of(&did, &screen).await, "#112233"));

    // ── read back the tree ──
    let tree = lab
        .execute_ok(json!({ "did": did, "description": "Read", "snippet": "return Get(G.screen, { depth = 2 })" }), Some(CHAT))
        .await;
    let node = &tree["returned"];
    assert_eq!(node["name"], "Home", "{tree}");
    assert_eq!(node["children"][0]["content"], "Hello lab", "{tree}");
    let found = lab
        .execute_ok(json!({ "did": did, "description": "Find", "snippet": r#"return FindByName("Title", G.screen)"# }), Some(CHAT))
        .await;
    assert_eq!(found["returned"], node["children"][0]["id"], "{found}");
    let exported = lab.service_ok("export", json!({ "did": did })).await;
    assert!(
        exported["text"]
            .as_str()
            .is_some_and(|t| t.contains("Hello lab")),
        "{exported}"
    );

    // ── design_state ──
    let state = lab.tool_ok("design_state", json!({}), None).await;
    assert!(
        state["recent"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["did"] == json!(did)),
        "recent lists the Design: {state}"
    );
    assert_eq!(state["open"], json!({}), "no chat, no tabs: {state}");
    lab.service_ok("tabs", json!({ "chat": CHAT, "dids": [did] }))
        .await;
    lab.service_ok(
        "select",
        json!({ "did": did, "ids": [screen], "chat": CHAT }),
    )
    .await;
    let state = lab.tool_ok("design_state", json!({}), Some(CHAT)).await;
    assert_eq!(state["open"][0]["did"], json!(did), "{state}");
    assert_eq!(state["open"][0]["selection"], json!([screen]), "{state}");
    // The front tab is the target when neither did nor name is given.
    let front = lab
        .execute_ok(
            json!({ "description": "Front", "snippet": "return #Get()" }),
            Some(CHAT),
        )
        .await;
    assert_eq!(front["design"]["did"], json!(did), "{front}");

    // ── undo / redo / history (the tab's calls, on the service) ──
    let history = lab.service_ok("history", json!({ "did": did })).await;
    assert!(history.is_object() || history.is_array(), "{history}");
    let undone = lab.service_ok("undo", json!({ "did": did })).await;
    assert_eq!(
        undone["label"], "Recolor",
        "undo takes back the last change: {undone}"
    );
    assert!(
        same_color(&lab.fill_of(&did, &screen).await, "#FAFAF9"),
        "undo restored the fill"
    );
    let redone = lab.service_ok("redo", json!({ "did": did })).await;
    assert_eq!(redone["label"], "Recolor", "{redone}");
    assert!(
        same_color(&lab.fill_of(&did, &screen).await, "#112233"),
        "redo put it back"
    );
    lab.service_refused("redo", json!({ "did": did }), "nothing to redo")
        .await;
    lab.service_refused("undo", json!({ "did": "no-such-did" }), "not_found")
        .await;
    lab.service_refused("undo", json!({}), "bad_params").await;

    // ── errors design_execute answers in its value ──
    let empty = lab.execute_err(json!({ "did": did }), Some(CHAT)).await;
    assert!(
        empty["error"].as_str().unwrap().contains("snippet"),
        "{empty}"
    );
    let before = lab.version_of(&did).await;
    let syntax = lab
        .execute_err(
            json!({ "did": did, "description": "Broken", "snippet": "local = = 1" }),
            Some(CHAT),
        )
        .await;
    assert_eq!(syntax["code"], "failed", "{syntax}");
    assert!(
        syntax["editId"].is_string(),
        "a failed call can be retried: {syntax}"
    );
    let js = lab
        .execute_err(
            json!({ "did": did, "description": "JS", "snippet": "const x = { a: 1 }" }),
            Some(CHAT),
        )
        .await;
    assert!(
        js["error"].as_str().unwrap().contains("not JavaScript"),
        "{js}"
    );
    // A runtime error after a change: nothing of it is kept.
    let boom = lab
        .execute_err(
            json!({ "did": did, "description": "Half", "snippet": r##"Update(G.screen, { fill = "#ABCDEF" }) error("boom")"## }),
            Some(CHAT),
        )
        .await;
    assert!(boom["error"].as_str().unwrap().contains("boom"), "{boom}");
    assert_eq!(
        lab.version_of(&did).await,
        before,
        "failed calls change nothing"
    );
    assert!(
        same_color(&lab.fill_of(&did, &screen).await, "#112233"),
        "the half change was rolled back"
    );

    // ── retry a failed call by editId ──
    let edit_id = boom["editId"].as_str().unwrap().to_owned();
    let retried = lab
        .execute_ok(json!({ "editId": edit_id, "edits": [{ "find": r#"error("boom")"#, "replace": r#"Print("fixed")"# }] }), Some(CHAT))
        .await;
    assert!(printed(&retried).contains("fixed"), "{retried}");
    assert!(
        same_color(&lab.fill_of(&did, &screen).await, "#ABCDEF"),
        "the retried change landed"
    );
    let stale = lab
        .execute_err(json!({ "editId": "no-such-edit", "edits": [] }), Some(CHAT))
        .await;
    assert!(
        stale["error"].as_str().unwrap().contains("editId"),
        "{stale}"
    );
    let bad_find = lab
        .execute_err(json!({ "editId": syntax["editId"], "edits": [{ "find": "not in it", "replace": "x" }] }), Some(CHAT))
        .await;
    assert!(bad_find["error"].is_string(), "{bad_find}");

    // ── errors the engine reports as failed tool calls ──
    let gone = lab
        .tool(
            "design_execute",
            json!({ "did": "no-such-did", "snippet": "return 1" }),
            Some(CHAT),
        )
        .await;
    assert!(
        gone["rpc_error"]
            .as_str()
            .is_some_and(|e| e.contains("no Design")),
        "{gone}"
    );

    // The service is still serving after all of that.
    lab.tool_ok("design_guide", json!({ "topic": "lab" }), Some(CHAT))
        .await;
    let status = call(
        &lab.plugins,
        methods::PLUGIN_STATUS,
        json!({ "id": lab.id }),
    )
    .await;
    assert_eq!(status["service"]["running"], true, "{status}");

    // ── a second Design, then delete the first ──
    let second = lab
        .execute_ok(
            json!({ "name": "Lab Two", "description": "Make two", "snippet": r#"return Insert({ type = "frame", name = "Two", width = 100, height = 100 })"# }),
            Some(OTHER_CHAT),
        )
        .await;
    let did2 = second["design"]["did"].as_str().unwrap().to_owned();
    assert_ne!(did2, did);
    lab.service_ok("delete", json!({ "did": did })).await;
    let designs = lab.service_ok("designs", json!({})).await;
    let dids: Vec<&Value> = designs["designs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| &d["did"])
        .collect();
    assert_eq!(dids, vec![&json!(did2)], "{designs}");
    let gone = lab
        .tool(
            "design_execute",
            json!({ "did": did, "snippet": "return 1" }),
            Some(CHAT),
        )
        .await;
    assert!(
        gone.get("rpc_error").is_some(),
        "a deleted Design can't be changed: {gone}"
    );
    let state = lab.tool_ok("design_state", json!({}), Some(CHAT)).await;
    assert_eq!(
        state["open"],
        json!({}),
        "a deleted Design's tab is no longer open: {state}"
    );

    // Everything stayed in the temp profile; the source is as it was.
    assert!(
        lab.dir
            .path()
            .join(PLUGINS_DIR)
            .join(&lab.id)
            .join(MANIFEST_FILE)
            .is_file()
    );
    lab.assert_source_untouched();
}

#[tokio::test]
#[ignore = "needs DESIGN_LAB_PLUGIN=/abs/path/to/plugin with the rendered library"]
async fn design_lab_library_media_and_review() {
    let lab = lab(true).await;
    lab.boot().await;
    let item = lab.item().await;
    assert!(
        !item["ask"]
            .as_array()
            .is_some_and(|a| a.contains(&json!("network")))
    );
    let library = |id: &str, action: &str| json!({"action": action, "id": id});
    let src = lab
        .tool_ok(
            "design_library",
            library("shader/aurora", "read"),
            Some(CHAT),
        )
        .await;
    assert!(src["source"].as_str().unwrap().contains("uniform"));
    let preview = lab
        .tool_ok(
            "design_library",
            library("shader/aurora", "preview"),
            Some(CHAT),
        )
        .await;
    let image = preview["imageContent"][0]["data"].as_str().unwrap();
    assert!(image.len() > 1000);
    let kit = format!("kit/{KIT_PREFIX}welcome");
    for id in [
        "shader/aurora",
        "scene/chrome-typography",
        "script/chart",
        kit.as_str(),
    ] {
        let d = lab
            .tool_ok(
                "design_library",
                json!({"action":"create","id":id,"index":-1}),
                Some(CHAT),
            )
            .await;
        let did = d["did"].as_str().unwrap_or_else(|| panic!("{id}: {d}"));
        let reply = lab
            .service_ok("scene", json!({"did":did,"max_bytes":500000}))
            .await;
        if id == "shader/aurora" {
            let exported = lab.service_ok("export", json!({"did": did})).await;
            let design = exported["text"].as_str().unwrap();
            assert!(design.contains("lab:preset/aurora-1"), "first preset");
            assert!(design.contains("lab:preset/aurora-2"), "second preset");
            let doc_file = lab
                .service_ok("export", json!({"did":did, "format":DESIGN_FILE_EXT}))
                .await;
            let doc_file = doc_file["text"].as_str().unwrap();
            assert!(
                !doc_file.contains("labPreview"),
                "transport metadata should stay local"
            );
            assert!(doc_file.contains("u_turbulence"));
        }
        assert!(
            reply["roots"].as_array().is_some_and(|a| !a.is_empty()),
            "scene {id}"
        );
    }
    let made = lab
        .execute_ok(
            json!({"name":"Lab test","snippet":r#"
        G.layer=Insert({type="frame",width=420,height=180,fill=Material("shader/aurora")})
        Generate(G.layer,"A grassland at sunrise")
        return G.layer"#}),
            Some(CHAT),
        )
        .await;
    assert_eq!(made["generationRequests"][0]["layer"], made["returned"]);
    let did = made["design"]["did"].as_str().unwrap();
    let archive = lab
        .service_ok("export", json!({"did":did,"format":"project"}))
        .await;
    let shader = "shaders/aurora.glsl";
    assert!(archive["text"].as_str().unwrap().contains(shader));
    assert_eq!(archive["assets"][0]["name"], shader);
    assert!(
        archive["assets"][0]["text"]
            .as_str()
            .unwrap()
            .contains("uniform")
    );
    let v = lab.version_of(did).await;
    let conflict = lab
        .execute_err(
            json!({"did":did, "expectedVersion":v-1, "snippet":"Update(G.layer,{width=10})"}),
            Some(CHAT),
        )
        .await;
    assert_eq!(conflict["version"], v);
    assert_eq!(lab.version_of(did).await, v);
    let media = lab
        .tool_ok(
            "design_media",
            json!({"did":did,"base64":image}),
            Some(CHAT),
        )
        .await;
    assert!(media["fill"]["url"].as_str().unwrap().starts_with("media:"));
    for format in [DESIGN_FILE_EXT, "zreview"] {
        let saved = lab
            .service_ok("export", json!({"did":did,"format":format}))
            .await;
        let text = saved["text"].as_str().unwrap();
        let copy = lab
            .service_ok("import", json!({"text":text,"name":"Copy","format":format}))
            .await;
        assert!(copy["did"].is_string() && copy["did"] != did);
        if format == "zreview" {
            let second = lab
                .service_ok("export", json!({"did":copy["did"],"format":format}))
                .await;
            let merge = lab
                .service_ok("review_merge", json!({"did":did,"text":second["text"]}))
                .await;
            assert_eq!(merge["changed"], false, "{merge}");
        }
    }
    lab.assert_source_untouched();
}

/// Exercise the optional renderer transport without a browser, then run the
/// whole local kit and script catalogue through the editor's service.
#[tokio::test]
#[ignore = "needs DESIGN_LAB_PLUGIN with the local library"]
async fn design_lab_renderer_and_catalogue() {
    let lab = lab(true).await;
    let preview = lab
        .tool_ok(
            "design_library",
            json!({"action":"preview","id":"shader/aurora"}),
            None,
        )
        .await;
    let image = preview["imageContent"][0]["data"].as_str().unwrap();
    let worker = async {
        for _ in 0..30 {
            let r = lab.service_ok("render_next", json!({})).await;
            if r["ticket"].is_string() {
                assert_eq!(r["id"], "aurora");
                assert_eq!(r["text"], "Lab");
                let reply = lab
                    .service_ok(
                        "render_result",
                        json!({"ticket":r["ticket"],"base64":image}),
                    )
                    .await;
                assert_eq!(reply["accepted"], true);
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(75)).await;
        }
        panic!("no render request");
    };
    let agent = lab.tool_ok(
        "design_render",
        json!({"id":"shader/aurora","text":"Lab","still":true}),
        Some(CHAT),
    );
    let (_, result) = tokio::join!(worker, agent);
    assert!(result["did"].is_string(), "{result}");
    assert!(
        result["fill"]["url"]
            .as_str()
            .unwrap()
            .starts_with("media:")
    );
    assert_eq!(
        lab.service_ok("render_result", json!({"ticket":"stale"}))
            .await["expired"],
        true
    );
    for (kind, count) in [("kit", 11), ("script", 13)] {
        let list = lab
            .tool_ok("design_library", json!({"kind":kind}), None)
            .await;
        let items = list["items"].as_array().unwrap();
        assert_eq!(items.len(), count);
        for row in items {
            let id = row["id"].as_str().unwrap();
            eprintln!("opening {id}");
            let d = lab
                .service_ok("library", json!({"action":"create","id":id,"index":-1}))
                .await;
            assert!(d["did"].is_string(), "{d}");
            let scene = lab
                .service_ok("scene", json!({"did":d["did"],"max_bytes":800000}))
                .await;
            assert!(
                scene["roots"]
                    .as_array()
                    .is_some_and(|roots| !roots.is_empty()),
                "scene {id}"
            );
            lab.service_ok("delete", json!({"did":d["did"]})).await;
        }
    }
}

#[tokio::test]
#[ignore = "needs DESIGN_LAB_PLUGIN with the local library"]
async fn design_lab_vector_search_and_generation() {
    let lab = lab(true).await;
    let list = lab
        .tool_ok(
            "design_library",
            json!({"query":"kerning","kind":"guide"}),
            Some(CHAT),
        )
        .await;
    assert!(list["total"].as_u64().unwrap() > 0);
    let vector = lab.tool_ok("design_svg",json!({"name":"Star","svg":r##"<svg viewBox="0 0 48 48"><path d="M1 1 L46 1 L24 47 Z" fill="#336699"/></svg>"##}),Some(CHAT)).await;
    let did = vector["did"].as_str().expect("vector design");
    let exported = lab.service_ok("export", json!({"did":did})).await;
    let text = exported["text"].as_str().unwrap();
    assert!(
        text.to_lowercase().contains("336699") && text.contains("path"),
        "{text}"
    );
    let refused = lab
        .tool_ok("design_generate", json!({"prompt":"A sphere"}), Some(CHAT))
        .await;
    assert!(refused["error"].is_string());
    let poll = json!({"images":true});
    lab.service_ok("render_next", poll.clone()).await;
    let queued = lab
        .tool_ok(
            "design_generate",
            json!({"did":did,"prompt":"A sphere"}),
            Some(CHAT),
        )
        .await;
    let ticket = queued["ticket"]
        .as_str()
        .unwrap_or_else(|| panic!("{queued}"));
    assert!(queued.get("prompt").is_none());
    let work = lab.service_ok("render_next", poll).await;
    assert_eq!(work["ticket"], ticket);
    assert_eq!(work["kind"], "image");
    assert_eq!(work["prompt"], "A sphere");
    // Fake image provider: exercise transport and storage with an existing
    // local preview. This test does not execute a model or contact a provider.
    let preview = lab
        .tool_ok(
            "design_library",
            json!({"action":"preview","id":"shader/aurora"}),
            None,
        )
        .await;
    let image = &preview["imageContent"][0]["data"];
    lab.service_ok("render_result", json!({"ticket":ticket,"base64":image}))
        .await;
    let done = lab
        .tool_ok("design_generate", json!({"ticket":ticket}), Some(CHAT))
        .await;
    assert_eq!(done["did"], did, "{done}");
    assert!(done["fill"]["url"].as_str().unwrap().starts_with("media:"));
    let gone = lab
        .tool_ok("design_generate", json!({"ticket":ticket}), Some(CHAT))
        .await;
    assert!(gone["error"].is_string());
}

#[cfg(target_os = "linux")]
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../design-lab/companions.rs"
));

/// Exercise the Linux picker reader with a local paged design project. Use a
/// private fixture, never commit its contents or include them in assertion logs.
#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires DESIGN_LAB_PLUGIN and DESIGN_LAB_SAMPLE_PROJECT (a design file with linked assets)"]
async fn design_lab_design_file() {
    let Some(file) = std::env::var_os("DESIGN_LAB_SAMPLE_PROJECT") else {
        eprintln!("Set DESIGN_LAB_SAMPLE_PROJECT to run the local design project fixture");
        return;
    };
    let file = PathBuf::from(file);
    let text = std::fs::read_to_string(&file).unwrap();
    let mut expected: Value = serde_json::from_str(&text).unwrap();
    let lab = lab(true).await;
    lab.boot().await;
    let assets = design_companions::read(&file).unwrap();
    let mut refs = vec![];
    for (url, data) in &assets {
        if url.trim_start_matches("./").starts_with("images/") {
            let put = lab.service("image_put", json!({"base64":data})).await;
            assert_eq!(put["ok"], true, "upload: {}", put["message"]);
            refs.push(json!({"url":url,"key":put["value"]["key"]}));
        } else {
            refs.push(json!({"url":url,"data":data}));
        }
    }
    let reply = lab
        .tool(
            "design_import_file",
            json!({"name":"Market","text":text,"assets":refs}),
            Some(CHAT),
        )
        .await;
    assert_eq!(reply["ok"], true, "import: {}", reply["message"]);
    let made = &reply["value"];
    eprintln!(
        "imported {} companions, warnings: {}",
        assets.len(),
        made["warnings"]
    );
    assert!(made["missingImages"].is_null());
    assert_eq!(made["status"], "imported");
    let did = &made["did"];
    let state = lab.tool_ok("design_state", json!({}), Some(CHAT)).await;
    assert_eq!(&state["open"][0]["did"], did);
    let scene = lab
        .service_ok("scene", json!({"did":did,"max_bytes":500000}))
        .await;
    assert!(scene["roots"].is_array());
    // The window requests 300 KB pages. Compare all of them to the
    // unpaged path, including pictures, layout, text and component data.
    let full = lab
        .service_ok("scene", json!({"did":did,"max_bytes":50000000}))
        .await;
    assert!(full["more"].is_null());
    // Change viewport priority after each response. Document paint order,
    // coordinates and text must still match a complete scene.
    for interactive in [false, true] {
        let mut seen = std::collections::HashSet::new();
        let mut request = json!({"did":did,"max_bytes":300000, "opening":interactive});
        let start = std::time::Instant::now();
        loop {
            let page = lab.service_ok("scene", request.clone()).await;
            if interactive {
                assert_eq!(page["order"], full["order"]);
                if seen.is_empty() && full["roots"].as_array().unwrap().len() > 6 {
                    assert!(page["overview"].is_array());
                    assert!(page["roots"].as_array().unwrap().len() <= 2);
                }
            }
            let roots = page["roots"].as_array().unwrap();
            for root in roots {
                let id = root["id"].as_str().unwrap();
                assert!(seen.insert(id.to_owned()), "duplicate root {id}");
                assert!(
                    full["roots"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|item| item["id"] == id && item == root),
                    "scene changed for {id}"
                );
            }
            if page["more"].is_null() {
                break;
            }
            assert!(!roots.is_empty(), "paging must advance");
            request["roots"] = page["more"].clone();
            if interactive {
                request["prioritized"] = json!(true);
                request["roots"].as_array_mut().unwrap().reverse();
            }
        }
        assert_eq!(seen.len(), full["roots"].as_array().unwrap().len());
        eprintln!(
            "{} scene roots across all pages in {:?}",
            seen.len(),
            start.elapsed()
        );
    }
    let saved = lab
        .service_ok("export", json!({"did":did,"format":DESIGN_FILE_EXT}))
        .await;
    assert!(saved["text"].as_str() == Some(&text), "unchanged bytes");
    let root = expected["children"][0]["children"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["type"] == "frame")
        .unwrap();
    root["name"] = json!("Round trip edit");
    lab.service_ok(
        "edit",
        json!({"did":did,"ops":[{"op":"update","id":root["id"],"props":{"name":root["name"]}}]}),
    )
    .await;
    let saved = lab
        .service_ok("export", json!({"did":did,"format":"project"}))
        .await;
    let copy: Value = serde_json::from_str(saved["text"].as_str().unwrap()).unwrap();
    assert!(copy == expected, "edited project changed other fields");
    let files = saved["assets"].as_array().unwrap();
    assert_eq!(files.len(), assets.len());
    for (url, bytes) in assets {
        let f = files
            .iter()
            .find(|f| f["name"] == url.trim_start_matches("./"))
            .unwrap();
        let restored = if f["key"].is_string() {
            lab.service_ok("image_get", json!({"key":f["key"]})).await["base64"].clone()
        } else {
            f["text"].clone()
        };
        assert!(restored.as_str() == Some(&bytes), "companion data mismatch");
    }
    lab.assert_source_untouched();
}

#[cfg(target_os = "linux")]
#[test]
fn design_lab_picker_reads_only_project_companions() {
    use std::fs;
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("board");
    fs::create_dir_all(base.join("images")).unwrap();
    fs::write(base.join("images/local.png"), b"sample").unwrap();
    fs::write(base.join("images/unreferenced.png"), b"skip").unwrap();
    fs::write(dir.path().join("outside.png"), b"skip").unwrap();
    fs::write(dir.path().join("test.js"), b"skip").unwrap();
    symlink(dir.path(), base.join("scripts")).unwrap();
    symlink(dir.path().join("outside.png"), base.join("images/link.png")).unwrap();
    let project = base.join(format!("test.{DESIGN_FILE_EXT}"));
    let doc = json!({"children":[
        {"type":"image","url":"images/local.png"},
        {"type":"image","url":"images/local.png"},
        {"type":"image","url":"images/link.png"},
        {"type":"image","url":"images/../../outside.png"},
        {"type":"image","url":dir.path().join("outside.png")},
        {"type":"script","scriptUri":"scripts/test.js"},
        {"type":"browser","url":"images/unreferenced.png"}
    ]});
    fs::write(&project, doc.to_string()).unwrap();
    let files = design_companions::read(&project).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].0, "images/local.png");
}

/// The worker is a fixture. The scheduler, transaction/undo path, VM and
/// per-chat discovery are the same ones used with a local image provider.
#[tokio::test]
#[ignore = "requires DESIGN_LAB_PLUGIN"]
async fn design_lab_targeted_assets() {
    let lab = lab(true).await;
    let initial = lab.tool_ok("design_state", json!({}), Some(CHAT)).await;
    let caps = &initial["generation"];
    assert_eq!(caps["localImage"], false);
    assert_eq!(caps["svg"], true);
    assert_eq!(caps["media"], true);
    let guide = initial["guide"].as_str().unwrap();
    assert!(!guide.contains("can't generate images"));
    assert!(guide.contains("design_svg") && guide.contains("design_media"));
    let made = lab
        .execute_ok(
            json!({"name":"Cover", "snippet":r##"
        G.hero = Insert({type="frame",width=512,height=384,fill="#123456"})
        G.mark = Insert({type="frame",width=128,height=128,x=540})
        Generate(G.hero,"hero photograph","image")
        Generate(G.mark,"Editable mark","svg")
        return G.hero"##}),
            Some(CHAT),
        )
        .await;
    let did = made["design"]["did"].as_str().unwrap();
    let first = &made["generationRequests"][0];
    let second = &made["generationRequests"][1];
    let hero = made["returned"].as_str().unwrap();
    assert_eq!(first["layer"], hero);
    assert_eq!(first["status"], "needs_agent");
    assert_eq!(second["tool"], "design_svg");
    assert_eq!(second["status"], "needs_agent");
    let before = lab.version_of(did).await;
    let svg = r##"<svg viewBox="0 0 48 48"><path d="M1 1 L46 1 L24 47 Z" fill="#336699"/></svg>"##;
    let target = &second["layer"];
    let inserted = lab
        .tool_ok(
            "design_svg",
            json!({"did":did,"target":target,"svg":svg,"expectedVersion":before}),
            Some(CHAT),
        )
        .await;
    assert_eq!(inserted["did"], did, "{inserted}");
    assert_eq!(inserted["version"], before + 1);
    let export = lab.service_ok("export", json!({"did":did})).await;
    let doc: Value = serde_json::from_str(export["text"].as_str().unwrap()).unwrap();
    let mark = doc["children"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == *target)
        .unwrap();
    assert!(mark["children"].to_string().contains("336699"));
    assert_eq!(doc["children"].as_array().unwrap().len(), 2);
    let rejected = lab
        .tool_ok(
            "design_svg",
            json!({"did":did,"target":target,"svg":svg,"expectedVersion":before}),
            Some(CHAT),
        )
        .await;
    assert!(rejected["error"].is_string());
    lab.service_ok("undo", json!({"did":did})).await;
    assert!(
        !lab.service_ok("export", json!({"did":did})).await["text"]
            .as_str()
            .unwrap()
            .contains("336699")
    );

    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
    let version = lab.version_of(did).await;
    let stale = lab
        .tool_ok(
            "design_media",
            json!({"did":did,"target":hero,"base64":png,"expectedVersion":before}),
            Some(CHAT),
        )
        .await;
    assert!(stale["error"].is_string());
    let applied = lab
        .tool_ok(
            "design_media",
            json!({"did":did,"target":hero,"base64":png,"expectedVersion":version}),
            Some(CHAT),
        )
        .await;
    assert_eq!(applied["version"], version + 1, "{applied}");
    assert!(
        applied["fill"]["url"]
            .as_str()
            .unwrap()
            .starts_with("media:")
    );
    lab.service_ok("undo", json!({"did":did})).await;
    assert!(same_color(&lab.fill_of(did, hero).await, "#123456"));

    let offer = json!({"images":true});
    lab.service_ok("render_next", offer.clone()).await;
    let state = lab.tool_ok("design_state", json!({}), Some(CHAT)).await;
    assert_eq!(state["generation"]["localImage"], true);
    let direct = lab
        .tool_ok("design_state", json!({"did":did}), Some(CHAT))
        .await;
    assert_eq!(direct["design"]["version"], lab.version_of(did).await);
    assert_eq!(direct["design"]["did"], did);
    assert!(state.get("guide").is_none());
    lab.execute_err(
        json!({"did":did,"snippet":r#"Generate(G.hero,"discard me") error("abort")"#}),
        Some(CHAT),
    )
    .await;
    assert_eq!(
        lab.service_ok("render_next", offer.clone()).await["idle"],
        true
    );
    let queued = lab.execute_ok(json!({"did":did,"snippet":r#"Generate(G.hero,"coast at sunset") Generate(G.mark,"small icon")"#}),Some(CHAT)).await;
    let jobs = &queued["generationRequests"];
    assert_eq!(jobs[0]["status"], "queued", "{jobs}");
    assert_eq!(jobs[1]["status"], "queued", "{jobs}");
    let poll = lab.service_ok("render_next", offer.clone()).await;
    assert_eq!(poll["ticket"], jobs[0]["ticket"]);
    assert_eq!(poll["width"], 512);
    assert_eq!(poll["height"], 384);
    let other = lab
        .tool_ok("design_state", json!({}), Some(OTHER_CHAT))
        .await;
    assert!(
        !other["generation"]
            .to_string()
            .contains(poll["ticket"].as_str().unwrap())
    );
    let state = lab.tool_ok("design_state", json!({}), Some(CHAT)).await;
    assert!(!state["generation"].to_string().contains("coast at sunset"));
    assert!(
        state["generation"]["recent"]
            .to_string()
            .contains("generating")
    );

    // Keep working on the other frame. Its delayed job must respect the new fill.
    lab.service_ok(
        "edit",
        json!({"did":did,"ops":[{"op":"update","id":target,"props":{"fill":"#fedcba"}}]}),
    )
    .await;
    let v = lab.version_of(did).await;
    lab.service_ok(
        "render_result",
        json!({"ticket":poll["ticket"],"base64":png}),
    )
    .await;
    // The result callback runs as a service task, independently of the tool.
    for _ in 0..100 {
        if lab.version_of(did).await > v {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(
        lab.version_of(did).await,
        v + 1,
        "must apply before polling"
    );
    let done = lab
        .tool_ok(
            "design_generate",
            json!({"ticket":poll["ticket"]}),
            Some(CHAT),
        )
        .await;
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["fill"], applied["fill"]);
    let exported = lab.service_ok("export", json!({"did":did})).await;
    assert!(
        exported["text"]
            .as_str()
            .unwrap()
            .contains(done["fill"]["url"].as_str().unwrap())
    );
    let later = lab.service_ok("render_next", offer).await;
    assert_eq!(later["ticket"], jobs[1]["ticket"]);
    lab.service_ok(
        "render_result",
        json!({"ticket":later["ticket"],"base64":png}),
    )
    .await;
    let conflict = lab
        .tool_ok(
            "design_generate",
            json!({"ticket":later["ticket"]}),
            Some(CHAT),
        )
        .await;
    assert_eq!(conflict["status"], "conflict", "{conflict}");
    assert_eq!(conflict["fill"], applied["fill"]);
    assert!(same_color(
        &lab.fill_of(did, target.as_str().unwrap()).await,
        "#fedcba"
    ));
    assert_eq!(lab.version_of(did).await, v + 1);
    lab.service_ok("undo", json!({"did":did})).await;
    assert!(same_color(&lab.fill_of(did, hero).await, "#123456"));
    // Superseded requests must never win, even if the old one arrives first.
    let pair = lab
        .execute_ok(
            json!({"did":did,"snippet":r#"Generate(G.hero,"old") Generate(G.hero,"new")"#}),
            Some(CHAT),
        )
        .await;
    let old = lab.service_ok("render_next", json!({"images":true})).await;
    assert_eq!(old["ticket"], pair["generationRequests"][0]["ticket"]);
    lab.service_ok(
        "render_result",
        json!({"ticket":old["ticket"],"base64":png}),
    )
    .await;
    let reply = lab
        .tool_ok(
            "design_generate",
            json!({"ticket":old["ticket"]}),
            Some(CHAT),
        )
        .await;
    assert_eq!(reply["status"], "conflict");
    let newest = lab.service_ok("render_next", json!({"images":true})).await;
    assert_eq!(newest["ticket"], pair["generationRequests"][1]["ticket"]);
    lab.service_ok(
        "render_result",
        json!({"ticket":newest["ticket"],"error":"Fixture unavailable"}),
    )
    .await;
    let reply = lab
        .tool_ok(
            "design_generate",
            json!({"ticket":newest["ticket"]}),
            Some(CHAT),
        )
        .await;
    assert_eq!(reply["status"], "failed");
    assert!(same_color(&lab.fill_of(did, hero).await, "#123456"));
    lab.assert_source_untouched();
}

#[tokio::test]
#[ignore = "requires DESIGN_LAB_PLUGIN"]
async fn design_lab_import_file_in_chat() {
    let lab = lab(true).await;
    let tool = "design_import_file";
    let doc_file = r##"{"version":"2.26","children":[{"id":"banner","type":"frame","width":200,"height":90,"fill":"#123456"}]}"##;
    for args in [
        json!({"text":"{bad json"}),
        json!({"text":"<svg/>"}),
        json!({"text":"{}"}),
        json!({"path":"/etc/passwd"}),
        json!({"ticket":"not-a-ticket"}),
    ] {
        let rejected = lab.tool_ok(tool, args, Some(CHAT)).await;
        assert!(rejected["error"].is_string(), "{rejected}");
    }
    let result = lab
        .tool_ok(tool, json!({"text":doc_file,"name":"From chat"}), Some(CHAT))
        .await;
    assert_eq!(result["status"], "imported", "{result}");
    assert_eq!(result["name"], "From chat");
    let did = result["did"].as_str().unwrap();
    let state = lab.tool_ok("design_state", json!({}), Some(CHAT)).await;
    assert_eq!(state["open"][0]["did"], did);
    assert_eq!(state["open"][0]["version"], result["version"]);
    let other = lab
        .tool_ok("design_state", json!({}), Some(OTHER_CHAT))
        .await;
    assert!(other["open"][0].is_null());
    let out = lab
        .service_ok("export", json!({"did":did,"format":DESIGN_FILE_EXT}))
        .await;
    assert_eq!(out["text"], doc_file);
    let updated = lab.execute_ok(json!({"expectedVersion":result["version"], "snippet":r#"Update("banner", {name="Changed"})"#}),Some(CHAT)).await;
    assert_eq!(updated["design"]["did"], did);
    assert_eq!(lab.version_of(did).await, 1);
}
