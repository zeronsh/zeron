#!/usr/bin/env python3
"""Tests the Design Lab batch CLI (audit 195) without building apps/zeron.

Writes a tiny cargo crate in --dir that includes design-lab/design_batch.rs as is,
plus the exact `PluginCommand` enum from crates/cli/src/lib.rs and the
design_tool/design_tools functions and DesignBatch/Export/Tools/Shell arms from
apps/zeron/src/plugin_cli.rs, over a stub IPC client. Then `cargo test --offline`
runs the module's unit tests and drives the real arms through clap.

    python3 -B design-lab/tests/design_batch_check.py --dir ~/Documents/dev/tmp/<task>/batch
"""
import argparse
import os
import pathlib
import re
import subprocess
import sys

REPO = pathlib.Path(__file__).resolve().parents[2]


def between(text, start, end, what):
    a = text.find(start)
    if a < 0:
        sys.exit(f"cannot find start of {what}")
    b = text.find(end, a + len(start))
    if b < 0:
        sys.exit(f"cannot find end of {what}")
    return text[a:b]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--dir", required=True)
    ap.add_argument("--heavy", default=os.path.expanduser("~/Documents/dev/tmp/locks/heavy-run"))
    a = ap.parse_args()
    d = pathlib.Path(a.dir).resolve()
    (d / "src").mkdir(parents=True, exist_ok=True)

    cli = (REPO / "crates/cli/src/lib.rs").read_text()
    enum = between(cli, "#[derive(Subcommand)]\npub enum PluginCommand {", "\n}\n", "PluginCommand") + "\n}\n"
    absolute = between(cli, "fn absolute_path(", "\n}\n", "absolute_path") + "\n}\n"
    plug = (REPO / "apps/zeron/src/plugin_cli.rs").read_text()
    helpers = between(plug, "/// One Design Lab tool call.", "pub(crate) async fn connect(", "design_tool")
    arms = between(plug, "        PluginCommand::DesignBatch {", "        PluginCommand::New {", "arms")
    batch = REPO / "design-lab/design_batch.rs"

    (d / "Cargo.toml").write_text("""[package]
name = "p25-batch-check"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
serde_json = "1"
base64 = "0.22"
anyhow = "1"
clap = { version = "4", features = ["derive"] }

[workspace]
""")
    (d / "src/lib.rs").write_text(f"""#![allow(dead_code, unused_imports)]
use serde_json::{{Value, json}};
use clap::Subcommand;

include!("{batch}");

pub mod zeron_rpc {{
    use serde_json::{{Value, json}};
    use std::cell::RefCell;
    pub struct RpcError(pub String);
    pub mod methods {{
        pub const CALL_PLUGIN_TOOL: &str = "CallPluginTool";
        pub const CALL_PLUGIN_SERVICE: &str = "CallPluginService";
    }}
    /// Records each call and answers like the engine relays design-lab.
    pub struct RpcClient {{ pub calls: RefCell<Vec<(String, Value)>> }}
    impl RpcClient {{
        pub async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {{
            self.calls.borrow_mut().push((method.to_string(), params.clone()));
            if params["plugin"] != "design-lab" {{ return Err(RpcError("wrong plugin".into())); }}
            let value = match (method, params["tool"].as_str().or(params["method"].as_str()).unwrap_or("")) {{
                ("CallPluginService", "agent_tools") => json!({{"tools":["design_export","design_state"],
                    "described":[{{"name":"design_export","description":"Export files.\\nMore"}},{{"name":"design_state","description":""}}]}}),
                ("CallPluginTool", "design_state") => json!({{"design":{{"did":"d1","version":3}}}}),
                ("CallPluginTool", "design_export") => {{
                    let a = &params["args"];
                    if a["format"] == "png" && a["partial"] != true {{
                        json!({{"error":"PNG needs the Design Lab window"}})
                    }} else {{
                        json!({{"files":[{{"name":"Board.svg","mime":"image/svg+xml","text":format!("<svg id='{{}}'/>", a["did"].as_str().unwrap_or(""))}}],
                               "warnings":["font fallback"]}})
                    }}
                }}
                ("CallPluginTool", "design_down") => return Ok(json!({{"ok":false,"message":"Design Lab is turned off"}})),
                _ => json!({{"error":"unknown"}}),
            }};
            Ok(json!({{"ok":true,"value":value}}))
        }}
    }}
}}
use zeron_rpc::methods;
fn plain(e: zeron_rpc::RpcError) -> String {{ e.0 }}
fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {{ value[key].as_str().unwrap_or("") }}

{absolute}
{enum}
{helpers}

pub async fn run_arm(command: PluginCommand, client: &zeron_rpc::RpcClient) -> anyhow::Result<()> {{
    let client = client;
    match command {{
{arms}
        _ => {{}}
    }}
    Ok(())
}}

#[cfg(test)]
mod wiring {{
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {{ #[command(subcommand)] command: PluginCommand }}

    fn block<F: std::future::Future>(f: F) -> F::Output {{
        use std::task::{{Context, Poll, RawWaker, RawWakerVTable, Waker}};
        fn raw() -> RawWaker {{ RawWaker::new(std::ptr::null(), &VT) }}
        static VT: RawWakerVTable = RawWakerVTable::new(|_| raw(), |_| {{}}, |_| {{}}, |_| {{}});
        let waker = unsafe {{ Waker::from_raw(raw()) }};
        let mut f = std::pin::pin!(f);
        match f.as_mut().poll(&mut Context::from_waker(&waker)) {{ Poll::Ready(v) => v, Poll::Pending => panic!("pending") }}
    }}
    fn client() -> zeron_rpc::RpcClient {{ zeron_rpc::RpcClient {{ calls: Default::default() }} }}
    fn parse(args: &[&str]) -> PluginCommand {{
        let mut v = vec!["plugin"]; v.extend_from_slice(args);
        Cli::try_parse_from(v).unwrap_or_else(|e| panic!("{{e}}")).command
    }}
    fn scratch(tag: &str) -> std::path::PathBuf {{
        let d = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scratch").join(tag);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }}

    #[test]
    fn clap_accepts_the_new_commands() {{
        assert!(matches!(parse(&["design-tools"]), PluginCommand::DesignTools));
        assert!(matches!(parse(&["design-shell"]), PluginCommand::DesignShell));
        match parse(&["design-batch", "steps.json", "--keep-going", "--out", "r.jsonl"]) {{
            PluginCommand::DesignBatch {{ file, out, keep_going }} => {{
                assert!(file.unwrap().is_absolute()); assert!(out.unwrap().is_absolute()); assert!(keep_going);
            }}
            _ => panic!(),
        }}
        match parse(&["design-export", "d1", "--format", "png", "--node", "a", "--node", "b", "--scale", "2", "--partial", "--out", "x.png", "--force"]) {{
            PluginCommand::DesignExport {{ did, format, nodes, scale, partial, force, page, .. }} => {{
                assert_eq!(did, "d1"); assert_eq!(format, "png"); assert_eq!(nodes, vec!["a", "b"]);
                assert_eq!(scale, Some(2.0)); assert!(partial && force && page.is_none());
            }}
            _ => panic!(),
        }}
        let mut v = vec!["plugin", "design-export", "d1"];
        assert!(Cli::try_parse_from(v.clone()).is_err(), "--out is required");
        v.extend(["--out", "o"]);
        match Cli::try_parse_from(v).unwrap().command {{ PluginCommand::DesignExport {{ format, .. }} => assert_eq!(format, "svg"), _ => panic!() }}
    }}

    #[test]
    fn export_writes_the_file_and_sends_scoped_args() {{
        let d = scratch("export");
        let out = d.join("board.svg");
        let c = client();
        block(run_arm(parse(&["design-export", "d1", "--page", "p2", "--out", out.to_str().unwrap()]), &c)).unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "<svg id='d1'/>");
        let calls = c.calls.borrow();
        assert_eq!(calls[0].0, "CallPluginTool");
        assert_eq!(calls[0].1["tool"], "design_export");
        assert_eq!(calls[0].1["args"], json!({{"did":"d1","format":"svg","page":"p2"}}));
        drop(calls);
        // exists: refused without --force
        let e = block(run_arm(parse(&["design-export", "d1", "--out", out.to_str().unwrap()]), &c)).unwrap_err();
        assert!(e.to_string().contains("--force"), "{{e}}");
        block(run_arm(parse(&["design-export", "d1", "--out", out.to_str().unwrap(), "--force"]), &c)).unwrap();
        // window-only format fails clearly, nothing written
        let png = d.join("b.png");
        let e = block(run_arm(parse(&["design-export", "d1", "--format", "png", "--out", png.to_str().unwrap()]), &c)).unwrap_err();
        assert!(e.to_string().contains("window"), "{{e}}");
        assert!(!png.exists());
        // into a folder
        let folder = d.join("out");
        block(run_arm(parse(&["design-export", "d1", "--out", folder.to_str().unwrap()]), &c)).unwrap();
        assert!(folder.join("Board.svg").is_file());
        let bad = block(run_arm(parse(&["design-export", "d1", "--format", "gif", "--out", folder.to_str().unwrap()]), &c)).unwrap_err();
        assert!(bad.to_string().contains("one of"));
    }}

    #[test]
    fn batch_runs_from_a_file_into_results() {{
        let d = scratch("batch");
        let steps = d.join("steps.json");
        std::fs::write(&steps, r#"[{{"tool":"state"}},{{"tool":"export","args":{{"did":"${{did}}","format":"svg"}},"label":"svg"}}]"#).unwrap();
        let out = d.join("results.jsonl");
        let c = client();
        block(run_arm(parse(&["design-batch", steps.to_str().unwrap(), "--out", out.to_str().unwrap()]), &c)).unwrap();
        let lines: Vec<Value> = std::fs::read_to_string(&out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1]["ok"], true);
        assert_eq!(c.calls.borrow()[1].1["args"]["did"], "d1");
        let e = block(run_arm(parse(&["design-batch", d.join("missing.json").to_str().unwrap()]), &c)).unwrap_err();
        assert!(e.to_string().contains("steps file"));
    }}

    #[test]
    fn tools_and_transport_errors() {{
        let c = client();
        let lines = block(design_tools(&c)).unwrap();
        assert_eq!(lines, vec!["design_export  Export files.", "design_state"]);
        let e = block(design_tool(&c, "design_down".into(), json!({{}}))).unwrap_err();
        assert_eq!(e, "Design Lab is turned off");
        let ok = block(design_tool(&c, "design_export".into(), json!({{"did":"d","format":"png"}}))).unwrap();
        assert!(ok["error"].is_string(), "tool errors stay in the result");
    }}
}}
""")
    (d / "scratch").mkdir(exist_ok=True)
    env = dict(os.environ, CARGO_TARGET_DIR=str(d / "target"), DESIGN_BATCH_SCRATCH=str(d / "scratch"))
    cmd = ["cargo", "test", "--offline", "-j", "2", "--quiet"]
    if os.path.exists(a.heavy):
        cmd = [a.heavy] + cmd
    r = subprocess.run(cmd, cwd=d, env=env)
    sys.exit(r.returncode)


if __name__ == "__main__":
    main()
