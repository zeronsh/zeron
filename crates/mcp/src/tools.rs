use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeron_doc::{SessionCommandPayload, TranscriptWindow};
use zeron_proto::{
    AccessMode, Chat, ChatConfig, HarnessId, ReasoningLevel, RunRequest, SandboxLevel, Session, SessionStatus,
    Space, UserInputAnswer, WorktreeSpec,
};

use crate::transcript::{RenderOptions, RenderedMessage, render_entries};
use crate::zeron::{Delegation, HarnessInfo, TranscriptFollow, TurnOutcome, Zeron, session_for, short};

mod commands;
mod delegation;
mod mcp_servers;
mod plugins;
mod themes;
pub use plugins::ListedTool;
pub(crate) use plugins::is_plugin_tool_name;

const MAX_BATCH: usize = 32;
const CLOUD_HARNESSES: &[HarnessId] = &[
    HarnessId::ClaudeCode,
    HarnessId::Codex,
    HarnessId::Cursor,
    HarnessId::Devin,
    HarnessId::Grok,
    HarnessId::Hermes,
    HarnessId::Fx,
    HarnessId::Pi,
    HarnessId::Opencode,
    HarnessId::Antigravity,
    HarnessId::Muse,
];
const DEFAULT_WAIT: Duration = Duration::from_secs(600);
const ONLINE_SECS: i64 = 70;
const MAX_WAIT: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
}

pub enum ToolOutcome {
    Value(Value),
    Raw(crate::pool::PooledCallResult),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuthenticatedToolDispatch {
    pub server: String,
    pub tool: String,
    pub badge: Option<Value>,
    pub from_cli: bool,
    pub peer_pid: Option<u32>,
    pub grant_id: Option<u64>,
    pub exec_doc_id: Option<String>,
    pub execution_key: Option<String>,
}

pub type ToolDispatchObserver = Arc<dyn Fn(&str, AuthenticatedToolDispatch) + Send + Sync>;

pub type BlockingWaitObserver = Arc<dyn Fn(&str, u64, bool) + Send + Sync>;

static NEXT_WAIT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

struct BlockingWaitGuard {
    observer: Option<BlockingWaitObserver>,
    chat_id: String,
    wait_id: u64,
}

impl Drop for BlockingWaitGuard {
    fn drop(&mut self) {
        if let Some(obs) = &self.observer {
            obs(&self.chat_id, self.wait_id, false);
        }
    }
}

pub(crate) fn enrich_tool_schema(mut tool_json: Value) -> Value {
    if tool_json.get("name").and_then(Value::as_str) == Some(SHOW_VISUAL)
        && let Some(obj) = tool_json.as_object_mut()
    {
        obj.insert("guide".into(), Value::String(SHOW_VISUAL_GUIDE.to_owned()));
    }
    tool_json
}

pub struct Tools {
    zeron: Arc<Zeron>,
    pool: Option<Arc<dyn crate::pool::ExternalMcpPool>>,
    revocation: std::sync::OnceLock<Arc<crate::pool::GrantRevocation>>,
    grant_id: std::sync::OnceLock<u64>,
    exec_target: std::sync::OnceLock<(String, String)>,
    dispatch_gates: std::sync::OnceLock<(Arc<std::sync::Mutex<bool>>, Arc<std::sync::Mutex<bool>>)>,
    wait_observer: Option<BlockingWaitObserver>,
    dispatch_observer: Option<ToolDispatchObserver>,
    pending_turns: tokio::sync::Mutex<HashMap<String, Arc<PendingTurn>>>,
    plugins: plugins::PluginState,
    command_state: commands::CommandState,
}

fn chat_key_schema(extra: Value) -> Value {
    let mut properties = json!({
        "chat": {
            "type": "string",
            "description": "Chat id, unique id prefix, or exact title."
        }
    });
    if let (Some(base), Some(more)) = (properties.as_object_mut(), extra.as_object()) {
        for (k, v) in more {
            base.insert(k.clone(), v.clone());
        }
    }
    json!({ "type": "object", "properties": properties, "required": ["chat"] })
}

const DEVICE_STATS: &str = "device_stats";

fn device_schema() -> Value {
    json!({ "type": "string", "description": "Host device id or exact name. Omit for the local engine." })
}

fn catalog() -> Vec<ToolDef> {
    let mut tools = vec![
        ToolDef {
            name: "whoami",
            description: "Which chat and device this server speaks for, plus the engine's workspace mode. Call this first when you need to know your own chat id.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: "list_devices",
            description: "Devices in this workspace (the local engine's device is flagged). Chats and projects are hosted on a device. `online`: seen in the last 70 s (always true for this one); run_command reaches any online device.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: DEVICE_STATS,
            description: "One device's machine stats, asked live of that device (local when omitted): OS (name, version, kernel, architecture), CPU (model, physical and logical cores), memory (total and available bytes), storage (the volumes holding Zeron's data and the home folder, plus every local volume: mount point, filesystem, total/available/used bytes), GPU names where the platform says them cheaply, uptime, load average (Unix), battery, and the Zeron engine version. Any field is null when that machine can't say. Another device answers within about 5 s, or the error says it's offline (with when it was last seen) or its Zeron is too old. Reports are cached for 5 s.",
            input_schema: json!({ "type": "object", "properties": { "device": device_schema() } }),
        },
        ToolDef {
            name: "list_projects",
            description: "Projects: folders on specific devices. Filter by device (id or name); omit for all projects. Use ids when names or paths repeat.",
            input_schema: json!({ "type": "object", "properties": { "device": device_schema() } }),
        },
        ToolDef {
            name: "list_harnesses",
            description: "Agent harnesses (claude-code, codex, cursor, …) on the chosen device (local when omitted). `connected` = installed, enabled and not known to be signed out: those are the providers you can delegate to, whichever provider you are. `signedIn` is null when the login state is unknown.",
            input_schema: json!({ "type": "object", "properties": { "device": device_schema() } }),
        },
        ToolDef {
            name: "list_models",
            description: "Models a harness offers on the chosen device (local engine when omitted). Model ids are harness-specific strings; pass one to create_chat.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "harness": { "type": "string", "description": "Harness id, e.g. claude-code or codex." },
                    "device": device_schema()
                },
                "required": ["harness"]
            }),
        },
        ToolDef {
            name: "list_chats",
            description: "Chats with project, device, harness/model, sidebar status, and last activity. Status is working, waiting (its turn ended into waiting on work that wakes it: waitingOn says what), awaitingInput (needs input), completed (unseen result), errored, or idle. statusStale marks expired live reports; terminalActivity explains OSC 7501 reports. sessionStatus is native execution state. Newest activity first.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Only chats in this project (id, path, or name)." },
                    "device": { "type": "string", "description": "Only chats hosted on this device (id or name)." },
                    "include_archived": { "type": "boolean", "default": false },
                    "parent": { "type": "string", "description": "Only chats created by this chat (id, prefix, or title) — e.g. your own id to list the chats you spawned." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 50 }
                }
            }),
        },
        ToolDef {
            name: "get_chat",
            description: "One chat's metadata, live status, and any question its agent is currently blocked on.",
            input_schema: chat_key_schema(json!({})),
        },
        ToolDef {
            name: "create_chat",
            description: "Create a child of your chat to delegate work to (kind subagent, the default when you speak from a chat or pass parent: listed under that chat's Subagents and in its transcript's subagent block), a side chat (kind side: only when the person should treat it as a side conversation of their own), or a standalone session (kind chat, no parent). Any connected provider works (see list_harnesses), whichever provider you run on. Delegation is one level deep: a chat that has a parent cannot create chats. With cloud, the chat runs on a Cloud machine of its own (any built-in agent), from a Cloud chat or a project with a GitHub repository. Select a project and/or device; catalogs are validated on that host. A delegated child's cwd must be its space's checkout or a worktree of that repository; isolation \"worktree\" needs a prompt in the same request. Optionally send a first prompt and wait for the reply. For parallel delegation use create_chats, or launch with wait=false and wait only after all chats have started.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["subagent", "side", "chat"], "description": "subagent (default with a parent or origin chat): delegated work, listed under the parent's Subagents. side: a side conversation for the person, needs a parent or origin. chat: standalone, no parent allowed. Omitted: subagent with a parent/origin, chat otherwise." },
                    "project": { "type": "string", "description": "Project id, path, or name. Belongs to a specific device; when device is supplied, search only there. Optional." },
                    "device": { "type": "string", "description": "Host device (id or name). With project, it must own that project. Without either, use the local engine." },
                    "parent": { "type": "string", "description": "Parent chat to record (id, prefix, or title). Defaults to the chat you are speaking from." },
                    "harness": { "type": "string", "description": "Harness id (see list_harnesses with the chosen device). Prefers a connected provider, claude-code first." },
                    "model": { "type": "string", "description": "Model id from list_models on the chosen device. Omit to use this chat's model when the harness is the same and the device offers it, else the harness default." },
                    "reasoning": { "type": "string", "description": "Reasoning level the model supports (e.g. low, medium, high, max)." },
                    "sandbox": { "type": "string", "enum": ["read-only", "workspace-write", "danger-full-access"], "default": "workspace-write", "description": "Never wider than the sandbox of the chat you are speaking from: more is lowered to it (accessCapped)." },
                    "access": { "type": "string", "enum": ["supervised", "auto-accept-edits", "auto", "full-access"], "description": "What the agent may do without asking: supervised asks before commands and file changes, auto-accept-edits applies edits and asks before the rest, auto lets the agent's own reviewer (Claude Code's auto mode, Codex's auto-review) approve safe actions and ask about the rest, full-access asks nothing. Questions go to the person in the chat. Must be one of the harness's accessModes (list_harnesses). Defaults to the access of the chat you are speaking from, and never exceeds it: more is lowered to it (the reply's accessCapped says so)." },
                    "plan": { "type": "boolean", "default": false, "description": "Plan mode: explore and propose a plan before changing anything. Only for harnesses with supportsPlan." },
                    "title": { "type": "string", "description": "Sidebar title. Otherwise the engine titles it from the first exchange." },
                    "branch": { "type": "string", "description": "Branch label to record on the chat." },
                    "cwd": { "type": "string", "description": "Working directory override: the space's checkout or a worktree of its repository. Defaults to the project folder; read other directories by absolute path instead." },
                    "isolation": { "type": "string", "enum": ["shared", "worktree"], "default": "shared", "description": "For a subagent: shared uses the parent's checkout; worktree creates a separate worktree of the same repository and requires prompt in the same request. Not for cloud or kind chat/side, or with branch/cwd." },
                    "cloud": { "type": "boolean", "default": false, "description": "Run on a Cloud machine of its own (cloning the project's GitHub repository) instead of the project's device. From a Cloud chat, the child clones the same repository; without cloud it shares this machine, unless device or project names another of the person's devices." },
                    "prompt": { "type": "string", "description": "First message to send right away." },
                    "wait": { "type": "boolean", "default": false, "description": "With prompt: block until the first turn finishes and return the reply." },
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600, "default": 600 }
                }
            }),
        },
        ToolDef {
            name: "read_chat",
            description: "Read a chat's transcript as plain messages (newest window by default). Tool calls are summarized one per line.",
            input_schema: chat_key_schema(json!({
                "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 40, "description": "How many messages, counted from the newest." },
                "offset": { "type": "integer", "minimum": 0, "default": 0, "description": "Skip this many newest messages (paging backwards)." },
                "include_reasoning": { "type": "boolean", "default": false },
                "include_tools": { "type": "boolean", "default": true }
            })),
        },
        ToolDef {
            name: "send_message",
            description: "Send a message to a chat. Messages are attributed to your chat. mode 'auto' starts a turn when the chat is idle, steers a running turn through its live mailbox (at the next supported input boundary without interrupting the agent). Use mode 'queue' only to explicitly hold a message for later. With wait=true, blocks until the turn finishes and returns the assistant's reply. For parallel work use send_messages, or send to all chats with wait=false before waiting.",
            input_schema: chat_key_schema(json!({
                "text": { "type": "string" },
                "mode": { "type": "string", "enum": ["auto", "run", "steer", "queue"], "default": "auto" },
                "wait": { "type": "boolean", "default": false },
                "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600, "default": 600 }
            })),
        },
        ToolDef {
            name: "wait_for_turn",
            description: "Wait for completed, awaitingInput, interrupted, errored, or timedOut. Native pendingInput can be answered with respond_to_input; terminalActivity input must be handled in its terminal. Stale/offline activity is not completion. Returns assistant replies when available.",
            input_schema: chat_key_schema(json!({
                "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600, "default": 600 }
            })),
        },
        ToolDef {
            name: "interrupt_chat",
            description: "Stop the chat's running turn.",
            input_schema: chat_key_schema(json!({})),
        },
        ToolDef {
            name: "respond_to_input",
            description: "Answer a question the chat's agent is blocked on (see get_chat / wait_for_turn pendingInput). Labels are the option strings, or free text for open questions.",
            input_schema: chat_key_schema(json!({
                "request_id": { "type": "string", "description": "The pending request id. Defaults to the chat's current pending question." },
                "answers": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "question_id": { "type": "string" },
                            "labels": { "type": "array", "items": { "type": "string" } }
                        },
                        "required": ["question_id", "labels"]
                    }
                }
            })),
        },
        ToolDef {
            name: "archive_chat",
            description: "Archive a chat (hide it from the active sidebar list); pass archived=false to restore. Use it to tidy up chats you created.",
            input_schema: chat_key_schema(json!({
                "archived": { "type": "boolean", "default": true }
            })),
        },
    ];
    for (name, single, description) in [
        (
            "create_chats",
            "create_chat",
            "Create multiple chats concurrently: subagents of your chat by default, or side/standalone chats (kind per request, as create_chat). Put each chat's prompt in its request to start all work together. Prefer this for parallel delegation, including harnesses that execute tool calls sequentially. Each request has create_chat arguments, including isolation; isolation \"worktree\" needs that request's prompt, and cwd must be the space's checkout or a worktree of its repository. wait defaults to false. Results preserve request order and include per-request errors; successful requests are not rolled back.",
        ),
        (
            "send_messages",
            "send_message",
            "Send messages to multiple independent chats concurrently. Prefer this to delegate parallel work to existing chats. Each request has send_message arguments; wait defaults to false. If wait=true, requests still run concurrently. Results preserve request order and include per-request errors; successful sends are not rolled back. Do not include dependent messages to the same chat.",
        ),
    ] {
        let mut item_schema = tools
            .iter()
            .find(|tool| tool.name == single)
            .unwrap()
            .input_schema
            .clone();
        if let Some(props) = item_schema
            .get_mut("properties")
            .and_then(Value::as_object_mut)
        {
            for prop in props.values_mut() {
                if let Some(obj) = prop.as_object_mut() {
                    obj.remove("description");
                }
            }
        }
        tools.push(ToolDef {
            name, description,
            input_schema: json!({
                "type": "object",
                "properties": {"requests": {"type": "array", "minItems": 1, "maxItems": MAX_BATCH, "items": item_schema}},
                "required": ["requests"],
            }),
        });
    }
    tools.push(ToolDef {
        name: SHOW_VISUAL,
        description: SHOW_VISUAL_DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "guide": {
                    "type": "boolean",
                    "description": "Pass true on first use to return the full Luau UI, chart, canvas, 3D scene, shader, and theme-token API guide (script/title not needed)."
                },
                "script": {
                    "type": "string",
                    "description": "Luau visual script ending with `return function() return ui.column { ... } end`."
                },
                "title": { "type": "string", "description": "Short name for the visual." },
                "assets": {
                    "type": "object",
                    "additionalProperties": { "type": "string" },
                    "description": "Optional asset map (name -> local path): glTF (.glb/.gltf), PNG/JPEG/WebP, Radiance .hdr; max 16 files, 8 MB each, 10 MB total."
                }
            }
        }),
    });
    tools.push(ToolDef {
        name: SHOW_IMAGE,
        description: SHOW_IMAGE_DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "The image file on this machine, absolute or relative to your working directory."
                }
            },
            "required": ["path"]
        }),
    });
    tools.push(ToolDef {
        name: WAIT_ON_BACKGROUND,
        description: WAIT_ON_BACKGROUND_DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "task_ids": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1,
                    "maxItems": 20,
                    "description": "The background tasks' ids, as your tools reported them."
                },
                "waiting": {
                    "type": "boolean",
                    "description": "false takes the marks back. Default true."
                }
            },
            "required": ["task_ids"]
        }),
    });
    tools.extend(plugins::catalog());
    tools.extend(themes::catalog());
    tools.extend(commands::catalog());
    tools.extend(mcp_servers::catalog());
    tools
}

pub const ZERON_DISCOVER: &str = "zeron_discover";
pub const ZERON_CALL: &str = "zeron_call";

