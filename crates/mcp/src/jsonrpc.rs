//! MCP stdio transport: newline-delimited JSON-RPC 2.0 on stdin/stdout.
//!
//! Requests are handled concurrently (a `wait_for_turn` may block for
//! minutes while the client keeps pinging); responses are serialized through
//! one writer task so frames never interleave. The one notification the server
//! sends on its own, `notifications/tools/list_changed` (when the engine's
//! plugin tools change), goes through the same writer.
//!
//! The server must outlive anything its client sends: a client never restarts
//! a stdio server that exits (its agent loses the tools for the session), so
//! a bad line is skipped, never fatal, and a reply too big for the client to
//! read is cut down rather than sent whole. A long call reports progress, as
//! clients abort a call that goes quiet; `notifications/cancelled` stops one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::tools::Tools;

/// Protocol revisions this server knows. The client's requested revision
/// is echoed when it is one of these; otherwise the newest is offered and
/// the client decides whether to continue (per the MCP handshake rules).
const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const LATEST_PROTOCOL: &str = "2025-06-18";

/// What every agent Zeron launches reads on every request (Claude Code puts
/// a server's instructions in its context whole, while its tools load only
/// when searched for), so it says only what the agent needs to reach for a
/// tool. How to use one is in that tool's own description: chat kinds,
/// hosts, Cloud and the one-level rule in `create_chat`, the visual API and
/// its style in `show_visual`.
const INSTRUCTIONS: &str = "\
Zeron runs coding agents in chats, each on a device and optionally in a project there. \
These tools find devices, projects, harnesses, models and chats; create chats to delegate \
work to, on any connected provider (not only your own); and message, wait on, read and \
answer them, on any of the person's devices. `run_command` runs shell commands on any online \
device as your own shell tool does here. Chats are named by id, unique id prefix, or exact \
title; `whoami` gives yours. \
For parallel work, start every chat before waiting on any: `create_chats` or `send_messages` \
(or `wait: false`, then `wait_for_turn`).\n\
\n\
Where `show_visual` is offered and a chart, table, diagram, dashboard, or 3D view would say \
more than prose, show one with it before your final reply, and don't restate it there. Show \
an image file with `show_image`.";

/// Appended to [`INSTRUCTIONS`] where the agent is offered
/// `wait_on_background` ([`zeron_proto::McpServer::WAITS_ON_BACKGROUND_ENV`]).
/// (Claude Code also gets the longer note in its system prompt.)
const WAITS_ON_BACKGROUND: &str = "\n\n\
Before ending a turn while background work you'll come back to is still running (tests, a \
build), call `wait_on_background` with its task id; never for a dev server or a watcher.";

/// How [`INSTRUCTIONS`] says to work in parallel; what takes its place where
/// the host runs delegated work in the background ([`crate::Delegation`]).
const PARALLEL: &str = "For parallel work, start every chat before waiting on any: `create_chats` or `send_messages` \
(or `wait: false`, then `wait_for_turn`).";
const DELEGATES: &str = "Work you delegate runs in the background: put a whole task in `create_chat`'s (or, for several \
at once, `create_chats`') `prompt`, carry on, and when there is nothing else to do, end your turn. Your chat reads as \
waiting and Zeron wakes you with the results in one message; don't wait for them or poll. Work with your own child \
chats. Start a standalone chat, or act on a chat that isn't your child (`peer: true`), only when the person asks or \
there is no other way.";
const DELEGATE: &str = "Another chat delegated this work to you: your final reply goes back to it as your result, by \
itself, so make that reply complete, and don't message the other chat to report. Ask a question only if you can't go on.";

/// Appended to [`INSTRUCTIONS`] when the host launched the agent without its
/// own subagent tools ([`zeron_proto::McpServer::SIDE_CHATS_ONLY_ENV`]).
const SIDE_CHATS_ONLY: &str = "\n\n\
Your own subagent tools are turned off in Zeron's settings: where you would start a \
subagent, delegate through Zeron chats instead, with `create_chats` (or `create_chat`).";

