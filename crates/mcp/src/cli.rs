//! Fast-path, std-only stateless CLI for coding agents (`zeron mcp …` and
//! `zeron tool …`).
//!
//! Invoked at the top of `main()` before clap, tokio, or engine initialization
//! (just like [`crate::proxy`]): ~2 ms startup, ~2 MB transient RSS, zero
//! persistent child processes. Every invocation authenticates to the engine's
//! loopback [`crate::http::McpHttpServer`] using the run-scoped `ZERON_MCP_URL`
//! and `ZERON_MCP_TOKEN_FILE` (`0600` file, deleted and revoked when the run
//! ends) so calls automatically act as the calling chat.

use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde_json::{Value, json};

use crate::pool::{
    PooledCallResult, PooledServerInfo, PooledToolSchema, PooledToolSummary, summarize_description,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// `wait_for_turn` / long tool calls may legitimately run up to an hour.
const READ_TIMEOUT: Duration = Duration::from_secs(3700);
/// Hard memory cap on HTTP responses read by the stateless CLI.
const MAX_CLI_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const SUMMARY_MAX_CHARS: usize = 140;

const MCP_USAGE: &str = "\
Usage:
  zeron mcp servers [--json]
  zeron mcp tools [<server>] [--search <query>] [--refresh] [--json]
  zeron mcp schema <server> <tool> [--json]
  zeron mcp call <server> <tool> [<json_args>] [--stdin] [--json]";

const TOOL_USAGE: &str = "\
Usage:
  zeron tool list [--search <query>] [--json]
  zeron tool schema <name> [--json]
  zeron tool call <name> [<json_args>] [--stdin] [--json]";

/// Check process argv and handle fast-path agent CLI commands before clap or
/// tokio initializes. Returns `None` for every non-fast-path command so the
/// regular CLI (including `zeron mcp` stdio server and `zeron mcp list|add|…`
/// admin commands) runs untouched.
pub fn try_fast_path() -> Option<anyhow::Result<()>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first().map(String::as_str)?;
    match first {
        "tool" => {
            if wants_help(&args[1..]) {
                return None;
            }
            Some(run_tool_command(&args[1..]))
        }
        "mcp" => {
            let sub = args.get(1).map(String::as_str)?;
            if matches!(sub, "servers" | "tools" | "schema" | "call") {
                if wants_help(&args[1..]) {
                    return None;
                }
                Some(run_mcp_command(&args[1..]))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn wants_help(args: &[String]) -> bool {
    if args.is_empty() || args[0] == "help" {
        return true;
    }
    for arg in args {
        if arg == "--" {
            return false;
        }
        if arg == "-h" || arg == "--help" {
            return true;
        }
    }
    false
}

/// Entrypoint for `zeron mcp servers|tools|schema|call …` (also callable from
/// clap dispatch if routed through a wrapper binary).
pub fn run_mcp_command(args: &[String]) -> anyhow::Result<()> {
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    if wants_help(args) {
        writeln!(stdout, "{MCP_USAGE}")?;
        return Ok(());
    }
    let endpoint = ClientEndpoint::from_env()?;
    exec_mcp(&endpoint, args, None, &mut stdout, &mut stderr)
}

/// Entrypoint for `zeron tool list|schema|call …`.
pub fn run_tool_command(args: &[String]) -> anyhow::Result<()> {
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    if wants_help(args) {
        writeln!(stdout, "{TOOL_USAGE}")?;
        return Ok(());
    }
    let endpoint = ClientEndpoint::from_env()?;
    exec_tool(&endpoint, args, None, &mut stdout, &mut stderr)
}

#[derive(Debug, Clone)]
struct ClientEndpoint {
    host: String,
    port: u16,
    mcp_path: String,
    token: String,
}

impl ClientEndpoint {
    fn from_env() -> anyhow::Result<Self> {
        if let Ok(path) = std::env::var(zeron_proto::McpServer::RUN_FILE_ENV)
            && !path.trim().is_empty()
        {
            return Self::from_run_file(path.trim());
        }
        let url = std::env::var(zeron_proto::McpServer::URL_ENV).map_err(|_| {
            anyhow::anyhow!(
                "neither {} nor {} is set — run this from a Zeron agent session (or use `zeron mcp list` to manage configured servers)",
                zeron_proto::McpServer::RUN_FILE_ENV,
                zeron_proto::McpServer::URL_ENV,
            )
        })?;
        let token = read_token_from_env()?;
        Self::parse(&url, token)
    }

    fn from_run_file(path: &str) -> anyhow::Result<Self> {
        let raw = std::fs::read_to_string(path).map_err(|err| {
            anyhow::anyhow!(
                "could not read {} ({path}): {err}",
                zeron_proto::McpServer::RUN_FILE_ENV
            )
        })?;
        let val: Value = serde_json::from_str(raw.trim()).map_err(|err| {
            anyhow::anyhow!(
                "invalid JSON in {} ({path}): {err}",
                zeron_proto::McpServer::RUN_FILE_ENV
            )
        })?;
        let url = val
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!("{} missing `url`", zeron_proto::McpServer::RUN_FILE_ENV)
            })?;
        let token = val
            .get("token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!("{} missing `token`", zeron_proto::McpServer::RUN_FILE_ENV)
            })?;
        Self::parse(url, token.to_owned())
    }

    fn parse(url: &str, token: String) -> anyhow::Result<Self> {
        let rest = url
            .trim()
            .strip_prefix("http://")
            .ok_or_else(|| anyhow::anyhow!("not an http:// URL: {url}"))?;
        let (authority, path) = match rest.find('/') {
            Some(slash) => (&rest[..slash], &rest[slash..]),
            None => (rest, "/mcp"),
        };
        let (host, port) = authority
            .rsplit_once(':')
            .ok_or_else(|| anyhow::anyhow!("no port in {url}"))?;
        if host != "127.0.0.1" && host != "localhost" && host != "[::1]" {
            anyhow::bail!("refusing non-loopback MCP endpoint: {url}");
        }
        let mcp_path = if path.is_empty() || path == "/" {
            "/mcp".to_owned()
        } else {
            path.to_owned()
        };
        Ok(Self {
            host: host.to_owned(),
            port: port.parse()?,
            mcp_path,
            token,
        })
    }

    fn request(&self, method: &str, path: &str, body: Option<&str>) -> anyhow::Result<(u16, Value)> {
        let connect_host = self.host.trim_matches(['[', ']']);
        let addr = (connect_host, self.port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| anyhow::anyhow!("could not resolve loopback MCP endpoint"))?;
        let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
            .map_err(|e| anyhow::anyhow!("could not connect to Zeron MCP endpoint: {e}"))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        let _ = stream.set_read_timeout(Some(READ_TIMEOUT));

        let payload = body.unwrap_or("");
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}:{}\r\nAuthorization: Bearer {}\r\nAccept: application/json\r\nX-Zeron-Cli: 1\r\nConnection: close\r\n",
            self.host, self.port, self.token
        );
        if body.is_some() {
            head.push_str("Content-Type: application/json\r\n");
            head.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        }
        head.push_str("\r\n");

        stream.write_all(head.as_bytes())?;
        if !payload.is_empty() {
            stream.write_all(payload.as_bytes())?;
        }
        stream.flush()?;

        let (status, is_sse, raw) = read_http_response(stream)?;
        if is_sse {
            let mut last = Value::Null;
            for block in raw.split("\n\n") {
                let mut data = String::new();
                for line in block.lines() {
                    if let Some(rest) = line.strip_prefix("data:") {
                        if !data.is_empty() {
                            data.push('\n');
                        }
                        data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
                    }
                }
                if !data.is_empty()
                    && let Ok(val) = serde_json::from_str::<Value>(&data)
                {
                    last = val;
                }
            }
            return Ok((status, last));
        }

        let trimmed = raw.trim();
        let value = if trimmed.is_empty() {
            Value::Null
        } else {
            serde_json::from_str::<Value>(trimmed).unwrap_or_else(|_| json!({ "error": trimmed }))
        };
        Ok((status, value))
    }
}