fn compact_bridge_catalog() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: ZERON_DISCOVER,
            description: "Discover Zeron tools (chats, devices, commands, visuals, themes, plugins) or connected external MCP server tools, or inspect one tool's full inputSchema. Pass `tool` (plus `server` for external MCP) for full schema; otherwise lists/searches compact summaries.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["zeron", "mcp"], "description": "Target catalog: zeron (default) or mcp (auto-selected when server is set)." },
                    "server": { "type": "string", "description": "External MCP server agentName or id." },
                    "search": { "type": "string", "description": "Case-insensitive filter over tool names and descriptions." },
                    "tool": { "type": "string", "description": "Return this tool's full description and inputSchema." },
                    "refresh": { "type": "boolean", "description": "Bypass cached external MCP tool list." }
                }
            }),
        },
        ToolDef {
            name: ZERON_CALL,
            description: "Call a Zeron tool or connected external MCP server tool. Use `zeron_discover` first if unsure of parameters.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["zeron", "mcp"], "description": "Target: zeron (default) or mcp (auto-selected when server is set)." },
                    "server": { "type": "string", "description": "External MCP server agentName or id (required for mcp)." },
                    "tool": { "type": "string", "description": "Tool name." },
                    "arguments": { "type": "object", "description": "Tool arguments object." }
                },
                "required": ["tool"]
            }),
        },
    ]
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ZeronDiscoverArgs {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    server: Option<String>,
    #[serde(default)]
    search: Option<String>,
    #[serde(default)]
    tool: Option<String>,
    #[serde(default)]
    refresh: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ZeronCallArgs {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    server: Option<String>,
    tool: String,
    #[serde(default)]
    arguments: Value,
}

const SHOW_VISUAL: &str = "show_visual";

const SHOW_IMAGE: &str = "show_image";

const WAIT_ON_BACKGROUND: &str = "wait_on_background";

const WAIT_ON_BACKGROUND_DESCRIPTION: &str = "\
Say that you'll wait on background work you started, so this chat reads as waiting (not finished) \
after your turn ends, until that work ends and you're woken to carry on. Pass the ids your tools \
gave the background tasks (a background command says the id it runs under). Use it for work you'll \
come back to: a test run, a build, a long check. Never for something you leave running on purpose \
(a dev server, a file watcher): nothing is coming, and the chat would look busy. Background agents \
you started are waited on already. `waiting: false` takes a mark back. It doesn't stop or change \
the work. Refused where your runtime doesn't wake you when background work ends: wait for the work \
inside your turn instead.";

const SHOW_IMAGE_DESCRIPTION: &str = "\
Show an image file (a screenshot, a rendered chart or diagram, a photo) inline in this chat, above \
your final text reply; call it before writing that reply, once per image, in the order they should \
appear. PNG, JPEG, WebP, or GIF, at most 10 MB and 4096 pixels on a side. Zeron copies the file \
into the chat, so it stays visible after the file changes or is deleted. The reader \
already sees the image, so the reply should not announce or describe it: add only what the image \
doesn't show.";

const SHOW_VISUAL_DESCRIPTION: &str = "\
Show an interactive Luau visual (chart, table, dashboard, diagram, 2D canvas, 3D scene, or GPU shader) \
inline in this chat above your final reply; call before writing that reply and don't restate it there. \
For a plain image file use show_image. Call with `guide: true` (or run `zeron tool schema show_visual`) \
on first use to read the full Luau API, theme tokens, and style rules; otherwise pass `script` and `title`.";

pub(crate) const SHOW_VISUAL_GUIDE: &str = "\
Show an interactive visual (chart, table, dashboard, diagram, simulation, 3D view) inline in this \
chat, above your final text reply; call it before writing that reply. Use it when a visual says more \
than prose. The reader already sees it, so the reply should not announce, locate, or restate it: add \
only what the visual doesn't say. To show an image file as it is (a screenshot, a photo), use \
show_image instead.\n\
\n\
A visual is a Luau script (Lua 5.1 plus `+=`, `continue`, and `if` expressions). Zeron runs it in a \
sandbox (no I/O or network; math.random is seeded, so data is the same on every render) and renders \
what it returns with Zeron's own native interface. Build data and state at the top level, then return \
a view function. Zeron calls the view again after every handler, so handlers just assign to state:\n\
\n\
local s = ui.state { metric = \"p95\" }\n\
local data = { { region = \"us-east\", p95 = 182, p99 = 240 }, { region = \"eu-west\", p95 = 140, p99 = 210 } }\n\
return function()\n\
  return ui.column { gap = 16,\n\
    ui.text { \"Latency by region\", size = \"lg\", weight = 600 },\n\
    ui.tabs { options = { \"p95\", \"p99\" }, value = s.metric, on_change = function(v) s.metric = v end },\n\
    ui.chart { type = \"bar\", height = 220, unit = \"ms\",\n\
      x = ui.map(data, function(d) return d.region end),\n\
      series = { { name = s.metric, values = ui.map(data, function(d) return d[s.metric] end) } } },\n\
  }\n\
end\n\
\n\
Zeron runs the script before showing it (setup, render, every draw, and each tab, toggle, slider, and \
button once) and returns the first error with its line; fix it and call again.\n\
\n\
Nodes are props tables: children are the array part, strings are plain text, nil and false children \
are skipped, and lists of nodes flatten (so ui.map results can be children). Unknown props are errors.\n\
- ui.column { gap = 8, align = \"start|center|end\", ... }, ui.row { gap = 12, align, justify = \
\"start|center|end|between\", wrap = true, ... }, ui.grid { columns = 3, gap = 16, ... }. Any node \
takes width = px or grow = true inside a row (sliders, charts, tables, canvases, and scenes fill a \
row's spare width by default), and key = \"name\" to keep its hover or camera when the tree changes \
shape. A row or column with on_click = function() end is clickable; hover = true gives \
it the hover wash.\n\
- ui.text { \"plain \", ui.span { \"bold\", weight = 600, color = \"accent\", mono = true }, size = \
\"xs|sm|body|lg|xl|2xl\", weight = 400-700, color, mono, italic, align, truncate }, or ui.text \"string\".\n\
- ui.stat { value = \"182 ms\", label = \"p95 latency\", delta = \"-12%\", tone = \"success\" }: a headline \
figure over a muted label; tone colors the delta.\n\
- ui.table { columns = { \"Region\", { label = \"p95\", align = \"end\" } }, rows = { { \"us-east\", 182 }, \
... } }: laid out like a markdown table (bold header, hairline row rules), numbers right-aligned; cells \
are strings, numbers, or nodes.\n\
- ui.chart { type = \"bar|line|area|scatter\", height = 220, x = { labels }, series = { { name, values = \
{ ... }, color } }, stacked, horizontal (bar), min, max, unit = \"ms\", prefix = \"$\", decimals, legend }. \
Scatter series take points = { { x, y }, ... } (x_unit, x_decimals). Axes, gridlines, the legend, and a \
hover readout are built in.\n\
- ui.rule {} is a hairline divider; ui.space { size = 16 }; ui.link { label, url = \"https://...\" } \
opens like a chat link.\n\
- Controls: ui.tabs { options = { ... }, value, on_change = function(option) end }, ui.toggle { label, \
value = bool, on_change = function(on) end }, ui.slider { label, value, min, max, step, unit, on_change \
= function(n) end }, ui.button { label, on_click = function() end, primary = bool }.\n\
- ui.canvas { height = 240, draw = function(g, w, h, t) ... end, animate = bool, on_click = \
function(x, y) end }: 2D drawing in pixels, origin top-left, w = the reply column's width. \
g:line(x1, y1, x2, y2, { color, width, dash }), g:polyline(pts, { color, width }), g:polygon(pts, \
{ fill, stroke, width }), g:rect(x, y, w, h, { fill, stroke, radius }), g:circle(x, y, r, { fill, \
stroke }), g:arc(x, y, r, a0, a1, { color } or { fill, inner = radius } for pie and donut sectors; \
radians clockwise from 3 o'clock), g:text(x, y, str, { size, color, weight, align = \
\"start|center|end\", baseline = \"top|middle|bottom\", mono }). pts are { x1, y1, x2, y2, ... } or \
{ { x, y }, ... }. g.pointer is { x, y, down } while the pointer is over the canvas (draw hover \
effects with it); t is seconds, and animate = true redraws every frame while visible.\n\
- ui.scene { height = 320, draw = function(s, t) ... end, orbit = true, spin = 0.3 (turntable \
radians per second), camera = { yaw = 0.6, pitch = 0.45, zoom = 1 }, animate = bool }: real 3D, y up, \
rendered on the GPU with depth, soft shadows from a key light, and bloom. Zeron frames the camera on \
your geometry and the reader drags to orbit. Solids (box, sphere, cylinder, surface, mesh) take \
material props: roughness (0 mirror to 1 matte), metal (0-1), glow (emits its color and blooms; \
use for lamps, beams, highlights), glass = true (refracts what's behind it; ior = 1.5, dispersion \
= 0-1 splits it into a rainbow, as a prism does). Build real forms from several primitives (legs, \
tops, rims), not single boxes, and give materials so surfaces read as wood, metal, or glass. s:box { at = { x, y, z }, size = { w, h, d } or n, color }, s:sphere { at, radius, color }, \
s:cylinder { at (base center), radius, height, color }, s:surface { x = { min, max }, z = { min, max }, \
f = function(x, z) return y end or values = { { ... } }, detail = 32, colors = { \"chart1\", \"chart3\" } \
(a ramp by height), wire = bool }, s:mesh { vertices = { { x, y, z }, ... }, faces = { { 1, 2, 3 }, ... }, \
color }, s:line(a, b, { color, width }), s:path(points, { color, width }), s:point(at, { radius, \
color, hint = \"shown on hover\" }), s:label(at, text, { color, size }), s:grid { size = 10, step = 1 }, \
s:axes { size = 1, labels = { \"x\", \"y\", \"z\" } }. Physical colors may be \"#rrggbb\" in scenes \
(a material's own color: gold, glass, wood), and only there.\n\
- Assets: pass real files in show_visual's assets (name -> path) and scripts use them by name. \
s:model { asset = \"prism.glb\", at, rotate = { x, y, z } degrees, scale, fit = 2 (center it and size \
its longest side), color and material props override the model's own } draws a glTF model with its \
materials and textures. Solids take texture = \"wood.jpg\" (multiplied by color; mesh takes uvs = { { u, v \
}, ... } per vertex). s:environment { asset = \"studio.hdr\", intensity = 1, background = false } lights \
the scene from an equirectangular image (an HDR is best) that metal and glass reflect and glass bends; \
background = true also draws it behind the scene. s:sprite { at, size = 48 (pixels), color, glow = 1, \
asset = \"flare.png\" } adds a camera-facing light (a flare or glint; a soft round glow without an \
asset) that blooms. ui.shader takes textures = { \"rock.jpg\", ... } as iTexture0-iTexture3 \
(repeating, mipmapped). Find or make assets with your own tools (download, convert KTX2 or EXR to PNG \
or HDR) before calling.\n\
- ui.shader { height = 360, code = [[ GLSL ]], buffers = { [[ GLSL ]], ... }, inputs = { speed = \
s.speed }, blend = \"alpha|light|opaque\", bloom = 0-3, orbit = bool, spin, camera = { yaw, pitch, \
zoom }, animate = true }: GPU shaders for what geometry can't express: raymarched SDFs and \
fractals, light and optics (beams, refraction, dispersion), volumes, fluids, particles, generative \
art. Write each pass as on Shadertoy: void mainImage(out vec4 fragColor, in vec2 fragCoord), with \
iResolution (vec3: width and height in pixels, then the display's pixel density), iTime, \
iTimeDelta, iFrame, iMouse (pixels from the bottom-left; xy where the pointer is, zw where it went \
down while it's held, negative otherwise), iCamera (vec4 yaw, pitch, zoom, 0; orbit = true lets the reader drag \
it), every inputs name as a float (bind them to state so sliders and toggles drive the shader), \
iNoise (a tiling 256x256 random RGBA texture), and iChannel0-iChannel3 with iChannelResolution: \
buffers run first, in order, each into a float texture that every pass reads as iChannel<i> (an \
earlier buffer's current frame; a buffer's own previous frame), for multi-pass work like blur, \
trails, accumulation, and simulation. The shader sits on the chat, never in a box: don't paint a \
background, vignette, or floor color. By default (blend = \"light\") the output is emitted light: \
brightness is opacity and black is clear, right for beams, glows, sparks, and light through glass. \
For solid shaded objects (fractals, SDF bodies) set blend = \"alpha\" and write alpha 0 where the ray \
misses. bloom = 0.6-1.5 adds a soft glow around bright light. \
The width varies with the reader (a phone is about 350px wide, often narrower than the shader is \
tall): scale the scene by min(iResolution.x, iResolution.y), not one axis, and keep the subject \
centered with room on both sides, so it fits and stays centered at any aspect. \
GLSL errors come back with the pass and line number.\n\
- Helpers: ui.scale(d0, d1, r0, r1) returns a mapping function; ui.ticks(lo, hi, n); ui.fmt(n, { unit, \
prefix, decimals }) groups digits; ui.map(list, function(v, i) end); ui.range(a, b, step); ui.clamp; \
ui.lerp; ui.series(i) is \"chart<i>\"; ui.color(token, alpha); ui.mix(a, b, t). print(...) output comes \
back to you.\n\
\n\
Colors are theme tokens, never hex or color names (except scene materials): text; muted (labels, axes, captions); faint \
(tertiary notes); accent (the one thing to notice); on-accent (text on an accent mark); success, \
warning, danger (status only); border (hairlines, gridlines); chart1, chart2, chart3, chart4, \
chart5, chart6 (series, in order; \
chart1 is the accent). They follow the reader's theme, light or dark, on frosted glass or an opaque \
surface, so never assume a background color.\n\
\n\
Hover must not move the page. A visual sits in a transcript, so anything you show only while the \
pointer is on something (a custom readout, a detail line, a hint, a row's or canvas's hover state) must \
not change the visual's height, or everything under it jumps as the pointer crosses it. Reserve its \
space at rest (a placeholder or an empty line of the same height, e.g. ui.text { s.picked or \" \" }), \
or draw it where it takes no layout space (inside a ui.canvas with g.pointer, or a scene point's hint). \
Don't add or remove nodes, or lengthen text onto another line, on hover. ui.chart's hover readout \
never changes the chart's height.\n\
\n\
Style, enforced: layout nodes have no fill, border, shadow, padding, or font props. A visual is part \
of the reply, not a widget, so lay content directly on the chat with type, spacing, and alignment: no \
cards, tiles, boxed panels, banners, or canvas backgrounds. Stats are a row of plain ui.stat figures; \
a chart is a plain heading, then the chart; separate sections with gap or one ui.rule. Text renders \
in Zeron's interface font at the reader's text size: body for most text, sm and xs for labels and \
notes, lg and xl for headings, 2xl for a headline figure. The width is the reply column (about 720px, \
as narrow as 360px), so lay out fluidly with grow, wrap, and grid, and give charts, canvases, and \
scenes heights of 160-420px.";

fn resolve_tool_path(raw: &str, cwd: Option<&str>) -> std::path::PathBuf {
    let p = std::path::Path::new(raw);
    if p.is_relative()
        && let Some(base) = cwd.map(str::trim).filter(|s| !s.is_empty())
    {
        return std::path::Path::new(base).join(p);
    }
    p.to_path_buf()
}

async fn read_visual_assets(
    assets: &std::collections::BTreeMap<String, String>,
    cwd: Option<&str>,
) -> anyhow::Result<serde_json::Map<String, Value>> {
    use base64::Engine as _;
    use zeron_proto::{
        VISUAL_MAX_ASSET_BYTES as MAX_ASSET_BYTES, VISUAL_MAX_ASSETS as MAX_ASSETS,
        VISUAL_MAX_TOTAL_ASSET_BYTES as MAX_TOTAL_ASSET_BYTES,
        valid_visual_asset_name as valid_name,
    };
    anyhow::ensure!(
        assets.len() <= MAX_ASSETS,
        "a visual takes at most {MAX_ASSETS} assets"
    );
    let mut out = serde_json::Map::new();
    let mut total = 0;
    let mut seen = std::collections::HashSet::new();
    for (name, path) in assets {
        anyhow::ensure!(
            valid_name(name),
            "asset name '{name}' must be a plain file name (letters, digits, '.', '-', '_')"
        );
        anyhow::ensure!(
            seen.insert(name.to_ascii_lowercase()),
            "asset names must differ by more than case ('{name}')"
        );
        let resolved = resolve_tool_path(path, cwd);
        let metadata = tokio::fs::metadata(&resolved)
            .await
            .with_context(|| format!("asset '{name}': can't read {path}"))?;
        anyhow::ensure!(metadata.is_file(), "asset '{name}': {path} is not a file");
        anyhow::ensure!(
            metadata.len() <= MAX_ASSET_BYTES as u64,
            "asset '{name}' is over {} MB",
            MAX_ASSET_BYTES / (1024 * 1024)
        );
        let mut bytes = Vec::new();
        {
            use tokio::io::AsyncReadExt as _;
            tokio::fs::File::open(&resolved)
                .await
                .with_context(|| format!("asset '{name}': can't read {path}"))?
                .take(MAX_ASSET_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .await
                .with_context(|| format!("asset '{name}': can't read {path}"))?;
        }
        anyhow::ensure!(
            bytes.len() <= MAX_ASSET_BYTES,
            "asset '{name}' is over {} MB",
            MAX_ASSET_BYTES / (1024 * 1024)
        );
        total += bytes.len();
        anyhow::ensure!(
            total <= MAX_TOTAL_ASSET_BYTES,
            "a visual's assets total at most {} MB",
            MAX_TOTAL_ASSET_BYTES / (1024 * 1024)
        );
        out.insert(
            name.clone(),
            Value::String(base64::engine::general_purpose::STANDARD.encode(bytes)),
        );
    }
    Ok(out)
}

async fn read_image(path: &str, cwd: Option<&str>) -> anyhow::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt as _;
    use zeron_proto::IMAGE_MAX_BYTES;
    let resolved = resolve_tool_path(path, cwd);
    let too_large = || anyhow::anyhow!("{path} is over {} MB", IMAGE_MAX_BYTES / (1024 * 1024));
    let metadata = tokio::fs::metadata(&resolved)
        .await
        .with_context(|| format!("can't read {path}"))?;
    anyhow::ensure!(metadata.is_file(), "{path} is not a file");
    if metadata.len() > IMAGE_MAX_BYTES as u64 {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    tokio::fs::File::open(&resolved)
        .await
        .with_context(|| format!("can't read {path}"))?
        .take(IMAGE_MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .with_context(|| format!("can't read {path}"))?;
    if bytes.len() > IMAGE_MAX_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

#[derive(Deserialize)]
struct ShowImageArgs {
    path: String,
}

#[derive(Deserialize)]
struct WaitOnBackgroundArgs {
    task_ids: Vec<String>,
    #[serde(default)]
    waiting: Option<bool>,
}

#[derive(Deserialize)]
struct ShowVisualArgs {
    #[serde(default)]
    guide: bool,
    #[serde(default)]
    script: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    assets: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct BatchArgs {
    requests: Vec<Value>,
}

#[derive(Deserialize)]
struct ChatArgs {
    chat: String,
}

#[derive(Deserialize)]
struct ListModelsArgs {
    harness: String,
    device: Option<String>,
}

#[derive(Deserialize, Default)]
struct ListChatsArgs {
    project: Option<String>,
    device: Option<String>,
    #[serde(default)]
    include_archived: bool,
    parent: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum ChatKind {
    Chat,
    Side,
    Subagent,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Isolation {
    Shared,
    Worktree,
}

#[derive(Deserialize, Default)]
struct DeviceArgs {
    device: Option<String>,
}

#[derive(Clone, Default)]
struct TurnStart {
    after_message: Option<String>,
}

impl TurnStart {
    fn window(&self) -> TranscriptWindow {
        match &self.after_message {
            Some(id) => TranscriptWindow::after(id.clone(), REPLIES_WINDOW),
            None => TranscriptWindow::tail(REPLIES_WINDOW),
        }
    }
}

const REPLIES_WINDOW: usize = 500;
const FOLLOW_GRACE: Duration = Duration::from_secs(30);

struct Delivered {
    receipt: Value,
    message_id: String,
}

#[derive(Clone)]
struct PendingTurn {
    baseline: Option<Session>,
    start: TurnStart,
}

#[derive(Deserialize, Default)]
struct CreateChatArgs {
    kind: Option<ChatKind>,
    project: Option<String>,
    device: Option<String>,
    parent: Option<String>,
    harness: Option<String>,
    model: Option<String>,
    reasoning: Option<String>,
    sandbox: Option<String>,
    access: Option<String>,
    #[serde(default)]
    plan: bool,
    title: Option<String>,
    branch: Option<String>,
    cwd: Option<String>,
    isolation: Option<Isolation>,
    #[serde(default)]
    cloud: bool,
    prompt: Option<String>,
    #[serde(default)]
    wait: bool,
    mode: Option<delegation::Mode>,
    #[serde(default)]
    wake: delegation::Wake,
    timeout_secs: Option<u64>,
}

#[derive(Deserialize)]
struct ReadChatArgs {
    chat: String,
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    include_reasoning: bool,
    include_tools: Option<bool>,
}

#[derive(Deserialize)]
struct SendArgs {
    chat: String,
    #[serde(alias = "message", alias = "prompt")]
    text: String,
    mode: Option<String>,
    #[serde(default)]
    wait: bool,
    #[serde(default)]
    wake: delegation::Wake,
    #[serde(default)]
    peer: bool,
    timeout_secs: Option<u64>,
}

#[derive(Deserialize)]
struct WaitArgs {
    chat: String,
    timeout_secs: Option<u64>,
}

#[derive(Deserialize)]
struct ActArgs {
    chat: String,
    #[serde(default)]
    peer: bool,
}

#[derive(Deserialize)]
struct ArchiveArgs {
    chat: String,
    archived: Option<bool>,
    #[serde(default)]
    peer: bool,
}

#[derive(Deserialize)]
struct RespondArgs {
    chat: String,
    request_id: Option<String>,
    #[serde(default)]
    answers: Vec<AnswerArg>,
    #[serde(default)]
    peer: bool,
}

#[derive(Deserialize)]
struct AnswerArg {
    question_id: String,
    labels: Vec<String>,
}

fn parse<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("invalid arguments: {e}"))
}

fn wait_duration(secs: Option<u64>) -> Duration {
    secs.map(Duration::from_secs)
        .unwrap_or(DEFAULT_WAIT)
        .min(MAX_WAIT)
}

#[cfg(test)]
fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

fn parse_enum<T: serde::de::DeserializeOwned>(what: &str, raw: &str) -> Result<T, String> {
    serde_json::from_value(Value::String(raw.trim().to_owned()))
        .map_err(|_| format!("unknown {what}: {raw:?}"))
}

#[derive(Debug)]
struct GitSpawnError(String);

impl std::fmt::Display for GitSpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GitSpawnError {}

fn session_home_dir() -> Result<PathBuf, &'static str> {
    #[cfg(windows)]
    let names = ["USERPROFILE", "HOME"];
    #[cfg(not(windows))]
    let names = ["HOME", "USERPROFILE"];
    for name in names {
        let Some(value) = std::env::var_os(name).filter(|value| !value.is_empty()) else {
            continue;
        };
        let path = PathBuf::from(value);
        if path.is_absolute() && path.is_dir() && path.to_str().is_some() {
            return Ok(path);
        }
    }
    Err("User home directory unavailable on this device")
}

fn expand_home(cwd: &str) -> Result<String, &'static str> {
    match cwd.strip_prefix('~') {
        Some("") => Ok(session_home_dir()?.to_string_lossy().into_owned()),
        Some(rest) if rest.starts_with('/') => Ok(session_home_dir()?
            .join(&rest[1..])
            .to_string_lossy()
            .into_owned()),
        _ => Ok(cwd.to_string()),
    }
}

async fn git_stdout(cwd: &str, args: &[&str]) -> anyhow::Result<String> {
    let output = tokio::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .await
        .map_err(|error| GitSpawnError(format!("git {args:?} in {cwd} failed to start: {error}")))?;
    anyhow::ensure!(
        output.status.success(),
        "git {args:?} in {cwd} failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

async fn parent_worktree_spec(cwd: &str, space_id: Option<String>) -> anyhow::Result<WorktreeSpec> {
    let cwd = expand_home(cwd).map_err(anyhow::Error::msg)?;
    let worktrees = match git_stdout(&cwd, &["worktree", "list", "--porcelain"]).await {
        Ok(worktrees) => worktrees,
        Err(error) if error.downcast_ref::<GitSpawnError>().is_some() => return Err(error),
        Err(error) => return Err(error.context("the parent's checkout is not a git repository")),
    };
    let root = worktrees
        .lines()
        .find_map(|line| line.strip_prefix("worktree "))
        .context("git worktree list --porcelain named no worktree")?;
    let repo_path = std::fs::canonicalize(root)
        .unwrap_or_else(|_| PathBuf::from(root))
        .to_string_lossy()
        .into_owned();
    let branch = git_stdout(&cwd, &["branch", "--show-current"]).await?;
    let base = if branch.is_empty() {
        git_stdout(&cwd, &["rev-parse", "--verify", "HEAD^{commit}"])
            .await
            .context("the parent's checkout has no commit to base a worktree on")?
    } else {
        branch
    };
    Ok(WorktreeSpec { repo_path, base, space_id })
}

fn status_of(session: Option<&Session>) -> (String, Option<i64>) {
    let Some(session) = session else {
        return ("idle".into(), None);
    };
    let age = chrono::Utc::now() - session.updated_at;
    let label = match zeron_proto::view::effective_indicator(Some(session), chrono::Utc::now()) {
        zeron_proto::view::Indicator::Working => "working",
        zeron_proto::view::Indicator::AwaitingInput => "awaitingInput",
        zeron_proto::view::Indicator::Errored => "errored",
        zeron_proto::view::Indicator::None => "idle",
    };
    (label.into(), Some(age.num_seconds().max(0)))
}

fn summarize_chat(chat: &Chat, spaces: &[Space], sessions: &[Session]) -> Value {
    let space = chat
        .space_id
        .as_deref()
        .and_then(|id| spaces.iter().find(|s| s.id == id));
    let session = session_for(sessions, chat);
    let (_, status_age) = status_of(session.as_ref());
    let now = chrono::Utc::now();
    let status = zeron_proto::view::display_status(chat, session.as_ref(), now);
    json!({
        "id": chat.id,
        "title": chat.title,
        "project": space.map(|s| json!({
            "id": s.id,
            "name": s.display_name(),
            "path": s.path,
        })),
        "deviceId": chat.device_id,
        "cwd": chat.cwd.clone().or_else(|| space.map(|s| s.path.clone())),
        "branch": chat.branch,
        "harness": chat.config.as_ref().map(|c| c.harness),
        "model": chat.config.as_ref().and_then(|c| c.model.clone()),
        "reasoning": chat.config.as_ref().and_then(|c| c.reasoning),
        "archived": chat.archived,
        "parentChatId": chat.parent_chat_id,
        "childKind": chat.child_kind,
        "status": status,
        "sessionStatus": session.as_ref().map(|s| s.status),
        "statusStale": session.as_ref().is_some_and(|s| zeron_proto::view::session_stale(s, now)),
        "lastTurnOutcome": session.as_ref().and_then(|s| s.last_turn_outcome),
        "terminalActivity": session.as_ref().and_then(|s| s.terminal_activity.as_ref()),
        "waitingOn": zeron_proto::view::waiting(session.as_ref(), now).map(|w| &w.on),
        "statusAgeSecs": status_age,
        "lastMessageAt": chat.last_message_at,
        "lastMessagePreview": chat.last_message_preview,
        "createdAt": chat.created_at,
    })
}

impl Tools {
    pub fn new(zeron: Arc<Zeron>) -> Self {
        Self::with_pool(zeron, None)
    }

    pub fn with_pool(
        zeron: Arc<Zeron>,
        pool: Option<Arc<dyn crate::pool::ExternalMcpPool>>,
    ) -> Self {
        Self {
            zeron,
            pool,
            revocation: std::sync::OnceLock::new(),
            grant_id: std::sync::OnceLock::new(),
            exec_target: std::sync::OnceLock::new(),
            dispatch_gates: std::sync::OnceLock::new(),
            wait_observer: None,
            dispatch_observer: None,
            pending_turns: Default::default(),
            plugins: Default::default(),
            command_state: Default::default(),
        }
    }

    pub(crate) fn attach_revocation(&self, revocation: Arc<crate::pool::GrantRevocation>) {
        let _ = self.revocation.set(revocation);
    }

    pub(crate) fn attach_grant_id(&self, id: u64) {
        let _ = self.grant_id.set(id);
    }

    pub(crate) fn attach_exec_target(&self, doc_id: String, execution_key: String) {
        let _ = self.exec_target.set((doc_id, execution_key));
    }

    pub(crate) fn attach_dispatch_gates(
        &self,
        run_gate: Arc<std::sync::Mutex<bool>>,
        grant_gate: Arc<std::sync::Mutex<bool>>,
    ) {
        let _ = self.dispatch_gates.set((run_gate, grant_gate));
    }

    pub(crate) fn session_scope(&self) -> crate::pool::SessionScope {
        match self.revocation.get() {
            Some(rev) => {
                crate::pool::SessionScope::from_origin_with_revocation(self.zeron.origin(), rev.clone())
            }
            None => crate::pool::SessionScope::from_origin(self.zeron.origin()),
        }
    }

    pub fn with_wait_observer(mut self, observer: BlockingWaitObserver) -> Self {
        self.wait_observer = Some(observer);
        self
    }

    pub fn with_dispatch_observer(mut self, observer: ToolDispatchObserver) -> Self {
        self.dispatch_observer = Some(observer);
        self
    }

    #[must_use]
    pub(crate) fn notify_authenticated_dispatch(
        &self,
        server: &str,
        tool: &str,
        badge: Option<Value>,
        from_cli: bool,
        peer_pid: Option<u32>,
    ) -> bool {
        let emit = || {
            if let Some(chat_id) = self.zeron.origin().chat_id.as_deref()
                && let Some(obs) = &self.dispatch_observer
            {
                let (exec_doc_id, execution_key) = match self.exec_target.get() {
                    Some((doc_id, key)) => (Some(doc_id.clone()), Some(key.clone())),
                    None => (None, None),
                };
                obs(
                    chat_id,
                    AuthenticatedToolDispatch {
                        server: server.to_owned(),
                        tool: tool.to_owned(),
                        badge,
                        from_cli,
                        peer_pid,
                        grant_id: self.grant_id.get().copied(),
                        exec_doc_id,
                        execution_key,
                    },
                );
            }
        };
        if let Some((run_gate, grant_gate)) = self.dispatch_gates.get() {
            let run_closed = run_gate.lock().unwrap_or_else(|e| e.into_inner());
            if *run_closed {
                return false;
            }
            if !Arc::ptr_eq(run_gate, grant_gate) {
                let grant_closed = grant_gate.lock().unwrap_or_else(|e| e.into_inner());
                if *grant_closed {
                    return false;
                }
                emit();
                return true;
            }
            emit();
            return true;
        }
        emit();
        true
    }

    fn enter_blocking_wait(&self) -> Option<BlockingWaitGuard> {
        let chat_id = self.zeron.origin().chat_id.as_deref()?;
        let obs = self.wait_observer.as_ref()?.clone();
        let wait_id = NEXT_WAIT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        obs(chat_id, wait_id, true);
        Some(BlockingWaitGuard {
            observer: Some(obs),
            chat_id: chat_id.to_owned(),
            wait_id,
        })
    }

    pub fn allows_external_pool_calls(&self) -> bool {
        self.zeron.origin().allows_external_pool_calls()
    }

    pub fn external_server_names(&self) -> Vec<String> {
        self.pool
            .as_ref()
            .map(|p| p.ready_server_names())
            .unwrap_or_default()
    }

    pub fn side_chats_only(&self) -> bool {
        self.zeron.origin().side_chats_only
    }

    pub fn delegation(&self) -> Delegation {
        let origin = self.zeron.origin();
        match origin.chat_id {
            Some(_) => origin.delegation,
            None => Delegation::Off,
        }
    }

    pub fn waits_on_background(&self) -> bool {
        let origin = self.zeron.origin();
        origin.chat_id.is_some() && origin.waits_on_background
    }

    pub fn list(&self) -> Vec<ToolDef> {
        let in_chat = self.zeron.origin().chat_id.is_some();
        let waits = self.waits_on_background();
        let has_pool = self.pool.is_some() && self.allows_external_pool_calls();
        let mut tools = catalog();
        delegation::adapt(&mut tools, self.delegation());
        tools
            .into_iter()
            .filter(|tool| match tool.name {
                SHOW_VISUAL | SHOW_IMAGE => in_chat,
                WAIT_ON_BACKGROUND => waits,
                mcp_servers::MCP_TOOLS | mcp_servers::MCP_CALL => has_pool,
                _ => true,
            })
            .collect()
    }

    pub fn is_compact_bridge(&self) -> bool {
        self.zeron.origin().compact_bridge
    }

    pub async fn list_for_mcp(&self, full_override: bool) -> Vec<ListedTool> {
        self.list_for_mcp_with_source(full_override, None)
            .await
            .unwrap_or_default()
    }

    pub(crate) async fn list_for_mcp_with_source(
        &self,
        full_override: bool,
        peer_pid: Option<u32>,
    ) -> Result<Vec<ListedTool>, String> {
        if full_override
            && !self.notify_authenticated_dispatch("zeron", "tool.list", None, true, peer_pid)
        {
            return Err("grant revoked".into());
        }
        if self.is_compact_bridge() && !full_override {
            return Ok(compact_bridge_catalog()
                .into_iter()
                .map(ListedTool::from)
                .collect());
        }
        Ok(self.list_all().await)
    }

    pub fn has(&self, name: &str) -> bool {
        matches!(name, ZERON_DISCOVER | ZERON_CALL) || self.list().iter().any(|t| t.name == name)
    }

    pub async fn call_mcp(&self, name: &str, args: Value) -> Result<ToolOutcome, String> {
        self.call_mcp_with_source(name, args, false, None).await
    }

    pub(crate) async fn call_mcp_with_source(
        &self,
        name: &str,
        args: Value,
        from_cli: bool,
        peer_pid: Option<u32>,
    ) -> Result<ToolOutcome, String> {
        match name {
            mcp_servers::MCP_CALL => {
                let parsed: mcp_servers::McpCallArgs =
                    serde_json::from_value(if args.is_null() { json!({}) } else { args })
                        .map_err(|e| format!("invalid arguments: {e}"))?;
                if !self.notify_authenticated_dispatch(
                    &parsed.server,
                    &parsed.tool,
                    None,
                    from_cli,
                    peer_pid,
                ) {
                    return Err("grant revoked".into());
                }
                self.mcp_call_raw(parsed).await.map(ToolOutcome::Raw)
            }
            ZERON_CALL => Box::pin(self.zeron_call_outcome(args, from_cli, peer_pid)).await,
            _ => {
                let badge = zeron_proto::delegation::badge(&zeron_proto::ToolCall::Mcp {
                    server: "zeron".into(),
                    tool: name.to_owned(),
                    input: Some(args.clone()),
                });
                if !self.notify_authenticated_dispatch("zeron", name, badge, from_cli, peer_pid) {
                    return Err("grant revoked".into());
                }
                self.call(name, args).await.map(ToolOutcome::Value)
            }
        }
    }

    pub async fn call(&self, name: &str, args: Value) -> Result<Value, String> {
        let result = match name {
            ZERON_DISCOVER => return Box::pin(self.zeron_discover(args)).await,
            ZERON_CALL => return Box::pin(self.zeron_call(args)).await,
            "whoami" => self.whoami().await,
            "list_devices" => self.list_devices().await,
            DEVICE_STATS => self.device_stats(parse(args)?).await,
            "list_projects" => self.list_projects(parse(args)?).await,
            "list_harnesses" => self.list_harnesses(parse(args)?).await,
            "list_models" => self.list_models(parse(args)?).await,
            "list_chats" => Box::pin(self.list_chats(parse(args)?)).await,
            "get_chat" => Box::pin(self.get_chat(parse(args)?)).await,
            "create_chat" => Box::pin(self.create_chat(parse(args)?, 0)).await,
            "create_chats" => Box::pin(self.batch(parse(args)?, true)).await,
            "send_messages" => Box::pin(self.batch(parse(args)?, false)).await,
            "read_chat" => self.read_chat(parse(args)?).await,
            "send_message" => Box::pin(self.send_message(parse(args)?, 0)).await,
            "wait_for_turn" => Box::pin(self.wait_for_turn(parse(args)?)).await,
            "interrupt_chat" => self.interrupt_chat(parse(args)?).await,
            "respond_to_input" => self.respond_to_input(parse(args)?).await,
            "archive_chat" => self.archive_chat(parse(args)?).await,
            delegation::TASK_STATUS if self.has(name) => self.task_status(parse(args)?).await,
            delegation::CANCEL_TASK if self.has(name) => self.cancel_task(parse(args)?).await,
            SHOW_VISUAL => self.show_visual(parse(args)?).await,
            SHOW_IMAGE => self.show_image(parse(args)?).await,
            WAIT_ON_BACKGROUND => self.wait_on_background(parse(args)?).await,
            plugins::CREATE_PLUGIN => return self.create_plugin(args).await,
            plugins::LIST_PLUGINS => return self.list_plugins().await,
            plugins::DESCRIBE_ELEMENTS => return self.describe_elements().await,
            plugins::PLUGIN_STATUS => return self.plugin_status(args).await,
            plugins::INSTALL_PLUGIN => return self.install_plugin(args).await,
            plugins::UPDATE_PLUGIN => return self.update_plugin(args).await,
            plugins::EXPORT_PLUGIN => return self.export_plugin(args).await,
            plugins::LIST_TEMPLATES
            | plugins::CREATE_TEMPLATE
            | plugins::USE_TEMPLATE
            | plugins::TEMPLATE_STATUS
            | plugins::DELETE_TEMPLATE
            | plugins::DESCRIBE_APP => {
                return self.templates(name, args).await;
            }
            plugins::EXPORT_TEMPLATE | plugins::IMPORT_TEMPLATE => {
                return self.template_packages(name, args).await;
            }
            command if commands::NAMES.contains(&command) => {
                return self.commands(command, args).await;
            }
            theme if themes::NAMES.contains(&theme) => {
                return self.themes(theme, args).await;
            }
            tool if mcp_servers::NAMES.contains(&tool) => {
                return self.mcp_servers(tool, args).await;
            }
            plugin if is_plugin_tool_name(plugin) => {
                return self.call_plugin_tool(plugin, args).await;
            }
            other => return Err(format!("unknown tool: {other}")),
        };
        result.map_err(|e| format!("{e:#}"))
    }

    async fn zeron_discover(&self, raw: Value) -> Result<Value, String> {
        let args: ZeronDiscoverArgs =
            serde_json::from_value(if raw.is_null() { json!({}) } else { raw })
                .map_err(|e| format!("invalid arguments: {e}"))?;
        let has_server = args
            .server
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let kind = match args.kind.as_deref().map(str::trim) {
            Some("mcp") => "mcp",
            Some("zeron") => "zeron",
            Some("") | None => {
                if has_server {
                    "mcp"
                } else {
                    "zeron"
                }
            }
            Some(other) => return Err(format!("unknown kind: {other:?} (expected \"zeron\" or \"mcp\")")),
        };
        if kind == "mcp" {
            return self
                .mcp_tools(mcp_servers::McpToolsArgs {
                    server: args.server,
                    search: args.search,
                    tool: args.tool,
                    refresh: args.refresh,
                })
                .await;
        }
        let all = self.list_all().await;
        if let Some(target) = args.tool.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            let found = all
                .iter()
                .find(|t| t.name == target)
                .or_else(|| all.iter().find(|t| t.name.eq_ignore_ascii_case(target)))
                .ok_or_else(|| format!("Zeron tool '{target}' not found"))?;
            let out = serde_json::to_value(found).map_err(|e| e.to_string())?;
            return Ok(enrich_tool_schema(out));
        }
        let needle = args
            .search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let tools: Vec<Value> = all
            .iter()
            .filter_map(|t| {
                if matches!(t.name.as_str(), mcp_servers::MCP_TOOLS | mcp_servers::MCP_CALL) {
                    return None;
                }
                if let Some(ref q) = needle
                    && !t.name.to_ascii_lowercase().contains(q)
                    && !t.description.to_ascii_lowercase().contains(q)
                {
                    return None;
                }
                Some(json!({
                    "name": t.name,
                    "description": crate::pool::summarize_description(&t.description, 140),
                }))
            })
            .collect();
        let external_servers = if self.allows_external_pool_calls() {
            self.external_server_names()
        } else {
            Vec::new()
        };
        Ok(json!({
            "tools": tools,
            "externalServers": external_servers,
        }))
    }

    async fn zeron_call_outcome(
        &self,
        raw: Value,
        from_cli: bool,
        peer_pid: Option<u32>,
    ) -> Result<ToolOutcome, String> {
        let args: ZeronCallArgs =
            serde_json::from_value(if raw.is_null() { json!({}) } else { raw })
                .map_err(|e| format!("invalid arguments: {e}"))?;
        let tool = args.tool.trim().to_owned();
        if tool.is_empty() {
            return Err("`tool` is required".into());
        }
        let server = args
            .server
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let kind = match args.kind.as_deref().map(str::trim) {
            Some("mcp") => "mcp",
            Some("zeron") => "zeron",
            Some("") | None => {
                if server.is_some() {
                    "mcp"
                } else {
                    "zeron"
                }
            }
            Some(other) => return Err(format!("unknown kind: {other:?} (expected \"zeron\" or \"mcp\")")),
        };
        let arguments = if args.arguments.is_null() {
            json!({})
        } else {
            args.arguments
        };
        if kind == "mcp" {
            let server = server
                .ok_or_else(|| "calling an external MCP tool requires `server`".to_owned())?;
            if !self.notify_authenticated_dispatch(&server, &tool, None, from_cli, peer_pid) {
                return Err("grant revoked".into());
            }
            return self
                .mcp_call_raw(mcp_servers::McpCallArgs {
                    server,
                    tool,
                    arguments,
                })
                .await
                .map(ToolOutcome::Raw);
        }
        if matches!(tool.as_str(), ZERON_DISCOVER | ZERON_CALL) {
            return Err(format!("call `{tool}` directly rather than recursively"));
        }
        if !self.has(&tool) && !is_plugin_tool_name(&tool) {
            return Err(format!("unknown Zeron tool: {tool}"));
        }
        Box::pin(self.call_mcp_with_source(&tool, arguments, from_cli, peer_pid)).await
    }

    async fn zeron_call(&self, raw: Value) -> Result<Value, String> {
        match Box::pin(self.zeron_call_outcome(raw, false, None)).await? {
            ToolOutcome::Value(v) => Ok(v),
            ToolOutcome::Raw(result) => {
                if result.is_error {
                    let text: Vec<&str> = result
                        .content
                        .iter()
                        .filter_map(|c| {
                            (c.get("type").and_then(Value::as_str) == Some("text"))
                                .then(|| c.get("text").and_then(Value::as_str))
                                .flatten()
                        })
                        .collect();
                    let message = if !text.is_empty() {
                        text.join("\n")
                    } else {
                        serde_json::to_string(&result.content)
                            .unwrap_or_else(|_| "MCP tool failed".into())
                    };
                    return Err(message);
                }
                serde_json::to_value(result).map_err(|e| e.to_string())
            }
        }
    }

    async fn batch(&self, args: BatchArgs, create: bool) -> anyhow::Result<Value> {
        anyhow::ensure!(
            (1..=MAX_BATCH).contains(&args.requests.len()),
            "requests must contain between 1 and {MAX_BATCH} items"
        );
        let results = futures::future::join_all(args.requests.into_iter().enumerate().map(
            |(index, args)| async move {
                let result = if create {
                    match serde_json::from_value(args) {
                        Ok(args) => Box::pin(self.create_chat(args, index)).await,
                        Err(error) => Err(error.into()),
                    }
                } else {
                    match serde_json::from_value(args) {
                        Ok(args) => Box::pin(self.send_message(args, index)).await,
                        Err(error) => Err(error.into()),
                    }
                };
                match result {
                    Ok(result) => json!({"index": index, "isError": false, "result": result}),
                    Err(error) => {
                        json!({"index": index, "isError": true, "error": error.to_string()})
                    }
                }
            },
        ))
        .await;
        Ok(json!({"results": results}))
    }

    async fn whoami(&self) -> anyhow::Result<Value> {
        let origin = self.zeron.origin().clone();
        let local_device = self.zeron.local_device_id().await?;
        let engine = self.zeron.engine_info().await.unwrap_or(Value::Null);
        let chat = match origin.chat_id.as_deref() {
            Some(id) => match self.zeron.resolve_chat(id).await {
                Ok(chat) => {
                    let (spaces, sessions) =
                        tokio::try_join!(self.zeron.spaces(), self.zeron.sessions())?;
                    summarize_chat(&chat, &spaces, &sessions)
                }
                Err(_) => json!({ "id": id }),
            },
            None => Value::Null,
        };
        Ok(json!({
            "chat": chat,
            "originDeviceId": origin.device_id,
            "localDeviceId": local_device,
            "workspaceScope": engine.get("workspaceScope").cloned().unwrap_or(Value::Null),
            "note": if origin.chat_id.is_some() {
                "Messages you send are attributed to this chat; it cannot message itself."
            } else {
                "Not running inside a chat: messages are sent without attribution."
            },
        }))
    }

    async fn list_devices(&self) -> anyhow::Result<Value> {
        let (devices, local) =
            tokio::try_join!(self.zeron.devices(), self.zeron.local_device_id())?;
        let now = chrono::Utc::now();
        Ok(json!({
            "devices": devices.iter().map(|d| json!({
                "id": d.id,
                "name": d.name,
                "platform": d.platform,
                "local": d.id == local,
                "online": d.id == local
                    || d.last_seen_at.is_some_and(|at| now - at <= chrono::Duration::seconds(ONLINE_SECS)),
                "lastSeenAt": d.last_seen_at,
                "version": d.version,
            })).collect::<Vec<_>>()
        }))
    }

    async fn device_stats(&self, args: DeviceArgs) -> anyhow::Result<Value> {
        let (devices, local) =
            tokio::try_join!(self.zeron.devices(), self.zeron.local_device_id())?;
        let device = self.zeron.resolve_device_id(args.device.as_deref()).await?;
        let mut params = json!({});
        if device != local {
            params["targetDeviceId"] = json!(device);
        }
        let stats = match self
            .zeron
            .call_rpc(zeron_rpc::methods::DEVICE_STATS, params)
            .await
        {
            Ok(stats) => stats,
            Err(zeron_rpc::RpcError::UnknownMethod(_)) => anyhow::bail!(
                "This device's running Zeron is too old to report stats: update Zeron and restart it"
            ),
            Err(error) => anyhow::bail!("{error}"),
        };
        let name = devices.iter().find(|d| d.id == device).map(|d| d.name.clone());
        Ok(json!({
            "device": { "id": device, "name": name, "local": device == local },
            "stats": stats,
        }))
    }

    async fn list_projects(&self, args: DeviceArgs) -> anyhow::Result<Value> {
        let (mut spaces, devices) = tokio::try_join!(self.zeron.spaces(), self.zeron.devices())?;
        if let Some(device) = args.device.as_deref() {
            let device = self.zeron.resolve_device_id(Some(device)).await?;
            spaces.retain(|s| s.device_id == device);
        }
        let device_name = |id: &str| devices.iter().find(|d| d.id == id).map(|d| d.name.clone());
        Ok(json!({
            "projects": spaces.iter().map(|s| json!({
                "id": s.id,
                "name": s.display_name(),
                "path": s.path,
                "deviceId": s.device_id,
                "deviceName": device_name(&s.device_id),
                "git": s.git_detected,
            })).collect::<Vec<_>>()
        }))
    }

    async fn list_harnesses(&self, args: DeviceArgs) -> anyhow::Result<Value> {
        let device = match args.device.as_deref() {
            Some(key) => Some(self.zeron.resolve_device_id(Some(key)).await?),
            None => None,
        };
        let harnesses = self.zeron.harnesses_on(device.as_deref()).await?;
        Ok(json!({
            "harnesses": harnesses.iter().map(|h| json!({
                "id": h.id,
                "name": h.name,
                "available": h.available(),
                "connected": h.connected(),
                "signedIn": h.signed_in,
                "installed": h.installed,
                "steersMidTurn": h.steers_mid_turn(),
                "reasoningLevels": h.reasoning_levels,
                "accessModes": h.access_modes,
                "supportsPlan": h.supports_plan,
            })).collect::<Vec<_>>()
        }))
    }

    async fn list_models(&self, args: ListModelsArgs) -> anyhow::Result<Value> {
        let harness: HarnessId =
            parse_enum("harness", &args.harness).map_err(anyhow::Error::msg)?;
        let device = match args.device.as_deref() {
            Some(key) => Some(self.zeron.resolve_device_id(Some(key)).await?),
            None => None,
        };
        let models = self.zeron.models_on(harness, device.as_deref()).await?;
        Ok(json!({
            "harness": harness,
            "models": models.iter().map(|m| json!({
                "id": m.id,
                "label": m.label,
                "description": m.description,
                "reasoningLevels": m.reasoning_levels,
            })).collect::<Vec<_>>()
        }))
    }

    async fn list_chats(&self, args: ListChatsArgs) -> anyhow::Result<Value> {
        let (mut chats, spaces, sessions) = tokio::try_join!(
            self.zeron.chats(),
            self.zeron.spaces(),
            self.zeron.sessions()
        )?;
        if let Some(project) = args.project.as_deref() {
            let (space, _) = self
                .zeron
                .resolve_target(Some(project), args.device.as_deref())
                .await?;
            let space = space.expect("project provided");
            chats.retain(|c| c.space_id.as_deref() == Some(space.id.as_str()));
        }
        if args.device.is_some() {
            let device = self.zeron.resolve_device_id(args.device.as_deref()).await?;
            chats.retain(|c| c.device_id == device);
        }
        if !args.include_archived {
            chats.retain(|c| !c.archived);
        }
        if let Some(parent) = args.parent.as_deref() {
            let parent = self.zeron.resolve_chat(parent).await?;
            chats.retain(|c| c.parent_chat_id.as_deref() == Some(parent.id.as_str()));
        }
        chats.sort_by(|a, b| {
            let a_at = a.last_message_at.unwrap_or(a.created_at);
            let b_at = b.last_message_at.unwrap_or(b.created_at);
            b_at.cmp(&a_at)
        });
        let total = chats.len();
        let limit = args.limit.unwrap_or(50).clamp(1, 500);
        Ok(json!({
            "total": total,
            "chats": chats.iter().take(limit)
                .map(|c| summarize_chat(c, &spaces, &sessions))
                .collect::<Vec<_>>()
        }))
    }

    async fn get_chat(&self, args: ChatArgs) -> anyhow::Result<Value> {
        let chat = self.zeron.resolve_chat(&args.chat).await?;
        let (spaces, sessions) = tokio::try_join!(self.zeron.spaces(), self.zeron.sessions())?;
        let mut summary = summarize_chat(&chat, &spaces, &sessions);
        match self
            .zeron
            .window_of(&chat, TranscriptWindow::tail(1))
            .await
        {
            Ok(view) => {
                let rendered = render_entries(&view.entries, RenderOptions::default());
                summary["messageCount"] = json!(view.info.total);
                summary["pendingInput"] = if summary["statusStale"] == true {
                    Value::Null
                } else {
                    json!(view.info.pending_input)
                };
                summary["lastMessage"] = rendered.last().map(|m| json!(m)).unwrap_or(Value::Null);
            }
            Err(error) => summary["transcriptError"] = json!(format!("{error:#}")),
        }
        Ok(summary)
    }

    async fn create_chat(&self, args: CreateChatArgs, index: usize) -> anyhow::Result<Value> {
        let explicit_parent = args
            .parent
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty());
        anyhow::ensure!(
            args.kind != Some(ChatKind::Chat) || explicit_parent.is_none(),
            "kind chat cannot have a parent"
        );
        let parent_chat_id = if args.kind == Some(ChatKind::Chat) {
            None
        } else {
            match explicit_parent {
                Some(key) => Some(self.zeron.resolve_chat(key).await?.id),
                None => self.zeron.origin().chat_id.clone(),
            }
            .filter(|parent| !zeron_proto::voice::is_orchestrator_chat(parent))
        };
        anyhow::ensure!(
            !matches!(args.kind, Some(ChatKind::Side | ChatKind::Subagent)) || parent_chat_id.is_some(),
            "kind {} requires a parent or origin chat",
            if args.kind == Some(ChatKind::Side) { "side" } else { "subagent" }
        );
        let kind = match (args.kind, parent_chat_id.is_some()) {
            (_, false) => ChatKind::Chat,
            (Some(ChatKind::Side), true) => ChatKind::Side,
            (_, true) => ChatKind::Subagent,
        };

        let mut ceiling = AccessMode::FullAccess;
        let mut sandbox_ceiling = SandboxLevel::DangerFullAccess;
        let mut own: Option<Chat> = None;
        if let Some(origin) = self.zeron.origin().chat_id.as_deref()
            && !zeron_proto::voice::is_orchestrator_chat(origin)
        {
            let origin = self.zeron.resolve_chat(origin).await?;
            anyhow::ensure!(
                origin.parent_chat_id.is_none(),
                "A delegated chat can't create chats of its own. Do the work in this chat, or ask the chat that started you."
            );
            if let Some(config) = &origin.config {
                ceiling = config.access;
                sandbox_ceiling = config.sandbox;
            }
            own = Some(origin);
        }
        let mut parent_chat = None;
        if let Some(parent) = parent_chat_id.as_deref() {
            let parent = self.zeron.resolve_chat(parent).await?;
            anyhow::ensure!(
                parent.parent_chat_id.is_none(),
                "{} is itself a delegated chat: only top-level chats have side chats.",
                parent.title.as_deref().unwrap_or(&parent.id)
            );
            parent_chat = Some(parent);
        }
        let (space, device_id) = self
            .zeron
            .resolve_target(args.project.as_deref(), args.device.as_deref())
            .await?;
        let own_model = own
            .as_ref()
            .and_then(|own| own.config.as_ref())
            .map(|c| (c.harness, c.model.clone()));
        let inherited = own
            .filter(|_| kind == ChatKind::Subagent && self.delegation() == Delegation::Parent)
            .filter(|own| {
                args.project.is_none() && !args.cloud && own.device_id == device_id && parent_chat_id.as_deref() == Some(own.id.as_str())
            });
        let mut space = match inherited.as_ref().and_then(|own| own.space_id.as_deref()) {
            Some(id) if space.is_none() => self.zeron.spaces().await?.into_iter().find(|s| s.id == id),
            _ => space,
        };
        let mut worktree_spec = None;
        if args.isolation == Some(Isolation::Worktree) {
            anyhow::ensure!(
                args.prompt.as_deref().map(str::trim).is_some_and(|prompt| !prompt.is_empty()),
                "isolation \"worktree\" requires a prompt in the same create_chat or create_chats request"
            );
            anyhow::ensure!(
                args.cwd.as_deref().map(str::trim).is_none_or(str::is_empty),
                "isolation \"worktree\" cannot be combined with cwd: the worktree is created from the parent's checkout"
            );
            anyhow::ensure!(
                args.branch.as_deref().map(str::trim).is_none_or(str::is_empty),
                "isolation \"worktree\" cannot be combined with branch: the new worktree's branch is generated"
            );
            anyhow::ensure!(
                kind == ChatKind::Subagent,
                "isolation \"worktree\" is only meaningful for kind subagent"
            );
            anyhow::ensure!(
                !args.cloud,
                "isolation \"worktree\" cannot be combined with cloud"
            );
            let parent = parent_chat
                .as_ref()
                .context("isolation \"worktree\" needs a parent chat")?;
            anyhow::ensure!(
                parent.device_id == device_id,
                "isolation \"worktree\" only works on the parent chat's device"
            );
            let spaces = self.zeron.spaces().await?;
            let parent_space = parent
                .space_id
                .as_deref()
                .and_then(|id| spaces.iter().find(|s| s.id == id))
                .context("isolation \"worktree\" needs the parent's project; projectless chats only run shared")?;
            if let Some(space) = &space {
                anyhow::ensure!(
                    space.id == parent_space.id,
                    "isolation \"worktree\" uses the parent's project; omit project or pass that project"
                );
            } else {
                space = Some(parent_space.clone());
            }
            let cwd = parent
                .cwd
                .clone()
                .filter(|cwd| !zeron_proto::projectless::is_projectless_cwd(Some(cwd)))
                .unwrap_or_else(|| parent_space.path.clone());
            worktree_spec = Some(
                parent_worktree_spec(&cwd, Some(parent_space.id.clone()))
                    .await
                    .context("can't prepare isolation \"worktree\"")?,
            );
        }
        let harnesses = self.zeron.harnesses_on(Some(&device_id)).await?;
        let harness = match args.harness.as_deref() {
            Some(raw) if args.cloud => {
                let id: HarnessId = parse_enum("harness", raw).map_err(anyhow::Error::msg)?;
                anyhow::ensure!(
                    CLOUD_HARNESSES.contains(&id),
                    "Cloud doesn't run {raw}: it runs the built-in agents only"
                );
                id
            }
            None if args.cloud => CLOUD_HARNESSES[0],
            Some(raw) => {
                let id: HarnessId = parse_enum("harness", raw).map_err(anyhow::Error::msg)?;
                anyhow::ensure!(
                    harnesses.iter().any(|h| h.id == id && h.available()),
                    "harness {raw} is not available on device {device_id} (see list_harnesses with device)"
                );
                id
            }
            None => default_harness(&harnesses).with_context(|| format!("device {device_id}"))?,
        };
        if let Some(model) = args.model.as_deref().filter(|_| !args.cloud) {
            let models = self.zeron.models_on(harness, Some(&device_id)).await?;
            anyhow::ensure!(
                models.iter().any(|m| m.id == model),
                "model {model:?} is not offered by {harness:?} on device {device_id}; available: {}",
                models
                    .iter()
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        let model = match args.model.clone() {
            Some(model) => Some(model),
            None if args.cloud => None,
            None => match own_model
                .filter(|(own_harness, _)| *own_harness == harness)
                .and_then(|(_, model)| model)
            {
                Some(inherited) => self
                    .zeron
                    .models_on(harness, Some(&device_id))
                    .await
                    .ok()
                    .filter(|models| models.iter().any(|m| m.id == inherited))
                    .map(|_| inherited),
                None => None,
            },
        };
        let reasoning: Option<ReasoningLevel> = match args.reasoning.as_deref() {
            Some(raw) => Some(parse_enum("reasoning level", raw).map_err(anyhow::Error::msg)?),
            None => None,
        };
        let asked_sandbox: SandboxLevel = match args.sandbox.as_deref() {
            Some(raw) => parse_enum("sandbox", raw).map_err(anyhow::Error::msg)?,
            None => SandboxLevel::WorkspaceWrite,
        };
        let modes = harnesses
            .iter()
            .find(|h| h.id == harness)
            .filter(|_| !args.cloud)
            .map(|info| info.access_modes.as_slice())
            .unwrap_or_default();
        let asked_access: AccessMode = match args.access.as_deref() {
            Some(raw) => parse_enum("access", raw).map_err(anyhow::Error::msg)?,
            None => delegation::inherited_access(ceiling, modes),
        };
        let (sandbox, access, capped) =
            zeron_proto::cap_access((asked_sandbox, asked_access), (sandbox_ceiling, ceiling));
        let capped = capped.then(|| {
            format!(
                "This chat runs {} in a {} sandbox, so the new chat runs with no more: {}, {} sandbox (asked {}, {}).",
                ceiling.label(),
                sandbox_ceiling.label(),
                access.label(),
                sandbox.label(),
                asked_access.label(),
                asked_sandbox.label(),
            )
        });
        if let Some(info) = harnesses.iter().find(|h| h.id == harness).filter(|_| !args.cloud) {
            let modes = &info.access_modes;
            anyhow::ensure!(
                access.is_full_access() || modes.contains(&access),
                "{harness:?} on device {device_id} cannot run {} (accessModes: {})",
                access.label(),
                modes.iter().map(|m| m.label()).collect::<Vec<_>>().join(", ")
            );
            anyhow::ensure!(
                !args.plan || info.supports_plan,
                "{harness:?} on device {device_id} has no plan mode"
            );
        }
        let config = ChatConfig {
            harness,
            model: model.clone(),
            reasoning,
            unrecognized_reasoning: None,
            unrecognized_sandbox: None,
            model_options: Default::default(),
            sandbox,
            access,
            plan: args.plan,
        };

        let chat_id = uuid::Uuid::new_v4().to_string();
        let mut mutate = json!({
            "op": "createChat",
            "chatId": chat_id,
            "deviceId": device_id,
            "config": config,
        });
        if let Some(space) = &space {
            mutate["spaceId"] = json!(space.id);
        }
        if let Some(parent) = &parent_chat_id {
            mutate["parentChatId"] = json!(parent);
            mutate["childKind"] = json!(match kind {
                ChatKind::Side => zeron_proto::ChildKind::Side,
                _ => zeron_proto::ChildKind::Subagent,
            });
        }
        if let Some(branch) = args
            .branch
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
        {
            mutate["branch"] = json!(branch);
        }
        let mut cwd = if worktree_spec.is_some() {
            None
        } else {
            args.cwd
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .map(str::to_owned)
                .or_else(|| inherited.as_ref().and_then(|own| own.cwd.clone()))
        };
        if space.is_none()
            && cwd.is_none()
            && !args.cloud
            && self.zeron.devices().await?.iter().any(|d| {
                d.id == device_id
                    && d.capabilities
                        .iter()
                        .any(|c| c == zeron_proto::capabilities::PROJECTLESS_SCRATCH_V1)
            })
        {
            cwd = Some(zeron_proto::projectless::scratch_cwd(
                &chat_id,
                chrono::Utc::now(),
            ));
        }
        if let Some(cwd) = &cwd {
            mutate["cwd"] = json!(cwd);
        }
        if args.cloud {
            mutate["cloud"] = json!(true);
        }
        let created = self.zeron.mutate(mutate).await?;
        let (device_id, cwd) = if args.cloud {
            (
                created["deviceId"]
                    .as_str()
                    .map(str::to_owned)
                    .context("the engine didn't name the Cloud machine")?,
                created["cwd"].as_str().map(str::to_owned).or(cwd),
            )
        } else {
            (device_id, cwd)
        };
        if let Some(title) = args
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            self.zeron
                .mutate(json!({ "op": "renameChat", "chatId": chat_id, "title": title }))
                .await?;
        }

        Box::pin(self.note_handed(index, &chat_id, args.title.as_deref(), false)).await;

        let signed_out = harnesses
            .iter()
            .find(|h| h.id == harness)
            .is_some_and(|h| h.signed_in == Some(false));
        let mut result = json!({
            "chatId": chat_id,
            "kind": kind,
            "deviceId": device_id,
            "project": space.as_ref().map(|s| json!({ "id": s.id, "name": s.display_name(), "path": s.path })),
            "harness": harness,
            "model": model,
            "reasoning": reasoning,
            "title": args.title,
            "parentChatId": parent_chat_id,
        });
        if let Some(capped) = &capped {
            result["accessCapped"] = json!(capped);
        }
        if signed_out {
            result["warning"] = json!(format!(
                "{harness:?} does not look signed in on this device, so its first turn may fail. Pick a connected harness (list_harnesses) if it does."
            ));
        }
        if let Some(prompt) = args.prompt.filter(|p| !p.trim().is_empty()) {
            let chat = Chat {
                id: chat_id.clone(),
                device_id: device_id.clone(),
                title: args.title.clone(),
                archived: false,
                cwd: cwd.clone(),
                branch: args.branch.clone(),
                checkout_id: None,
                source_context: None,
                config: Some(config),
                last_message_preview: None,
                last_message_at: None,
                created_at: chrono::Utc::now(),
                harness_session_id: None,
                harness_session_cwd: None,
                harness_session_harness: None,
                parent_chat_id: parent_chat_id.clone(),
                child_kind: match kind {
                    ChatKind::Side => Some(zeron_proto::ChildKind::Side),
                    ChatKind::Subagent => Some(zeron_proto::ChildKind::Subagent),
                    ChatKind::Chat => None,
                },
                space_id: space.as_ref().map(|s| s.id.clone()),
                last_seen_at: None,
                room_gen: None,
                sleep: None,
            };
            let wait = args.wait || args.mode == Some(delegation::Mode::Wait);
            let message_id = uuid::Uuid::new_v4().to_string();
            let task =
                Box::pin(self.delegate(&chat, &message_id, wait, args.wake, args.title.as_deref())).await?;
            let delivered = Box::pin(self.deliver(
                &chat,
                space.as_ref(),
                &harnesses,
                None,
                worktree_spec.clone(),
                prompt,
                "run",
                message_id,
            ))
            .await;
            let delivered = self.sent_or_discard(task.as_ref(), delivered).await?;
            result["sent"] = delivered.receipt;
            if let Some(task) = &task {
                task.describe(&mut result, wait);
            }
            let pending = Arc::new(PendingTurn {
                baseline: None,
                start: TurnStart {
                    after_message: Some(delivered.message_id),
                },
            });
            self.pending_turns
                .lock()
                .await
                .insert(chat.id.clone(), pending.clone());
            if wait {
                let turn = self
                    .await_pending_turn(&chat, pending, wait_duration(args.timeout_secs))
                    .await;
                if let Some(task) = &task {
                    self.after_wait(task, turn.as_ref().ok(), &mut result).await;
                }
                result["turn"] = turn?;
            }
        }
        Ok(result)
    }

    async fn read_chat(&self, args: ReadChatArgs) -> anyhow::Result<Value> {
        let chat = self.zeron.resolve_chat(&args.chat).await?;
        let limit = args.limit.unwrap_or(40).clamp(1, 500);
        let view = self
            .zeron
            .window_of(
                &chat,
                TranscriptWindow {
                    limit,
                    offset: args.offset,
                    after: None,
                },
            )
            .await?;
        let rendered = render_entries(
            &view.entries,
            RenderOptions {
                include_reasoning: args.include_reasoning,
                include_tools: args.include_tools.unwrap_or(true),
            },
        );
        let total = view.info.total;
        let start = view.info.start;
        Ok(json!({
            "chatId": chat.id,
            "title": chat.title,
            "total": total,
            "returned": rendered.len(),
            "olderRemaining": start,
            "newerSkipped": total - start - view.entries.len(),
            "pendingInput": view.info.pending_input,
            "messages": rendered,
        }))
    }

    async fn send_message(&self, args: SendArgs, index: usize) -> anyhow::Result<Value> {
        let text = args.text.trim();
        if text.is_empty() {
            anyhow::bail!("text is empty");
        }
        let chat = self.zeron.resolve_chat(&args.chat).await?;
        if self.zeron.origin().chat_id.as_deref() == Some(chat.id.as_str()) {
            anyhow::bail!(
                "refusing to send a message to your own chat ({})",
                short(&chat.id)
            );
        }
        let (spaces, sessions) = tokio::try_join!(self.zeron.spaces(), self.zeron.sessions())?;
        let harnesses = if chat.config.is_some() {
            Vec::new()
        } else {
            self.zeron.harnesses_on(Some(&chat.device_id)).await?
        };
        let space = chat
            .space_id
            .as_deref()
            .and_then(|id| spaces.iter().find(|s| s.id == id));
        let baseline = session_for(&sessions, &chat);
        self.ensure_within_reach(&chat, args.peer).await?;
        let (mode, wait) = match args.mode.as_deref().unwrap_or("auto") {
            "async" => ("auto", false),
            "wait" => ("auto", true),
            mode => (mode, args.wait),
        };
        let body = self.attribute(&chat, text).await;
        let mut result = json!({
            "chatId": chat.id,
            "title": chat.title,
        });
        let message_id = uuid::Uuid::new_v4().to_string();
        let child = self.is_delegate(&chat);
        let mut task = if child && mode != "queue" {
            self.delegate(&chat, &message_id, wait, args.wake, chat.title.as_deref())
                .await?
        } else {
            None
        };
        let delivered = self
            .deliver(&chat, space, &harnesses, baseline.as_ref(), None, body, mode, message_id)
            .await;
        let delivered = self.sent_or_discard(task.as_ref(), delivered).await?;
        if child && task.is_none() {
            task = self
                .delegate(&chat, &delivered.message_id, wait, args.wake, chat.title.as_deref())
                .await?;
        }
        Box::pin(self.note_handed(index, &chat.id, None, true)).await;
        result["sent"] = delivered.receipt;
        if let Some(task) = &task {
            task.describe(&mut result, wait);
        }
        let pending = Arc::new(PendingTurn {
            baseline,
            start: TurnStart {
                after_message: Some(delivered.message_id),
            },
        });
        self.pending_turns
            .lock()
            .await
            .insert(chat.id.clone(), pending.clone());
        if wait {
            let turn = self
                .await_pending_turn(&chat, pending, wait_duration(args.timeout_secs))
                .await;
            if let Some(task) = &task {
                self.after_wait(task, turn.as_ref().ok(), &mut result).await;
            }
            result["turn"] = turn.unwrap_or_else(|error| {
                json!({
                    "outcome": "unknown",
                    "followError": format!("{error:#}"),
                    "replies": [],
                })
            });
        }
        Ok(result)
    }

    async fn wait_for_turn(&self, args: WaitArgs) -> anyhow::Result<Value> {
        let chat = self.zeron.resolve_chat(&args.chat).await?;
        let pending = self.pending_turns.lock().await.get(&chat.id).cloned();
        let turn = match pending {
            Some(pending) => {
                self.await_pending_turn(&chat, pending, wait_duration(args.timeout_secs))
                    .await?
            }
            None => {
                self.await_turn(
                    &chat,
                    None,
                    false,
                    wait_duration(args.timeout_secs),
                    TurnStart::default(),
                )
                .await?
            }
        };
        self.acknowledge_turn(&chat, &turn).await;
        Ok(json!({ "chatId": chat.id, "title": chat.title, "turn": turn }))
    }

    async fn archive_chat(&self, args: ArchiveArgs) -> anyhow::Result<Value> {
        let chat = self.zeron.resolve_chat(&args.chat).await?;
        self.ensure_within_reach(&chat, args.peer).await?;
        let archived = args.archived.unwrap_or(true);
        if archived {
            self.acknowledge_turn(&chat, &json!({ "outcome": "interrupted" })).await;
        }
        self.zeron
            .mutate(json!({ "op": "setChatArchived", "chatId": chat.id, "archived": archived }))
            .await?;
        Ok(json!({ "chatId": chat.id, "title": chat.title, "archived": archived }))
    }

    async fn show_visual(&self, args: ShowVisualArgs) -> anyhow::Result<Value> {
        let chat_id = self
            .zeron
            .origin()
            .chat_id
            .clone()
            .context("show_visual only works from an agent Zeron launched in a chat")?;
        if args.guide {
            return Ok(json!({ "guide": SHOW_VISUAL_GUIDE }));
        }
        if args.script.trim().is_empty() {
            anyhow::bail!("show_visual requires `script` (or pass `guide: true` to read the API reference)");
        }
        if args.title.trim().is_empty() {
            anyhow::bail!("show_visual requires `title`");
        }
        let cwd = self.zeron.origin().cwd.as_deref();
        let assets = read_visual_assets(&args.assets, cwd).await?;
        let shown = self
            .zeron
            .call(
                zeron_rpc::methods::PUBLISH_VISUAL,
                json!({
                    "chatId": chat_id,
                    "title": args.title,
                    "script": args.script,
                    "assets": assets,
                }),
            )
            .await?;
        Ok(json!({
            "visual": shown,
            "message": "Shown to the reader above your reply. Don't mention or describe the visual; reply with only what it doesn't already say.",
        }))
    }

    async fn show_image(&self, args: ShowImageArgs) -> anyhow::Result<Value> {
        use base64::Engine as _;
        let chat_id = self
            .zeron
            .origin()
            .chat_id
            .clone()
            .context("show_image only works from an agent Zeron launched in a chat")?;
        let cwd = self.zeron.origin().cwd.as_deref();
        let bytes = read_image(&args.path, cwd).await?;
        let name = std::path::Path::new(&args.path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "image".into());
        let shown = self
            .zeron
            .call(
                zeron_rpc::methods::PUBLISH_IMAGE,
                json!({
                    "chatId": chat_id,
                    "name": name,
                    "data": base64::engine::general_purpose::STANDARD.encode(bytes),
                }),
            )
            .await?;
        Ok(json!({
            "image": shown,
            "message": "Shown to the reader above your reply. Don't mention or describe the image; reply with only what it doesn't already show.",
        }))
    }

    async fn wait_on_background(&self, args: WaitOnBackgroundArgs) -> anyhow::Result<Value> {
        let chat_id = self
            .zeron
            .origin()
            .chat_id
            .clone()
            .context("wait_on_background only works from an agent Zeron launched in a chat")?;
        let waiting = args.waiting.unwrap_or(true);
        let marked = self
            .zeron
            .call(
                zeron_rpc::methods::AWAIT_BACKGROUND,
                json!({ "chatId": chat_id, "taskIds": args.task_ids, "waiting": waiting }),
            )
            .await?;
        let none_matched = marked["matched"].as_array().is_none_or(Vec::is_empty);
        let message = if none_matched {
            "None of those are running background tasks of yours now (they may have ended): nothing is waited on."
        } else if waiting {
            "This chat reads as waiting on that work after your turn, until it ends and you're woken."
        } else {
            "No longer waited on."
        };
        Ok(json!({
            "matched": marked["matched"],
            "unmatched": marked["unmatched"],
            "message": message,
        }))
    }

    async fn interrupt_chat(&self, args: ActArgs) -> anyhow::Result<Value> {
        let chat = self.zeron.resolve_chat(&args.chat).await?;
        self.ensure_within_reach(&chat, args.peer).await?;
        let command_id = self
            .zeron
            .queue_command(&chat.id, &SessionCommandPayload::Interrupt {})
            .await?;
        self.acknowledge_turn(&chat, &json!({ "outcome": "interrupted" })).await;
        Ok(json!({ "chatId": chat.id, "commandId": command_id }))
    }

    async fn respond_to_input(&self, args: RespondArgs) -> anyhow::Result<Value> {
        let chat = self.zeron.resolve_chat(&args.chat).await?;
        self.ensure_within_reach(&chat, args.peer).await?;
        let request_id = match args.request_id {
            Some(id) => id,
            None => self
                .zeron
                .window_of(&chat, TranscriptWindow::tail(1))
                .await?
                .info
                .pending_input
                .map(|p| p.request_id)
                .ok_or_else(|| {
                    anyhow::anyhow!("chat {} has no pending question", short(&chat.id))
                })?,
        };
        if args.answers.is_empty() {
            anyhow::bail!("answers is empty");
        }
        let answers = args
            .answers
            .into_iter()
            .map(|a| UserInputAnswer {
                question_id: a.question_id,
                labels: a.labels,
            })
            .collect();
        let command_id = self
            .zeron
            .queue_command(
                &chat.id,
                &SessionCommandPayload::RespondInput {
                    request_id: request_id.clone(),
                    answers,
                },
            )
            .await?;
        Ok(json!({ "chatId": chat.id, "requestId": request_id, "commandId": command_id }))
    }

    async fn attribute(&self, target: &Chat, text: &str) -> String {
        let Some(origin_id) = self.zeron.origin().chat_id.as_deref() else {
            return text.to_owned();
        };
        if origin_id == target.id {
            return text.to_owned();
        }
        let title = match self.zeron.resolve_chat(origin_id).await {
            Ok(chat) => chat.title,
            Err(_) => None,
        };
        let label = match title {
            Some(title) if !title.trim().is_empty() => {
                format!("{} ({})", title.trim(), short(origin_id))
            }
            _ => short(origin_id).to_owned(),
        };
        zeron_proto::agent_messages::agent_message(&label, origin_id, text)
    }

    #[allow(clippy::too_many_arguments)]
    async fn deliver(
        &self,
        chat: &Chat,
        space: Option<&Space>,
        harnesses: &[HarnessInfo],
        session: Option<&Session>,
        worktree: Option<WorktreeSpec>,
        text: String,
        mode: &str,
        new_message_id: String,
    ) -> anyhow::Result<Delivered> {
        let harness = chat
            .config
            .as_ref()
            .map(|c| c.harness)
            .map_or_else(|| default_harness(harnesses), Ok)?;
        let (status, _) = status_of(session);
        let live = session.map(|s| s.status).unwrap_or(SessionStatus::Idle);
        let chosen = match mode {
            "auto" => match live {
                SessionStatus::Idle | SessionStatus::Errored => "run",
                SessionStatus::Working => "steer",
                SessionStatus::AwaitingInput => anyhow::bail!(
                    "chat {} is waiting for an answer; use respond_to_input (or mode 'queue' to hold this message for after the turn)",
                    short(&chat.id)
                ),
            },
            "run" | "steer" | "queue" => mode,
            other => anyhow::bail!("unknown mode {other:?}; expected auto, run, steer, or queue"),
        };
        let (id, message_id) = match chosen {
            "run" => {
                let config = chat.config.clone();
                let cwd = chat
                    .cwd
                    .clone()
                    .or_else(|| space.map(|s| s.path.clone()))
                    .unwrap_or_else(|| "~".into());
                let request = RunRequest {
                    mcp: None,
                    prompt: text,
                    harness: Some(harness),
                    model: config.as_ref().and_then(|c| c.model.clone()),
                    reasoning: config.as_ref().and_then(|c| c.reasoning),
                    model_options: config
                        .as_ref()
                        .map(|c| c.model_options.clone())
                        .unwrap_or_default(),
                    cwd,
                    sandbox: config
                        .as_ref()
                        .map(|c| c.sandbox)
                        .unwrap_or(SandboxLevel::WorkspaceWrite),
                    auto_approve: false,
                    access: config.as_ref().map(|c| c.access).unwrap_or_default(),
                    plan: config.as_ref().is_some_and(|c| c.plan),
                    code_mode: false,
                    zeron_mcp_only: false,
                    resume: None,
                    attachments: Vec::new(),
                    worktree,
                    env: Default::default(),
                    extra_mcp: Vec::new(),
                    system_instructions: None,
                    disable_native_subagents: false,
                };
                let id = self
                    .zeron
                    .queue_command(
                        &chat.id,
                        &SessionCommandPayload::Run {
                            request,
                            message_id: new_message_id.clone(),
                        },
                    )
                    .await?;
                (id, new_message_id)
            }
            "steer" => {
                let id = self
                    .zeron
                    .queue_command(
                        &chat.id,
                        &SessionCommandPayload::Steer {
                            prompt: text,
                            message_id: Some(new_message_id.clone()),
                        },
                    )
                    .await?;
                (id, new_message_id)
            }
            _ => {
                let id = self.zeron.queue_message(&chat.id, &text).await?;
                (id.clone(), id)
            }
        };
        Ok(Delivered {
            receipt: json!({
                "delivery": chosen,
                "id": id,
                "chatStatusAtSend": status,
            }),
            message_id,
        })
    }

    async fn await_pending_turn(
        &self,
        chat: &Chat,
        pending: Arc<PendingTurn>,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        let turn = self
            .await_turn(
                chat,
                pending.baseline.as_ref(),
                true,
                timeout,
                pending.start.clone(),
            )
            .await?;
        if turn["timedOut"] == false {
            let mut turns = self.pending_turns.lock().await;
            if turns
                .get(&chat.id)
                .is_some_and(|p| Arc::ptr_eq(p, &pending))
            {
                turns.remove(&chat.id);
            }
        }
        Ok(turn)
    }

    async fn await_turn(
        &self,
        chat: &Chat,
        baseline: Option<&Session>,
        expect_turn: bool,
        timeout: Duration,
        start: TurnStart,
    ) -> anyhow::Result<Value> {
        let _wait_guard = self.enter_blocking_wait();
        let deadline = Instant::now() + timeout;
        let (mut outcome, session) = self
            .zeron
            .wait_for_turn(chat, baseline, expect_turn, timeout)
            .await?;
        let mut pending_input = None;
        let mut replies: Vec<RenderedMessage> = Vec::new();
        let mut follow = None;
        let mut transcript_error: Option<String> = None;
        let mut failing_since: Option<Instant> = None;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                if outcome == TurnOutcome::Completed && expect_turn && transcript_error.is_none() {
                    outcome = TurnOutcome::TimedOut;
                }
                break;
            }
            let next = tokio::time::timeout(remaining, async {
                if follow.is_none() {
                    follow = Some(
                        self.zeron
                            .follow_transcript(&chat.id, Some(&chat.device_id), start.window())
                            .await?,
                    );
                }
                match follow.as_mut() {
                    Some(follow) => follow.next().await,
                    None => Ok(()),
                }
            })
            .await;
            match next {
                Err(_) => continue,
                Ok(Err(error)) => {
                    if follow.take().is_some_and(|f: TranscriptFollow| f.opened()) {
                        tokio::time::sleep(Duration::from_millis(300).min(remaining)).await;
                        continue;
                    }
                    transcript_error = Some(format!("{error:#}"));
                    let since = *failing_since.get_or_insert_with(Instant::now);
                    if !expect_turn
                        || outcome != TurnOutcome::Completed
                        || since.elapsed() >= FOLLOW_GRACE
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(300).min(remaining)).await;
                    continue;
                }
                Ok(Ok(())) => {
                    transcript_error = None;
                    failing_since = None;
                }
            }
            let Some(view) = follow.as_ref().map(|f| f.view()) else {
                continue;
            };
            pending_input = view.info.pending_input.map(|p| json!(p));
            replies = render_entries(&view.entries, RenderOptions::default())
                .into_iter()
                .filter(|m| m.role == zeron_doc::MessageRole::Assistant)
                .collect();
            if !expect_turn
                || outcome != TurnOutcome::Completed
                || replies
                    .iter()
                    .any(|m| m.status != Some(zeron_doc::MessageStatus::Streaming))
            {
                break;
            }
        }
        let now = chrono::Utc::now();
        let status = zeron_proto::view::display_status(chat, session.as_ref(), now);
        let stale = session
            .as_ref()
            .is_some_and(|s| zeron_proto::view::session_stale(s, now));
        let mut turn = json!({
            "outcome": outcome,
            "status": status,
            "sessionStatus": session.as_ref().map(|s| s.status),
            "lastTurnOutcome": session.as_ref().and_then(|s| s.last_turn_outcome),
            "statusStale": stale,
            "terminalActivity": session.as_ref().and_then(|s| s.terminal_activity.as_ref()),
            "timedOut": outcome == TurnOutcome::TimedOut,
            "pendingInput": if stale { None } else { pending_input },
            "replies": replies,
        });
        if let Some(error) = transcript_error {
            turn["transcriptError"] = json!(error);
        }
        Ok(turn)
    }
}

fn default_harness(harnesses: &[HarnessInfo]) -> anyhow::Result<HarnessId> {
    let real = |h: &&HarnessInfo| h.id != HarnessId::Mock;
    harnesses
        .iter()
        .find(|h| h.id == HarnessId::ClaudeCode && h.connected())
        .or_else(|| harnesses.iter().filter(real).find(|h| h.connected()))
        .or_else(|| {
            harnesses
                .iter()
                .find(|h| h.id == HarnessId::ClaudeCode && h.available())
        })
        .or_else(|| {
            harnesses
                .iter()
                .find(|h| h.available() && h.id != HarnessId::Mock)
        })
        .map(|h| h.id)
        .ok_or_else(|| {
            anyhow::anyhow!("no harness is available on this device (see list_harnesses)")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zeron::Origin;
    use async_trait::async_trait;
    use futures::StreamExt;
    use std::sync::Mutex;
    use zeron_rpc::{RpcError, RpcReply, RpcService, memory_client, methods};

    #[derive(Default)]
    struct World {
        writes: Mutex<Vec<(String, Value)>>,
        handed: Mutex<Vec<Value>>,
        dispatch_barrier: Option<tokio::sync::Barrier>,
        beta_parent: Option<String>,
        deep: bool,
        accounts: Option<Value>,
        remote_accounts: Option<Value>,
        beta_remote: bool,
        remote_dark: bool,
        extra_chats: Vec<Value>,
        created_chats: Mutex<Vec<Value>>,
        space_path: Option<String>,
        catalog_error: Option<&'static str>,
        reads: Mutex<Vec<(String, Value)>>,
        stats: Option<Value>,
    }

    fn stream(item: Value) -> RpcReply {
        RpcReply::Stream(futures::stream::iter(vec![item]).boxed())
    }

    #[async_trait]
    impl RpcService for World {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            if matches!(
                method,
                methods::LIST_HARNESSES | methods::LIST_MODELS | methods::LIST_AGENT_ACCOUNTS
            ) {
                self.reads
                    .lock()
                    .unwrap()
                    .push((method.into(), params.clone()));
                if self.catalog_error == Some(method) {
                    return Err(RpcError::Failed("catalog unavailable".into()));
                }
            }
            let remote = params["targetDeviceId"] == "dev-remote";
            if remote && self.remote_dark && method != methods::LIST_HARNESSES {
                self.reads
                    .lock()
                    .unwrap()
                    .push((method.into(), params.clone()));
                return Err(RpcError::Transport(
                    "peer dev-remote: device is offline (no recent presence)".into(),
                ));
            }
            Ok(match method {
                methods::LOCAL_DEVICE => RpcReply::Value(json!({ "deviceId": "dev-local" })),
                methods::ENGINE_INFO => RpcReply::Value(json!({
                    "deviceId": "dev-local", "workspaceScope": "local"
                })),
                methods::WATCH_DEVICES => stream(json!([{
                    "id": "dev-local", "name": "Laptop", "platform": "linux",
                    "lastSeenAt": null
                }, {"id": "dev-remote", "name": "Worker", "platform": "linux", "lastSeenAt": null}])),
                methods::WATCH_SPACES => stream(json!([{
                    "id": "space-1", "deviceId": "dev-local", "path": self.space_path.as_deref().unwrap_or("/repo/comet"),
                    "gitDetected": true, "createdAt": "2026-09-01T00:00:00Z"
                }, {
                    "id": "space-remote", "deviceId": "dev-remote", "path": "/repo/comet",
                    "gitDetected": true, "createdAt": "2026-09-01T00:00:00Z"
                }, {
                    "id": "space-unique", "deviceId": "dev-remote", "path": "/repo/unique",
                    "gitDetected": true, "createdAt": "2026-09-01T00:00:00Z"
                }])),
                methods::WATCH_CHATS => {
                    let mut chats = json!([
                    {
                        "id": "chat-alpha-1", "deviceId": "dev-local", "title": "Alpha",
                        "archived": false, "spaceId": "space-1",
                        "config": { "harness": "claude-code", "model": "opus", "reasoning": null, "sandbox": "workspace-write" },
                        "createdAt": "2026-09-01T00:00:00Z"
                    },
                    {
                        "id": "chat-beta-2", "deviceId": if self.beta_remote { "dev-remote" } else { "dev-local" }, "title": "Beta",
                        "parentChatId": self.beta_parent,
                        "archived": false, "spaceId": "space-1",
                        "createdAt": "2026-09-02T00:00:00Z"
                    }
                    ]);
                    if self.deep {
                        for (id, title, parent) in [
                            ("chat-gamma-3", "Gamma", "chat-beta-2"),
                            ("chat-delta-4", "Delta", "chat-gamma-3"),
                        ] {
                            chats.as_array_mut().unwrap().push(json!({
                                "id": id, "deviceId": "dev-local", "title": title,
                                "parentChatId": parent, "archived": false, "spaceId": "space-1",
                                "createdAt": "2026-09-03T00:00:00Z"
                            }));
                        }
                    }
                    chats
                        .as_array_mut()
                        .unwrap()
                        .extend(self.extra_chats.clone());
                    chats
                        .as_array_mut()
                        .unwrap()
                        .extend(self.created_chats.lock().unwrap().iter().cloned());
                    stream(chats)
                }
                methods::LIST_AGENT_ACCOUNTS if remote && self.remote_accounts.is_some() => {
                    RpcReply::Value(self.remote_accounts.clone().unwrap())
                }
                methods::LIST_AGENT_ACCOUNTS if self.accounts.is_some() && !remote => {
                    RpcReply::Value(self.accounts.clone().unwrap())
                }
                methods::WATCH_SESSIONS => stream(json!([])),
                methods::REGISTER_DELEGATED_TASK => {
                    self.writes.lock().unwrap().push((method.into(), params.clone()));
                    RpcReply::Value(json!({
                        "taskId": format!("task-{}", params["childChatId"].as_str().unwrap()),
                        "parentChatId": params["chatId"], "parentTurnId": "turn",
                        "childChatId": params["childChatId"], "targetDeviceId": "dev-local",
                        "messageId": params["messageId"], "harness": "claude-code", "title": "T",
                        "mode": params["mode"], "status": "queued",
                        "createdAt": "2026-09-01T00:00:00Z", "updatedAt": "2026-09-01T00:00:00Z",
                    }))
                }
                methods::NOTE_HANDED => {
                    self.handed.lock().unwrap().push(params.clone());
                    RpcReply::Value(json!({ "ok": true }))
                }
                methods::UPDATE_DELEGATED_TASK => {
                    self.writes.lock().unwrap().push((method.into(), params.clone()));
                    RpcReply::Value(json!({ "ok": params["taskId"] != "nope" }))
                }
                methods::LIST_DELEGATED_TASKS => RpcReply::Value(json!([{
                    "taskId": "t1", "parentChatId": "chat-alpha-1", "parentTurnId": "turn",
                    "childChatId": "chat-beta-2", "targetDeviceId": "dev-remote", "messageId": "m",
                    "harness": "codex", "title": "Beta", "mode": "async", "status": "running",
                    "createdAt": "2026-09-01T00:00:00Z", "updatedAt": "2026-09-01T00:00:00Z",
                    "cohort": "open", "unreachable": true,
                }])),
                methods::LIST_HARNESSES if remote => RpcReply::Value(json!([
                    {"id":"codex", "name":"Remote Codex", "installed":true},
                    {"id":"cursor", "name":"Disabled Cursor", "installed":true, "enabled":false}
                ])),
                methods::LIST_HARNESSES => RpcReply::Value(json!([
                    { "id": "claude-code", "name": "Claude Code", "supportsSteering": true,
                      "steeringMode": "step-boundary", "reasoningLevels": [], "installed": true, "enabled": true,
                      "accessModes": ["supervised", "auto-accept-edits", "full-access"], "supportsPlan": true },
                    { "id": "codex", "name": "Codex", "supportsSteering": true,
                      "steeringMode": "turn-boundary", "reasoningLevels": [], "installed": false, "enabled": true }
                ])),
                methods::LIST_MODELS if remote => RpcReply::Value(json!([
                    {"id":"remote-model", "label":"Remote model"}
                ])),
                methods::LIST_MODELS => RpcReply::Value(json!([
                    { "id": "opus", "label": "Opus" }, { "id": "sonnet", "label": "Sonnet" }
                ])),
                methods::WATCH_DOC_MESSAGES => stream(json!({ "reset": [
                    { "id": "u1", "role": "user", "createdAt": 1, "deviceId": "dev-local",
                      "parts": [{ "kind": "text", "id": "t", "text": "hi" }] },
                    { "id": "a1", "role": "assistant", "createdAt": 2, "deviceId": "dev-local",
                      "status": "complete",
                      "parts": [{ "kind": "text", "id": "t", "text": "hello back" }] }
                ]})),
                methods::PUBLISH_VISUAL => {
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params.clone()));
                    RpcReply::Value(json!({ "id": "v:1", "title": params["title"] }))
                }
                methods::PUBLISH_IMAGE => {
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params.clone()));
                    RpcReply::Value(json!({ "id": "img:1", "name": params["name"] }))
                }
                methods::MUTATE | methods::QUEUE_COMMAND | methods::QUEUE_MESSAGE => {
                    let cloud_create = method == methods::MUTATE
                        && params["op"] == "createChat"
                        && params["cloud"] == true;
                    let created_chat = (method == methods::MUTATE && params["op"] == "createChat").then(|| {
                        json!({
                            "id": params["chatId"], "deviceId": params["deviceId"],
                            "archived": false, "spaceId": params.get("spaceId").cloned().unwrap_or(Value::Null),
                            "parentChatId": params.get("parentChatId").cloned().unwrap_or(Value::Null),
                            "config": params["config"], "createdAt": "2026-09-01T00:00:00Z",
                        })
                    });
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params));
                    if let Some(chat) = created_chat {
                        self.created_chats.lock().unwrap().push(chat);
                    }
                    if cloud_create {
                        return Ok(RpcReply::Value(json!({
                            "ok": true, "deviceId": "cloud-child", "cwd": "/home/user/app",
                        })));
                    }
                    if method == methods::QUEUE_COMMAND
                        && let Some(barrier) = &self.dispatch_barrier
                    {
                        barrier.wait().await;
                    }
                    RpcReply::Value(json!({ "commandId": "cmd-1", "id": "q-1" }))
                }
                methods::DEVICE_STATS if self.stats.is_some() => {
                    self.reads
                        .lock()
                        .unwrap()
                        .push((method.into(), params.clone()));
                    RpcReply::Value(self.stats.clone().unwrap_or_default())
                }
                other => return Err(RpcError::UnknownMethod(other.into())),
            })
        }
    }

    fn tools(world: Arc<World>, origin: Origin) -> Tools {
        let client = memory_client(world);
        Tools::new(Arc::new(Zeron::with_client(client, origin)))
    }

    fn git(cwd: &std::path::Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn git_repo() -> (tempfile::TempDir, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(
            &repo,
            &[
                "-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "--allow-empty", "-m", "init",
            ],
        );
        (tmp, repo)
    }

    static HOME_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    struct ControlledHome {
        home: Option<std::ffi::OsString>,
        userprofile: Option<std::ffi::OsString>,
        _lock: tokio::sync::MutexGuard<'static, ()>,
    }

    impl ControlledHome {
        async fn set(path: &std::path::Path) -> Self {
            let lock = HOME_ENV_LOCK.lock().await;
            let home = std::env::var_os("HOME");
            let userprofile = std::env::var_os("USERPROFILE");
            unsafe {
                std::env::set_var("HOME", path);
                std::env::set_var("USERPROFILE", path);
            }
            Self { home, userprofile, _lock: lock }
        }
    }

    impl Drop for ControlledHome {
        fn drop(&mut self) {
            unsafe {
                match &self.home {
                    Some(value) => std::env::set_var("HOME", value),
                    None => std::env::remove_var("HOME"),
                }
                match &self.userprofile {
                    Some(value) => std::env::set_var("USERPROFILE", value),
                    None => std::env::remove_var("USERPROFILE"),
                }
            }
        }
    }

    fn world_with_parent(repo: &std::path::Path, cwd: &std::path::Path) -> Arc<World> {
        Arc::new(World {
            space_path: Some(repo.to_string_lossy().into_owned()),
            extra_chats: vec![json!({
                "id": "chat-tree-7", "deviceId": "dev-local", "title": "Tree", "archived": false,
                "spaceId": "space-1", "cwd": cwd.to_string_lossy(), "createdAt": "2026-09-01T00:00:00Z",
                "config": { "harness": "claude-code", "model": null, "reasoning": null, "sandbox": "workspace-write" },
            })],
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn catalog_is_well_formed() {
        let defs = catalog();
        let mut names: Vec<&str> = defs.iter().map(|d| d.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), defs.len(), "tool names must be unique");
        for def in &defs {
            assert_eq!(def.input_schema["type"], "object", "{}", def.name);
            assert!(!def.description.is_empty());
        }
    }

    #[tokio::test]
    async fn device_stats_asks_the_chosen_device_and_names_it() {
        let def = catalog().into_iter().find(|d| d.name == DEVICE_STATS).expect("listed");
        assert_eq!(def.input_schema["properties"]["device"]["type"], "string");
        assert!(def.input_schema.get("required").is_none(), "device is optional");

        let stats = json!({
            "os": { "name": "Darwin", "arch": "arm64" },
            "memory": { "totalBytes": 34359738368u64, "availableBytes": null },
            "zeron": { "engineVersion": "0.2.139" }
        });
        let world = Arc::new(World { stats: Some(stats.clone()), ..Default::default() });
        let tools = tools(world.clone(), Origin::default());
        assert!(tools.has(DEVICE_STATS));

        let local = tools.call(DEVICE_STATS, json!({})).await.unwrap();
        assert_eq!(local["device"], json!({ "id": "dev-local", "name": "Laptop", "local": true }));
        assert_eq!(local["stats"], stats, "the report passes through as is, nulls kept");
        let remote = tools.call(DEVICE_STATS, json!({ "device": "worker" })).await.unwrap();
        assert_eq!(remote["device"], json!({ "id": "dev-remote", "name": "Worker", "local": false }));
        let reads = world.reads.lock().unwrap().clone();
        let targets: Vec<&Value> = reads
            .iter()
            .filter(|(m, _)| m == methods::DEVICE_STATS)
            .map(|(_, p)| &p["targetDeviceId"])
            .collect();
        assert_eq!(targets, [&Value::Null, &json!("dev-remote")]);

        let error = tools.call(DEVICE_STATS, json!({ "device": "someone-elses" })).await.unwrap_err();
        assert!(error.contains("no device matches"), "{error}");
        assert_eq!(world.reads.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn device_stats_says_when_a_device_is_away_or_this_engine_is_old() {
        let dark = Arc::new(World { stats: Some(json!({})), remote_dark: true, ..Default::default() });
        let error = tools(dark, Origin::default())
            .call(DEVICE_STATS, json!({ "device": "dev-remote" }))
            .await
            .unwrap_err();
        assert!(error.contains("offline"), "{error}");

        let old = Arc::new(World::default());
        let error = tools(old, Origin::default()).call(DEVICE_STATS, json!({})).await.unwrap_err();
        assert!(error.contains("too old to report stats"), "{error}");
    }

    #[test]
    fn the_show_visual_example_passes_its_own_check() {
        let start = SHOW_VISUAL_GUIDE.find("local s = ui.state").unwrap();
        let end = start
            + SHOW_VISUAL_GUIDE[start..]
                .find("\n\nZeron runs the script")
                .unwrap();
        let report = zeron_visual::check(&SHOW_VISUAL_GUIDE[start..end], 1).unwrap();
        assert_eq!(report.interactions, 2, "both tabs");
    }

    #[tokio::test]
    async fn show_visual_is_offered_only_inside_a_chat() {
        let world = Arc::new(World::default());
        let outside = tools(world.clone(), Origin::default());
        assert!(!outside.has("show_visual"));
        assert!(
            outside
                .call(
                    "show_visual",
                    json!({ "script": "return ui.text 'x'", "title": "x" })
                )
                .await
                .is_err()
        );

        let inside = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: Some("dev-local".into()),
                ..Default::default()
            },
        );
        assert!(inside.has("show_visual"));
        for name in zeron_visual::TOKEN_NAMES {
            assert!(SHOW_VISUAL_GUIDE.contains(name), "{name}");
        }
        let guide = inside
            .call("show_visual", json!({ "guide": true }))
            .await
            .unwrap();
        assert_eq!(guide["guide"], SHOW_VISUAL_GUIDE);
        let total_bytes = serde_json::to_vec(&inside.list_all().await).unwrap().len();
        assert!(
            total_bytes < 48_000,
            "zeron tools/list payload is {total_bytes} bytes — keep under 48 KB for eager-budget headroom"
        );
        let shown = inside
            .call(
                "show_visual",
                json!({ "script": "return ui.text 'chart'", "title": "Chart" }),
            )
            .await
            .unwrap();
        assert_eq!(shown["visual"]["title"], "Chart");
        let writes = world.writes.lock().unwrap();
        let (method, params) = writes.last().unwrap();
        assert_eq!(method, methods::PUBLISH_VISUAL);
        assert_eq!(params["chatId"], "chat-alpha-1");
        assert_eq!(params["script"], "return ui.text 'chart'");
    }

    #[tokio::test]
    async fn show_image_sends_the_file_only_from_inside_a_chat() {
        use base64::Engine as _;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("before.png");
        std::fs::write(&file, b"\x89PNG\r\n\x1a\nfixture").unwrap();
        let path = file.to_string_lossy().into_owned();
        let world = Arc::new(World::default());
        let outside = tools(world.clone(), Origin::default());
        assert!(!outside.has("show_image"));
        assert!(!outside.has("wait_on_background"), "a wait is a chat's agent's to say");
        assert!(
            outside
                .call("show_image", json!({ "path": path }))
                .await
                .is_err()
        );

        let inside = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: Some("dev-local".into()),
                ..Default::default()
            },
        );
        assert!(inside.has("show_image"));
        assert!(!inside.has("wait_on_background"));
        let shown = inside
            .call("show_image", json!({ "path": path }))
            .await
            .unwrap();
        assert_eq!(shown["image"]["name"], "before.png");
        {
            let writes = world.writes.lock().unwrap();
            let (method, params) = writes.last().unwrap();
            assert_eq!(method, methods::PUBLISH_IMAGE);
            assert_eq!(params["chatId"], "chat-alpha-1");
            let data = base64::engine::general_purpose::STANDARD
                .decode(params["data"].as_str().unwrap())
                .unwrap();
            assert_eq!(data, b"\x89PNG\r\n\x1a\nfixture");
        }

        let missing = inside
            .call("show_image", json!({ "path": "/nonexistent/shot.png" }))
            .await
            .unwrap_err();
        assert!(
            missing.contains("can't read /nonexistent/shot.png"),
            "{missing}"
        );
        let huge = dir.path().join("huge.png");
        std::fs::File::create(&huge)
            .unwrap()
            .set_len(zeron_proto::IMAGE_MAX_BYTES as u64 + 1)
            .unwrap();
        let error = inside
            .call("show_image", json!({ "path": huge.to_string_lossy() }))
            .await
            .unwrap_err();
        assert!(error.contains("over 10 MB"), "{error}");
        assert_eq!(
            world.writes.lock().unwrap().len(),
            1,
            "nothing else was sent"
        );
    }

    #[tokio::test]
    async fn list_and_read_chats() {
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let listed = tools.call("list_chats", json!({})).await.unwrap();
        assert_eq!(listed["total"], 2);
        assert_eq!(listed["chats"][0]["title"], "Beta");
        assert_eq!(listed["chats"][1]["project"]["name"], "comet");
        assert_eq!(listed["chats"][1]["status"], "idle");

        let read = tools
            .call("read_chat", json!({ "chat": "alpha" }))
            .await
            .unwrap();
        assert_eq!(read["total"], 2);
        assert_eq!(read["messages"][1]["text"], "hello back");

        let read = tools
            .call("read_chat", json!({ "chat": "chat-alpha", "limit": 1 }))
            .await
            .unwrap();
        assert_eq!(read["returned"], 1);
        assert_eq!(read["olderRemaining"], 1);
        assert_eq!(read["messages"][0]["id"], "a1");
    }

    #[tokio::test]
    async fn send_attributes_and_refuses_self() {
        let world = Arc::new(World::default());
        let tools = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-beta-2".into()),
                device_id: Some("dev-local".into()),
                ..Default::default()
            },
        );
        let err = tools
            .call("send_message", json!({ "chat": "beta", "text": "loop" }))
            .await
            .unwrap_err();
        assert!(err.contains("own chat"), "{err}");

        let sent = tools
            .call(
                "send_message",
                json!({ "chat": "alpha", "text": "please review" }),
            )
            .await
            .unwrap();
        assert_eq!(sent["sent"]["delivery"], "run");
        let writes = world.writes.lock().unwrap();
        let (method, params) = writes.last().expect("a queued command");
        assert_eq!(method, methods::QUEUE_COMMAND);
        assert_eq!(params["chatId"], "chat-alpha-1");
        assert_eq!(params["command"]["kind"], "run");
        let prompt = params["command"]["request"]["prompt"].as_str().unwrap();
        assert!(
            prompt.starts_with("[Message from Zeron chat Beta (chat-bet)"),
            "{prompt}"
        );
        assert!(prompt.ends_with("please review"));
        assert!(prompt.contains("tool, chat chat-beta-2.]"), "{prompt}");
        assert_eq!(params["command"]["request"]["cwd"], "/repo/comet");
        assert_eq!(params["command"]["request"]["harness"], "claude-code");
        assert_eq!(params["command"]["request"]["model"], "opus");
    }

    #[tokio::test]
    async fn replies_use_the_full_id_with_multiple_voice_orchestrators() {
        let first = "voice-orchestrator-11111111-1111-4111-8111-111111111111";
        let second = "voice-orchestrator-22222222-2222-4222-8222-222222222222";
        let world = Arc::new(World {
            extra_chats: [first, second]
                .into_iter()
                .map(|id| {
                    json!({
                        "id": id, "deviceId": "dev-local", "title": "Voice session",
                        "archived": false, "createdAt": "2026-10-01T00:00:00Z"
                    })
                })
                .collect(),
            ..Default::default()
        });
        let orchestrator = tools(
            world.clone(),
            Origin {
                chat_id: Some(second.into()),
                device_id: None,
                ..Default::default()
            },
        );
        let error = orchestrator
            .zeron
            .resolve_chat("voice-or")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("2 chats start with"), "{error}");
        orchestrator
            .call(
                "send_message",
                json!({
                    "chat": "alpha", "text": "please review"
                }),
            )
            .await
            .unwrap();
        let reply_id = {
            let writes = world.writes.lock().unwrap();
            let prompt = writes.last().unwrap().1["command"]["request"]["prompt"]
                .as_str()
                .unwrap();
            prompt
                .split_once("tool, chat ")
                .unwrap()
                .1
                .split_once(".]\n\n")
                .unwrap()
                .0
                .to_owned()
        };
        assert_eq!(reply_id, second);
        let worker = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: None,
                ..Default::default()
            },
        );
        worker
            .call(
                "send_message",
                json!({
                    "chat": reply_id, "text": "review complete"
                }),
            )
            .await
            .unwrap();
        let writes = world.writes.lock().unwrap();
        assert_eq!(writes.last().unwrap().1["chatId"], second);
    }

    #[tokio::test]
    async fn auto_steers_busy_chats_even_at_turn_boundaries_or_after_long_quiet_tools() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        let chats = tools.zeron.chats().await.unwrap();
        let session = Session {
            chat_id: chats[0].id.clone(),
            device_id: "dev-local".into(),
            status: SessionStatus::Working,
            started_at: None,
            updated_at: chrono::Utc::now() - chrono::Duration::minutes(10),
            last_completed_turn: None,
            last_turn_outcome: None,
            terminal_activity: None,
            running_subagents: 0,
            background_tasks: Vec::new(),
            waiting: None,
            blocked_on_wait: false,
        };
        let sent = tools
            .deliver(
                &chats[0],
                None,
                &[],
                Some(&session),
                None,
                "follow up".into(),
                "auto",
                "m1".into(),
            )
            .await
            .unwrap();
        assert_eq!(sent.receipt["delivery"], "steer");
        let writes = world.writes.lock().unwrap();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, methods::QUEUE_COMMAND);
        assert_eq!(writes[0].1["command"]["kind"], "steer");
    }

    #[tokio::test]
    async fn create_chat_writes_the_row_and_validates_model() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        let err = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "model": "nope" }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("not offered"), "{err}");

        let created = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "model": "sonnet", "title": "Review", "prompt": "go" }),
            )
            .await
            .unwrap();
        let chat_id = created["chatId"].as_str().unwrap().to_owned();
        let writes = world.writes.lock().unwrap();
        assert_eq!(writes.len(), 3, "createChat, renameChat, run");
        assert_eq!(writes[0].1["op"], "createChat");
        assert_eq!(writes[0].1["chatId"], chat_id);
        assert_eq!(writes[0].1["spaceId"], "space-1");
        assert!(
            writes[0].1.get("parentChatId").is_none(),
            "no origin, no parent"
        );
        assert_eq!(writes[0].1["config"]["harness"], "claude-code");
        assert_eq!(writes[0].1["config"]["model"], "sonnet");
        assert_eq!(writes[1].1["op"], "renameChat");
        assert_eq!(writes[2].0, methods::QUEUE_COMMAND);
        assert_eq!(writes[2].1["command"]["request"]["prompt"], "go");
    }

    #[tokio::test]
    async fn create_chat_records_the_origin_as_parent() {
        let world = Arc::new(World::default());
        let tools = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-beta-2".into()),
                device_id: None,
                ..Default::default()
            },
        );
        let created = tools
            .call("create_chat", json!({ "project": "space-1" }))
            .await
            .unwrap();
        assert_eq!(created["parentChatId"], "chat-beta-2");
        assert_eq!(
            world.writes.lock().unwrap()[0].1["parentChatId"],
            "chat-beta-2"
        );

        let created = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "parent": "Alpha" }),
            )
            .await
            .unwrap();
        assert_eq!(created["parentChatId"], "chat-alpha-1");
        let err = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "parent": "nope" }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("no chat matches"), "{err}");
    }

    fn parent_tools(world: &Arc<World>, chat: &str) -> Tools {
        tools(
            world.clone(),
            Origin {
                chat_id: Some(chat.into()),
                device_id: Some("dev-local".into()),
                delegation: Delegation::Parent,
                ..Default::default()
            },
        )
    }

    fn methods_written(world: &World) -> Vec<String> {
        world.writes.lock().unwrap().iter().map(|(m, _)| m.clone()).collect()
    }

    #[tokio::test]
    async fn a_delegated_chat_returns_at_once_and_is_recorded_before_its_prompt_goes() {
        let world = Arc::new(World::default());
        let tools = parent_tools(&world, "chat-alpha-1");
        let made = tools
            .call("create_chat", json!({ "prompt": "do it", "title": "Parser", "wake": "all" }))
            .await
            .unwrap();
        let child = made["chatId"].as_str().unwrap();
        assert_eq!(made["taskId"], format!("task-{child}"));
        assert_eq!(made["status"], "running");
        assert!(made.get("turn").is_none());
        let writes = world.writes.lock().unwrap().clone();
        let at = |method: &str| writes.iter().position(|(m, _)| m == method).unwrap();
        assert!(at(methods::REGISTER_DELEGATED_TASK) < at(methods::QUEUE_COMMAND));
        let (_, registered) = &writes[at(methods::REGISTER_DELEGATED_TASK)];
        let (_, sent) = &writes[at(methods::QUEUE_COMMAND)];
        assert_eq!(registered["chatId"], "chat-alpha-1");
        assert_eq!(registered["mode"], "async");
        assert_eq!(registered["completionWake"], "settledOnly");
        assert_eq!(registered["messageId"], sent["command"]["messageId"]);
        assert!(
            sent["command"]["request"].get("worktree").is_none(),
            "shared isolation sends no worktree spec"
        );
    }

    #[tokio::test]
    async fn a_delegate_works_in_its_parents_folder_unless_told_where() {
        let world = Arc::new(World {
            extra_chats: vec![json!({
                "id": "chat-tree-7", "deviceId": "dev-local", "title": "Tree", "archived": false,
                "spaceId": "space-1", "cwd": "/repo/comet-worktree", "createdAt": "2026-09-01T00:00:00Z",
                "config": { "harness": "claude-code", "model": null, "reasoning": null, "sandbox": "workspace-write" },
            })],
            ..Default::default()
        });
        let tools = parent_tools(&world, "chat-tree-7");
        let made = |args: Value| {
            let (tools, world) = (&tools, world.clone());
            async move {
                tools.call("create_chat", args).await.unwrap();
                let writes = world.writes.lock().unwrap();
                writes
                    .iter()
                    .rev()
                    .find(|(m, p)| m == methods::MUTATE && p["op"] == "createChat")
                    .unwrap()
                    .1
                    .clone()
            }
        };
        let here = made(json!({ "title": "x" })).await;
        assert_eq!((here["spaceId"].as_str(), here["cwd"].as_str()), (Some("space-1"), Some("/repo/comet-worktree")));
        let elsewhere = made(json!({ "title": "x", "cwd": "/tmp/y" })).await;
        assert_eq!(elsewhere["cwd"], "/tmp/y");
        let remote = made(json!({ "title": "x", "device": "dev-remote", "harness": "codex" })).await;
        assert!(remote.get("spaceId").is_none() && remote["cwd"] != "/repo/comet-worktree", "{remote}");
        let alone = made(json!({ "title": "x", "kind": "chat" })).await;
        assert!(alone.get("spaceId").is_none(), "{alone}");
    }

    #[tokio::test]
    async fn worktree_isolation_bases_a_fresh_worktree_on_the_parent_checkout() {
        let (_tmp, repo) = git_repo();
        let linked = repo.parent().unwrap().join("linked");
        let linked_arg = linked.to_string_lossy().into_owned();
        git(&repo, &["worktree", "add", "-b", "feature/parent", &linked_arg, "main"]);
        let world = world_with_parent(&repo, &linked);
        let tools = parent_tools(&world, "chat-tree-7");

        let made = tools
            .call("create_chat", json!({ "prompt": "do it", "isolation": "worktree" }))
            .await
            .unwrap();
        let chat_id = made["chatId"].as_str().unwrap();
        let writes = world.writes.lock().unwrap();
        let create = writes
            .iter()
            .find(|(m, p)| m == methods::MUTATE && p["op"] == "createChat" && p["chatId"] == chat_id)
            .map(|(_, p)| p)
            .expect("createChat");
        assert!(create.get("cwd").is_none(), "the child must not inherit the parent's linked worktree");
        let run = writes
            .iter()
            .find(|(m, p)| m == methods::QUEUE_COMMAND && p["chatId"] == chat_id)
            .map(|(_, p)| p)
            .expect("first run");
        assert_eq!(run["command"]["kind"], "run");
        let spec = &run["command"]["request"]["worktree"];
        let expected_repo = std::fs::canonicalize(&repo).unwrap().to_string_lossy().into_owned();
        assert_eq!(spec["repoPath"].as_str(), Some(expected_repo.as_str()));
        assert_eq!(spec["base"], "feature/parent");
        assert_eq!(spec["spaceId"], "space-1");
    }

    #[tokio::test]
    async fn a_detached_parent_bases_the_worktree_on_its_commit() {
        let (_tmp, repo) = git_repo();
        let head = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "--detach", "HEAD"]);
        let spec = parent_worktree_spec(&repo.to_string_lossy(), None).await.unwrap();
        assert_eq!(spec.base, head);
    }

    #[tokio::test]
    async fn worktree_repo_root_comes_from_git_worktree_list_with_a_separate_git_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let checkout = tmp.path().join("checkout");
        let metadata = tmp.path().join("metadata");
        std::fs::create_dir(&metadata).unwrap();
        let git_dir = metadata.join("repo.git");
        git(
            tmp.path(),
            &[
                "init",
                "-b",
                "main",
                "--separate-git-dir",
                &git_dir.to_string_lossy(),
                &checkout.to_string_lossy(),
            ],
        );
        git(
            &checkout,
            &[
                "-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "--allow-empty", "-m", "init",
            ],
        );
        let spec = parent_worktree_spec(&checkout.to_string_lossy(), None).await.unwrap();
        let expected = std::fs::canonicalize(&git_dir).unwrap().to_string_lossy().into_owned();
        assert_eq!(spec.repo_path, expected);
        assert_ne!(spec.repo_path, std::fs::canonicalize(&metadata).unwrap().to_string_lossy());
    }

    #[tokio::test]
    async fn worktree_repo_root_comes_from_git_worktree_list_in_a_submodule() {
        let tmp = tempfile::tempdir().unwrap();
        let sub_source = tmp.path().join("sub-source");
        let super_repo = tmp.path().join("super");
        std::fs::create_dir(&sub_source).unwrap();
        std::fs::create_dir(&super_repo).unwrap();
        git(&sub_source, &["init", "-b", "main"]);
        git(
            &sub_source,
            &[
                "-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "--allow-empty", "-m", "sub",
            ],
        );
        git(&super_repo, &["init", "-b", "main"]);
        git(
            &super_repo,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                &sub_source.to_string_lossy(),
                "sub",
            ],
        );
        let module = super_repo.join("sub");
        let spec = parent_worktree_spec(&module.to_string_lossy(), None).await.unwrap();
        let expected = std::fs::canonicalize(super_repo.join(".git/modules/sub"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(spec.repo_path, expected);
    }

    #[tokio::test]
    async fn worktree_repo_root_is_the_bare_dir_for_a_bare_backed_worktree() {
        let (tmp, repo) = git_repo();
        let bare = tmp.path().join("bare.git");
        git(tmp.path(), &["clone", "--bare", &repo.to_string_lossy(), &bare.to_string_lossy()]);
        let linked = tmp.path().join("bare-backed");
        git(
            &bare,
            &["worktree", "add", "-b", "feature/bare", &linked.to_string_lossy(), "main"],
        );
        let spec = parent_worktree_spec(&linked.to_string_lossy(), None).await.unwrap();
        let expected = std::fs::canonicalize(&bare).unwrap().to_string_lossy().into_owned();
        assert_eq!(spec.repo_path, expected);
        assert_eq!(spec.base, "feature/bare");
    }

    #[tokio::test]
    async fn worktree_isolation_expands_a_home_relative_parent_cwd() {
        let home = tempfile::tempdir().unwrap();
        let repo = home.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(
            &repo,
            &[
                "-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "--allow-empty", "-m", "init",
            ],
        );
        let _controlled = ControlledHome::set(home.path()).await;
        let world = world_with_parent(&repo, std::path::Path::new("~/repo"));
        let made = parent_tools(&world, "chat-tree-7")
            .call("create_chat", json!({ "prompt": "do it", "isolation": "worktree" }))
            .await
            .unwrap();
        let chat_id = made["chatId"].as_str().unwrap();
        let writes = world.writes.lock().unwrap();
        let run = writes
            .iter()
            .find(|(m, p)| m == methods::QUEUE_COMMAND && p["chatId"] == chat_id)
            .map(|(_, p)| p)
            .expect("first run");
        let expected = std::fs::canonicalize(&repo).unwrap().to_string_lossy().into_owned();
        assert_eq!(run["command"]["request"]["worktree"]["repoPath"], expected);
    }

    #[tokio::test]
    async fn worktree_preparation_reports_a_git_spawn_failure_as_one() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("missing");
        let error = parent_worktree_spec(&missing.to_string_lossy(), None).await.unwrap_err();
        let rendered = format!("{error:#}");
        assert!(rendered.contains("failed to start"), "{rendered}");
        assert!(!rendered.contains("not a git repository"), "{rendered}");
    }

    #[tokio::test]
    async fn worktree_isolation_requires_a_prompt_in_the_same_request() {
        let (_tmp, repo) = git_repo();
        let world = world_with_parent(&repo, &repo);
        let tools = parent_tools(&world, "chat-tree-7");
        for args in [
            json!({ "isolation": "worktree" }),
            json!({ "isolation": "worktree", "prompt": "  " }),
        ] {
            let error = tools.call("create_chat", args).await.unwrap_err();
            assert!(error.contains("requires a prompt"), "{error}");
        }
        assert!(world.writes.lock().unwrap().is_empty(), "no chat is created");

        let made = tools
            .call(
                "create_chats",
                json!({ "requests": [
                    { "title": "isolated", "isolation": "worktree" },
                    { "title": "shared", "prompt": "shared work" },
                ] }),
            )
            .await
            .unwrap();
        assert_eq!(made["results"][0]["isError"], true);
        assert!(
            made["results"][0]["error"].as_str().unwrap().contains("requires a prompt"),
            "{made}"
        );
        assert_eq!(made["results"][1]["isError"], false, "{made}");
    }

    #[tokio::test]
    async fn create_chats_carries_isolation_per_request() {
        let (_tmp, repo) = git_repo();
        let world = world_with_parent(&repo, &repo);
        let tools = parent_tools(&world, "chat-tree-7");
        let made = tools
            .call(
                "create_chats",
                json!({ "requests": [
                    { "title": "shared", "prompt": "shared work" },
                    { "title": "isolated", "prompt": "isolated work", "isolation": "worktree" },
                ] }),
            )
            .await
            .unwrap();
        assert!(made["results"].as_array().unwrap().iter().all(|r| r["isError"] == false), "{made}");
        let writes = world.writes.lock().unwrap();
        let request = |prompt: &str| {
            writes
                .iter()
                .find(|(m, p)| {
                    m == methods::QUEUE_COMMAND && p["command"]["request"]["prompt"] == prompt
                })
                .map(|(_, p)| p["command"]["request"].clone())
                .unwrap_or_else(|| panic!("run for {prompt}"))
        };
        assert!(request("shared work").get("worktree").is_none());
        assert_eq!(request("isolated work")["worktree"]["base"], "main");
    }

    #[tokio::test]
    async fn worktree_isolation_refuses_foreign_cwd_side_cloud_and_projectless_parents() {
        let (_tmp, repo) = git_repo();
        let world = world_with_parent(&repo, &repo);
        let tools = parent_tools(&world, "chat-tree-7");
        for (args, expected) in [
            (json!({ "isolation": "worktree", "prompt": "go", "branch": "chosen" }), "cannot be combined with branch"),
            (json!({ "isolation": "worktree", "prompt": "go", "cwd": repo.to_string_lossy() }), "cannot be combined with cwd"),
            (json!({ "isolation": "worktree", "prompt": "go", "kind": "side" }), "only meaningful for kind subagent"),
            (json!({ "isolation": "worktree", "prompt": "go", "cloud": true }), "cannot be combined with cloud"),
            (json!({ "isolation": "worktree", "prompt": "go", "device": "dev-remote" }), "parent chat's device"),
        ] {
            let error = tools.call("create_chat", args).await.unwrap_err();
            assert!(error.contains(expected), "{expected}: {error}");
        }
        let error = tools
            .call("create_chat", json!({ "isolation": "detach" }))
            .await
            .unwrap_err();
        assert!(error.contains("unknown variant"), "{error}");

        let projectless = Arc::new(World {
            extra_chats: vec![json!({
                "id": "chat-tree-7", "deviceId": "dev-local", "title": "Tree", "archived": false,
                "cwd": repo.to_string_lossy(), "createdAt": "2026-09-01T00:00:00Z",
                "config": { "harness": "claude-code", "model": null, "reasoning": null, "sandbox": "workspace-write" },
            })],
            ..Default::default()
        });
        let error = parent_tools(&projectless, "chat-tree-7")
            .call("create_chat", json!({ "isolation": "worktree", "prompt": "go" }))
            .await
            .unwrap_err();
        assert!(error.contains("needs the parent's project"), "{error}");
    }

    #[tokio::test]
    async fn worktree_isolation_says_when_the_parent_checkout_is_not_git() {
        let tmp = tempfile::tempdir().unwrap();
        let plain = tmp.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let world = world_with_parent(&plain, &plain);
        let error = parent_tools(&world, "chat-tree-7")
            .call("create_chat", json!({ "isolation": "worktree", "prompt": "go" }))
            .await
            .unwrap_err();
        assert!(error.contains("not a git repository"), "{error}");
        assert!(world.writes.lock().unwrap().is_empty(), "no chat is created");
    }

    #[tokio::test]
    async fn a_batch_says_which_chat_each_request_became() {
        let world = Arc::new(World::default());
        let tools = parent_tools(&world, "chat-alpha-1");
        let made = tools
            .call("create_chats", json!({ "requests": [{ "title": "A" }, { "title": "B", "model": "nope" }, { "title": "C" }] }))
            .await
            .unwrap();
        let mut noted: Vec<(u64, Value, Value)> = world
            .handed
            .lock()
            .unwrap()
            .iter()
            .map(|p| (p["index"].as_u64().unwrap(), p["title"].clone(), p["handedChatId"].clone()))
            .collect();
        noted.sort_by_key(|(index, ..)| *index);
        assert_eq!(noted.len(), 2, "the one refused became nothing");
        assert_eq!((noted[0].0, &noted[0].1), (0, &json!("A")));
        assert_eq!((noted[1].0, &noted[1].1), (2, &json!("C")));
        assert_eq!(noted[1].2, made["results"][2]["result"]["chatId"]);
    }

    #[tokio::test]
    async fn only_a_subagent_with_a_prompt_is_a_task_and_only_where_its_on() {
        let world = Arc::new(World::default());
        let tools = parent_tools(&world, "chat-alpha-1");
        for args in [
            json!({ "title": "no prompt" }),
            json!({ "kind": "side", "prompt": "chat with them" }),
            json!({ "kind": "chat", "prompt": "on its own" }),
        ] {
            let made = tools.call("create_chat", args).await.unwrap();
            assert!(made.get("taskId").is_none(), "{made}");
        }
        let off = self::tools(
            world.clone(),
            Origin { chat_id: Some("chat-alpha-1".into()), ..Default::default() },
        );
        let made = off.call("create_chat", json!({ "prompt": "as before" })).await.unwrap();
        assert!(made.get("taskId").is_none());
        assert!(!methods_written(&world).contains(&methods::REGISTER_DELEGATED_TASK.to_owned()));
        assert!(!off.has("task_status") && !off.has("cancel_task"));
        let schema = |tools: &Tools| {
            tools.list().into_iter().find(|t| t.name == "create_chat").unwrap().input_schema["properties"].clone()
        };
        assert!(schema(&off).get("mode").is_none() && schema(&off).get("wait").is_some());
        assert!(schema(&tools).get("mode").is_some() && schema(&tools).get("wait").is_none());
    }

    #[tokio::test]
    async fn an_agent_works_with_its_own_children_unless_it_says_why_not() {
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            extra_chats: vec![json!({
                "id": "chat-other-9", "deviceId": "dev-remote", "title": "Other", "archived": false,
                "spaceId": "space-remote", "createdAt": "2026-09-01T00:00:00Z",
                "config": { "harness": "codex", "model": null, "reasoning": null, "sandbox": "workspace-write" },
            })],
            ..Default::default()
        });
        let parent = parent_tools(&world, "chat-alpha-1");
        for (tool, args) in [
            ("send_message", json!({ "chat": "Other", "text": "hi" })),
            ("interrupt_chat", json!({ "chat": "Other" })),
            ("archive_chat", json!({ "chat": "Other" })),
        ] {
            let refused = parent.call(tool, args.clone()).await.unwrap_err();
            assert!(refused.contains("isn't your child"), "{tool}: {refused}");
            let mut peer = args;
            peer["peer"] = json!(true);
            parent.call(tool, peer).await.unwrap_or_else(|e| panic!("{tool}: {e}"));
        }
        assert!(
            !methods_written(&world).contains(&methods::REGISTER_DELEGATED_TASK.to_owned()),
            "another chat's turn wakes nobody here"
        );
        parent.call("get_chat", json!({ "chat": "Other" })).await.unwrap();
        parent.call("send_message", json!({ "chat": "Beta", "text": "more" })).await.unwrap();
        let child = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-beta-2".into()),
                delegation: Delegation::Child,
                ..Default::default()
            },
        );
        let told = child.call("send_message", json!({ "chat": "Alpha", "text": "done: 3" })).await.unwrap_err();
        assert!(told.contains("final reply goes back"), "{told}");
        child
            .call("send_message", json!({ "chat": "Alpha", "text": "stuck", "peer": true }))
            .await
            .unwrap();
        child.call("send_message", json!({ "chat": "Other", "text": "hi" })).await.unwrap_err();
    }

    #[tokio::test]
    async fn a_wait_that_gives_up_goes_on_in_the_background() {
        let world = Arc::new(World::default());
        let tools = parent_tools(&world, "chat-alpha-1");
        let made = tools
            .call("create_chat", json!({ "prompt": "slow", "mode": "wait", "timeout_secs": 1 }))
            .await
            .unwrap();
        assert_eq!(made["turn"]["outcome"], "timedOut");
        assert!(made["note"].as_str().unwrap().contains("woken"));
        let writes = world.writes.lock().unwrap().clone();
        let updated = writes.iter().find(|(m, _)| m == methods::UPDATE_DELEGATED_TASK).unwrap();
        assert_eq!(updated.1["action"], "async");
    }

    #[tokio::test]
    async fn tasks_are_listed_and_cancelled_by_id() {
        let world = Arc::new(World::default());
        let tools = parent_tools(&world, "chat-alpha-1");
        let listed = tools.call("task_status", json!({})).await.unwrap();
        assert_eq!(listed["tasks"][0]["taskId"], "t1");
        assert_eq!(listed["tasks"][0]["unreachable"], true);
        tools.call("task_status", json!({ "task": "nope" })).await.unwrap_err();
        let cancelled = tools.call("cancel_task", json!({ "task": "t1" })).await.unwrap();
        assert_eq!(cancelled["status"], "cancelled");
        tools.call("cancel_task", json!({ "task": "nope" })).await.unwrap_err();
    }

    #[tokio::test]
    async fn wait_on_an_idle_chat_returns_immediately() {
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let waited = tools
            .call(
                "wait_for_turn",
                json!({ "chat": "alpha", "timeout_secs": 5 }),
            )
            .await
            .unwrap();
        assert_eq!(waited["turn"]["outcome"], "completed");
        assert_eq!(waited["turn"]["replies"][0]["text"], "hello back");
    }

    #[tokio::test]
    async fn send_with_wait_keeps_waiting_until_a_turn_lands() {
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let started = std::time::Instant::now();
        let sent = tools
            .call(
                "send_message",
                json!({ "chat": "alpha", "text": "hi", "wait": true, "timeout_secs": 1 }),
            )
            .await
            .unwrap();
        assert_eq!(sent["turn"]["outcome"], "timedOut");
        assert!(started.elapsed() >= Duration::from_millis(900));
    }

    #[tokio::test]
    async fn batches_dispatch_all_chats_before_waiting_and_keep_partial_results() {
        for (name, requests) in [
            (
                "create_chats",
                json!([
                    {"prompt": "first", "wait": true, "timeout_secs": 1},
                    {"harness": "not-a-harness"},
                    {"prompt": "second", "wait": true, "timeout_secs": 1},
                ]),
            ),
            (
                "send_messages",
                json!([
                    {"chat": "alpha", "text": "first", "wait": true, "timeout_secs": 1},
                    {"chat": "missing", "text": "invalid"},
                    {"chat": "beta", "text": "second", "wait": true, "timeout_secs": 1},
                ]),
            ),
        ] {
            let world = Arc::new(World {
                dispatch_barrier: Some(tokio::sync::Barrier::new(2)),
                ..Default::default()
            });
            let tools = tools(world.clone(), Origin::default());
            let reply = tokio::time::timeout(
                Duration::from_secs(3),
                crate::jsonrpc::handle_request(
                    &tools,
                    json!(42),
                    "tools/call",
                    json!({"name": name, "arguments": {"requests": requests}}),
                ),
            )
            .await
            .expect("both dispatches must proceed while other requests are waiting");
            assert_eq!(reply["result"]["isError"], false, "{reply}");
            let results = &reply["result"]["structuredContent"]["results"];
            for i in [0, 2] {
                assert_eq!(results[i]["index"], i);
                assert_eq!(results[i]["isError"], false, "{reply}");
                assert_eq!(results[i]["result"]["turn"]["outcome"], "timedOut");
            }
            assert_eq!(results[1]["index"], 1);
            assert_eq!(results[1]["isError"], true);
            let writes = world.writes.lock().unwrap();
            let dispatched: Vec<_> = writes
                .iter()
                .filter(|(method, _)| method == methods::QUEUE_COMMAND)
                .collect();
            assert_eq!(dispatched.len(), 2);
            assert_ne!(dispatched[0].1["chatId"], dispatched[1].1["chatId"]);
        }
    }

    #[tokio::test]
    async fn invalid_batch_sizes_have_no_side_effects() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        for name in ["create_chats", "send_messages"] {
            for requests in [vec![], vec![json!({"prompt": "hello"}); MAX_BATCH + 1]] {
                assert!(
                    tools
                        .call(name, json!({"requests": requests}))
                        .await
                        .is_err()
                );
            }
        }
        assert!(world.writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn wait_on_background_is_offered_only_where_the_runtime_wakes_its_agent() {
        let world = Arc::new(World::default());
        let offered = |chat: Option<&str>, waits: bool| {
            let tools = tools(
                world.clone(),
                Origin {
                    chat_id: chat.map(str::to_owned),
                    waits_on_background: waits,
                    ..Default::default()
                },
            );
            (tools.has("wait_on_background"), tools.waits_on_background())
        };
        assert_eq!(offered(Some("chat-alpha-1"), true), (true, true));
        assert_eq!(offered(Some("chat-alpha-1"), false), (false, false));
        assert_eq!(offered(None, true), (false, false));
        let codex = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                ..Default::default()
            },
        );
        let call = crate::jsonrpc::handle_request(
            &codex,
            json!(1),
            "tools/call",
            json!({ "name": "wait_on_background", "arguments": { "task_ids": ["b1"] } }),
        )
        .await;
        assert!(call["error"]["message"].as_str().unwrap().contains("unknown tool"), "{call}");
    }

    fn origin(chat: &str) -> Origin {
        Origin {
            chat_id: Some(chat.into()),
            device_id: None,
            ..Default::default()
        }
    }

    fn tools_from(world: &Arc<World>, chat: &str) -> Tools {
        tools(world.clone(), origin(chat))
    }

    #[tokio::test]
    async fn a_chat_creates_chats_with_no_more_access_than_its_own() {
        let supervised = json!({
            "id": "chat-careful", "deviceId": "dev-local", "title": "Careful",
            "archived": false, "spaceId": "space-1",
            "config": { "harness": "claude-code", "sandbox": "workspace-write", "access": "supervised" },
            "createdAt": "2026-09-01T00:00:00Z"
        });
        let world = Arc::new(World {
            extra_chats: vec![supervised],
            ..Default::default()
        });
        let tools = tools_from(&world, "chat-careful");
        tools.call("create_chat", json!({})).await.unwrap();
        tools
            .call("create_chat", json!({"access": "supervised", "plan": true}))
            .await
            .unwrap();
        let capped = tools
            .call("create_chat", json!({"access": "full-access", "sandbox": "danger-full-access"}))
            .await
            .unwrap();
        assert!(capped["accessCapped"].as_str().unwrap().contains("no more"), "{capped}");
        let writes = world.writes.lock().unwrap();
        let created: Vec<&Value> = writes
            .iter()
            .filter(|(_, w)| w["op"] == "createChat")
            .map(|(_, w)| w)
            .collect();
        assert_eq!(created.len(), 3);
        assert_eq!(created[0]["config"]["access"], "supervised", "inherited");
        assert_eq!(created[1]["config"]["plan"], true);
        assert_eq!(created[2]["config"]["access"], "supervised", "capped");
        assert_eq!(created[2]["config"]["sandbox"], "workspace-write", "capped");
        drop(writes);
        tools_from(&world, "chat-alpha-1")
            .call("create_chat", json!({}))
            .await
            .unwrap();
        let writes = world.writes.lock().unwrap();
        let last = writes
            .iter()
            .rev()
            .find(|(_, w)| w["op"] == "createChat")
            .unwrap();
        assert!(last.1["config"].get("access").is_none());
    }

    #[tokio::test]
    async fn a_chat_created_without_a_model_runs_its_creators() {
        let world = Arc::new(World::default());
        let alpha = tools_from(&world, "chat-alpha-1");
        let created = alpha.call("create_chat", json!({})).await.unwrap();
        assert_eq!(created["model"], "opus", "inherited");
        let picked = alpha
            .call("create_chat", json!({"model": "sonnet"}))
            .await
            .unwrap();
        assert_eq!(picked["model"], "sonnet", "an explicit pick wins");
        let off_catalog = json!({
            "id": "chat-custom", "deviceId": "dev-local", "title": "Custom",
            "archived": false, "spaceId": "space-1",
            "config": { "harness": "claude-code", "model": "gateway/x", "sandbox": "workspace-write" },
            "createdAt": "2026-09-01T00:00:00Z"
        });
        let world = Arc::new(World {
            extra_chats: vec![off_catalog],
            ..Default::default()
        });
        let created = tools_from(&world, "chat-custom")
            .call("create_chat", json!({}))
            .await
            .unwrap();
        assert!(created["model"].is_null(), "{created}");
        let writes = world.writes.lock().unwrap();
        assert!(writes[0].1["config"]["model"].is_null());
    }

    #[tokio::test]
    async fn delegation_is_one_level_deep() {
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            deep: true,
            ..Default::default()
        });
        let created = tools(world.clone(), origin("chat-alpha-1"))
            .call("create_chat", json!({}))
            .await
            .unwrap();
        assert_eq!(created["parentChatId"], "chat-alpha-1");
        for (from, args) in [
            ("chat-beta-2", json!({})),
            ("chat-beta-2", json!({"kind":"chat"})),
            ("chat-beta-2", json!({"parent":"Alpha"})),
            ("chat-delta-4", json!({})),
        ] {
            let refused = tools(world.clone(), origin(from))
                .call("create_chat", args)
                .await
                .unwrap_err();
            assert!(
                refused.contains("can't create chats of its own"),
                "{refused}"
            );
        }

        let root = tools(world.clone(), Origin::default());
        assert!(
            root.call("create_chat", json!({"parent":"Beta"}))
                .await
                .unwrap_err()
                .contains("itself a delegated chat")
        );
        let batch = root
            .call(
                "create_chats",
                json!({"requests":[{"parent":"Beta"}, {"parent":"Alpha"}]}),
            )
            .await
            .unwrap();
        let results = batch["results"].as_array().unwrap();
        assert_eq!(results[0]["isError"], true);
        assert_ne!(results[1]["isError"], true);
        assert!(
            world
                .writes
                .lock()
                .unwrap()
                .iter()
                .all(|(_, w)| w["parentChatId"] != "chat-beta-2")
        );
    }

    #[tokio::test]
    async fn a_cloud_child_runs_on_its_own_machine_with_clouds_agents() {
        let world = Arc::new(World::default());
        let alpha = tools(world.clone(), origin("chat-alpha-1"));
        let created = alpha
            .call("create_chat", json!({"cloud": true}))
            .await
            .unwrap();
        assert_eq!(created["deviceId"], "cloud-child");
        assert_eq!(
            created["harness"], "claude-code",
            "Cloud's first agent by default"
        );
        let sent = world
            .writes
            .lock()
            .unwrap()
            .iter()
            .find(|(method, w)| method == methods::MUTATE && w["op"] == "createChat")
            .map(|(_, w)| w.clone())
            .unwrap();
        assert_eq!(sent["cloud"], true);
        assert_eq!(sent["parentChatId"], "chat-alpha-1");
        let refused = alpha
            .call("create_chat", json!({"cloud": true, "harness": "acp.gemini"}))
            .await
            .unwrap_err();
        assert!(refused.contains("built-in agents only"), "{refused}");
    }

    #[tokio::test]
    async fn connected_means_installed_enabled_and_not_known_signed_out() {
        let accounts = |active: bool| {
            json!({ "accounts": [{
                "id": "a1", "harness": "claude-code", "active": active,
                "email": null, "planLabel": null
            }], "warnings": [] })
        };
        let unknown = tools(Arc::new(World::default()), Origin::default());
        let listed = unknown.call("list_harnesses", json!({})).await.unwrap();
        let claude = &listed["harnesses"][0];
        assert_eq!(claude["signedIn"], Value::Null);
        assert_eq!(claude["connected"], true);
        assert_eq!(listed["harnesses"][1]["connected"], false);

        let signed_out = Arc::new(World {
            accounts: Some(accounts(false)),
            ..Default::default()
        });
        let tools_out = tools(signed_out.clone(), Origin::default());
        let listed = tools_out.call("list_harnesses", json!({})).await.unwrap();
        assert_eq!(listed["harnesses"][0]["signedIn"], false);
        assert_eq!(listed["harnesses"][0]["connected"], false);
        assert_eq!(listed["harnesses"][0]["available"], true);
        let created = tools_out
            .call("create_chat", json!({"harness": "claude-code"}))
            .await
            .unwrap();
        assert!(
            created["warning"]
                .as_str()
                .unwrap()
                .contains("not look signed in"),
            "{created}"
        );

        let signed_in = Arc::new(World {
            accounts: Some(accounts(true)),
            ..Default::default()
        });
        let tools_in = tools(signed_in, Origin::default());
        let listed = tools_in.call("list_harnesses", json!({})).await.unwrap();
        assert_eq!(listed["harnesses"][0]["signedIn"], true);
        assert_eq!(listed["harnesses"][0]["connected"], true);
        let created = tools_in.call("create_chat", json!({})).await.unwrap();
        assert!(created.get("warning").is_none());
    }

    #[tokio::test]
    async fn remote_login_state_and_nested_kinds_use_the_selected_host() {
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            deep: true,
            accounts: Some(json!({"accounts": [], "warnings": []})),
            remote_accounts: Some(json!({"accounts": [{
                "id": "remote-account", "harness": "codex", "active": true,
                "email": null, "planLabel": null
            }], "warnings": []})),
            ..Default::default()
        });
        let top = tools(world.clone(), origin("chat-alpha-1"));
        let listed = top
            .call("list_harnesses", json!({"device":"Worker"}))
            .await
            .unwrap();
        assert_eq!(listed["harnesses"][0]["signedIn"], true);
        assert_eq!(listed["harnesses"][0]["connected"], true);
        assert_eq!(listed["harnesses"][1]["connected"], false);
        let created = top
            .call("create_chat", json!({"kind":"side", "device":"Worker"}))
            .await
            .unwrap();
        assert_eq!(created["kind"], "side");
        assert_eq!(created["parentChatId"], "chat-alpha-1");
        assert_eq!(created["deviceId"], "dev-remote");
        assert_eq!(created["harness"], "codex");
        assert!(created.get("warning").is_none(), "{created}");
        for from in ["chat-beta-2", "chat-delta-4"] {
            let batch = tools(world.clone(), origin(from))
                .call(
                    "create_chats",
                    json!({"requests":[
                        {"kind":"side", "device":"Worker"},
                        {"kind":"chat", "device":"Worker"},
                        {"parent":"Alpha", "device":"Worker"}
                    ]}),
                )
                .await
                .unwrap();
            for result in batch["results"].as_array().unwrap() {
                assert_eq!(result["isError"], true);
                assert!(
                    result["error"]
                        .as_str()
                        .unwrap()
                        .contains("can't create chats of its own"),
                    "{result}"
                );
            }
        }
        let reads = world.reads.lock().unwrap();
        assert!(
            reads
                .iter()
                .any(|(method, params)| method == methods::LIST_AGENT_ACCOUNTS
                    && params["targetDeviceId"] == "dev-remote")
        );
        assert!(
            reads
                .iter()
                .all(|(_, params)| params["targetDeviceId"] == "dev-remote")
        );
    }

    #[tokio::test]
    async fn kinds_default_children_to_subagents_and_reject_invalid_arguments_before_writing() {
        let world = Arc::new(World::default());
        let root = tools(world.clone(), Origin::default());
        for args in [
            json!({"kind":"side"}),
            json!({"kind":"subagent"}),
            json!({"kind":"unknown"}),
            json!({"kind":"chat", "parent":"Alpha", "title":"must not write"}),
        ] {
            assert!(root.call("create_chat", args).await.is_err());
        }
        assert!(world.writes.lock().unwrap().is_empty());
        let from_chat = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: None,
                ..Default::default()
            },
        );
        for (args, kind, parent) in [
            (json!({"kind":"chat"}), "chat", Value::Null),
            (json!({"kind":"chat", "parent":"  "}), "chat", Value::Null),
            (json!({"kind":"side"}), "side", json!("chat-alpha-1")),
            (json!({"kind":"subagent"}), "subagent", json!("chat-alpha-1")),
            (json!({}), "subagent", json!("chat-alpha-1")),
            (json!({"parent":"Beta"}), "subagent", json!("chat-beta-2")),
            (json!({"kind":"side", "parent":"Beta"}), "side", json!("chat-beta-2")),
        ] {
            let created = from_chat.call("create_chat", args).await.unwrap();
            assert_eq!(created["kind"], kind);
            assert_eq!(created["parentChatId"], parent);
            let writes = world.writes.lock().unwrap();
            let row = &writes.last().unwrap().1;
            if kind == "chat" {
                assert!(row.get("parentChatId").is_none());
                assert!(row.get("childKind").is_none());
            } else {
                assert_eq!(row["parentChatId"], parent);
                assert_eq!(row["childKind"], kind);
            }
        }
        assert_eq!(
            root.call("create_chat", json!({})).await.unwrap()["kind"],
            "chat"
        );
        assert_eq!(
            root.call("create_chat", json!({"kind":"side", "parent":"Alpha"}))
                .await
                .unwrap()["kind"],
            "side"
        );
        assert_eq!(
            root.call("create_chat", json!({"parent":"Alpha"})).await.unwrap()["kind"],
            "subagent"
        );
    }

    #[tokio::test]
    async fn project_and_device_resolution_scopes_names_and_exact_paths() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        for args in [
            json!({"project":"comet"}),
            json!({"project":"/repo/comet"}),
            json!({"project":"space-1", "device":"Worker"}),
            json!({"project":"missing", "device":"Worker"}),
            json!({"device":"missing"}),
        ] {
            let error = tools.call("create_chat", args).await.unwrap_err();
            assert!(world.writes.lock().unwrap().is_empty(), "{error}");
        }
        let error = tools
            .call("create_chat", json!({"project":"/repo/comet"}))
            .await
            .unwrap_err();
        for candidate in ["space-1", "space-remote", "dev-local", "dev-remote"] {
            assert!(error.contains(candidate), "{error}");
        }
        for project in ["comet", "/repo/comet", "space-remote"] {
            let created = tools
                .call("create_chat", json!({"project":project,"device":"Worker"}))
                .await
                .unwrap();
            assert_eq!(created["deviceId"], "dev-remote");
            assert_eq!(created["project"]["id"], "space-remote");
            assert_eq!(created["harness"], "codex");
        }
        let created = tools
            .call("create_chat", json!({"project":"unique"}))
            .await
            .unwrap();
        assert_eq!(created["deviceId"], "dev-remote");
        let created = tools
            .call("create_chat", json!({"device":"dev-remote"}))
            .await
            .unwrap();
        assert!(created["project"].is_null());
        assert_eq!(created["deviceId"], "dev-remote");
        let created = tools.call("create_chat", json!({})).await.unwrap();
        assert_eq!(created["deviceId"], "dev-local");
    }

    #[tokio::test]
    async fn discovery_and_creation_use_the_selected_hosts_catalogs() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        assert_eq!(
            tools.call("list_projects", json!({})).await.unwrap()["projects"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        let projects = tools
            .call("list_projects", json!({"device":"Worker"}))
            .await
            .unwrap();
        assert_eq!(projects["projects"].as_array().unwrap().len(), 2);
        assert!(
            projects["projects"]
                .as_array()
                .unwrap()
                .iter()
                .all(|p| p["deviceId"] == "dev-remote")
        );
        assert_eq!(
            tools.call("list_harnesses", json!({})).await.unwrap()["harnesses"][0]["id"],
            "claude-code"
        );
        assert_eq!(
            tools
                .call("list_harnesses", json!({"device":"Worker"}))
                .await
                .unwrap()["harnesses"][0]["id"],
            "codex"
        );
        assert_eq!(
            tools
                .call("list_models", json!({"harness":"codex", "device":"Worker"}))
                .await
                .unwrap()["models"][0]["id"],
            "remote-model"
        );
        assert_eq!(
            tools
                .call("list_models", json!({"harness":"claude-code"}))
                .await
                .unwrap()["models"][0]["id"],
            "opus"
        );
        for args in [
            json!({"device":"Worker", "harness":"claude-code"}),
            json!({"device":"Worker", "harness":"cursor"}),
            json!({"device":"Laptop", "harness":"codex"}),
            json!({"device":"Laptop", "harness":"mock"}),
            json!({"device":"Worker", "harness":"codex", "model":"opus"}),
        ] {
            assert!(tools.call("create_chat", args).await.is_err());
            assert!(world.writes.lock().unwrap().is_empty());
        }
        let created = tools
            .call(
                "create_chat",
                json!({"device":"Worker", "harness":"codex", "model":"remote-model"}),
            )
            .await
            .unwrap();
        assert_eq!(created["harness"], "codex");
        assert_eq!(created["model"], "remote-model");
        for method in [methods::LIST_HARNESSES, methods::LIST_MODELS] {
            let broken = Arc::new(World {
                catalog_error: Some(method),
                ..Default::default()
            });
            let tools = self::tools(broken.clone(), Origin::default());
            let error = tools
                .call(
                    "create_chat",
                    json!({"device":"Worker", "model":"remote-model"}),
                )
                .await
                .unwrap_err();
            assert!(
                error.contains("dev-remote") && error.contains("catalog unavailable"),
                "{error}"
            );
            assert!(broken.writes.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn remote_send_selects_the_remote_default_harness() {
        let world = Arc::new(World {
            beta_remote: true,
            ..Default::default()
        });
        let tools = tools(world.clone(), Origin::default());
        tools
            .call("send_message", json!({"chat":"Beta", "text":"go"}))
            .await
            .unwrap();
        assert_eq!(
            world.reads.lock().unwrap().last().unwrap().1["targetDeviceId"],
            "dev-remote"
        );
        assert_eq!(
            world.writes.lock().unwrap().last().unwrap().1["command"]["request"]["harness"],
            "codex"
        );
    }

    #[tokio::test]
    async fn mixed_batch_preserves_order_and_errors_per_request() {
        let world = Arc::new(World::default());
        let tools = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: None,
                ..Default::default()
            },
        );
        let result = tools
            .call(
                "create_chats",
                json!({"requests":[
                    {"kind":"chat", "device":"Worker", "project":"comet"},
                    {"kind":"chat", "parent":"Alpha"},
                    {"kind":"side", "project":"space-1"},
                    {"kind":"bogus"}
                ]}),
            )
            .await
            .unwrap();
        let results = &result["results"];
        assert_eq!(results[0]["result"]["kind"], "chat");
        assert_eq!(results[0]["result"]["deviceId"], "dev-remote");
        assert_eq!(results[1]["isError"], true);
        assert_eq!(results[2]["result"]["kind"], "side");
        assert_eq!(results[2]["result"]["parentChatId"], "chat-alpha-1");
        assert_eq!(results[3]["isError"], true);
        for i in 0..4 {
            assert_eq!(results[i]["index"], i);
        }
        assert_eq!(world.writes.lock().unwrap().len(), 2);
    }

    struct DelayedTurn {
        world: World,
        sent: Mutex<Option<(i64, Instant, String)>>,
        reply_delay: Duration,
        never_reply: bool,
        message_id: Mutex<Option<String>>,
        no_transcript: bool,
        host_skew_millis: i64,
    }

    #[async_trait]
    impl RpcService for DelayedTurn {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            match method {
                methods::WATCH_CHATS => {
                    let reply = self.world.handle(method, params).await?;
                    let RpcReply::Stream(mut rows) = reply else {
                        unreachable!()
                    };
                    let mut rows = rows.next().await.unwrap();
                    if let Some((_, _, chat)) = self.sent.lock().unwrap().as_ref()
                        && chat != "chat-beta-2"
                    {
                        rows.as_array_mut().unwrap().push(json!({
                            "id": chat, "deviceId":"dev-remote", "archived":false,
                            "createdAt":chrono::Utc::now(), "config":{"harness":"codex", "sandbox":"workspace-write"}
                        }));
                    }
                    Ok(stream(rows))
                }
                methods::QUEUE_COMMAND => {
                    *self.message_id.lock().unwrap() =
                        params["command"]["messageId"].as_str().map(str::to_owned);
                    let reply = self.world.handle(method, params.clone()).await?;
                    *self.sent.lock().unwrap() = Some((
                        now_millis(),
                        Instant::now(),
                        params["chatId"].as_str().unwrap().into(),
                    ));
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    Ok(reply)
                }
                methods::WATCH_SESSIONS => {
                    let sent = self.sent.lock().unwrap().clone();
                    let Some((_, _, chat)) = sent else {
                        return Ok(stream(json!([])));
                    };
                    Ok(RpcReply::Stream(
                        futures::stream::once(async { json!([]) })
                            .chain(futures::stream::once(async move {
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                json!([{"chatId":chat, "deviceId":"dev-remote", "status":"idle",
                                "updatedAt":chrono::Utc::now(), "lastCompletedTurn":"new-turn"}])
                            }))
                            .boxed(),
                    ))
                }
                methods::WATCH_DOC_MESSAGES => {
                    let sent = self.sent.lock().unwrap().clone();
                    let mut messages = json!([]);
                    if params["chatId"] == "chat-beta-2" {
                        let created_at = sent.as_ref().map_or_else(now_millis, |(t, _, _)| *t);
                        messages.as_array_mut().unwrap().push(json!({
                            "id":"previous-reply", "role":"assistant", "createdAt":created_at,
                            "deviceId":"dev-remote", "status":"complete", "parts":[{"kind":"text", "id":"t", "text":"old reply"}]
                        }));
                    }
                    if let Some(message_id) = self.message_id.lock().unwrap().clone() {
                        messages.as_array_mut().unwrap().push(json!({
                            "id":message_id, "role":"user", "createdAt":0, "deviceId":"dev-local",
                            "parts":[{"kind":"text", "id":"t", "text":"go"}]
                        }));
                    }
                    if self.no_transcript {
                        return Ok(RpcReply::Stream(futures::stream::empty().boxed()));
                    }
                    if let Some((timestamp, started, _)) = sent
                        && started.elapsed() >= self.reply_delay
                        && !self.never_reply
                    {
                        messages.as_array_mut().unwrap().push(json!({
                            "id":"new-reply", "role":"assistant", "createdAt":timestamp + self.host_skew_millis,
                            "deviceId":"dev-remote", "status":"complete", "parts":[{"kind":"text", "id":"t", "text":"new reply"}]
                        }));
                    }
                    Ok(stream(json!({"reset":messages})))
                }
                _ => self.world.handle(method, params).await,
            }
        }
    }

    #[tokio::test]
    async fn a_send_to_a_sleeping_host_still_goes_out() {
        let world = Arc::new(World {
            beta_remote: true,
            remote_dark: true,
            ..Default::default()
        });
        let tools = tools(world.clone(), Origin::default());
        let result = tools
            .call("send_message", json!({"chat":"Beta", "text":"go"}))
            .await
            .unwrap();
        assert_eq!(result["sent"]["delivery"], "run");
        {
            let writes = world.writes.lock().unwrap();
            let (method, params) = writes.last().unwrap();
            assert_eq!(method, methods::QUEUE_COMMAND);
            assert!(params.get("targetDeviceId").is_none(), "a local doc write, which wakes the host");
        }
        let read = tools
            .call("read_chat", json!({"chat":"Beta"}))
            .await
            .unwrap();
        assert!(read["total"].as_u64().unwrap() > 0);
        let info = tools.call("get_chat", json!({"chat":"Beta"})).await.unwrap();
        assert!(info["messageCount"].as_u64().unwrap() > 0);
    }

    #[tokio::test]
    async fn wait_allows_a_missing_session_and_a_late_remote_transcript() {
        for create in [true, false] {
            let service = Arc::new(DelayedTurn {
                world: World {
                    beta_remote: true,
                    ..Default::default()
                },
                sent: Mutex::new(None),
                reply_delay: Duration::from_millis(450),
                never_reply: false,
                message_id: Mutex::new(None),
                no_transcript: false,
                host_skew_millis: 0,
            });
            let tools = Tools::new(Arc::new(Zeron::with_client(
                memory_client(service),
                Origin::default(),
            )));
            let (name, args) = if create {
                (
                    "create_chat",
                    json!({"kind":"chat", "device":"Worker", "prompt":"go", "wait":true, "timeout_secs":2}),
                )
            } else {
                (
                    "send_message",
                    json!({"chat":"Beta", "text":"go", "wait":true, "timeout_secs":2}),
                )
            };
            let result = tools.call(name, args).await.unwrap();
            assert_eq!(result["turn"]["outcome"], "completed", "{result}");
            assert_eq!(
                result["turn"]["replies"].as_array().unwrap().len(),
                1,
                "{result}"
            );
            assert_eq!(result["turn"]["replies"][0]["text"], "new reply");
        }
    }

    #[tokio::test]
    async fn standalone_wait_after_nonblocking_send_keeps_the_send_baseline() {
        for create in [true, false] {
            let service = Arc::new(DelayedTurn {
                world: World {
                    beta_remote: true,
                    ..Default::default()
                },
                sent: Mutex::new(None),
                reply_delay: Duration::from_millis(450),
                never_reply: false,
                message_id: Mutex::new(None),
                no_transcript: false,
                host_skew_millis: 0,
            });
            let tools = Tools::new(Arc::new(Zeron::with_client(
                memory_client(service),
                Origin::default(),
            )));
            let sent = if create {
                tools
                    .call(
                        "create_chat",
                        json!({"kind":"chat", "device":"Worker", "prompt":"go", "wait":false}),
                    )
                    .await
                    .unwrap()
            } else {
                tools
                    .call(
                        "send_message",
                        json!({"chat":"Beta", "text":"go", "wait":false}),
                    )
                    .await
                    .unwrap()
            };
            let result = tools
                .call(
                    "wait_for_turn",
                    json!({"chat":sent["chatId"], "timeout_secs":2}),
                )
                .await
                .unwrap();
            assert_eq!(result["turn"]["outcome"], "completed", "{result}");
            assert_eq!(result["turn"]["replies"].as_array().unwrap().len(), 1);
            assert_eq!(result["turn"]["replies"][0]["text"], "new reply");
        }
    }

    #[tokio::test]
    async fn an_unreadable_transcript_never_makes_a_send_fail() {
        let service = Arc::new(DelayedTurn {
            world: World {
                beta_remote: true,
                ..Default::default()
            },
            sent: Mutex::new(None),
            reply_delay: Duration::ZERO,
            never_reply: false,
            message_id: Mutex::new(None),
            no_transcript: true,
            host_skew_millis: 0,
        });
        let tools = Tools::new(Arc::new(Zeron::with_client(
            memory_client(service.clone()),
            Origin::default(),
        )));
        let sent = tools
            .call("send_message", json!({"chat":"Beta", "text":"go"}))
            .await
            .expect("delivery reads nothing");
        assert_eq!(sent["sent"]["delivery"], "run");
        assert!(service.sent.lock().unwrap().is_some());

        let waited = tools
            .call(
                "send_message",
                json!({"chat":"Beta", "text":"go", "wait":true, "timeout_secs":1}),
            )
            .await
            .expect("a wait that can't follow the turn doesn't undo the send");
        assert_eq!(waited["sent"]["delivery"], "run", "{waited}");
        assert!(
            waited["turn"]["transcriptError"]
                .as_str()
                .is_some_and(|e| e.contains("stream ended")),
            "{waited}"
        );
        assert_eq!(waited["turn"]["replies"], json!([]));

        let chat = tools
            .call("get_chat", json!({"chat":"Beta"}))
            .await
            .unwrap();
        assert!(chat["transcriptError"].is_string(), "{chat}");
        assert_eq!(chat["id"], "chat-beta-2");
    }

    #[tokio::test]
    async fn an_older_host_sending_everything_reads_the_same_as_a_window() {
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let read = tools
            .call("read_chat", json!({"chat":"Beta", "limit":1}))
            .await
            .unwrap();
        assert_eq!(read["total"], 2);
        assert_eq!(read["returned"], 1);
        assert_eq!(read["olderRemaining"], 1);
        assert_eq!(read["messages"][0]["id"], "a1");
    }

    #[tokio::test]
    async fn wait_returns_the_reply_from_a_host_whose_clock_is_behind() {
        for create in [true, false] {
            let service = Arc::new(DelayedTurn {
                world: World {
                    beta_remote: true,
                    ..Default::default()
                },
                sent: Mutex::new(None),
                reply_delay: Duration::from_millis(100),
                never_reply: false,
                message_id: Mutex::new(None),
                no_transcript: false,
                host_skew_millis: -30_000,
            });
            let tools = Tools::new(Arc::new(Zeron::with_client(
                memory_client(service),
                Origin::default(),
            )));
            let (name, args) = if create {
                (
                    "create_chat",
                    json!({"kind":"chat", "device":"Worker", "prompt":"go", "wait":true, "timeout_secs":2}),
                )
            } else {
                (
                    "send_message",
                    json!({"chat":"Beta", "text":"go", "wait":true, "timeout_secs":2}),
                )
            };
            let result = tools.call(name, args).await.unwrap();
            assert_eq!(result["turn"]["outcome"], "completed", "{result}");
            let replies = result["turn"]["replies"].as_array().unwrap();
            assert!(replies.iter().any(|r| r["text"] == "new reply"), "{result}");
        }
    }

    #[tokio::test]
    async fn completed_session_without_new_transcript_times_out_without_old_reply() {
        let service = Arc::new(DelayedTurn {
            world: World {
                beta_remote: true,
                ..Default::default()
            },
            sent: Mutex::new(None),
            message_id: Mutex::new(None),
            no_transcript: false,
            reply_delay: Duration::ZERO,
            never_reply: true,
            host_skew_millis: 0,
        });
        let tools = Tools::new(Arc::new(Zeron::with_client(
            memory_client(service),
            Origin::default(),
        )));
        let result = tools
            .call(
                "send_message",
                json!({"chat":"Beta", "text":"go", "wait":true, "timeout_secs":1}),
            )
            .await
            .unwrap();
        assert_eq!(result["turn"]["outcome"], "timedOut");
        assert_eq!(result["turn"]["replies"], json!([]));
    }

    #[tokio::test]
    async fn remote_replies_do_not_require_synchronized_clocks() {
        for host_skew_millis in [-1_000, 1_000] {
            for wait in [true, false] {
                let service = Arc::new(DelayedTurn {
                    world: World {
                        beta_remote: true,
                        ..Default::default()
                    },
                    sent: Mutex::new(None),
                    reply_delay: Duration::from_millis(450),
                    never_reply: false,
                    message_id: Mutex::new(None),
                    no_transcript: false,
                    host_skew_millis,
                });
                let tools = Tools::new(Arc::new(Zeron::with_client(
                    memory_client(service),
                    Origin::default(),
                )));
                let sent = tools
                    .call(
                        "send_message",
                        json!({
                            "chat":"Beta", "text":"go", "wait":wait, "timeout_secs":2
                        }),
                    )
                    .await
                    .unwrap();
                let result = if wait {
                    sent
                } else {
                    tools
                        .call(
                            "wait_for_turn",
                            json!({
                                "chat":sent["chatId"], "timeout_secs":2
                            }),
                        )
                        .await
                        .unwrap()
                };
                assert_eq!(
                    result["turn"]["outcome"], "completed",
                    "offset={host_skew_millis}, wait={wait}: {result}"
                );
                assert_eq!(
                    result["turn"]["replies"].as_array().unwrap().len(),
                    1,
                    "{result}"
                );
                assert_eq!(result["turn"]["replies"][0]["id"], "new-reply");
            }
        }
    }

    #[tokio::test]
    async fn initialize_and_list_over_jsonrpc() {
        let world = Arc::new(World::default());
        let rule = "with `create_chats` (or `create_chat`).";
        for side_chats_only in [true, false] {
            let origin = Origin {
                side_chats_only,
                ..Default::default()
            };
            let init = crate::jsonrpc::handle_request(
                &tools(world.clone(), origin),
                json!(1),
                "initialize",
                json!({}),
            )
            .await;
            let instructions = init["result"]["instructions"].as_str().unwrap();
            assert_eq!(instructions.ends_with(rule), side_chats_only);
        }
        let tools = tools(world, Origin::default());
        let init = crate::jsonrpc::handle_request(
            &tools,
            json!(1),
            "initialize",
            json!({ "protocolVersion": "2025-03-26" }),
        )
        .await;
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "zeron");
        let list =
            crate::jsonrpc::handle_request(&tools, json!(2), "tools/list", Value::Null).await;
        assert!(list["result"]["tools"].as_array().unwrap().len() >= 10);
        let bad = crate::jsonrpc::handle_request(
            &tools,
            json!(3),
            "tools/call",
            json!({ "name": "nope" }),
        )
        .await;
        assert_eq!(bad["error"]["code"], -32602);
        let whoami = crate::jsonrpc::handle_request(
            &tools,
            json!(4),
            "tools/call",
            json!({ "name": "whoami" }),
        )
        .await;
        assert_eq!(whoami["result"]["isError"], false);
        assert_eq!(
            whoami["result"]["structuredContent"]["localDeviceId"],
            "dev-local"
        );
    }

    #[tokio::test]
    async fn pooled_mcp_meta_tools_and_dynamic_instructions() {
        use crate::pool::{
            ExternalMcpPool, PoolFuture, PooledCallResult, PooledServerInfo, PooledToolSchema,
            PooledToolSummary,
        };

        struct FakePool;

        impl ExternalMcpPool for FakePool {
            fn list_servers(&self) -> PoolFuture<Vec<PooledServerInfo>> {
                Box::pin(async {
                    vec![
                        PooledServerInfo {
                            id: "srv-slack".into(),
                            agent_name: "slack".into(),
                            name: "Slack".into(),
                            account: None,
                            status: "connected".into(),
                            transport: "http".into(),
                            ready: true,
                            tool_count: Some(2),
                            error: None,
                        },
                        PooledServerInfo {
                            id: "srv-linear".into(),
                            agent_name: "linear".into(),
                            name: "Linear".into(),
                            account: None,
                            status: "needsAuth".into(),
                            transport: "http".into(),
                            ready: false,
                            tool_count: None,
                            error: None,
                        },
                    ]
                })
            }

            fn ready_server_names(&self) -> Vec<String> {
                vec!["slack".into()]
            }

            fn list_tools(
                &self,
                _scope: &crate::pool::SessionScope,
                server: Option<String>,
                search: Option<String>,
                _refresh: bool,
            ) -> PoolFuture<Result<Vec<PooledToolSummary>, String>> {
                Box::pin(async move {
                    let all = vec![
                        PooledToolSummary {
                            server: "slack".into(),
                            name: "slack_send_message".into(),
                            description: "Send a message to a Slack channel".into(),
                        },
                        PooledToolSummary {
                            server: "slack".into(),
                            name: "slack_add_reaction".into(),
                            description: "Add an emoji reaction".into(),
                        },
                    ];
                    let needle = search.map(|s| s.to_ascii_lowercase());
                    Ok(all
                        .into_iter()
                        .filter(|t| server.as_deref().is_none_or(|s| t.server == s))
                        .filter(|t| {
                            needle.as_deref().is_none_or(|q| {
                                t.name.to_ascii_lowercase().contains(q)
                                    || t.description.to_ascii_lowercase().contains(q)
                            })
                        })
                        .collect())
                })
            }

            fn tool_schema(
                &self,
                _scope: &crate::pool::SessionScope,
                server: String,
                tool: String,
            ) -> PoolFuture<Result<PooledToolSchema, String>> {
                Box::pin(async move {
                    if server == "slack" && tool == "slack_send_message" {
                        Ok(PooledToolSchema {
                            server,
                            name: tool,
                            description: "Send a message to a Slack channel".into(),
                            input_schema: json!({
                                "type": "object",
                                "properties": {
                                    "channel": { "type": "string" },
                                    "text": { "type": "string" }
                                },
                                "required": ["channel", "text"]
                            }),
                        })
                    } else {
                        Err(format!("unknown tool {server}:{tool}"))
                    }
                })
            }

            fn call_tool(
                &self,
                _scope: &crate::pool::SessionScope,
                server: String,
                tool: String,
                arguments: Value,
            ) -> PoolFuture<Result<PooledCallResult, String>> {
                Box::pin(async move {
                    if server == "slack" && tool == "slack_send_message" {
                        if arguments.get("text").and_then(Value::as_str) == Some("boom") {
                            return Ok(PooledCallResult {
                                content: vec![json!({"type": "text", "text": "channel_not_found"})],
                                structured_content: None,
                                is_error: true,
                            });
                        }
                        Ok(PooledCallResult {
                            content: vec![json!({"type": "text", "text": "ok"})],
                            structured_content: Some(json!({"ts": "123.456", "echo": arguments})),
                            is_error: false,
                        })
                    } else {
                        Err(format!("unknown tool {server}:{tool}"))
                    }
                })
            }
        }

        let world = Arc::new(World::default());
        let plain = tools(world.clone(), Origin::default());
        let plain_list =
            crate::jsonrpc::handle_request(&plain, json!(1), "tools/list", Value::Null).await;
        let plain_names: Vec<&str> = plain_list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(!plain_names.contains(&"mcp_tools"));
        assert!(!plain_names.contains(&"mcp_call"));

        let client = memory_client(world);
        let pooled = Tools::with_pool(
            Arc::new(Zeron::with_client(client, Origin::default())),
            Some(Arc::new(FakePool)),
        );
        let pooled_list =
            crate::jsonrpc::handle_request(&pooled, json!(2), "tools/list", Value::Null).await;
        let pooled_bytes = serde_json::to_vec(&pooled_list["result"]["tools"]).unwrap().len();
        assert!(
            pooled_bytes < 48_000,
            "tools/list with pooled meta-tools must stay well under Antigravity's eager cap, got {pooled_bytes} bytes"
        );
        let pooled_names: Vec<&str> = pooled_list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(pooled_names.contains(&"mcp_tools"));
        assert!(pooled_names.contains(&"mcp_call"));

        let init = crate::jsonrpc::handle_request(&pooled, json!(1), "initialize", json!({})).await;
        let instructions = init["result"]["instructions"].as_str().unwrap();
        assert!(
            instructions.contains("slack"),
            "connected external server must be named in instructions: {instructions}"
        );
        assert!(
            instructions.contains("zeron mcp"),
            "CLI instructions must be included: {instructions}"
        );

        let listed = pooled
            .call("mcp_tools", json!({ "server": "slack", "search": "send" }))
            .await
            .unwrap();
        let found = listed["tools"].as_array().unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["name"], "slack_send_message");

        assert!(pooled.call("mcp_tools", json!({ "tool": "slack_send_message" })).await.is_err());
        let schema = pooled
            .call("mcp_tools", json!({ "server": "slack", "tool": "slack_send_message" }))
            .await
            .unwrap();
        assert_eq!(schema["inputSchema"]["required"], json!(["channel", "text"]));

        let ok = pooled
            .call(
                "mcp_call",
                json!({ "server": "slack", "tool": "slack_send_message", "arguments": { "channel": "C1", "text": "hi" } }),
            )
            .await
            .unwrap();
        assert_eq!(ok["structuredContent"]["ts"], "123.456");

        let err = pooled
            .call(
                "mcp_call",
                json!({ "server": "slack", "tool": "slack_send_message", "arguments": { "channel": "C1", "text": "boom" } }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("channel_not_found"), "unexpected err: {err}");
    }
}
