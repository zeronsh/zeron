use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::comments::Tokenizers;
use crate::kinds::{Kind, classify};
use crate::rules::{Finding, allowed, comment, position, untokenizable};

struct Added {
    patch_line: usize,
    text: String,
}

struct Patched {
    path: String,
    added: BTreeMap<usize, Added>,
}

fn hunk_range(range: &str) -> (usize, usize) {
    let mut parts = range[1..].split(',');
    let start = parts.next().and_then(|start| start.parse().ok()).unwrap_or(0);
    let length = parts.next().map_or(1, |length| length.parse().unwrap_or(0));
    (start, length)
}

fn parse(text: &str) -> Vec<Patched> {
    let mut files: Vec<Patched> = Vec::new();
    let (mut old_left, mut new_left, mut new_line) = (0, 0, 0);
    for (index, line) in text.lines().enumerate() {
        if old_left > 0 || new_left > 0 {
            let mark = line.chars().next().unwrap_or(' ');
            if mark == '\\' {
                continue;
            }
            if mark != '-' {
                new_left -= 1;
            }
            if mark != '+' {
                old_left -= 1;
            }
            if mark == '+' {
                if let Some(file) = files.last_mut() {
                    file.added.insert(new_line, Added { patch_line: index + 1, text: line[1..].to_owned() });
                }
            }
            if mark != '-' {
                new_line += 1;
            }
        } else if let Some(path) = line.strip_prefix("+++ ") {
            let path = path.split('\t').next().unwrap_or(path);
            if path != "/dev/null" {
                files.push(Patched { path: path.strip_prefix("b/").unwrap_or(path).to_owned(), added: BTreeMap::new() });
            }
        } else if line.starts_with("@@ ") {
            let mut ranges = line.split(' ').skip(1);
            old_left = hunk_range(ranges.next().unwrap_or("-0")).1;
            (new_line, new_left) = hunk_range(ranges.next().unwrap_or("+0"));
        }
    }
    files
}

fn installed(root: &Path, manifest: &Value, name: &str, version: &str) -> Option<PathBuf> {
    let workspaces = manifest["workspaces"]["packages"].as_array().cloned().unwrap_or_default();
    std::iter::once(".".to_owned()).chain(workspaces.iter().filter_map(|workspace| workspace.as_str().map(str::to_owned))).find_map(|workspace| {
        let dir = root.join(workspace).join("node_modules").join(name).canonicalize().ok()?;
        let package: Value = serde_json::from_slice(&std::fs::read(dir.join("package.json")).ok()?).ok()?;
        (package["version"].as_str() == Some(version)).then_some(dir)
    })
}

pub fn lint(root: &Path, tokenizers: &Tokenizers, manifest: &[u8], path: &str, text: &str) -> Vec<Finding> {
    let Ok(manifest) = serde_json::from_slice::<Value>(manifest) else {
        return vec![untokenizable(path, "package.json does not parse")];
    };
    let dependency = manifest["patchedDependencies"]
        .as_object()
        .and_then(|patches| patches.iter().find(|(_, patch)| patch.as_str() == Some(path)).map(|(dependency, _)| dependency.clone()));
    let Some(dependency) = dependency else {
        return vec![untokenizable(path, "no patchedDependencies entry in package.json applies this patch")];
    };
    let (name, version) = dependency.rsplit_once('@').unwrap_or((&dependency, ""));
    let Some(dir) = installed(root, &manifest, name, version) else {
        return vec![untokenizable(path, &format!("{dependency} is not installed: bun install"))];
    };
    let mut findings = Vec::new();
    for file in parse(text) {
        let Ok(bytes) = std::fs::read(dir.join(&file.path)) else {
            findings.push(untokenizable(path, &format!("{} is not in {dependency}", file.path)));
            continue;
        };
        let Kind::Code(language) = classify(&file.path, &bytes) else {
            findings.push(untokenizable(path, &format!("no tokenizer for {}", file.path)));
            continue;
        };
        let source = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = source.lines().collect();
        if file.added.iter().any(|(line, added)| lines.get(line - 1) != Some(&added.text.as_str())) {
            findings.push(untokenizable(path, "node_modules is not patched by this patch: bun install"));
            continue;
        }
        let comments = match tokenizers.comments(language, &source) {
            Ok(comments) => comments,
            Err(error) => {
                findings.push(untokenizable(path, &format!("{}: {error}", file.path)));
                continue;
            }
        };
        for range in comments.iter().filter(|range| !allowed(language, &source, range)) {
            let first = position(&source, range.start).0;
            let last = position(&source, range.end).0;
            if let Some((_, added)) = file.added.range(first..=last).next() {
                findings.push(Finding { line: added.patch_line, column: 1, ..comment(path, language, &source, range) });
            }
        }
    }
    findings
}