fn read_token_from_env() -> anyhow::Result<String> {
    if let Ok(path) = std::env::var(zeron_proto::McpServer::TOKEN_FILE_ENV)
        && !path.trim().is_empty()
    {
        let raw = std::fs::read_to_string(path.trim()).map_err(|err| {
            anyhow::anyhow!(
                "could not read {} ({path}): {err}",
                zeron_proto::McpServer::TOKEN_FILE_ENV
            )
        })?;
        let token = raw.trim().to_owned();
        if !token.is_empty() {
            return Ok(token);
        }
    }
    if let Ok(token) = std::env::var(zeron_proto::McpServer::TOKEN_ENV) {
        let token = token.trim().to_owned();
        if !token.is_empty() {
            return Ok(token);
        }
    }
    anyhow::bail!(
        "neither {} nor {} is set",
        zeron_proto::McpServer::TOKEN_FILE_ENV,
        zeron_proto::McpServer::TOKEN_ENV
    );
}

fn read_http_response(stream: TcpStream) -> anyhow::Result<(u16, bool, String)> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let status = line
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse::<u16>().ok())
        .ok_or_else(|| anyhow::anyhow!("malformed HTTP status line: {line:?}"))?;

    let mut content_length: Option<u64> = None;
    let mut chunked = false;
    let mut is_sse = false;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "content-length" => content_length = value.parse().ok(),
                "transfer-encoding" => chunked = value.to_ascii_lowercase().contains("chunked"),
                "content-type" => {
                    is_sse = value.to_ascii_lowercase().starts_with("text/event-stream");
                }
                _ => {}
            }
        }
    }

    let body = if chunked {
        let mut decoded = Vec::new();
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            let hex = line.trim().split(';').next().unwrap_or("");
            if hex.is_empty() {
                continue;
            }
            let size = usize::from_str_radix(hex, 16)
                .map_err(|_| anyhow::anyhow!("invalid HTTP chunk size: {line:?}"))?;
            if size == 0 {
                break;
            }
            if decoded.len().saturating_add(size) > MAX_CLI_RESPONSE_BYTES {
                anyhow::bail!("HTTP response exceeded {MAX_CLI_RESPONSE_BYTES} byte limit");
            }
            let start = decoded.len();
            decoded.resize(start + size, 0);
            reader.read_exact(&mut decoded[start..])?;
            // Consume trailing CRLF after chunk data.
            let mut crlf = [0u8; 2];
            let _ = reader.read_exact(&mut crlf);
        }
        String::from_utf8_lossy(&decoded).into_owned()
    } else if let Some(len) = content_length {
        if len > MAX_CLI_RESPONSE_BYTES as u64 {
            anyhow::bail!("HTTP response exceeded {MAX_CLI_RESPONSE_BYTES} byte limit");
        }
        let mut raw = Vec::with_capacity((len as usize).min(64 * 1024));
        reader.take(len).read_to_end(&mut raw)?;
        String::from_utf8_lossy(&raw).into_owned()
    } else {
        let mut raw = Vec::new();
        reader
            .take((MAX_CLI_RESPONSE_BYTES as u64) + 1)
            .read_to_end(&mut raw)?;
        if raw.len() > MAX_CLI_RESPONSE_BYTES {
            anyhow::bail!("HTTP response exceeded {MAX_CLI_RESPONSE_BYTES} byte limit");
        }
        String::from_utf8_lossy(&raw).into_owned()
    };
    Ok((status, is_sse, body))
}

