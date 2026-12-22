// review_host LUAU_DIR [PORT]
//
// Runs the host's review loop (`zeron plugin design-review`, from
// plugin_cli.rs) on 127.0.0.1. The plugin IPC is a Luau REPL in LUAU_DIR
// running tests/review_host_bridge.luau over the assembled service. A second
// loopback port takes one JSON line per call ({"m": method, "args": {...}})
// and answers one line: the Lab window's own service calls in the test.
// Prints "control PORT" and then the loop's "review http://127.0.0.1:PORT".
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

struct Bridge {
    stdin: tokio::process::ChildStdin,
    stdout: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
}

impl Bridge {
    async fn start(dir: &str) -> anyhow::Result<(Self, tokio::process::Child)> {
        // The REPL's stdout is block-buffered on a pipe: line-buffer it.
        let mut child = tokio::process::Command::new("stdbuf")
            .args(["-oL", "-eL", "luau"])
            .current_dir(dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut b = Bridge { stdin, stdout };
        b.stdin.write_all(b"B = require(\"./tests/review_host_bridge\")\n").await?;
        let ready = b.reply().await?;
        anyhow::ensure!(ready == "ready", "bridge did not start: {ready}");
        Ok((b, child))
    }

    async fn reply(&mut self) -> anyhow::Result<String> {
        while let Some(line) = self.stdout.next_line().await? {
            if let Some(rest) = line.strip_prefix("@@") {
                return Ok(rest.to_string());
            }
            eprintln!("luau: {line}");
        }
        anyhow::bail!("bridge exited")
    }

    async fn call(&mut self, method: &str, args: &Value) -> anyhow::Result<Value> {
        let req = json!({ "m": method, "args": args }).to_string();
        let hex: String = req.bytes().map(|b| format!("{b:02x}")).collect();
        self.stdin.write_all(format!("B.h(\"{hex}\")\n").as_bytes()).await?;
        Ok(serde_json::from_str(&self.reply().await?)?)
    }
}

mod zeron_rpc {
    use super::*;
    pub enum RpcError {
        Failed(String),
    }
    pub struct RpcClient {
        pub bridge: Arc<Mutex<Bridge>>,
    }
    impl RpcClient {
        pub async fn call(&self, method: &str, p: Value) -> Result<Value, RpcError> {
            if method != methods::CALL_PLUGIN_SERVICE || p["plugin"] != "design-lab" {
                return Err(RpcError::Failed(format!("unexpected call {method}")));
            }
            let m = p["method"].as_str().unwrap_or("").to_string();
            let mut b = self.bridge.lock().await;
            b.call(&m, &p["args"]).await.map_err(|e| RpcError::Failed(e.to_string()))
        }
    }
    pub mod methods {
        pub const CALL_PLUGIN_SERVICE: &str = "call_plugin_service";
    }
}
use zeron_rpc::methods;

fn plain(error: zeron_rpc::RpcError) -> String {
    match error {
        zeron_rpc::RpcError::Failed(message) => message,
    }
}

async fn call(client: &zeron_rpc::RpcClient, method: &'static str, params: Value) -> anyhow::Result<Value> {
    client.call(method, params).await.map_err(|e| anyhow::anyhow!("{}", plain(e)))
}

include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../review_server.rs"));
include!(concat!(env!("OUT_DIR"), "/review_loop.rs"));

async fn control(listener: tokio::net::TcpListener, bridge: Arc<Mutex<Bridge>>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let bridge = bridge.clone();
        tokio::spawn(async move {
            let (r, mut w) = stream.into_split();
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let out = match serde_json::from_str::<Value>(&line) {
                    Ok(req) => {
                        let m = req["m"].as_str().unwrap_or("").to_string();
                        let mut b = bridge.lock().await;
                        b.call(&m, &req["args"]).await.unwrap_or_else(|e| json!({ "ok": false, "message": e.to_string() }))
                    }
                    Err(e) => json!({ "ok": false, "message": e.to_string() }),
                };
                if w.write_all(format!("{out}\n").as_bytes()).await.is_err() {
                    break;
                }
            }
        });
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let dir = args.next().ok_or_else(|| anyhow::anyhow!("usage: review_host LUAU_DIR [PORT]"))?;
    let port: u16 = args.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let (bridge, _child) = Bridge::start(&dir).await?;
    let bridge = Arc::new(Mutex::new(bridge));
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    println!("control {}", listener.local_addr()?.port());
    tokio::spawn(control(listener, bridge.clone()));
    review(&zeron_rpc::RpcClient { bridge }, port).await
}
