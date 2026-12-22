// Copies `review_read` and `review` out of apps/zeron/src/plugin_cli.rs, as
// committed, so the harness runs the host's own loop rather than a copy.
use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../..");
    let cli = root.join("apps/zeron/src/plugin_cli.rs");
    println!("cargo:rerun-if-changed={}", cli.display());
    let text = std::fs::read_to_string(&cli).expect("read plugin_cli.rs");
    let start = text.find("// Browser review links").expect("review loop start");
    let end = start + text[start..].find("\nasync fn import_design_file").expect("review loop end");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("review_loop.rs");
    std::fs::write(out, &text[start..end]).expect("write review_loop.rs");
}
