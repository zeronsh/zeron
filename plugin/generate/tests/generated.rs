use std::path::Path;

use zeron_plugin_generate::{COUNTS, GENERATED_FROM, Generated, generate, zeron, zgx_src};

#[test]
fn the_generated_plugin_edge_is_fresh_against_zgx_src() {
    let zgx = zgx_src();
    let zeron = zeron();
    let mut stale = Vec::new();
    for Generated { path, text } in generate(&zgx, &zeron) {
        let committed = std::fs::read_to_string(zeron.join(path)).unwrap_or_default();
        if committed != text {
            stale.push(path);
        }
    }
    assert!(
        stale.is_empty(),
        "stale against {}: {}; run `ZGX_SRC={} cargo run -p zeron-plugin-generate`",
        zgx.display(),
        stale.join(", "),
        zgx.display()
    );
}

#[test]
fn arrays_zgx_reads_in_pairs_cross_whole() {
    let zgx = zgx_src();
    let mut missing = Vec::new();
    for dir in [
        "crates/zgx-c/src",
        "crates/zgx-c/src/platform",
        "crates/zgx-c/src/embed",
    ] {
        for entry in std::fs::read_dir(zgx.join(dir)).expect("zgx-c's sources") {
            let path = entry.expect("a source").path();
            if path.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("a source");
            let mut rest = text.as_str();
            while let Some(at) = rest.find("from_raw_parts(") {
                rest = &rest[at + "from_raw_parts(".len()..];
                let Some(end) = rest.find(')') else { break };
                let args = &rest[..end];
                let Some((array, len)) = args.split_once(", ") else {
                    continue;
                };
                let Some(times) = len.rsplit_once(" * ").map(|(_, n)| n.trim()) else {
                    continue;
                };
                let Some((_, field)) = array.rsplit_once('.') else {
                    continue;
                };
                if times.parse::<usize>().is_err()
                    || !field.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                {
                    continue;
                }
                let counted = COUNTS
                    .iter()
                    .any(|(_, p, e)| *p == field && e.starts_with(&format!("{times} * ")));
                if !counted {
                    missing.push(format!(
                        "{}: `{field}` read {times} to a count",
                        path.display()
                    ));
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "say how many cross in COUNTS:\n  {}",
        missing.join("\n  ")
    );
}

fn toml_file(path: &Path) -> toml::Table {
    let text =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    text.parse()
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn every_app_pins_the_zgx_the_plugin_edge_is_generated_from() {
    let zeron = zeron();
    let from = toml_file(&zeron.join(GENERATED_FROM));
    let zgx = from["zgx"].as_table().expect("[zgx]");
    let commit = zgx["commit"].as_str().expect("zgx.commit");
    let releases: Vec<&str> = zgx["releases"]
        .as_array()
        .expect("zgx.releases")
        .iter()
        .map(|r| r.as_str().expect("a release"))
        .collect();
    let mut apps: Vec<_> = std::fs::read_dir(zeron.join("apps"))
        .expect("apps/")
        .map(|e| e.expect("an app").path().join("odin.toml"))
        .filter(|p| p.exists())
        .collect();
    apps.sort();
    let mut pins = Vec::new();
    let mut differ = Vec::new();
    for app in apps {
        let manifest = toml_file(&app);
        let Some(pin) = manifest
            .get("dependencies")
            .and_then(|d| d.get("zgx"))
            .and_then(|z| z.get("version"))
            .and_then(|v| v.as_str())
        else {
            continue;
        };
        let app = app
            .strip_prefix(&zeron)
            .unwrap_or(&app)
            .display()
            .to_string();
        if !releases.contains(&pin) {
            differ.push(format!("{app} pins zgx {pin}"));
        }
        pins.push(app);
    }
    assert!(!pins.is_empty(), "no app under apps/ pins zgx");
    let generated = if releases.is_empty() {
        format!("zgx {commit}, which no release tags")
    } else {
        format!("zgx {} ({commit})", releases.join(", "))
    };
    assert!(
        differ.is_empty(),
        "the plugin edge is generated from {generated}, but:\n  {}\nregenerate from the pinned release (ZGX_SRC=<zgx at it> cargo run -p zeron-plugin-generate) or move the pins",
        differ.join("\n  ")
    );
}