fn check_http_status(status: u16, value: &Value) -> anyhow::Result<()> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    if status == 401 {
        anyhow::bail!(
            "unauthorized (HTTP 401): this run's MCP token expired or the Zeron engine restarted"
        );
    }
    let msg = value
        .get("error")
        .and_then(|e| {
            e.as_str()
                .or_else(|| e.get("message").and_then(Value::as_str))
        })
        .unwrap_or("request failed");
    anyhow::bail!("HTTP {status}: {msg}");
}

fn exec_mcp(
    endpoint: &ClientEndpoint,
    args: &[String],
    stdin_override: Option<&str>,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> anyhow::Result<()> {
    let Some(sub) = args.first().map(String::as_str) else {
        writeln!(out, "{MCP_USAGE}")?;
        return Ok(());
    };
    let rest = &args[1..];
    if matches!(sub, "-h" | "--help" | "help")
        || rest.iter().any(|a| matches!(a.as_str(), "-h" | "--help"))
    {
        writeln!(out, "{MCP_USAGE}")?;
        return Ok(());
    }

    match sub {
        "servers" => {
            let as_json = rest.iter().any(|a| a == "--json");
            let (status, val) = endpoint.request("GET", "/mcp/pool/servers", None)?;
            check_http_status(status, &val)?;
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(&val)?)?;
                return Ok(());
            }
            let servers: Vec<PooledServerInfo> = val
                .get("servers")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            if servers.is_empty() {
                writeln!(out, "No MCP servers configured in Zeron.")?;
                return Ok(());
            }
            for s in servers {
                let tools_note = s
                    .tool_count
                    .map(|n| format!(", {n} tools"))
                    .unwrap_or_default();
                let acct = s
                    .account
                    .as_deref()
                    .filter(|a| !a.is_empty())
                    .map(|a| format!(" [{a}]"))
                    .unwrap_or_default();
                let err_note = s
                    .error
                    .as_deref()
                    .filter(|e| !e.is_empty())
                    .map(|e| format!(" — error: {e}"))
                    .unwrap_or_default();
                writeln!(
                    out,
                    "{} ({}, {}{}) — {}{}{}",
                    s.agent_name, s.status, s.transport, tools_note, s.name, acct, err_note
                )?;
            }
            Ok(())
        }
        "tools" => {
            let mut server: Option<String> = None;
            let mut search: Option<String> = None;
            let mut refresh = false;
            let mut as_json = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => as_json = true,
                    "--refresh" => refresh = true,
                    "--search" | "-s" => {
                        i += 1;
                        let q = rest
                            .get(i)
                            .ok_or_else(|| anyhow::anyhow!("--search requires a value"))?;
                        search = Some(q.clone());
                    }
                    other if other.starts_with("--search=") => {
                        search = Some(other["--search=".len()..].to_owned());
                    }
                    other if other.starts_with('-') => {
                        anyhow::bail!("unknown option for `zeron mcp tools`: {other}");
                    }
                    pos => {
                        if server.is_some() {
                            anyhow::bail!("unexpected extra argument: {pos}");
                        }
                        server = Some(pos.to_owned());
                    }
                }
                i += 1;
            }
            let body = json!({
                "server": server,
                "search": search,
                "refresh": refresh,
            })
            .to_string();
            let (status, val) = endpoint.request("POST", "/mcp/pool/tools", Some(&body))?;
            check_http_status(status, &val)?;
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(&val)?)?;
                return Ok(());
            }
            let tools: Vec<PooledToolSummary> = val
                .get("tools")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            if tools.is_empty() {
                writeln!(out, "No matching MCP tools found.")?;
                return Ok(());
            }
            for t in tools {
                if t.description.is_empty() {
                    writeln!(out, "{}\t{}", t.server, t.name)?;
                } else {
                    writeln!(out, "{}\t{}\t{}", t.server, t.name, t.description)?;
                }
            }
            Ok(())
        }
        "schema" => {
            let mut positionals: Vec<&str> = Vec::new();
            let mut as_json = false;
            for arg in rest {
                match arg.as_str() {
                    "--json" => as_json = true,
                    other if other.starts_with('-') => {
                        anyhow::bail!("unknown option for `zeron mcp schema`: {other}");
                    }
                    pos => positionals.push(pos),
                }
            }
            if positionals.len() != 2 {
                anyhow::bail!("usage: zeron mcp schema <server> <tool> [--json]");
            }
            let body = json!({ "server": positionals[0], "tool": positionals[1] }).to_string();
            let (status, val) = endpoint.request("POST", "/mcp/pool/schema", Some(&body))?;
            check_http_status(status, &val)?;
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(&val)?)?;
                return Ok(());
            }
            let schema: PooledToolSchema = serde_json::from_value(val)?;
            writeln!(out, "{} / {}", schema.server, schema.name)?;
            if !schema.description.is_empty() {
                writeln!(out, "{}", schema.description)?;
            }
            writeln!(
                out,
                "\ninputSchema:\n{}",
                serde_json::to_string_pretty(&schema.input_schema)?
            )?;
            Ok(())
        }
        "call" => {
            let mut positionals: Vec<&str> = Vec::new();
            let mut as_json = false;
            let mut use_stdin = false;
            for arg in rest {
                match arg.as_str() {
                    "--json" => as_json = true,
                    "--stdin" => use_stdin = true,
                    other if other.starts_with('-') => {
                        anyhow::bail!("unknown option for `zeron mcp call`: {other}");
                    }
                    pos => positionals.push(pos),
                }
            }
            if positionals.len() < 2 || positionals.len() > 3 {
                anyhow::bail!("usage: zeron mcp call <server> <tool> [<json_args>] [--stdin] [--json]");
            }
            let arguments = parse_call_arguments(positionals.get(2).copied(), use_stdin, stdin_override)?;
            let body = json!({
                "server": positionals[0],
                "tool": positionals[1],
                "arguments": arguments,
            })
            .to_string();
            let (status, val) = endpoint.request("POST", "/mcp/pool/call", Some(&body))?;
            check_http_status(status, &val)?;
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(&val)?)?;
                if val.get("isError").and_then(Value::as_bool).unwrap_or(false) {
                    anyhow::bail!("tool returned an error");
                }
                return Ok(());
            }
            let result: PooledCallResult = serde_json::from_value(val)?;
            write_call_result(&result.content, result.structured_content.as_ref(), result.is_error, out, err_out)
        }
        other => anyhow::bail!("unknown `zeron mcp` subcommand: {other}\n{MCP_USAGE}"),
    }
}

