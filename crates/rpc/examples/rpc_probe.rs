use zeron_rpc::{connect_ws, ipc_auth};

fn data_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("ZERON_DATA_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| std::path::Path::new(&home).join(".zeron")))
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [url, method, params, rest @ ..] = args.as_slice() else {
        eprintln!("usage: rpc_probe <ws-url> <method> <params-json> [--stream [n]]");
        std::process::exit(2);
    };
    let params: serde_json::Value = serde_json::from_str(params).expect("params json");
    let token = ipc_auth::client_tokens(data_dir().as_deref())
        .into_iter()
        .next();
    let client = connect_ws(url, token.as_deref()).await.expect("connect");
    if rest.first().map(String::as_str) == Some("--stream") {
        let count: usize = rest.get(1).and_then(|n| n.parse().ok()).unwrap_or(1);
        let timeout = std::env::var("RPC_PROBE_TIMEOUT_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(30);
        let mut rx = client.subscribe(method, params).await.expect("subscribe");
        for _ in 0..count {
            match tokio::time::timeout(std::time::Duration::from_secs(timeout), rx.recv()).await {
                Ok(Some(item)) => println!("{item}"),
                Ok(None) => {
                    eprintln!("stream ended");
                    break;
                }
                Err(_) => {
                    eprintln!("timed out");
                    break;
                }
            }
        }
    } else {
        match client.call(method, params).await {
            Ok(value) => println!("{value}"),
            Err(err) => {
                eprintln!("error: {err}");
                std::process::exit(1);
            }
        }
    }
}