/// Compact developer/system instructions for CLI-first Zeron runs (or
/// sandboxed Codex runs using the 2-tool compact MCP bridge).
///
/// Kept around ~150 tokens instead of injecting 58 tool schemas (~12,000+ tokens).
pub fn cli_instructions(
    waits: bool,
    side_chats_only: bool,
    delegation: crate::Delegation,
    external_servers: &[String],
    sandboxed_bridge: bool,
    allow_external_pool_calls: bool,
) -> String {
    let mut out = if sandboxed_bridge {
        if allow_external_pool_calls {
            String::from(
                "You are running in a Zeron chat (your sandboxed shell cannot reach Zeron's loopback endpoint directly). \
                 Use the two Zeron MCP tools `zeron_discover` and `zeron_call` for Zeron tools (chats, devices, projects, remote commands, visuals, images, themes, plugins) and connected external MCP servers:\n\
                 - `zeron_discover` with `{ \"kind\": \"zeron\", \"search\"?, \"tool\"? }` — list Zeron tools or fetch one tool's full schema (fetch `show_visual` before using it)\n\
                 - `zeron_call` with `{ \"kind\": \"zeron\", \"tool\": \"<name>\", \"arguments\": {...} }` — run a Zeron tool as this chat (e.g. `{\"tool\":\"whoami\"}`)\n\
                 - `zeron_discover` / `zeron_call` with `{ \"kind\": \"mcp\", \"server\"?, \"tool\"?, \"arguments\"? }` — discover and call external MCP server tools\n\
                 Chats are named by id, unique id prefix, or exact title; `whoami` gives yours. \
                 Show charts, tables, diagrams, dashboards, or 3D views with `show_visual` (inspect its schema first) and image files with `show_image`, before your final reply.",
            )
        } else {
            String::from(
                "You are running in a Zeron chat (your sandboxed shell cannot reach Zeron's loopback endpoint directly). \
                 Use the two Zeron MCP tools `zeron_discover` and `zeron_call` for Zeron's own tools (chats, devices, projects, remote commands, visuals, images, themes, plugins):\n\
                 - `zeron_discover` with `{ \"kind\": \"zeron\", \"search\"?, \"tool\"? }` — list Zeron tools or fetch one tool's full schema (fetch `show_visual` before using it)\n\
                 - `zeron_call` with `{ \"kind\": \"zeron\", \"tool\": \"<name>\", \"arguments\": {...} }` — run a Zeron tool as this chat (e.g. `{\"tool\":\"whoami\"}`)\n\
                 Connected external MCP servers are attached directly as approval-gated MCP tools — call those tools directly rather than through `zeron_call`.\n\
                 Chats are named by id, unique id prefix, or exact title; `whoami` gives yours. \
                 Show charts, tables, diagrams, dashboards, or 3D views with `show_visual` (inspect its schema first) and image files with `show_image`, before your final reply.",
            )
        }
    } else {
        String::from(
            "You are running in a Zeron chat. Use the `zeron` CLI in your shell for Zeron tools (chats, devices, projects, remote commands, visuals, images, themes, plugins) and connected external MCP servers — fast and stateless, automatically authenticated as this chat:\n\
             - `zeron tool list [--search <q>]` — list available Zeron tools\n\
             - `zeron tool schema <name>` — inspect a tool's full schema and guide (run before `show_visual`)\n\
             - `zeron tool call <name> --stdin` (preferred for prompts, messages, scripts, or sensitive payloads via heredoc/pipe) or `zeron tool call <name> '<json>'` for tiny calls (e.g. `zeron tool call whoami`)\n\
             - `zeron mcp servers` / `zeron mcp tools [server] [--search <q>]` / `zeron mcp schema <server> <tool>` / `zeron mcp call <server> <tool> --stdin` — discover and call external MCP server tools\n\
             Chats are named by id, unique id prefix, or exact title; `whoami` gives yours. \
             Show charts, tables, diagrams, dashboards, or 3D views with `show_visual` (inspect its schema first) and image files with `show_image`, before your final reply.",
        )
    };
    if !external_servers.is_empty() {
        out.push_str("\n\nConnected external MCP servers: ");
        out.push_str(&external_servers.join(", "));
        out.push('.');
    }
    match delegation {
        crate::Delegation::Off => {}
        crate::Delegation::Parent => {
            out.push_str("\n\n");
            out.push_str(DELEGATES);
        }
        crate::Delegation::Child => {
            out.push_str("\n\n");
            out.push_str(DELEGATE);
        }
    }
    if waits {
        out.push_str("\n\nBefore ending a turn while background work you'll come back to is still running (tests, a build, a long check), call `wait_on_background` with its task id");
        if sandboxed_bridge {
            out.push_str(" (`zeron_call { tool: \"wait_on_background\", arguments: { task_ids: [...] } }`)");
        } else {
            out.push_str(" (`zeron tool call wait_on_background '{\"task_ids\":[...]}'`)");
        }
        out.push_str(" so this chat reads as waiting rather than finished; never for a dev server or a watcher.");
    }
    if side_chats_only {
        out.push_str(SIDE_CHATS_ONLY);
    }
    out
}

/// Instructions for MCP `initialize` / `server/discover`: compact bridge
/// instructions when `compact_bridge` is set, else full MCP instructions.
pub(crate) fn instructions_for_mode(
    waits: bool,
    side_chats_only: bool,
    delegation: crate::Delegation,
    external_servers: &[String],
    compact_bridge: bool,
    allow_external_pool_calls: bool,
) -> std::borrow::Cow<'static, str> {
    if compact_bridge {
        cli_instructions(
            waits,
            side_chats_only,
            delegation,
            external_servers,
            true,
            allow_external_pool_calls,
        )
        .into()
    } else if allow_external_pool_calls {
        instructions(waits, side_chats_only, delegation, external_servers)
    } else {
        instructions(waits, side_chats_only, delegation, &[])
    }
}

/// What `initialize` tells the agent: with when to say it waits where it's
/// offered `wait_on_background`, the side-chat rule when its host turned
/// the agent's own subagents off, and the compact external MCP CLI + fallback
/// discovery note whenever external MCP servers are connected.
pub(crate) fn instructions(
    waits: bool,
    side_chats_only: bool,
    delegation: crate::Delegation,
    external_servers: &[String],
) -> std::borrow::Cow<'static, str> {
    let parallel = match delegation {
        crate::Delegation::Off => PARALLEL,
        crate::Delegation::Parent => DELEGATES,
        crate::Delegation::Child => DELEGATE,
    };
    if !waits
        && !side_chats_only
        && delegation == crate::Delegation::Off
        && external_servers.is_empty()
    {
        return INSTRUCTIONS.into();
    }
    let waits = if waits { WAITS_ON_BACKGROUND } else { "" };
    let side_chats = if side_chats_only { SIDE_CHATS_ONLY } else { "" };
    let external = if external_servers.is_empty() {
        String::new()
    } else {
        format!(
            "\n\nConnected external MCP servers: {}.\n\
             Use the `zeron` CLI in your shell for external MCP tools (fast, stateless): \
             `zeron mcp tools [server] [--search <q>]`, `zeron mcp schema <server> <tool>`, \
             `zeron mcp call <server> <tool> '<json>'`. \
             Without shell access, use `mcp_tools` and `mcp_call`.",
            external_servers.join(", ")
        )
    };
    let base = INSTRUCTIONS.replace(PARALLEL, parallel);
    format!("{base}{waits}{side_chats}{external}").into()
}