fn exec_tool(
    endpoint: &ClientEndpoint,
    args: &[String],
    stdin_override: Option<&str>,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> anyhow::Result<()> {
    let Some(sub) = args.first().map(String::as_str) else {
        writeln!(out, "{TOOL_USAGE}")?;
        return Ok(());
    };
    let rest = &args[1..];
    if matches!(sub, "-h" | "--help" | "help")
        || rest.iter().any(|a| matches!(a.as_str(), "-h" | "--help"))
    {
        writeln!(out, "{TOOL_USAGE}")?;
        return Ok(());
    }

    match sub {
        "list" => {
            let mut search: Option<String> = None;
            let mut as_json = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => as_json = true,
                    "--search" | "-s" => {
                        i += 1;
                        let q = rest
                            .get(i)
                            .ok_or_else(|| anyhow::anyhow!("--search requires a value"))?;
                        search = Some(q.clone());
                    }
                    other if other.starts_with("--search=") => {
                        search = Some(other["--search=".len()..].to_owned());
                    }
                    other => anyhow::bail!("unknown option for `zeron tool list`: {other}"),
                }
                i += 1;
            }
            let rpc_body = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/list",
                "params": {},
            })
            .to_string();
            let (status, val) = endpoint.request("POST", &endpoint.mcp_path, Some(&rpc_body))?;
            check_http_status(status, &val)?;
            let result = extract_rpc_result(&val)?;
            let needle = search
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase);
            let mut filtered: Vec<Value> = Vec::new();
            for tool in result
                .get("tools")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
                let desc = tool.get("description").and_then(Value::as_str).unwrap_or("");
                if let Some(ref q) = needle
                    && !name.to_ascii_lowercase().contains(q)
                    && !desc.to_ascii_lowercase().contains(q)
                {
                    continue;
                }
                filtered.push(tool.clone());
            }
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(&json!({ "tools": filtered }))?)?;
                return Ok(());
            }
            if filtered.is_empty() {
                writeln!(out, "No matching Zeron tools found.")?;
                return Ok(());
            }
            for tool in filtered {
                let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
                let desc = tool.get("description").and_then(Value::as_str).unwrap_or("");
                let summary = summarize_description(desc, SUMMARY_MAX_CHARS);
                if summary.is_empty() {
                    writeln!(out, "{name}")?;
                } else {
                    writeln!(out, "{name}\t{summary}")?;
                }
            }
            Ok(())
        }
        "schema" => {
            let mut target: Option<&str> = None;
            let mut as_json = false;
            for arg in rest {
                match arg.as_str() {
                    "--json" => as_json = true,
                    other if other.starts_with('-') => {
                        anyhow::bail!("unknown option for `zeron tool schema`: {other}");
                    }
                    pos => {
                        if target.is_some() {
                            anyhow::bail!("unexpected extra argument: {pos}");
                        }
                        target = Some(pos);
                    }
                }
            }
            let name = target.ok_or_else(|| anyhow::anyhow!("usage: zeron tool schema <name> [--json]"))?;
            let rpc_body = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/list",
                "params": {},
            })
            .to_string();
            let (status, val) = endpoint.request("POST", &endpoint.mcp_path, Some(&rpc_body))?;
            check_http_status(status, &val)?;
            let result = extract_rpc_result(&val)?;
            let tools = result
                .get("tools")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let found = tools
                .iter()
                .find(|t| t.get("name").and_then(Value::as_str) == Some(name))
                .or_else(|| {
                    tools.iter().find(|t| {
                        t.get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|n| n.eq_ignore_ascii_case(name))
                    })
                })
                .ok_or_else(|| anyhow::anyhow!("Zeron tool '{name}' not found"))?;
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(found)?)?;
                return Ok(());
            }
            let tool_name = found.get("name").and_then(Value::as_str).unwrap_or(name);
            let desc = found.get("description").and_then(Value::as_str).unwrap_or("");
            writeln!(out, "{tool_name}")?;
            if !desc.is_empty() {
                writeln!(out, "{desc}")?;
            }
            if let Some(schema) = found.get("inputSchema") {
                writeln!(out, "\ninputSchema:\n{}", serde_json::to_string_pretty(schema)?)?;
            }
            if tool_name == "show_visual" {
                writeln!(out, "\n{}", crate::tools::SHOW_VISUAL_GUIDE)?;
            }
            Ok(())
        }
        "call" => {
            let mut positionals: Vec<&str> = Vec::new();
            let mut as_json = false;
            let mut use_stdin = false;
            for arg in rest {
                match arg.as_str() {
                    "--json" => as_json = true,
                    "--stdin" => use_stdin = true,
                    other if other.starts_with('-') => {
                        anyhow::bail!("unknown option for `zeron tool call`: {other}");
                    }
                    pos => positionals.push(pos),
                }
            }
            if positionals.is_empty() || positionals.len() > 2 {
                anyhow::bail!("usage: zeron tool call <name> [<json_args>] [--stdin] [--json]");
            }
            let arguments = parse_call_arguments(positionals.get(1).copied(), use_stdin, stdin_override)?;
            let rpc_body = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": positionals[0],
                    "arguments": arguments,
                },
            })
            .to_string();
            let (status, val) = endpoint.request("POST", &endpoint.mcp_path, Some(&rpc_body))?;
            check_http_status(status, &val)?;
            let result = extract_rpc_result(&val)?;
            if as_json {
                writeln!(out, "{}", serde_json::to_string_pretty(result)?)?;
                if result.get("isError").and_then(Value::as_bool).unwrap_or(false) {
                    anyhow::bail!("tool returned an error");
                }
                return Ok(());
            }
            let content = result
                .get("content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let structured = result.get("structuredContent");
            let is_error = result.get("isError").and_then(Value::as_bool).unwrap_or(false);
            write_call_result(&content, structured, is_error, out, err_out)
        }
        other => anyhow::bail!("unknown `zeron tool` subcommand: {other}\n{TOOL_USAGE}"),
    }
}

