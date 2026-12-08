use std::path::{Path, PathBuf};

use crate::comments::Tokenizers;
use crate::files::{self, Files};
use crate::kinds::{Kind, classify};
use crate::patch;
use crate::rules::{Finding, allowed, comment, prose, unknown, untokenizable};

fn check(root: &Path, tokenizers: &Tokenizers, files: &Files, path: &str) -> Result<Vec<Finding>, String> {
    let bytes = files.read(path)?;
    Ok(match classify(path, &bytes) {
        Kind::Binary | Kind::Generated | Kind::PublicProse => Vec::new(),
        Kind::Prose => vec![prose(path)],
        Kind::Unknown => vec![unknown(path)],
        Kind::Patch => patch::lint(root, tokenizers, &files.read("package.json")?, path, &String::from_utf8_lossy(&bytes)),
        Kind::Code(language) => {
            let Ok(source) = String::from_utf8(bytes) else {
                return Ok(vec![untokenizable(path, "not UTF-8")]);
            };
            match tokenizers.comments(language, &source) {
                Err(error) => vec![untokenizable(path, &error)],
                Ok(comments) => comments
                    .iter()
                    .filter(|range| !allowed(language, &source, range))
                    .map(|range| comment(path, language, &source, range))
                    .collect(),
            }
        }
    })
}

fn wanted(root: &Path, args: &[String]) -> Result<Vec<String>, String> {
    let here = std::env::current_dir().map_err(|error| error.to_string())?;
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    args.iter()
        .map(|arg| {
            let full: PathBuf = here.join(arg);
            let full = full.canonicalize().unwrap_or(full);
            let relative = full.strip_prefix(&root).map_err(|_| format!("{arg} is not in {}", root.display()))?;
            Ok(relative.to_string_lossy().into_owned())
        })
        .collect()
}

pub fn run(args: &[String]) -> Result<bool, String> {
    let (rev, paths): (Option<&str>, &[String]) = match args {
        [flag, rev, rest @ ..] if flag == "--rev" => (Some(rev), rest),
        [flag] if flag == "--rev" => return Err("--rev needs a commit".to_owned()),
        rest => (None, rest),
    };
    let root = files::root()?;
    let files = match rev {
        Some(rev) => files::revision(&root, rev)?,
        None => files::worktree(&root)?,
    };
    let wanted = wanted(&root, paths)?;
    let selected: Vec<&String> = files
        .paths()
        .iter()
        .filter(|path| wanted.is_empty() || wanted.iter().any(|want| want.is_empty() || *path == want || path.starts_with(&format!("{want}/"))))
        .collect();
    let tokenizers = Tokenizers::new();
    let mut findings = Vec::new();
    for path in &selected {
        findings.extend(check(&root, &tokenizers, &files, path)?);
    }
    findings.sort();
    for finding in &findings {
        println!("{finding}");
    }
    let place = rev.map(|rev| format!(" in {}", &rev[..rev.len().min(12)])).unwrap_or_default();
    match findings.len() {
        0 => eprintln!("lint: {} files clean{place}", selected.len()),
        count => eprintln!("lint: {count} problems{place}"),
    }
    Ok(findings.is_empty())
}