/// How often a call still running reports progress. Clients abort a call
/// that sends nothing for long enough (Claude Code: 30 minutes); a Zeron
/// wait may run an hour.
const PROGRESS_EVERY: Duration = Duration::from_secs(30);

/// The largest reply this server writes. Claude Code drops its stdio
/// connection, for good, on a message past 16 MiB.
const MAX_REPLY_BYTES: usize = 8 * 1024 * 1024;
/// Maximum serialized byte length accepted for a JSON-RPC `id` at ingress so
/// error/omission replies can never exceed [`MAX_REPLY_BYTES`] because of an
/// oversized client-supplied request identifier.
pub(crate) const MAX_JSONRPC_ID_BYTES: usize = 1024;

/// Validate a JSON-RPC 2.0 request `id` at ingress: must be `null`, a JSON
/// number, or a string whose serialized representation fits within
/// [`MAX_JSONRPC_ID_BYTES`].
pub(crate) fn validate_jsonrpc_id(id: &Value) -> bool {
    matches!(id, Value::Null | Value::Number(_) | Value::String(_))
        && serde_json::to_vec(id).is_ok_and(|bytes| bytes.len() <= MAX_JSONRPC_ID_BYTES)
}

/// Requests in flight, by id, so `notifications/cancelled` can stop one.
type InFlight = Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>>;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// Serve MCP on this process's stdin/stdout until stdin closes.
pub async fn serve_stdio(tools: Arc<Tools>) -> anyhow::Result<()> {
    let (out_tx, mut out_rx) = mpsc::channel::<String>(64);
    let list_watch = spawn_tool_list_watch(tools.clone(), out_tx.clone());
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(line) = out_rx.recv().await {
            if stdout.write_all(line.as_bytes()).await.is_err()
                || stdout.write_all(b"\n").await.is_err()
                || stdout.flush().await.is_err()
            {
                break;
            }
        }
    });

    let in_flight = InFlight::default();
    let mut stdin = BufReader::new(tokio::io::stdin());
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match stdin.read_until(b'\n', &mut buf).await {
            Ok(0) => break, // the client closed stdin: we're done
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => {
                tracing::warn!(error = %err, "mcp: stdin failed");
                break;
            }
        }
        // A line that isn't UTF-8 fails to parse below, and is answered as
        // such, rather than ending the server.
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(err) => {
                let _ = out_tx
                    .send(
                        error_response(Value::Null, PARSE_ERROR, &format!("parse error: {err}"))
                            .to_string(),
                    )
                    .await;
                continue;
            }
        };
        let Some(response) = route(&tools, message, &out_tx, &in_flight) else {
            continue;
        };
        let _ = out_tx.send(response.to_string()).await;
    }
    // The watch holds a writer handle: stop it so the writer can drain.
    list_watch.abort();
    let _ = list_watch.await;
    drop(out_tx);
    let _ = writer.await;
    Ok(())
}

/// The notification a client re-lists its tools on.
fn list_changed_notification() -> Value {
    json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" })
}

/// Follow the engine's plugin tools and write `notifications/tools/list_changed`
/// to `out` (the shared writer) whenever their names change.
fn spawn_tool_list_watch(
    tools: Arc<Tools>,
    out: mpsc::Sender<String>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let (changed_tx, mut changed) = mpsc::channel::<()>(1);
        let watch = tools.watch_plugin_tools(changed_tx);
        let forward = async {
            while changed.recv().await.is_some() {
                if out
                    .send(list_changed_notification().to_string())
                    .await
                    .is_err()
                {
                    break;
                }
            }
        };
        tokio::join!(watch, forward);
    })
}

/// Classify one inbound message. Requests are answered asynchronously via
/// `out`; an immediate `Some` is a synchronous error reply.
fn route(
    tools: &Arc<Tools>,
    message: Value,
    out: &mpsc::Sender<String>,
    in_flight: &InFlight,
) -> Option<Value> {
    let Some(object) = message.as_object() else {
        return Some(error_response(
            Value::Null,
            INVALID_REQUEST,
            "expected a JSON-RPC object",
        ));
    };
    let id = object.get("id").cloned();
    let method = object
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    match (id, method) {
        (Some(id), Some(method)) => {
            if !validate_jsonrpc_id(&id) {
                return Some(error_response(
                    Value::Null,
                    INVALID_REQUEST,
                    "invalid or oversized JSON-RPC id",
                ));
            }
            let tools = tools.clone();
            let out = out.clone();
            let key = id.to_string();
            let token = params
                .get("_meta")
                .and_then(|meta| meta.get("progressToken"))
                .cloned();
            let registry = in_flight.clone();
            let done_key = key.clone();
            // Held across the spawn, so a request that finishes at once
            // can't remove its entry before it is made.
            let mut requests = lock(in_flight);
            let task = tokio::spawn(async move {
                let progress = token.map(|token| spawn_progress(token, out.clone()));
                let response = handle_request(&tools, id, &method, params).await;
                if let Some(progress) = progress {
                    progress.abort();
                }
                let _ = out.send(cap_reply(response).to_string()).await;
                lock(&registry).remove(&done_key);
            });
            requests.insert(key, task.abort_handle());
            None
        }
        (None, Some(method)) if method == "notifications/cancelled" => {
            // The client gave up on a request: stop it (a wait holding a
            // subscription to the engine releases it) and send nothing back.
            let key = params.get("requestId").map(Value::to_string);
            if let Some(task) = key.and_then(|key| lock(in_flight).remove(&key)) {
                task.abort();
            }
            None
        }
        (None, Some(method)) => {
            tracing::debug!(method, "mcp: notification");
            None
        }
        // A response to a server-initiated request: we never send any.
        (Some(_), None) => None,
        (None, None) => Some(error_response(
            Value::Null,
            INVALID_REQUEST,
            "missing method",
        )),
    }
}

