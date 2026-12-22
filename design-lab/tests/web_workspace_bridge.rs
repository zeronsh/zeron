// Lane 29 runtime check: lane 28's loopback HTTP core in front of a real
// engine. review_server.rs is included unchanged (the std-only code
// `zeron plugin design-review` includes): host and origin checks, size
// limits, head parsing, the header allow-list and rendering are 28's. Only
// the host CLI's IPC forwarding (tokio + zeron_rpc) is replaced by a line
// protocol to the test driver, which calls the plugin's `review_http` over
// the engine's IPC with the same arguments the CLI sends.
//
//   REVIEW_SERVER_RS=/abs/design-lab/review_server.rs \
//     rustc --edition 2021 -O web_workspace_bridge.rs -o bridge
//
// stdout: "review http://127.0.0.1:PORT", then one JSON request per line.
// stdin:  one reply per request, "STATUS\tHEX(headers k\nv\n...)\tHEX(body)".
include!(env!("REVIEW_SERVER_RS"));

use review_server as rs;
use std::io::{BufRead, Read, Write};

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn opt(s: &Option<String>) -> String {
    s.as_deref().map(json_str).unwrap_or_else(|| "null".into())
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

struct Driver {
    input: std::io::StdinLock<'static>,
}

impl Driver {
    // One request to the plugin; (status, headers, body) or None when the
    // driver had no answer (the CLI's 502).
    #[allow(clippy::too_many_arguments)]
    fn forward(&mut self, method: &str, path: &str, query: &str, auth: &Option<String>, ctype: &Option<String>, body: &str, origin: &str) -> Option<(u16, Vec<(String, String)>, Vec<u8>)> {
        let entropy = rs::entropy().ok()?;
        let line = format!(
            "{{\"method\":{},\"path\":{},\"query\":{},\"auth\":{},\"contentType\":{},\"body\":{},\"origin\":{},\"entropy\":{}}}",
            json_str(method), json_str(path), json_str(query), opt(auth), opt(ctype), json_str(body), json_str(origin), json_str(&entropy)
        );
        let mut out = std::io::stdout().lock();
        writeln!(out, "{line}").ok()?;
        out.flush().ok()?;
        let mut reply = String::new();
        self.input.read_line(&mut reply).ok()?;
        let mut parts = reply.trim_end_matches('\n').splitn(3, '\t');
        let status: u16 = parts.next()?.parse().ok()?;
        let heads = String::from_utf8(unhex(parts.next()?)?).ok()?;
        let body = unhex(parts.next()?)?;
        let mut headers = Vec::new();
        let mut it = heads.split('\n');
        while let (Some(k), Some(v)) = (it.next(), it.next()) {
            if !k.is_empty() {
                headers.push((k.to_string(), v.to_string()));
            }
        }
        Some((status, headers, body))
    }
}

fn read_request(stream: &mut std::net::TcpStream, port: u16) -> Result<(rs::Head, Vec<u8>), rs::Reject> {
    let failed = |message| rs::Reject { status: 400, message };
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 8192];
    let end = loop {
        if let Some(end) = rs::head_len(&buf) {
            break end;
        }
        if buf.len() > rs::HEAD_MAX {
            return Err(rs::Reject { status: 431, message: "Request head too large" });
        }
        let n = stream.read(&mut chunk).map_err(|_| failed("Read failed"))?;
        if n == 0 {
            return Err(failed("Incomplete request"));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = rs::parse(&buf[..end], port)?;
    let mut body = buf[end..].to_vec();
    while body.len() < head.content_length {
        let n = stream.read(&mut chunk).map_err(|_| failed("Read failed"))?;
        if n == 0 {
            return Err(failed("Incomplete body"));
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(head.content_length);
    Ok((head, body))
}

fn main() {
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let origin = rs::origin(port);
    let mut driver = Driver { input: Box::leak(Box::new(std::io::stdin())).lock() };
    // As the CLI: a first ping seeds the plugin's entropy and records the origin.
    driver.forward("GET", "/__ping", "", &None, &None, "", &origin).expect("Design Lab is not reachable");
    eprintln!("review {origin}");
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        if !stream.peer_addr().map(|a| a.ip().is_loopback()).unwrap_or(false) {
            continue;
        }
        let timeout = Some(std::time::Duration::from_secs(rs::READ_TIMEOUT_SECS));
        let _ = stream.set_read_timeout(timeout);
        let _ = stream.set_write_timeout(timeout);
        let (status, bytes, line) = match read_request(&mut stream, port) {
            Err(r) => (r.status, rs::plain(r.status, r.message), String::new()),
            Ok((head, body)) => match String::from_utf8(body) {
                Err(_) => (400, rs::plain(400, "Expected a UTF-8 body"), String::new()),
                Ok(body) => {
                    let head_only = head.method == "HEAD";
                    let (status, bytes) = match driver.forward(&head.method, &head.path, &head.query, &head.auth, &head.content_type, &body, &origin) {
                        None => (502, rs::plain(502, "Design Lab is not reachable")),
                        Some((status, headers, body)) => (status, rs::render(status, &headers, &body, head_only)),
                    };
                    (status, bytes, rs::log_line(&head.method, &head.path, status))
                }
            },
        };
        let _ = stream.write_all(&bytes);
        let _ = stream.shutdown(std::net::Shutdown::Both);
        if line.is_empty() {
            eprintln!("refused {status}");
        } else {
            eprintln!("{line}");
        }
    }
}
