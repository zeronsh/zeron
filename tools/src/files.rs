use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub enum Files {
    Worktree { root: PathBuf, paths: Vec<String> },
    Revision { paths: Vec<String>, contents: HashMap<String, Vec<u8>> },
}

pub fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let ran = Command::new("git").args(args).current_dir(root).output().map_err(|error| format!("git: {error}"))?;
    if !ran.status.success() {
        return Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&ran.stderr).trim()));
    }
    Ok(ran.stdout)
}

fn nul_separated(out: &[u8]) -> Vec<String> {
    out.split(|byte| *byte == 0).filter(|entry| !entry.is_empty()).map(|entry| String::from_utf8_lossy(entry).into_owned()).collect()
}

pub fn root() -> Result<PathBuf, String> {
    let out = git(Path::new("."), &["rev-parse", "--show-toplevel"])?;
    Ok(PathBuf::from(String::from_utf8_lossy(&out).trim()))
}

pub fn worktree(root: &Path) -> Result<Files, String> {
    let mut paths: Vec<String> = nul_separated(&git(root, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"])?)
        .into_iter()
        .filter(|path| root.join(path).symlink_metadata().is_ok_and(|metadata| metadata.is_file()))
        .collect();
    paths.sort();
    paths.dedup();
    Ok(Files::Worktree { root: root.to_owned(), paths })
}

fn blobs(root: &Path, objects: Vec<String>) -> Result<Vec<Vec<u8>>, String> {
    let mut child = Command::new("git")
        .args(["cat-file", "--batch"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| format!("git cat-file: {error}"))?;
    let mut stdin = child.stdin.take().ok_or("git cat-file took no input")?;
    let count = objects.len();
    let writer = std::thread::spawn(move || stdin.write_all(objects.iter().map(|object| format!("{object}\n")).collect::<String>().as_bytes()));
    let mut out = Vec::new();
    child.stdout.take().ok_or("git cat-file gave no output")?.read_to_end(&mut out).map_err(|error| error.to_string())?;
    writer.join().map_err(|_| "writing to git cat-file panicked")?.map_err(|error| error.to_string())?;
    if !child.wait().map_err(|error| error.to_string())?.success() {
        return Err("git cat-file failed".to_owned());
    }
    let mut contents = Vec::with_capacity(count);
    let mut at = 0;
    for _ in 0..count {
        let end = at + out[at..].iter().position(|byte| *byte == b'\n').ok_or("git cat-file ended early")?;
        let header = String::from_utf8_lossy(&out[at..end]);
        let size: usize = header.split(' ').nth(2).and_then(|size| size.parse().ok()).ok_or_else(|| format!("git cat-file: {header}"))?;
        contents.push(out[end + 1..end + 1 + size].to_vec());
        at = end + 1 + size + 1;
    }
    Ok(contents)
}

pub fn revision(root: &Path, rev: &str) -> Result<Files, String> {
    let mut objects = Vec::new();
    let mut paths = Vec::new();
    for entry in nul_separated(&git(root, &["ls-tree", "-r", "-z", "--full-tree", rev])?) {
        let (meta, path) = entry.split_once('\t').ok_or_else(|| format!("git ls-tree: {entry}"))?;
        let fields: Vec<&str> = meta.split(' ').collect();
        match fields.as_slice() {
            ["120000", "blob", _] => {}
            [_, "blob", object] => {
                objects.push((*object).to_owned());
                paths.push(path.to_owned());
            }
            _ => return Err(format!("{rev} has {path}, which lint cannot read")),
        }
    }
    let contents = paths.iter().cloned().zip(blobs(root, objects)?).collect();
    paths.sort();
    Ok(Files::Revision { paths, contents })
}

impl Files {
    pub fn paths(&self) -> &[String] {
        match self {
            Files::Worktree { paths, .. } | Files::Revision { paths, .. } => paths,
        }
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        match self {
            Files::Worktree { root, .. } => std::fs::read(root.join(path)).map_err(|error| format!("{path}: {error}")),
            Files::Revision { contents, .. } => contents.get(path).cloned().ok_or_else(|| format!("{path} is not in this revision")),
        }
    }
}