/// Answer one request. Public for tests and for embedding the dispatcher
/// behind another transport.
pub async fn handle_request(tools: &Tools, id: Value, method: &str, params: Value) -> Value {
    handle_request_with_options(tools, id, method, params, false).await
}

/// Answer one request; when `full_tool_list` is true (e.g. CLI requests
/// carrying `X-Zeron-Cli: 1`), `tools/list` returns the full Zeron tool
/// catalog even if the grant uses `compact_bridge`.
pub async fn handle_request_with_options(
    tools: &Tools,
    id: Value,
    method: &str,
    params: Value,
    full_tool_list: bool,
) -> Value {
    handle_request_with_context(tools, id, method, params, full_tool_list, None).await
}

pub(crate) async fn handle_request_with_context(
    tools: &Tools,
    id: Value,
    method: &str,
    params: Value,
    full_tool_list: bool,
    peer_pid: Option<u32>,
) -> Value {
    match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(LATEST_PROTOCOL);
            let version = if PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                LATEST_PROTOCOL
            };
            ok_response(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": true } },
                    "serverInfo": {
                        "name": "zeron",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "instructions": instructions_for_mode(
                        tools.waits_on_background(),
                        tools.side_chats_only(),
                        tools.delegation(),
                        &tools.external_server_names(),
                        tools.is_compact_bridge(),
                        tools.allows_external_pool_calls(),
                    ),
                }),
            )
        }
        "ping" => ok_response(id, json!({})),
        "tools/list" => match tools.list_for_mcp_with_source(full_tool_list, peer_pid).await {
            Ok(listed) => ok_response(id, json!({ "tools": listed })),
            Err(message) => error_response(id, INVALID_REQUEST, &message),
        },
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return error_response(id, INVALID_PARAMS, "tools/call needs a tool name");
            };
            if !tools.has(name) && !crate::tools::is_plugin_tool_name(name) {
                return error_response(id, INVALID_PARAMS, &format!("unknown tool: {name}"));
            }
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match tools
                .call_mcp_with_source(name, arguments, full_tool_list, peer_pid)
                .await
            {
                Ok(crate::tools::ToolOutcome::Value(value)) => {
                    let (content, value) = match crate::tools::is_plugin_tool_name(name) {
                        true => tool_content(value),
                        // (Only a plugin's tool shows the agent images: a
                        // built-in one's result is all text, whatever its keys.)
                        false => (vec![json!({ "type": "text", "text": pretty(&value) })], value),
                    };
                    // Given `structuredContent`, Codex shows the model only
                    // that (no images), and Claude Code shows it in place of
                    // the texts, so content beyond the result's text (its
                    // images, what was left out) goes without it.
                    let structured = (content.len() == 1).then(|| wrap_structured(value));
                    let mut result = json!({ "content": content, "isError": false });
                    if let Some(structured) = structured {
                        result["structuredContent"] = structured;
                    }
                    ok_response(id, result)
                }
                Ok(crate::tools::ToolOutcome::Raw(raw)) => {
                    let mut result = serde_json::Map::new();
                    result.insert("content".into(), Value::Array(raw.content));
                    if let Some(structured) = raw.structured_content {
                        result.insert("structuredContent".into(), wrap_structured(structured));
                    }
                    result.insert("isError".into(), Value::Bool(raw.is_error));
                    ok_response(id, Value::Object(result))
                }
                Err(message) => ok_response(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": message }],
                        "isError": true,
                    }),
                ),
            }
        }
        // Optional capabilities we do not advertise; answer empty rather
        // than erroring so permissive clients do not log noise.
        "resources/list" => ok_response(id, json!({ "resources": [] })),
        "prompts/list" => ok_response(id, json!({ "prompts": [] })),
        other => error_response(id, METHOD_NOT_FOUND, &format!("unknown method: {other}")),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Report progress on token `token` every [`PROGRESS_EVERY`] until aborted.
fn spawn_progress(token: Value, out: mpsc::Sender<String>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut beat = 0u64;
        loop {
            tokio::time::sleep(PROGRESS_EVERY).await;
            beat += 1;
            let note = json!({
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": { "progressToken": token, "progress": beat, "message": "still working" },
            });
            if out.send(note.to_string()).await.is_err() {
                return;
            }
        }
    })
}

