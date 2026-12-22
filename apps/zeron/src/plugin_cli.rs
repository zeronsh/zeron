include!("../../../design-lab/saved_names.rs");
use serde_json::{Value, json};
use zeron_cli::{PluginCommand, TemplateCommand};
use zeron_rpc::methods;

#[cfg(target_os = "linux")]
include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design-lab/companions.rs"));
include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design-lab/review_server.rs"));
include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design-lab/design_batch.rs"));

/// One Design Lab tool call. `Err` is a transport or plugin failure; a tool's own
/// `{error}` result comes back in `Ok` for the caller to report.
async fn design_tool(
    client: &zeron_rpc::RpcClient,
    tool: String,
    args: Value,
) -> Result<Value, String> {
    let chat = std::env::var("ZERON_CHAT_ID")
        .ok()
        .filter(|v| !v.is_empty());
    let reply = client
        .call(
            methods::CALL_PLUGIN_TOOL,
            json!({ "plugin": "design-lab", "tool": tool, "chatId": chat, "args": args }),
        )
        .await
        .map_err(plain)?;
    if reply["ok"] != true {
        return Err(reply["message"]
            .as_str()
            .map_or_else(|| reply["message"].to_string(), str::to_owned));
    }
    Ok(reply["value"].clone())
}

async fn design_tools(client: &zeron_rpc::RpcClient) -> Result<Vec<String>, String> {
    let reply = client
        .call(
            methods::CALL_PLUGIN_SERVICE,
            json!({ "plugin": "design-lab", "method": "agent_tools", "args": {}, "timeout": 10 }),
        )
        .await
        .map_err(plain)?;
    if reply["ok"] != true {
        return Err(reply["message"].to_string());
    }
    let value = &reply["value"];
    let described = value["described"].as_array();
    Ok(match described {
        Some(list) => list
            .iter()
            .map(|t| {
                format!(
                    "{}  {}",
                    str_of(t, "name"),
                    str_of(t, "description").lines().next().unwrap_or("")
                )
                .trim_end()
                .to_owned()
            })
            .collect(),
        None => value["tools"]
            .as_array()
            .map(|xs| xs.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
            .unwrap_or_default(),
    })
}

pub(crate) async fn connect(
    ipc_port: u16,
    data_dir: &std::path::Path,
) -> anyhow::Result<zeron_rpc::RpcClient> {
    zeron_rpc::connect_ipc(ipc_port, Some(data_dir))
        .await
        .map_err(|_| {
            anyhow::anyhow!("Zeron isn't running here. Open it, or start it with `zeron headless`.")
        })
}

async fn call(
    client: &zeron_rpc::RpcClient,
    method: &'static str,
    params: Value,
) -> anyhow::Result<Value> {
    client
        .call(method, params)
        .await
        .map_err(|e| anyhow::anyhow!("{}", plain(e)))
}

pub async fn run_template(
    command: TemplateCommand,
    ipc_port: u16,
    data_dir: &std::path::Path,
) -> anyhow::Result<()> {
    use zeron_engine::plugins::{TEMPLATES_DIR, templates};
    let client = match connect(ipc_port, data_dir).await {
        Ok(client) => client,
        Err(_) if matches!(&command, TemplateCommand::Use { id } if id.trim() == templates::ZERON) =>
        {
            templates::use_template(&data_dir.join(TEMPLATES_DIR), templates::ZERON, None)
                .map_err(anyhow::Error::msg)?;
            println!("Using Zeron's own interface.");
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    match command {
        TemplateCommand::List => {
            let list = call(&client, methods::LIST_TEMPLATES, json!({})).await?;
            for item in list["templates"].as_array().cloned().unwrap_or_default() {
                println!("{}", template_line(&item));
            }
            println!("Folder: {}", str_of(&list, "dir"));
        }
        TemplateCommand::Use { id } => {
            let reply = call(&client, methods::USE_TEMPLATE, json!({ "id": id })).await?;
            match str_of(&reply, "active") {
                templates::ZERON => println!("Using Zeron's own interface."),
                active => println!("Using {active}."),
            }
        }
        TemplateCommand::Create { id, name, from } => {
            let mut params = json!({ "id": id, "name": name.unwrap_or_else(|| id.clone()) });
            if let Some(from) = from {
                params["from"] = json!(from);
            }
            let reply = call(&client, methods::CREATE_TEMPLATE, params).await?;
            let files = reply["files"].as_array().map_or(0, Vec::len);
            println!(
                "Made {} in {} ({files} file{}).",
                str_of(&reply, "id"),
                str_of(&reply, "dir"),
                if files == 1 { "" } else { "s" }
            );
            println!("Use it with `zeron template use {}`.", str_of(&reply, "id"));
        }
        TemplateCommand::Status { id } => {
            let reply = call(&client, methods::TEMPLATE_STATUS, json!({ "id": id })).await?;
            let files = reply["files"].as_u64().unwrap_or(0);
            let inherits = reply["inherits"].as_u64().unwrap_or(0);
            println!(
                "{}{}: {files} file{}, {inherits} inherited from Zeron.",
                str_of(&reply, "id"),
                if reply["active"] == true {
                    " (in use)"
                } else {
                    ""
                },
                if files == 1 { "" } else { "s" },
            );
            if let Some(error) = reply["root_error"].as_str() {
                println!("Broken: {error}");
            }
            if let Some(errors) = reply["file_errors"].as_object() {
                for (rel, error) in errors {
                    println!(
                        "Error in {rel} (Zeron's own shows instead): {}",
                        error.as_str().unwrap_or("")
                    );
                }
            }
            for rel in reply["out_of_date"].as_array().cloned().unwrap_or_default() {
                println!(
                    "Out of date: {} (Zeron's own has changed since it was copied)",
                    rel.as_str().unwrap_or("")
                );
            }
        }
        TemplateCommand::Delete { id } => {
            let reply = call(&client, methods::DELETE_TEMPLATE, json!({ "id": id })).await?;
            println!("Deleted {}.", str_of(&reply, "deleted"));
            if str_of(&reply, "active") == templates::ZERON {
                println!("Using Zeron's own interface.");
            }
        }
    }
    Ok(())
}

fn template_line(item: &Value) -> String {
    let mut line = format!(
        "{}  {} {}",
        str_of(item, "id"),
        str_of(item, "name"),
        str_of(item, "version")
    )
    .trim_end()
    .to_owned();
    if item["active"] == true {
        line.push_str("  in use");
    }
    let status = str_of(item, "status");
    line.push_str(&format!("  {}", status.replace('_', " ")));
    if let Some(error) = item["error"].as_str() {
        line.push_str(&format!(" ({error})"));
    }
    line
}

pub async fn run(
    command: PluginCommand,
    ipc_port: u16,
    data_dir: &std::path::Path,
) -> anyhow::Result<()> {
    let client = connect(ipc_port, data_dir).await?;
    let call = |method: &'static str, params: Value| call(&client, method, params);
    match command {
        PluginCommand::DesignImport { path, name } => {
            import_design_file(&client, path, name).await?;
        }
        PluginCommand::DesignRenderer => {
            use std::io::{BufRead, Write};
            // No network listener or plugin-provided process/path. The local
            // renderer initiates each exchange and can stop by closing stdin.
            for line in std::io::stdin().lock().lines() {
                let line = line?;
                anyhow::ensure!(line.len() <= 22 * 1024 * 1024, "Image too large");
                let args: Value = serde_json::from_str(&line)?;
                let method = if args["ticket"].is_string() {
                    "render_result"
                } else {
                    "render_next"
                };
                let response = call(
                    methods::CALL_PLUGIN_SERVICE,
                    json!({ "plugin": "design-lab", "method": method, "args": args, "timeout": 10 }),
                )
                .await?;
                anyhow::ensure!(response["ok"] == true, "{}", response["message"]);
                println!("{}", response["value"]);
                std::io::stdout().flush()?;
            }
        }
        PluginCommand::DesignReview { port } => {
            review(&client, port).await?;
        }
        PluginCommand::DesignImage { did, path } => {
            use base64::Engine;
            use std::io::Read;

            // Bytes go to the enabled plugin via the existing authenticated IPC.
            // The plugin receives neither a filesystem path nor a file capability.
            const LIMIT: u64 = 15 * 1024 * 1024;
            anyhow::ensure!(path.is_file(), "Choose a regular image file");
            let mut bytes = Vec::new();
            std::fs::File::open(path)?
                .take(LIMIT + 1)
                .read_to_end(&mut bytes)?;
            anyhow::ensure!(bytes.len() as u64 <= LIMIT, "Image exceeds 15 MiB");
            anyhow::ensure!(
                bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                    || bytes.starts_with(b"\xff\xd8\xff")
                    || bytes.starts_with(b"GIF87a")
                    || bytes.starts_with(b"GIF89a")
                    || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")),
                "Expected PNG, JPEG, GIF or WebP"
            );
            let image = base64::engine::general_purpose::STANDARD.encode(bytes);
            let response = call(
                methods::CALL_PLUGIN_TOOL,
                json!({ "plugin": "design-lab", "tool": "design_media",
                        "args": { "did": did, "base64": image } }),
            )
            .await?;
            anyhow::ensure!(response["ok"] == true, "{}", response["message"]);
            let result = &response["value"];
            anyhow::ensure!(result["fill"].is_object(), "{}", result["error"]);
            println!("{}", result["fill"]);
        }
        PluginCommand::DesignBatch {
            file,
            out,
            keep_going,
        } => {
            use std::io::Read;
            let text = match &file {
                Some(path) => {
                    anyhow::ensure!(
                        path.is_file() && path.metadata()?.len() <= 16 << 20,
                        "Choose a steps file up to 16 MiB"
                    );
                    std::fs::read_to_string(path)?
                }
                None => {
                    let mut text = String::new();
                    std::io::stdin().take(16 << 20).read_to_string(&mut text)?;
                    text
                }
            };
            let steps = design_batch::parse(&text).map_err(anyhow::Error::msg)?;
            let mut sink: Box<dyn std::io::Write> = match &out {
                Some(path) => Box::new(std::fs::File::create(path)?),
                None => Box::new(std::io::stdout().lock()),
            };
            let sum = design_batch::run(
                &steps,
                |tool, args| design_tool(&client, tool, args),
                &design_batch::Options { keep_going },
                &mut sink,
            )
            .await
            .map_err(anyhow::Error::msg)?;
            drop(sink);
            eprintln!(
                "{} done, {} failed{}",
                sum.ok,
                sum.failed,
                if sum.skipped > 0 {
                    format!(", {} skipped", sum.skipped)
                } else {
                    String::new()
                }
            );
            if sum.failed > 0 {
                std::process::exit(1);
            }
        }
        PluginCommand::DesignExport {
            did,
            format,
            page,
            nodes,
            scale,
            partial,
            out,
            force,
        } => {
            let args =
                design_batch::export_args(&did, &format, page.as_deref(), &nodes, scale, partial)
                    .map_err(anyhow::Error::msg)?;
            let result = design_tool(&client, "design_export".into(), args)
                .await
                .map_err(anyhow::Error::msg)?;
            let export = design_batch::decode(&result).map_err(anyhow::Error::msg)?;
            for warning in &export.warnings {
                eprintln!("warning: {warning}");
            }
            if export.partial {
                eprintln!("warning: the export is partial: some content is missing");
            }
            for path in design_batch::write(&out, &export, force).map_err(anyhow::Error::msg)? {
                println!("{}", path.display());
            }
        }
        PluginCommand::DesignTools => {
            for line in design_tools(&client).await.map_err(anyhow::Error::msg)? {
                println!("{line}");
            }
        }
        PluginCommand::DesignShell => {
            use std::io::IsTerminal;
            if std::io::stdin().is_terminal() {
                eprintln!("{}", design_batch::HELP);
            }
            let sum = design_batch::shell(
                &mut std::io::stdin().lock(),
                &mut std::io::stdout(),
                |tool, args| design_tool(&client, tool, args),
                || design_tools(&client),
            )
            .await
            .map_err(anyhow::Error::msg)?;
            if sum.failed > 0 && !std::io::stdin().is_terminal() {
                std::process::exit(1);
            }
        }
        PluginCommand::New {
            id,
            name,
            permissions,
        } => {
            let item = call(
                methods::NEW_PLUGIN,
                json!({ "id": id, "name": name.unwrap_or_else(|| id.clone()), "permissions": permissions }),
            )
            .await?;
            println!("Made {} in {}.", str_of(&item, "id"), str_of(&item, "dir"));
            println!("{}", line(&item));
        }
        PluginCommand::Sign { target } => {
            let path = std::path::Path::new(&target);
            let params = if target.contains('/') || path.is_dir() && !looks_like_id(&target) {
                let absolute = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
                json!({ "path": absolute.display().to_string() })
            } else {
                json!({ "id": target })
            };
            let reply = call(methods::SIGN_PLUGIN, params).await?;
            let files = reply["files"].as_u64().unwrap_or(0);
            let name = reply["id"].as_str().map(str::to_owned).unwrap_or(target);
            println!(
                "Signed {name} as {} ({files} file{}).",
                author(&reply["author"]),
                if files == 1 { "" } else { "s" }
            );
        }
        PluginCommand::Verify { path } => {
            let absolute = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone().into());
            let reply = call(
                methods::VERIFY_PLUGIN,
                json!({ "path": absolute.display().to_string() }),
            )
            .await?;
            let status = str_of(&reply, "status");
            let by = author(&reply["author"]);
            match status {
                "ok" => println!("Signed by {by}. Its files match."),
                "unsigned" => println!("It isn't signed."),
                "tampered" => println!(
                    "{}.",
                    reply["author"]["reason"]
                        .as_str()
                        .unwrap_or("Its files don't match its signature")
                ),
                _ => println!("It's broken: {}", str_of(&reply, "error")),
            }
            if let Some(reason) = reply["author"]["reason"].as_str()
                && status == "ok"
            {
                println!("{reason}.");
            }
            if status != "ok" {
                std::process::exit(1);
            }
        }
        PluginCommand::List => {
            let list = call(methods::LIST_PLUGINS, json!({})).await?;
            let plugins = list["plugins"].as_array().cloned().unwrap_or_default();
            if plugins.is_empty() {
                println!("No plugins yet. Make one with `zeron plugin new <id>`.");
            }
            for item in &plugins {
                println!("{}", line(item));
            }
        }
        PluginCommand::On { id } => switch(&client, &id, true).await?,
        PluginCommand::Off { id } => switch(&client, &id, false).await?,
        PluginCommand::Export { id, to } => {
            let mut params = json!({ "id": id });
            if let Some(to) = to {
                params["to"] = json!(to.display().to_string());
            }
            let reply = call(methods::EXPORT_PLUGIN, params).await?;
            println!(
                "Saved {id} to {} ({}).",
                str_of(&reply, "path"),
                size(reply["bytes"].as_u64().unwrap_or(0))
            );
            println!("Share that file: anyone installs it from the file or a link to it.");
        }
    }
    Ok(())
}

async fn switch(client: &zeron_rpc::RpcClient, id: &str, on: bool) -> anyhow::Result<()> {
    let id = id.trim();
    let reply = call(client, methods::SET_PLUGIN_OFF, json!({ "id": id, "off": !on }))
        .await
        .map_err(|error| match error.to_string() {
            message if message.starts_with("There's no plugin") => anyhow::anyhow!(
                "{message}. Zeron's own plugins are known once Zeron's window has opened."
            ),
            message => anyhow::anyhow!("{message}"),
        })?;
    let list = call(client, methods::LIST_PLUGINS, json!({})).await?;
    let item = find(&list, id).unwrap_or(&reply);
    let said = switched(item);
    if str_of(item, "status") != if on { "on" } else { "off" } {
        anyhow::bail!("{said}");
    }
    println!("{said}");
    Ok(())
}

fn find<'a>(list: &'a Value, id: &str) -> Option<&'a Value> {
    let plugins = list["plugins"].as_array()?;
    let mut matching = plugins.iter().filter(|p| str_of(p, "id") == id);
    let first = matching.clone().next();
    matching.find(|p| p["builtin"] == true).or(first)
}

