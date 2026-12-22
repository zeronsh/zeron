//! One `zeron.image` call per stdin line (JSON), one answer per stdout line:
//! `{"ok": …}` or `{"error": "…"}`, with `{"ms": …}` the call's time. For the
//! Design Lab tests that hold the Luau and native paths to the same results.

use std::io::{BufRead, Write};
use std::time::Instant;

fn main() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let started = Instant::now();
        let answer = match serde_json::from_str::<serde_json::Value>(&line) {
            Ok(args) => match zeron_imgedit::op("cli", &args) {
                Ok(v) => serde_json::json!({ "ok": v, "ms": started.elapsed().as_secs_f64() * 1000.0 }),
                Err(e) => serde_json::json!({ "error": e, "ms": started.elapsed().as_secs_f64() * 1000.0 }),
            },
            Err(e) => serde_json::json!({ "error": format!("bad JSON: {e}") }),
        };
        let _ = writeln!(out, "{answer}");
        let _ = out.flush();
    }
}