fn extract_rpc_result(val: &Value) -> anyhow::Result<&Value> {
    if let Some(err) = val.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("JSON-RPC error");
        anyhow::bail!("{msg}");
    }
    val.get("result")
        .ok_or_else(|| anyhow::anyhow!("malformed JSON-RPC response: missing `result`"))
}

fn parse_call_arguments(
    inline: Option<&str>,
    use_stdin: bool,
    stdin_override: Option<&str>,
) -> anyhow::Result<Value> {
    let raw = if let Some(inline) = inline {
        inline.to_owned()
    } else if let Some(mock) = stdin_override {
        mock.to_owned()
    } else if use_stdin || !std::io::stdin().is_terminal() {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        buf
    } else {
        return Ok(json!({}));
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(json!({}));
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|e| anyhow::anyhow!("invalid JSON arguments: {e}"))?;
    if !parsed.is_object() {
        anyhow::bail!("tool arguments must be a JSON object");
    }
    Ok(parsed)
}

fn write_call_result(
    content: &[Value],
    structured: Option<&Value>,
    is_error: bool,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> anyhow::Result<()> {
    let target: &mut dyn Write = if is_error { err_out } else { out };
    let mut wrote_any = false;
    for item in content {
        if item.get("type").and_then(Value::as_str) == Some("text")
            && let Some(text) = item.get("text").and_then(Value::as_str)
        {
            writeln!(target, "{text}")?;
            wrote_any = true;
        } else {
            writeln!(target, "{}", serde_json::to_string_pretty(item)?)?;
            wrote_any = true;
        }
    }
    if !wrote_any && let Some(structured) = structured {
        writeln!(target, "{}", serde_json::to_string_pretty(structured)?)?;
    }
    if is_error {
        anyhow::bail!("tool call returned an error");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;

    use async_trait::async_trait;
    use zeron_rpc::{RpcError, RpcReply, RpcService, memory_client, methods};

    use crate::http::{McpHttpServer, ToolsFactory};
    use crate::pool::{ExternalMcpPool, PoolFuture};
    use crate::tools::Tools;
    use crate::zeron::{Origin, Zeron};

    struct FakePool;

    impl ExternalMcpPool for FakePool {
        fn list_servers(&self) -> PoolFuture<Vec<PooledServerInfo>> {
            Box::pin(async {
                vec![PooledServerInfo {
                    id: "slack".into(),
                    name: "Slack".into(),
                    agent_name: "slack".into(),
                    account: Some("Work".into()),
                    status: "connected".into(),
                    transport: "http".into(),
                    ready: true,
                    tool_count: Some(2),
                    error: None,
                }]
            })
        }

        fn ready_server_names(&self) -> Vec<String> {
            vec!["slack".into()]
        }

        fn list_tools(
            &self,
            server: Option<String>,
            search: Option<String>,
            _refresh: bool,
        ) -> PoolFuture<Result<Vec<PooledToolSummary>, String>> {
            Box::pin(async move {
                if server.as_deref().is_some_and(|s| s != "slack") {
                    return Err("server not found".into());
                }
                let mut tools = vec![
                    PooledToolSummary {
                        server: "slack".into(),
                        name: "slack_send_message".into(),
                        description: "Send a Slack message.".into(),
                    },
                    PooledToolSummary {
                        server: "slack".into(),
                        name: "slack_add_reaction".into(),
                        description: "Add an emoji reaction.".into(),
                    },
                ];
                if let Some(q) = search {
                    let q = q.to_ascii_lowercase();
                    tools.retain(|t| t.name.contains(&q) || t.description.to_ascii_lowercase().contains(&q));
                }
                Ok(tools)
            })
        }

        fn tool_schema(&self, server: String, tool: String) -> PoolFuture<Result<PooledToolSchema, String>> {
            Box::pin(async move {
                Ok(PooledToolSchema {
                    server,
                    name: tool,
                    description: "Send a Slack message to a channel.".into(),
                    input_schema: json!({
                        "type": "object",
                        "properties": { "channel": { "type": "string" }, "text": { "type": "string" } },
                        "required": ["channel", "text"]
                    }),
                })
            })
        }

        fn call_tool(
            &self,
            _server: String,
            tool: String,
            arguments: Value,
        ) -> PoolFuture<Result<PooledCallResult, String>> {
            Box::pin(async move {
                if tool == "fail_me" {
                    return Ok(PooledCallResult {
                        content: vec![json!({ "type": "text", "text": "boom" })],
                        structured_content: None,
                        is_error: true,
                    });
                }
                let ch = arguments["channel"].as_str().unwrap_or("");
                Ok(PooledCallResult {
                    content: vec![json!({ "type": "text", "text": format!("sent to {ch}") })],
                    structured_content: None,
                    is_error: false,
                })
            })
        }
    }

    struct FakeEngine;

    #[async_trait]
    impl RpcService for FakeEngine {
        async fn handle(&self, method: &str, _params: Value) -> Result<RpcReply, RpcError> {
            match method {
                methods::LIST_PLUGIN_TOOLS => {
                    Ok(RpcReply::Value(json!({ "device": { "id": "d" }, "tools": [] })))
                }
                methods::LOCAL_DEVICE => Ok(RpcReply::Value(json!({ "deviceId": "dev-1" }))),
                methods::ENGINE_INFO => Ok(RpcReply::Value(json!({
                    "deviceId": "dev-1",
                    "workspaceScope": "local",
                }))),
                other => Err(RpcError::UnknownMethod(other.into())),
            }
        }
    }

    #[tokio::test]
    async fn fast_path_cli_drives_pool_and_zeron_tools_and_revokes_on_grant_drop() {
        let engine = Arc::new(FakeEngine);
        let factory: ToolsFactory = Arc::new(move |origin: &Origin| {
            let service = zeron_rpc::agent_service(
                engine.clone(),
                origin.chat_id.clone().unwrap_or_default(),
            );
            Arc::new(Tools::new(Arc::new(Zeron::with_client(
                memory_client(service),
                origin.clone(),
            ))))
        });
        let server = McpHttpServer::bind_with_backends(factory, None, Some(Arc::new(FakePool)))
            .await
            .unwrap();
        let grant = server
            .grant(Origin {
                chat_id: Some("chat-42".into()),
                device_id: Some("dev-1".into()),
                ..Default::default()
            })
            .unwrap();
        let token_file = grant.token_file().unwrap();
        let token = std::fs::read_to_string(&token_file).unwrap();
        let endpoint = ClientEndpoint::parse(&server.url(), token).unwrap();

        let ep = endpoint.clone();
        tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            let mut err = Vec::new();

            // 1. zeron mcp servers
            exec_mcp(&ep, &["servers".into()], Some(""), &mut out, &mut err).unwrap();
            let text = String::from_utf8(out).unwrap();
            assert!(text.contains("slack (connected, http, 2 tools) — Slack [Work]"), "{text}");

            // 2. zeron mcp tools --search send
            let mut out = Vec::new();
            exec_mcp(
                &ep,
                &["tools".into(), "--search".into(), "send".into()],
                Some(""),
                &mut out,
                &mut err,
            )
            .unwrap();
            let text = String::from_utf8(out).unwrap();
            assert!(text.contains("slack_send_message"), "{text}");
            assert!(!text.contains("slack_add_reaction"), "{text}");

            // 3. zeron mcp schema slack slack_send_message
            let mut out = Vec::new();
            exec_mcp(
                &ep,
                &["schema".into(), "slack".into(), "slack_send_message".into()],
                Some(""),
                &mut out,
                &mut err,
            )
            .unwrap();
            let text = String::from_utf8(out).unwrap();
            assert!(text.contains("\"channel\""), "{text}");

            // 4. zeron mcp call slack slack_send_message '{"channel":"C9"}'
            let mut out = Vec::new();
            exec_mcp(
                &ep,
                &[
                    "call".into(),
                    "slack".into(),
                    "slack_send_message".into(),
                    r#"{"channel":"C9"}"#.into(),
                ],
                Some(""),
                &mut out,
                &mut err,
            )
            .unwrap();
            assert_eq!(String::from_utf8(out).unwrap().trim(), "sent to C9");

            // 5. zeron mcp call with isError fails with non-zero error
            let mut out = Vec::new();
            let mut err = Vec::new();
            assert!(
                exec_mcp(
                    &ep,
                    &["call".into(), "slack".into(), "fail_me".into()],
                    Some(""),
                    &mut out,
                    &mut err
                )
                .is_err()
            );
            assert_eq!(String::from_utf8_lossy(&err).trim(), "boom");
            err.clear();

            // 6. zeron tool list --search whoami & zeron tool call whoami
            let mut out = Vec::new();
            exec_tool(
                &ep,
                &["list".into(), "--search".into(), "whoami".into()],
                Some(""),
                &mut out,
                &mut err,
            )
            .unwrap();
            assert!(String::from_utf8(out).unwrap().contains("whoami"));

            let mut out = Vec::new();
            exec_tool(&ep, &["call".into(), "whoami".into()], Some(""), &mut out, &mut err)
                .unwrap();
            let whoami_text = String::from_utf8(out).unwrap();
            assert!(whoami_text.contains("chat-42"), "{whoami_text}");
        })
        .await
        .unwrap();

        // Dropping the run's Grant revokes the token immediately (401).
        drop(grant);
        assert!(!token_file.exists());
        tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let res = exec_mcp(&endpoint, &["servers".into()], Some(""), &mut out, &mut err);
            assert!(res.is_err());
            assert!(res.unwrap_err().to_string().contains("401"));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn run_file_and_compact_bridge_expose_two_mcp_tools_while_cli_keeps_full_catalog() {
        // Env var name must never match Codex's default `*KEY*`/`*SECRET*`/`*TOKEN*` filter.
        let env_name = zeron_proto::McpServer::RUN_FILE_ENV;
        assert!(!env_name.contains("KEY"));
        assert!(!env_name.contains("SECRET"));
        assert!(!env_name.contains("TOKEN"));

        let engine = Arc::new(FakeEngine);
        let pool: Arc<dyn crate::pool::ExternalMcpPool> = Arc::new(FakePool);
        let factory_pool = pool.clone();
        let factory: ToolsFactory = Arc::new(move |origin: &Origin| {
            let service = zeron_rpc::agent_service(
                engine.clone(),
                origin.chat_id.clone().unwrap_or_default(),
            );
            Arc::new(Tools::with_pool(
                Arc::new(Zeron::with_client(
                    memory_client(service),
                    origin.clone(),
                )),
                Some(factory_pool.clone()),
            ))
        });
        let server = McpHttpServer::bind_with_backends(factory, None, Some(pool))
            .await
            .unwrap();
        let grant = server
            .grant(Origin {
                chat_id: Some("chat-99".into()),
                device_id: Some("dev-1".into()),
                compact_bridge: true,
                ..Default::default()
            })
            .unwrap();

        // Memoized 0600 run file holds loopback url + token, removed on drop.
        let run_file = grant.run_file().unwrap();
        assert_eq!(run_file, grant.run_file().unwrap());
        let endpoint = ClientEndpoint::from_run_file(run_file.to_str().unwrap()).unwrap();

        // 1. Standard MCP client (no X-Zeron-Cli header) sees ONLY 2 compact bridge tools.
        let ep_for_mcp = endpoint.clone();
        tokio::task::spawn_blocking(move || {
            let post_mcp = |payload: Value| -> Value {
                let addr = ("127.0.0.1", ep_for_mcp.port);
                let mut stream = TcpStream::connect(addr).unwrap();
                let body = payload.to_string();
                let head = format!(
                    "POST {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    ep_for_mcp.mcp_path, ep_for_mcp.port, ep_for_mcp.token, body.len()
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(body.as_bytes()).unwrap();
                let (status, _, raw) = read_http_response(stream).unwrap();
                assert_eq!(status, 200, "{raw}");
                serde_json::from_str(&raw).unwrap()
            };

            let list_resp = post_mcp(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }));
            let tools_arr = list_resp["result"]["tools"].as_array().unwrap();
            let names: Vec<&str> = tools_arr
                .iter()
                .map(|t| t["name"].as_str().unwrap())
                .collect();
            assert_eq!(names, vec!["zeron_discover", "zeron_call"]);
            let serialized_len = serde_json::to_string(tools_arr).unwrap().len();
            assert!(
                serialized_len < 1_800,
                "compact bridge should stay tiny (<1.8 KB), got {serialized_len} bytes"
            );

            // 2. zeron_discover lists Zeron tools + externalServers, fetches show_visual guide,
            //    and routes external MCP discovery when `server` is provided.
            let discover_zeron = post_mcp(json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "zeron_discover", "arguments": { "search": "whoami" } }
            }));
            assert_eq!(discover_zeron["result"]["isError"], false);
            assert_eq!(
                discover_zeron["result"]["structuredContent"]["tools"][0]["name"],
                "whoami"
            );
            assert_eq!(
                discover_zeron["result"]["structuredContent"]["externalServers"],
                json!(["slack"])
            );

            let discover_visual = post_mcp(json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "zeron_discover", "arguments": { "tool": "show_visual" } }
            }));
            assert!(
                discover_visual["result"]["structuredContent"]["guide"]
                    .as_str()
                    .is_some_and(|g| g.contains("ui.column")),
                "{discover_visual}"
            );

            // 3. zeron_call invokes Zeron tools (`whoami`) and external MCP tools (`slack`).
            let call_whoami = post_mcp(json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": { "name": "zeron_call", "arguments": { "tool": "whoami" } }
            }));
            assert_eq!(call_whoami["result"]["isError"], false);
            assert!(
                call_whoami["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("chat-99")
            );

            let call_slack = post_mcp(json!({
                "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": {
                    "name": "zeron_call",
                    "arguments": { "server": "slack", "tool": "slack_send_message", "arguments": { "channel": "C7" } }
                }
            }));
            assert_eq!(call_slack["result"]["isError"], false);
            assert!(
                call_slack["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("sent to C7")
            );

            // 4. Stateless CLI (`X-Zeron-Cli: 1`) on the SAME compact_bridge grant
            //    still gets the full Zeron tool list via `zeron tool list`.
            let mut out = Vec::new();
            let mut err = Vec::new();
            exec_tool(&ep_for_mcp, &["list".into()], Some(""), &mut out, &mut err).unwrap();
            let text = String::from_utf8(out).unwrap();
            assert!(text.contains("whoami"), "{text}");
            assert!(text.contains("list_devices"), "{text}");
            assert!(!text.contains("zeron_discover"), "{text}");
        })
        .await
        .unwrap();

        drop(grant);
        assert!(!run_file.exists());
    }
}