fn switched(item: &Value) -> String {
    let name = match str_of(item, "name") {
        "" => str_of(item, "id"),
        name => name,
    };
    let where_ = if str_of(item, "scope") == "account" {
        "for your whole account"
    } else {
        "on this device"
    };
    match str_of(item, "status") {
        status @ ("on" | "off") => format!("{name} is {status} {where_}."),
        "pending" => format!("{name} is waiting for you to allow it."),
        "tampered" => format!("{name} has changed since you allowed it."),
        _ => match item["error"].as_str() {
            Some(error) => format!("{name} is broken: {error}"),
            None => format!("{name} is broken."),
        },
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        1 => "1 byte".into(),
        0..1024 => format!("{bytes} bytes"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

fn looks_like_id(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn author(author: &Value) -> String {
    match str_of(author, "kind") {
        "you" => "you".into(),
        "zeron" => "Zeron".into(),
        "verified" => match author["username"].as_str() {
            Some(name) => format!("@{name}"),
            None => "a verified author".into(),
        },
        _ => "someone unknown".into(),
    }
}

fn line(item: &Value) -> String {
    let status = str_of(item, "status");
    let mut line = format!(
        "{} {}  by {}  {}",
        str_of(item, "id"),
        str_of(item, "version"),
        author(&item["author"]),
        if status == "tampered" {
            "changed since you allowed it"
        } else {
            status
        }
    );
    // One switch for every device of the account, not this one's.
    if str_of(item, "scope") == "account" {
        line.push_str("  account");
    }
    if let Some(ask) = item["ask"]
        .as_array()
        .filter(|a| !a.is_empty() && status == "pending")
    {
        let ask: Vec<&str> = ask.iter().filter_map(Value::as_str).collect();
        line.push_str(&format!("  (asks for {})", ask.join(", ")));
    }
    if let Some(error) = item["error"].as_str() {
        line.push_str(&format!("  ({error})"));
    }
    line
}

fn plain(error: zeron_rpc::RpcError) -> String {
    match error {
        zeron_rpc::RpcError::Failed(message) => message,
        zeron_rpc::RpcError::UnknownMethod(_) => {
            "This Zeron is too old for plugins. Update it first.".into()
        }
        other => other.to_string(),
    }
}

// Browser review links: a loopback-only listener started by the person. Each
// request goes to the Design Lab service over the authenticated IPC, which
// decides everything about access (design-lab/review_server.rs checks host,
// origin and size first). Requests are read in their own tasks, so a slow
// client delays nobody, then forwarded one at a time. Only the method, path
// and status are logged.
async fn review_read(
    stream: &mut tokio::net::TcpStream,
    port: u16,
) -> Result<(review_server::Head, Vec<u8>), review_server::Reject> {
    use review_server::{self as rs, Reject};
    use tokio::io::AsyncReadExt;
    let failed = |message| Reject {
        status: 400,
        message,
    };
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 8192];
    let end = loop {
        if let Some(end) = rs::head_len(&buf) {
            break end;
        }
        if buf.len() > rs::HEAD_MAX {
            return Err(Reject {
                status: 431,
                message: "Request head too large",
            });
        }
        let n = stream
            .read(&mut chunk)
            .await
            .map_err(|_| failed("Read failed"))?;
        if n == 0 {
            return Err(failed("Incomplete request"));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = rs::parse(&buf[..end], port)?;
    let mut body = buf[end..].to_vec();
    while body.len() < head.content_length {
        let n = stream
            .read(&mut chunk)
            .await
            .map_err(|_| failed("Read failed"))?;
        if n == 0 {
            return Err(failed("Incomplete body"));
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(head.content_length);
    Ok((head, body))
}

async fn review(client: &zeron_rpc::RpcClient, port: u16) -> anyhow::Result<()> {
    use self::review_server as rs;
    use base64::Engine;
    use std::sync::Arc;
    use tokio::io::AsyncWriteExt;
    use tokio::sync::{OwnedSemaphorePermit, Semaphore};

    type Read = Result<(rs::Head, Vec<u8>), rs::Reject>;
    const READERS: usize = 64;
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let port = listener.local_addr()?.port();
    let origin = rs::origin(port);
    let forward = |args: Value| async move {
        let response = call(
            client,
            methods::CALL_PLUGIN_SERVICE,
            json!({ "plugin": "design-lab", "method": "review_http", "args": args, "timeout": 60 }),
        )
        .await?;
        anyhow::ensure!(response["ok"] == true, "{}", response["message"]);
        Ok::<Value, anyhow::Error>(response["value"].clone())
    };
    let base = |method: &str, path: &str| -> anyhow::Result<Value> {
        Ok(json!({ "method": method, "path": path, "origin": origin, "entropy": rs::entropy()? }))
    };
    forward(base("GET", "/__ping")?)
        .await
        .map_err(|e| anyhow::anyhow!("Design Lab is not reachable: {e}"))?;
    println!("review {origin}");
    eprintln!("Serving Design Lab review links on {origin} only. Press Ctrl+C to stop.");
    // One permit per connection, held from accept until its response is
    // written, so at most READERS connections are open at once.
    let (tx, mut rx) =
        tokio::sync::mpsc::channel::<(tokio::net::TcpStream, Read, OwnedSemaphorePermit)>(READERS);
    let slots = Arc::new(Semaphore::new(READERS));
    let mut ping = tokio::time::interval(std::time::Duration::from_secs(5));
    let stop = tokio::signal::ctrl_c();
    tokio::pin!(stop);
    loop {
        let (mut stream, read, permit) = tokio::select! {
            _ = &mut stop => break,
            _ = ping.tick() => {
                let _ = forward(base("GET", "/__ping")?).await;
                continue;
            }
            accepted = listener.accept() => {
                let Ok((mut stream, peer)) = accepted else { continue };
                if !peer.ip().is_loopback() {
                    continue;
                }
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    tokio::spawn(async move {
                        let timeout = std::time::Duration::from_secs(1);
                        let _ = tokio::time::timeout(timeout, stream.write_all(&rs::plain(503, "Busy"))).await;
                    });
                    continue;
                };
                let tx = tx.clone();
                tokio::spawn(async move {
                    let timeout = std::time::Duration::from_secs(rs::READ_TIMEOUT_SECS);
                    let read = tokio::time::timeout(timeout, review_read(&mut stream, port))
                        .await
                        .unwrap_or(Err(rs::Reject { status: 408, message: "Request timeout" }));
                    let _ = tx.send((stream, read, permit)).await;
                });
                continue;
            }
            Some(next) = rx.recv() => next,
        };
        let (status, bytes, line) = match read {
            Err(r) => (r.status, rs::plain(r.status, r.message), String::new()),
            Ok((head, body)) => match String::from_utf8(body) {
                Err(_) => (400, rs::plain(400, "Expected a UTF-8 body"), String::new()),
                Ok(body) => {
                    let mut args = base(&head.method, &head.path)?;
                    args["query"] = json!(head.query);
                    args["auth"] = json!(head.auth);
                    args["contentType"] = json!(head.content_type);
                    args["body"] = json!(body);
                    let head_only = head.method == "HEAD";
                    let (status, bytes) = match forward(args).await {
                        Err(_) => (502, rs::plain(502, "Design Lab is not reachable")),
                        Ok(reply) => {
                            let status = reply["status"]
                                .as_u64()
                                .and_then(|s| u16::try_from(s).ok())
                                .unwrap_or(502);
                            let headers: Vec<(String, String)> = reply["headers"]
                                .as_object()
                                .map(|m| {
                                    m.iter()
                                        .filter_map(|(k, v)| {
                                            v.as_str().map(|v| (k.clone(), v.to_string()))
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            let text = reply["body"].as_str().unwrap_or("");
                            let body = if reply["encoding"] == "base64" {
                                base64::engine::general_purpose::STANDARD.decode(text).ok()
                            } else {
                                Some(text.as_bytes().to_vec())
                            };
                            match body {
                                Some(body) => {
                                    (status, rs::render(status, &headers, &body, head_only))
                                }
                                None => (502, rs::plain(502, "Bad reply from Design Lab")),
                            }
                        }
                    };
                    (
                        status,
                        bytes,
                        rs::log_line(&head.method, &head.path, status),
                    )
                }
            },
        };
        // Writing can be slow too: hand the bytes to a task of their own.
        tokio::spawn(async move {
            let timeout = std::time::Duration::from_secs(rs::READ_TIMEOUT_SECS);
            let _ = tokio::time::timeout(timeout, async {
                let _ = stream.write_all(&bytes).await;
                let _ = stream.shutdown().await;
            })
            .await;
            drop(permit);
        });
        if line.is_empty() {
            eprintln!("refused {status}");
        } else {
            eprintln!("{line}");
        }
    }
    Ok(())
}

async fn import_design_file(
    client: &zeron_rpc::RpcClient,
    path: Option<std::path::PathBuf>,
    name: Option<String>,
) -> anyhow::Result<()> {
    let mut args = json!({});
    if let Some(path) = path {
        anyhow::ensure!(
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case(DESIGN_FILE_EXT)),
            "Choose a design file file"
        );
        let suggested = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Imported design");
        args["name"] = json!(suggested);
        // The CLI owns the file selection. Pass only contents to the plugin,
        // in the same bounded per-image messages the desktop picker uses.
        #[cfg(target_os = "linux")]
        let (text, files) = design_companions::project(&path).ok_or_else(|| {
            anyhow::anyhow!("Choose a readable, regular design file JSON file up to 24 MiB")
        })?;
        #[cfg(not(target_os = "linux"))]
        let (text, files) = {
            anyhow::ensure!(
                path.is_file() && path.metadata()?.len() <= 24 << 20,
                "Choose a design file file up to 24 MiB"
            );
            (
                std::fs::read_to_string(path)?,
                Vec::<(String, String)>::new(),
            )
        };
        let mut assets = Vec::new();
        for (url, data) in files {
            if url.trim_start_matches("./").starts_with("images/") {
                let reply = call(client, methods::CALL_PLUGIN_SERVICE, json!({
                    "plugin":"design-lab", "method":"image_put", "args":{"base64":data}, "timeout":60
                })).await?;
                let key = reply["value"]["key"].as_str().ok_or_else(|| {
                    anyhow::anyhow!("Unable to import {url}: {}", reply["message"])
                })?;
                assets.push(json!({"url":url,"key":key}));
            } else {
                assets.push(json!({"url":url,"data":data}));
            }
        }
        args["text"] = Value::String(text);
        args["assets"] = Value::Array(assets);
    }
    if let Some(name) = name {
        args["name"] = Value::String(name);
    }
    let chat = std::env::var("ZERON_CHAT_ID")
        .ok()
        .filter(|v| !v.is_empty());
    loop {
        let response = call(
            client,
            methods::CALL_PLUGIN_TOOL,
            json!({
                "plugin":"design-lab", "tool":"design_import_file","chatId":chat,"args":args
            }),
        )
        .await?;
        anyhow::ensure!(response["ok"] == true, "{}", response["message"]);
        let result = &response["value"];
        if let Some(error) = result["error"].as_str() {
            anyhow::bail!("{error}");
        }
        if result["status"] != "pending" {
            println!("{result}");
            return Ok(());
        }
        let ticket = result["ticket"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Missing picker ticket"))?;
        args = json!({"ticket":ticket});
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::{find, line, size, switched};
    use serde_json::json;

    fn orchestrators(status: &str) -> serde_json::Value {
        json!({
            "id": "orchestrators", "name": "Orchestrators", "version": "1.0.0",
            "author": { "kind": "zeron" }, "status": status, "builtin": true,
            "scope": "account", "default_off": true,
        })
    }

    #[test]
    fn a_switch_says_what_is_in_effect_and_where() {
        assert_eq!(switched(&orchestrators("on")), "Orchestrators is on for your whole account.");
        assert_eq!(switched(&orchestrators("off")), "Orchestrators is off for your whole account.");
        let git = json!({ "id": "git", "name": "Git", "status": "off", "builtin": true });
        assert_eq!(switched(&git), "Git is off on this device.");
        let focus = json!({ "id": "focus", "name": "Focus", "status": "pending" });
        assert_eq!(switched(&focus), "Focus is waiting for you to allow it.");
        let broken = json!({ "id": "x", "status": "broken", "error": "Its entry file init.luau is missing" });
        assert_eq!(switched(&broken), "x is broken: Its entry file init.luau is missing");
    }

    #[test]
    fn the_list_says_on_or_off_and_an_account_switch() {
        assert_eq!(line(&orchestrators("on")), "orchestrators 1.0.0  by Zeron  on  account");
        let focus = json!({ "id": "focus", "version": "1.2.0", "author": { "kind": "verified", "username": "ada" }, "status": "off" });
        assert_eq!(line(&focus), "focus 1.2.0  by @ada  off");
    }

    /// A folder of yours under a built-in's id is listed too (broken): the
    /// switch read back is Zeron's own.
    #[test]
    fn the_switch_read_back_is_zeron_s_own() {
        let list = json!({ "plugins": [
            { "id": "orchestrators", "status": "broken", "author": { "kind": "you" } },
            orchestrators("on"),
            { "id": "focus", "status": "on" },
        ] });
        assert_eq!(find(&list, "orchestrators").unwrap()["status"], "on");
        assert_eq!(find(&list, "focus").unwrap()["status"], "on");
        assert!(find(&list, "nope").is_none());
    }

    #[test]
    fn sizes_read_in_plain_words() {
        assert_eq!(size(1), "1 byte");
        assert_eq!(size(512), "512 bytes");
        assert_eq!(size(12_595), "12.3 KB");
        assert_eq!(size(4_299_161), "4.1 MB");
    }
}
