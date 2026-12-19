use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::model::read;

pub struct OdinConst {
    pub ty: String,
    pub value: String,
}

pub fn odin_bindings_consts(zgx: &Path) -> BTreeMap<String, OdinConst> {
    let dir = zgx.join("bindings/odin/zgx");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("zgx's Odin bindings at {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("generated") && n.ends_with(".odin"))
        })
        .collect();
    files.sort();
    let mut out = BTreeMap::new();
    for f in files {
        for l in read(&f).lines() {
            let Some((name, rest)) = l.split_once(" :: ") else {
                continue;
            };
            let Some((ty, value)) = rest
                .trim()
                .strip_suffix(')')
                .and_then(|r| r.split_once('('))
            else {
                continue;
            };
            if !matches!(ty, "u8" | "u16" | "u32" | "u64") || name.contains(char::is_whitespace) {
                continue;
            }
            let previous = out.insert(
                name.to_string(),
                OdinConst {
                    ty: ty.to_string(),
                    value: value.to_string(),
                },
            );
            assert!(
                previous.is_none(),
                "{name} is declared twice in zgx's Odin bindings"
            );
        }
    }
    out
}

pub fn names_used(source: &str, prefixes: &[&str]) -> BTreeSet<String> {
    source
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| prefixes.iter().any(|p| w.starts_with(p)))
        .map(str::to_string)
        .collect()
}

pub fn c_number(value: &str) -> Option<(&'static str, String)> {
    match value {
        "UINT64_MAX" => Some(("u64", "u64::MAX".into())),
        "UINT32_MAX" => Some(("u32", "u32::MAX".into())),
        v => v.parse::<u32>().ok().map(|n| ("u32", n.to_string())),
    }
}