/// `response`, cut down to [`MAX_REPLY_BYTES`] when it is bigger:
/// drops `structuredContent` first (preserving native media blocks if they
/// fit), then truncates oversized text blocks without flattening image/audio
/// blocks into text, and finally verifies the encoded JSON envelope fits
/// strictly within [`MAX_REPLY_BYTES`].
pub(crate) fn cap_reply(mut response: Value) -> Value {
    let encoded_len = |v: &Value| serde_json::to_vec(v).map(|b| b.len()).unwrap_or(usize::MAX);
    if encoded_len(&response) <= MAX_REPLY_BYTES {
        return response;
    }
    let is_error = response
        .get("result")
        .and_then(|r| r.get("isError"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // Dropping the redundant `structuredContent` often halves the payload while
    // preserving native `content` blocks (including image/audio/resource).
    if let Some(result_obj) = response.get_mut("result").and_then(Value::as_object_mut) {
        result_obj.remove("structuredContent");
    }
    if encoded_len(&response) <= MAX_REPLY_BYTES {
        return response;
    }
    if let Some(result_obj) = response.get_mut("result").and_then(Value::as_object_mut) {
        // Preserve non-text media blocks when they fit individually; trim text blocks
        // to fit within budget.
        if let Some(blocks) = result_obj.get_mut("content").and_then(Value::as_array_mut) {
            let mut kept = Vec::with_capacity(blocks.len());
            let mut budget = MAX_REPLY_BYTES.saturating_sub(2048);
            for block in std::mem::take(blocks) {
                let block_len = encoded_len(&block).saturating_add(1);
                if block_len <= budget {
                    budget = budget.saturating_sub(block_len);
                    kept.push(block);
                    continue;
                }
                if block.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(text) = block.get("text").and_then(Value::as_str)
                {
                    let mut end = (budget / 2).min(text.len());
                    while !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    let cut = format!(
                        "{}\n… (reply cut short: too large to send whole. Ask for less, e.g. a smaller `limit` with `offset`.)",
                        &text[..end]
                    );
                    kept.push(json!({
                        "type": "text",
                        "text": cut,
                    }));
                    break;
                }
                let kind = block
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("content");
                kept.push(json!({
                    "type": "text",
                    "text": format!("… (omitted oversized {kind} block: {block_len} bytes exceeds reply limit)")
                }));
                break;
            }
            if kept.is_empty() {
                kept.push(json!({
                    "type": "text",
                    "text": "… (reply cut short: too large to send whole.)"
                }));
            }
            result_obj.insert("content".into(), Value::Array(kept));
            result_obj.insert("isError".into(), Value::Bool(is_error));
        }
    }
    // Final guarantee: measure the actual encoded JSON-RPC envelope. Large
    // sibling metadata fields or many small blocks can still push the envelope
    // over `MAX_REPLY_BYTES`; replace with a small valid omission notice.
    if encoded_len(&response) > MAX_REPLY_BYTES {
        if let Some(obj) = response.as_object_mut() {
            if obj.contains_key("result") {
                obj.insert(
                    "result".into(),
                    json!({
                        "content": [{
                            "type": "text",
                            "text": "… (reply omitted: serialized payload exceeded 8 MiB limit. Ask for less, e.g. a smaller `limit` with `offset`.)"
                        }],
                        "isError": is_error,
                    }),
                );
            } else if let Some(err_obj) = obj.get("error").and_then(Value::as_object) {
                let code = err_obj.get("code").and_then(Value::as_i64).unwrap_or(-32603);
                obj.insert(
                    "error".into(),
                    json!({
                        "code": code,
                        "message": "error payload omitted: exceeded 8 MiB reply limit",
                    }),
                );
            }
        }
    }
    // Re-measure after fallback replacement: if an oversized/unrepresentable
    // `id` (or unexpected extra top-level keys) still pushes the serialized
    // envelope over `MAX_REPLY_BYTES`, return a bounded invalid-request reply.
    if encoded_len(&response) > MAX_REPLY_BYTES {
        return error_response(
            Value::Null,
            INVALID_REQUEST,
            "response omitted: request id or envelope exceeded 8 MiB reply limit",
        );
    }
    response
}

/// Where a tool's result (a plugin's `zeron.tool` answer included) carries
/// images for the agent: `{type: "image", data: <base64>, mimeType}` each,
/// MCP's own image content. They go out as image content, after the rest of
/// the result as text.
const IMAGE_CONTENT: &str = "imageContent";

/// Image types the agents' models read.
const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

/// The largest image passed on, decoded; the models refuse larger ones.
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;

/// The most images one result passes on: past a request's few dozen, the
/// models refuse the whole turn, and the result stays in the chat.
const MAX_IMAGES: usize = 20;

/// A tool result as MCP content: the result as text, then the images its
/// [`IMAGE_CONTENT`] carries, and the result without them. An image left
/// out is named in a last text, so the agent knows.
fn tool_content(mut value: Value) -> (Vec<Value>, Value) {
    let text = |value: &Value| json!({ "type": "text", "text": pretty(value) });
    if !value.get(IMAGE_CONTENT).is_some_and(Value::is_array) {
        return (vec![text(&value)], value);
    }
    let images = match value.as_object_mut().and_then(|v| v.remove(IMAGE_CONTENT)) {
        Some(Value::Array(images)) => images,
        _ => Vec::new(),
    };
    let mut content = vec![text(&value)];
    // What the reply has left before `cap_reply` would cut it to text,
    // images and all; a 64 KiB margin for the notes and the envelope.
    let mut room = MAX_REPLY_BYTES.saturating_sub(content[0].to_string().len() + 64 * 1024);
    let mut left_out = Vec::new();
    for (index, image) in images.iter().enumerate() {
        if index >= MAX_IMAGES {
            left_out.push(format!("{IMAGE_CONTENT}[{index}] left out: {MAX_IMAGES} images at most"));
            continue;
        }
        match image_content(image) {
            Ok(image) => {
                let size = image["data"].as_str().map_or(0, str::len);
                if size > room {
                    let mb = MAX_REPLY_BYTES / (1024 * 1024);
                    left_out.push(format!(
                        "{IMAGE_CONTENT}[{index}] left out: the reply would pass {mb} MB"
                    ));
                } else {
                    room -= size;
                    content.push(image);
                }
            }
            Err(why) => left_out.push(format!("{IMAGE_CONTENT}[{index}] left out: {why}")),
        }
    }
    if !left_out.is_empty() {
        content.push(text(&Value::String(left_out.join("\n"))));
    }
    (content, value)
}

fn image_content(image: &Value) -> Result<Value, String> {
    use base64::Engine as _;
    let shape = "not { type = \"image\", data = <base64>, mimeType }";
    if image.get("type").and_then(Value::as_str) != Some("image") {
        return Err(shape.into());
    }
    let (Some(data), Some(mime_type)) = (
        image.get("data").and_then(Value::as_str),
        image.get("mimeType").and_then(Value::as_str),
    ) else {
        return Err(shape.into());
    };
    if !IMAGE_TYPES.contains(&mime_type) {
        return Err(format!(
            "{mime_type} is not one of {}",
            IMAGE_TYPES.join(", ")
        ));
    }
    let too_large = || format!("larger than {} MB", MAX_IMAGE_BYTES / (1024 * 1024));
    // Too long to be small enough, without decoding it.
    if data.len() / 4 * 3 > MAX_IMAGE_BYTES + 3 {
        return Err(too_large());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| "data is not base64".to_owned())?;
    if bytes.is_empty() {
        return Err("data is empty".into());
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    // What its bytes are, not only what it's called: a model refuses an
    // image that isn't, and the whole turn with it.
    let is = match mime_type {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => false,
    };
    if !is {
        return Err(format!("data is not {mime_type} data"));
    }
    Ok(json!({ "type": "image", "data": data, "mimeType": mime_type }))
}

/// `structuredContent` must be an object; arrays and scalars are wrapped.
fn wrap_structured(value: Value) -> Value {
    if value.is_object() {
        value
    } else {
        json!({ "result": value })
    }
}

fn pretty(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

fn ok_response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub(crate) fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::zeron::{Origin, Zeron};
    use async_trait::async_trait;
    use futures::StreamExt;
    use std::time::Duration;
    use zeron_rpc::{RpcError, RpcReply, RpcService, memory_client, methods};

    /// An engine whose plugin tools go from one to two, then stay.
    struct Watching;

    #[async_trait]
    impl RpcService for Watching {
        async fn handle(&self, method: &str, _params: Value) -> Result<RpcReply, RpcError> {
            let item = |names: &[&str]| {
                json!({
                    "device": { "id": "d", "name": "Studio" },
                    "tools": names.iter().map(|n| json!({
                        "plugin": "p", "plugin_name": "P", "tool": "t", "mcp_name": n,
                        "description": "", "input": {}, "open": true,
                    })).collect::<Vec<_>>(),
                })
            };
            match method {
                methods::WATCH_PLUGIN_TOOLS => Ok(RpcReply::Stream(
                    futures::stream::iter(vec![item(&["p__one"]), item(&["p__one", "p__two"])])
                        .chain(futures::stream::pending())
                        .boxed(),
                )),
                methods::LIST_PLUGIN_TOOLS => Ok(RpcReply::Value(item(&["p__one"]))),
                other => Err(RpcError::UnknownMethod(other.into())),
            }
        }
    }

    fn watching_tools() -> Arc<Tools> {
        Arc::new(Tools::new(Arc::new(Zeron::with_client(
            memory_client(Arc::new(Watching)),
            Origin::default(),
        ))))
    }

    #[tokio::test]
    async fn list_changed_goes_out_when_the_plugin_tool_names_change() {
        let (out_tx, mut out) = mpsc::channel(8);
        let watch = spawn_tool_list_watch(watching_tools(), out_tx);
        let frame = tokio::time::timeout(Duration::from_secs(5), out.recv())
            .await
            .expect("a notification in time")
            .expect("writer open");
        let frame: Value = serde_json::from_str(&frame).unwrap();
        assert_eq!(frame, list_changed_notification());
        assert!(frame.get("id").is_none(), "a notification has no id");
        assert!(
            tokio::time::timeout(Duration::from_millis(200), out.recv())
                .await
                .is_err(),
            "one change, one notification"
        );
        watch.abort();
    }

    #[tokio::test]
    async fn initialize_advertises_list_changed_and_the_listing_names_plugin_tools() {
        let tools = watching_tools();
        let init = handle_request(&tools, json!(1), "initialize", json!({})).await;
        assert_eq!(init["result"]["capabilities"]["tools"]["listChanged"], true);
        let listed = handle_request(&tools, json!(2), "tools/list", json!({})).await;
        let names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"whoami"));
        assert!(names.contains(&"p__one"));
        for tool in listed["result"]["tools"].as_array().unwrap() {
            assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        }
    }

    /// An engine whose plugin tool answers with the value it was given.
    struct Answering(Value);

    #[async_trait]
    impl RpcService for Answering {
        async fn handle(&self, method: &str, _params: Value) -> Result<RpcReply, RpcError> {
            match method {
                methods::CALL_PLUGIN_TOOL => {
                    Ok(RpcReply::Value(json!({ "ok": true, "value": self.0 })))
                }
                other => Err(RpcError::UnknownMethod(other.into())),
            }
        }
    }

    /// What `tools/call` of a plugin tool answering `value` gives the client.
    async fn plugin_call(value: Value) -> Value {
        let tools = Tools::new(Arc::new(Zeron::with_client(
            memory_client(Arc::new(Answering(value))),
            Origin::default(),
        )));
        let reply = handle_request(
            &tools,
            json!(1),
            "tools/call",
            json!({ "name": "design__screenshot" }),
        )
        .await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        reply["result"].clone()
    }

    /// A 1x1 PNG, base64.
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    /// A 1x1 lossless WebP, base64.
    const WEBP: &str = "UklGRhoAAABXRUJQVlA4TA0AAAAvAAAAEAcQERGIiP4HAA==";

    #[tokio::test]
    async fn a_plugin_tools_image_content_reaches_the_agent_as_images() {
        let result = plugin_call(json!({
            "id": "screen-1",
            "imageContent": [
                { "type": "image", "data": PNG, "mimeType": "image/png" },
                { "type": "image", "data": WEBP, "mimeType": "image/webp", "label": "extra fields go" },
            ],
        }))
        .await;
        let content = result["content"].as_array().unwrap();
        assert_eq!(content.len(), 3, "{result}");
        assert_eq!(content[0]["type"], "text");
        let text: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            text,
            json!({ "id": "screen-1" }),
            "the images leave the text"
        );
        assert_eq!(
            content[1],
            json!({ "type": "image", "data": PNG, "mimeType": "image/png" })
        );
        assert_eq!(
            content[2],
            json!({ "type": "image", "data": WEBP, "mimeType": "image/webp" })
        );
        assert!(
            result.get("structuredContent").is_none(),
            "clients would show it in place of the images"
        );
    }

    #[tokio::test]
    async fn a_bad_or_oversized_image_is_left_out_and_said_so() {
        use base64::Engine as _;
        let huge = base64::engine::general_purpose::STANDARD.encode(vec![0u8; MAX_IMAGE_BYTES + 1]);
        let result = plugin_call(json!({
            "ok": true,
            "imageContent": [
                "data:image/png;base64,abc",
                { "type": "image", "data": "not base64!", "mimeType": "image/png" },
                { "type": "image", "data": PNG, "mimeType": "image/svg+xml" },
                { "type": "image", "data": huge, "mimeType": "image/png" },
                { "type": "image", "data": "A".repeat(2 * MAX_IMAGE_BYTES), "mimeType": "image/png" },
                { "type": "image", "data": PNG, "mimeType": "image/png" },
                { "type": "image", "data": PNG, "mimeType": "image/jpeg" },
                { "type": "image", "data": "AAAAAAAA", "mimeType": "image/gif" },
            ],
        }))
        .await;
        let content = result["content"].as_array().unwrap();
        assert_eq!(content.len(), 3, "{result}");
        assert_eq!(content[0]["text"], pretty(&json!({ "ok": true })));
        assert_eq!(content[1]["type"], "image");
        assert!(
            result.get("structuredContent").is_none(),
            "clients would show it in place of the images"
        );
        assert_eq!(
            content[2]["text"],
            "imageContent[0] left out: not { type = \"image\", data = <base64>, mimeType }\n\
             imageContent[1] left out: data is not base64\n\
             imageContent[2] left out: image/svg+xml is not one of image/png, image/jpeg, image/webp, image/gif\n\
             imageContent[3] left out: larger than 5 MB\n\
             imageContent[4] left out: larger than 5 MB\n\
             imageContent[6] left out: data is not image/jpeg data\n\
             imageContent[7] left out: data is not image/gif data"
        );
    }

    #[tokio::test]
    async fn a_result_shows_so_many_images_at_most() {
        let image = json!({ "type": "image", "data": PNG, "mimeType": "image/png" });
        let result = plugin_call(json!({ "imageContent": vec![image; MAX_IMAGES + 2] })).await;
        let content = result["content"].as_array().unwrap();
        assert_eq!(content.len(), 1 + MAX_IMAGES + 1, "the text, the images, the note");
        assert_eq!(
            content.last().unwrap()["text"],
            format!(
                "imageContent[{MAX_IMAGES}] left out: {MAX_IMAGES} images at most\n\
                 imageContent[{}] left out: {MAX_IMAGES} images at most",
                MAX_IMAGES + 1
            )
        );
    }

    #[tokio::test]
    async fn images_stop_before_the_reply_would_be_cut() {
        use base64::Engine as _;
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.resize(3 * 1024 * 1024, 0);
        let big = base64::engine::general_purpose::STANDARD.encode(png);
        let image = json!({ "type": "image", "data": big, "mimeType": "image/png" });
        let result = plugin_call(json!({ "imageContent": [image, image, image] })).await;
        let content = result["content"].as_array().unwrap();
        assert_eq!(content.len(), 3, "the text, one image, the note");
        assert_eq!(content[1]["type"], "image");
        assert_eq!(
            content[2]["text"],
            "imageContent[1] left out: the reply would pass 8 MB\n\
             imageContent[2] left out: the reply would pass 8 MB"
        );
        let reply = ok_response(json!(1), result);
        assert_eq!(
            cap_reply(reply.clone()),
            reply,
            "sent whole, the image kept"
        );
    }

    #[tokio::test]
    async fn a_result_without_an_image_array_stays_text() {
        for value in [
            json!({ "imageContent": "screenshot.png" }),
            json!([{ "type": "image", "data": PNG, "mimeType": "image/png" }]),
            json!("done"),
        ] {
            let result = plugin_call(value.clone()).await;
            assert_eq!(
                result["content"],
                json!([{ "type": "text", "text": pretty(&value) }])
            );
            assert_eq!(result["structuredContent"], wrap_structured(value));
        }
    }

    #[test]
    fn side_chats_only_instructions_add_the_delegation_rule() {
        assert_eq!(instructions(false, false, crate::Delegation::Off, &[]), INSTRUCTIONS);
        let side_chats = instructions(false, true, crate::Delegation::Off, &[]);
        assert!(side_chats.starts_with(INSTRUCTIONS));
        assert!(side_chats.ends_with("with `create_chats` (or `create_chat`)."));
    }

    #[test]
    fn background_delegation_replaces_waiting_with_ending_the_turn() {
        let parent = instructions(false, false, crate::Delegation::Parent, &[]);
        assert!(!parent.contains(PARALLEL) && parent.contains(DELEGATES));
        assert!(parent.contains("show_image"), "the rest stands");
        let child = instructions(true, false, crate::Delegation::Child, &[]);
        assert!(child.contains(DELEGATE) && child.ends_with(WAITS_ON_BACKGROUND));
    }

    #[test]
    fn a_reply_too_big_to_send_is_cut_down_not_dropped() {
        let small = ok_response(
            json!(1),
            json!({ "content": [{ "type": "text", "text": "hi" }], "isError": false }),
        );
        assert_eq!(cap_reply(small.clone()), small);
        let huge = "é".repeat(MAX_REPLY_BYTES);
        let big = ok_response(
            json!(2),
            json!({
                "content": [{ "type": "text", "text": huge }],
                "structuredContent": { "messages": huge },
                "isError": false,
            }),
        );
        let cut = cap_reply(big);
        assert!(serde_json::to_vec(&cut).unwrap().len() <= MAX_REPLY_BYTES);
        assert_eq!(cut["id"], 2);
        assert!(cut["result"].get("structuredContent").is_none());
        assert!(cut["result"]["content"][0]["text"].as_str().unwrap().ends_with("`offset`.)"));

        // Oversized metadata on result or extra fields on a text block must
        // STILL respect the final 8 MiB serialized envelope cap and preserve isError.
        let giant_meta = "x".repeat(MAX_REPLY_BYTES + 4096);
        let with_meta = ok_response(
            json!(3),
            json!({
                "content": [{ "type": "text", "text": "short", "extraBlob": giant_meta }],
                "_meta": { "huge": giant_meta },
                "isError": true,
            }),
        );
        let cut_meta = cap_reply(with_meta);
        assert!(serde_json::to_vec(&cut_meta).unwrap().len() <= MAX_REPLY_BYTES);
        assert_eq!(cut_meta["id"], 3);
        assert_eq!(cut_meta["result"]["isError"], true);
        assert!(cut_meta["result"]["content"][0]["text"].as_str().is_some());

        // Oversized JSON-RPC ID must be rejected at ingress AND never push the
        // final fallback envelope past `MAX_REPLY_BYTES`.
        let giant_id = Value::String("i".repeat(MAX_REPLY_BYTES + 1024));
        assert!(!validate_jsonrpc_id(&giant_id));
        assert!(!validate_jsonrpc_id(&json!({ "nested": "object" })));
        assert!(validate_jsonrpc_id(&json!("req-123")));
        assert!(validate_jsonrpc_id(&json!(42)));
        let oversized_id_reply = ok_response(giant_id, json!({ "ok": true }));
        let bounded = cap_reply(oversized_id_reply);
        assert!(serde_json::to_vec(&bounded).unwrap().len() <= MAX_REPLY_BYTES);
        assert_eq!(bounded["id"], Value::Null);
        assert_eq!(bounded["error"]["code"], INVALID_REQUEST);
    }

    #[tokio::test(start_paused = true)]
    async fn a_long_call_reports_progress_until_it_ends() {
        let (tx, mut rx) = mpsc::channel(8);
        let progress = spawn_progress(json!("tok-1"), tx);
        tokio::time::sleep(PROGRESS_EVERY * 2 + Duration::from_secs(1)).await;
        let first: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
        assert_eq!(first["method"], "notifications/progress");
        assert_eq!(first["params"]["progressToken"], "tok-1");
        assert_eq!(first["params"]["progress"], 1);
        let second: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
        assert_eq!(second["params"]["progress"], 2);
        progress.abort();
        tokio::time::sleep(PROGRESS_EVERY * 2).await;
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn only_an_agent_offered_wait_on_background_is_told_when_to_use_it() {
        assert!(!INSTRUCTIONS.contains("wait_on_background"));
        let waits = instructions(true, false, crate::Delegation::Off, &[]);
        assert!(waits.starts_with(INSTRUCTIONS));
        assert!(waits.contains("call `wait_on_background`"));
        let both = instructions(true, true, crate::Delegation::Off, &[]);
        assert!(both.contains("call `wait_on_background`"));
        assert!(both.ends_with("with `create_chats` (or `create_chat`)."));
        let with_ext = instructions(false, false, crate::Delegation::Off, &["linear".into(), "slack".into()]);
        assert!(with_ext.contains("Connected external MCP servers: linear, slack."));
        assert!(with_ext.contains("zeron mcp tools"));
        assert!(with_ext.contains("mcp_tools"));
    }
}
