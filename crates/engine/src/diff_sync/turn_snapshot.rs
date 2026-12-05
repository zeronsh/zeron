use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use super::{MAX_PATH_ARGUMENT_BYTES, capture_git, path_argument, path_batches};
use crate::EngineError;
use crate::repos::Repos;

const STORE_DIR: &str = "turn-snapshots";
const MAX_UNTRACKED_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_UNTRACKED_FILES: usize = 10_000;
const MAX_UNTRACKED_BYTES: u64 = 256 * 1024 * 1024;
const MAX_UNTRACKED_LISTING_BYTES: usize = 8 * 1024 * 1024;
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(120);

#[cfg(windows)]
const ALTERNATES_SEPARATOR: char = ';';
#[cfg(not(windows))]
const ALTERNATES_SEPARATOR: char = ':';

#[derive(Debug, Clone)]
pub struct TreeSnapshot {
    tree: String,
    store: Arc<ObjectStore>,
    skipped: Arc<Vec<Vec<u8>>>,
}

impl TreeSnapshot {
    pub fn tree(&self) -> &str {
        &self.tree
    }

    pub(super) fn apply_to(&self, cmd: &mut tokio::process::Command) {
        self.store.apply_to(cmd);
    }
}

#[derive(Debug)]
struct ObjectStore {
    dir: PathBuf,
    alternates: OsString,
    _base: Option<Arc<ObjectStore>>,
}

impl ObjectStore {
    async fn create(
        repos: &Repos,
        root: &Path,
        base: Option<&Arc<ObjectStore>>,
    ) -> Result<Self, EngineError> {
        let alternates = match base {
            Some(base) => {
                let mut value = alternates_value(&[&base.objects_dir()]);
                value.push(ALTERNATES_SEPARATOR.to_string());
                value.push(&base.alternates);
                value
            }
            None => {
                let listed = capture_git(
                    root,
                    &[
                        "rev-parse",
                        "--path-format=absolute",
                        "--git-path",
                        "objects",
                    ],
                    16 * 1024,
                )
                .await?;
                let mut path = listed.stdout.as_slice();
                while let Some(rest) = path
                    .strip_suffix(b"\n")
                    .or_else(|| path.strip_suffix(b"\r"))
                {
                    path = rest;
                }
                if path.is_empty() {
                    return Err(EngineError::Other("git object directory unknown".into()));
                }
                let mut value = alternates_value(&[Path::new(&path_argument(path))]);
                if let Some(inherited) = std::env::var_os("GIT_ALTERNATE_OBJECT_DIRECTORIES")
                    .filter(|inherited| !inherited.is_empty())
                {
                    value.push(ALTERNATES_SEPARATOR.to_string());
                    value.push(inherited);
                }
                value
            }
        };
        let dir = std::path::absolute(store_root(repos.data_dir()))
            .map_err(|error| EngineError::Other(format!("turn snapshot store: {error}")))?
            .join(uuid::Uuid::new_v4().to_string());
        let objects = dir.join("objects");
        tokio::fs::create_dir_all(&objects)
            .await
            .map_err(|error| EngineError::Other(format!("turn snapshot store: {error}")))?;
        Ok(Self {
            dir,
            alternates,
            _base: base.cloned(),
        })
    }

    fn objects_dir(&self) -> PathBuf {
        self.dir.join("objects")
    }

    fn apply_to(&self, cmd: &mut tokio::process::Command) {
        cmd.env("GIT_OBJECT_DIRECTORY", self.objects_dir());
        cmd.env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &self.alternates);
    }
}

impl Drop for ObjectStore {
    fn drop(&mut self) {
        let dir = std::mem::take(&mut self.dir);
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(move || {
                    let _ = std::fs::remove_dir_all(dir);
                });
            }
            Err(_) => {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }
}

fn alternates_value(dirs: &[&Path]) -> OsString {
    let mut value = OsString::new();
    for (index, dir) in dirs.iter().enumerate() {
        if index > 0 {
            value.push(ALTERNATES_SEPARATOR.to_string());
        }
        match dir.to_str() {
            Some(text) if text.contains(ALTERNATES_SEPARATOR) || text.starts_with('"') => {
                value.push("\"");
                value.push(text.replace('\\', "\\\\").replace('"', "\\\""));
                value.push("\"");
            }
            _ => value.push(dir.as_os_str()),
        }
    }
    value
}

fn store_root(data_dir: &Path) -> PathBuf {
    data_dir.join(STORE_DIR).join(run_id())
}

fn run_id() -> &'static str {
    static RUN_ID: OnceLock<String> = OnceLock::new();
    RUN_ID.get_or_init(|| {
        format!(
            "{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        )
    })
}

pub(super) fn sweep_stale_stores(data_dir: &Path) {
    let parent = data_dir.join(STORE_DIR);
    tokio::task::spawn_blocking(move || remove_other_runs(&parent, OsStr::new(run_id())));
}

fn remove_other_runs(parent: &Path, current: &OsStr) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name() == current {
            continue;
        }
        let path = entry.path();
        if std::fs::remove_dir_all(&path).is_err() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub async fn snapshot_tree(repos: &Repos, root: &Path) -> Result<TreeSnapshot, EngineError> {
    snapshot_tree_onto(repos, root, None).await
}

pub(super) async fn snapshot_tree_onto(
    repos: &Repos,
    root: &Path,
    base: Option<&TreeSnapshot>,
) -> Result<TreeSnapshot, EngineError> {
    let snapshot = Box::pin(write_snapshot(repos, root, base));
    match tokio::time::timeout(SNAPSHOT_TIMEOUT, snapshot).await {
        Ok(result) => result,
        Err(_) => Err(EngineError::Other(format!(
            "turn snapshot timed out after {}s",
            SNAPSHOT_TIMEOUT.as_secs()
        ))),
    }
}

async fn write_snapshot(
    repos: &Repos,
    root: &Path,
    base: Option<&TreeSnapshot>,
) -> Result<TreeSnapshot, EngineError> {
    let store = Arc::new(ObjectStore::create(repos, root, base.map(|base| &base.store)).await?);
    let mut skipped = untracked_to_skip(root).await?;
    let index = store.dir.join("index");
    if let Some(base) = base {
        let read = snapshot_git(root, &store, &index, &["read-tree", base.tree()], None)
            .await
            .map_err(|e| EngineError::Other(format!("git read-tree failed: {e}")))?;
        if !read.status.success() {
            return Err(EngineError::Other(format!(
                "git read-tree: {}",
                String::from_utf8_lossy(&read.stderr).trim()
            )));
        }
        let known: std::collections::HashSet<&[u8]> = skipped.iter().map(Vec::as_slice).collect();
        let inherited: Vec<Vec<u8>> = base
            .skipped
            .iter()
            .filter(|path| !known.contains(path.as_slice()))
            .cloned()
            .collect();
        skipped.extend(inherited);
    }
    let mut pathspecs = b".\0".to_vec();
    for path in &skipped {
        pathspecs.extend_from_slice(b":(top,exclude,literal)");
        pathspecs.extend_from_slice(path);
        pathspecs.push(0);
    }
    let added = snapshot_git(
        root,
        &store,
        &index,
        &[
            "add",
            "-A",
            "--ignore-errors",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ],
        Some(pathspecs),
    )
    .await
    .map_err(|e| EngineError::Other(format!("git add failed: {e}")))?;
    if !added.status.success() {
        return Err(EngineError::Other(format!(
            "git add: {}",
            String::from_utf8_lossy(&added.stderr).trim()
        )));
    }
    let written = snapshot_git(root, &store, &index, &["write-tree"], None)
        .await
        .map_err(|e| EngineError::Other(format!("git write-tree failed: {e}")));
    let _ = tokio::fs::remove_file(&index).await;
    let written = written?;
    if !written.status.success() {
        return Err(EngineError::Other(format!(
            "git write-tree: {}",
            String::from_utf8_lossy(&written.stderr).trim()
        )));
    }
    Ok(TreeSnapshot {
        tree: String::from_utf8_lossy(&written.stdout).trim().to_string(),
        store,
        skipped: Arc::new(skipped),
    })
}

async fn snapshot_git(
    root: &Path,
    store: &ObjectStore,
    index: &Path,
    args: &[&str],
    stdin: Option<Vec<u8>>,
) -> std::io::Result<std::process::Output> {
    let mut cmd = tokio::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.as_std_mut().creation_flags(0x08000000);
    }
    cmd.arg("-C").arg(root).args(args);
    cmd.env("GIT_INDEX_FILE", index);
    store.apply_to(&mut cmd);
    cmd.stdin(if stdin.is_some() {
        std::process::Stdio::piped()
    } else {
        std::process::Stdio::null()
    });
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    cmd.kill_on_drop(true);
    let mut child = cmd.spawn()?;
    let _tree = crate::git_tree::GitTree::adopt(&child);
    if let Some(input) = stdin
        && let Some(mut pipe) = child.stdin.take()
    {
        pipe.write_all(&input).await?;
        pipe.shutdown().await?;
    }
    child.wait_with_output().await
}

async fn untracked_to_skip(root: &Path) -> Result<Vec<Vec<u8>>, EngineError> {
    let listing = capture_git(
        root,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
        MAX_UNTRACKED_LISTING_BYTES,
    )
    .await?;
    if listing.truncated {
        return Err(EngineError::Other(
            "too many untracked paths to snapshot".into(),
        ));
    }
    let units = split_nul(&listing.stdout);
    if units.is_empty() {
        return Ok(Vec::new());
    }

    let cancel = CancellationToken::new();
    let _stop_walk = cancel.clone().drop_guard();
    let walk_root = root.to_path_buf();
    let walk_units = units.clone();
    let (mut skipped, dirs, files) =
        tokio::task::spawn_blocking(move || triage_units(&walk_root, walk_units, &cancel))
            .await
            .map_err(|error| EngineError::Other(format!("untracked walk: {error}")))?;

    let mut measured: Vec<Unit> = files
        .into_iter()
        .map(|path| Unit {
            files: vec![path.clone()],
            path,
        })
        .collect();
    let dir_units: std::collections::HashMap<Vec<u8>, usize> = dirs
        .iter()
        .enumerate()
        .map(|(index, dir)| (dir.clone(), measured.len() + index))
        .collect();
    measured.extend(dirs.iter().map(|dir| Unit {
        path: dir.clone(),
        files: Vec::new(),
    }));
    for batch in path_batches(&dirs, MAX_PATH_ARGUMENT_BYTES) {
        let mut args: Vec<OsString> = [
            "--literal-pathspecs",
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        args.extend(batch.iter().map(|dir| path_argument(dir)));
        let listed = capture_git(root, &args, MAX_UNTRACKED_LISTING_BYTES).await?;
        if listed.truncated {
            skipped.extend(dirs);
            return Ok(skipped);
        }
        for file in split_nul(&listed.stdout) {
            let owner = file
                .iter()
                .enumerate()
                .filter(|(_, byte)| **byte == b'/')
                .find_map(|(end, _)| dir_units.get(&file[..=end]));
            if let Some(&owner) = owner {
                measured[owner].files.push(file);
            }
        }
    }

    let stat_root = root.to_path_buf();
    let (oversized, excess) = tokio::task::spawn_blocking(move || fit_units(&stat_root, measured))
        .await
        .map_err(|error| EngineError::Other(format!("untracked stat: {error}")))?;
    skipped.extend(oversized);
    skipped.extend(excess);
    Ok(skipped)
}

struct Unit {
    path: Vec<u8>,
    files: Vec<Vec<u8>>,
}

fn split_nul(bytes: &[u8]) -> Vec<Vec<u8>> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

#[allow(clippy::type_complexity)]
fn triage_units(
    root: &Path,
    units: Vec<Vec<u8>>,
    cancel: &CancellationToken,
) -> (Vec<Vec<u8>>, Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut skipped = Vec::new();
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for unit in units {
        if cancel.is_cancelled() {
            break;
        }
        if !unit.ends_with(b"/") {
            files.push(unit);
        } else if dir_exceeds_budget(&root.join(path_argument(&unit))) {
            skipped.push(unit);
        } else {
            dirs.push(unit);
        }
    }
    (skipped, dirs, files)
}

fn dir_exceeds_budget(dir: &Path) -> bool {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let walk = ignore::WalkBuilder::new(dir)
        .hidden(false)
        .ignore(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();
    for entry in walk.flatten() {
        let Some(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            continue;
        }
        files += 1;
        if kind.is_file()
            && let Ok(metadata) = entry.metadata()
            && metadata.len() <= MAX_UNTRACKED_FILE_BYTES
        {
            bytes += metadata.len();
        }
        if files > MAX_UNTRACKED_FILES || bytes > MAX_UNTRACKED_BYTES {
            return true;
        }
    }
    false
}

fn fit_units(root: &Path, units: Vec<Unit>) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut oversized = Vec::new();
    let mut costs = Vec::with_capacity(units.len());
    for unit in units {
        let (mut files, mut bytes) = (0usize, 0u64);
        for file in unit.files {
            let Ok(metadata) = std::fs::symlink_metadata(root.join(path_argument(&file))) else {
                continue;
            };
            if metadata.is_file() && metadata.len() > MAX_UNTRACKED_FILE_BYTES {
                oversized.push(file);
                continue;
            }
            files += 1;
            if metadata.is_file() {
                bytes += metadata.len();
            }
        }
        costs.push((unit.path, files, bytes));
    }
    let mut files: usize = costs.iter().map(|(_, files, _)| files).sum();
    let mut bytes: u64 = costs.iter().map(|(_, _, bytes)| bytes).sum();
    let mut excess = Vec::new();
    if files <= MAX_UNTRACKED_FILES && bytes <= MAX_UNTRACKED_BYTES {
        return (oversized, excess);
    }
    let weight = |unit_files: usize, unit_bytes: u64| {
        (unit_files as f64 / MAX_UNTRACKED_FILES as f64)
            .max(unit_bytes as f64 / MAX_UNTRACKED_BYTES as f64)
    };
    costs.sort_by(|a, b| weight(b.1, b.2).total_cmp(&weight(a.1, a.2)));
    for (path, unit_files, unit_bytes) in costs {
        if files <= MAX_UNTRACKED_FILES && bytes <= MAX_UNTRACKED_BYTES {
            break;
        }
        files -= unit_files;
        bytes -= unit_bytes;
        if unit_files > 0 || unit_bytes > 0 {
            excess.push(path);
        }
    }
    (oversized, excess)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    use super::{
        MAX_UNTRACKED_BYTES, MAX_UNTRACKED_FILE_BYTES, MAX_UNTRACKED_FILES, STORE_DIR,
        TreeSnapshot, alternates_value, remove_other_runs, run_id, snapshot_tree,
    };
    use crate::repos::Repos;

    async fn git(cwd: &Path, args: &[&str]) {
        let output = tokio::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@test")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@test")
            .output()
            .await
            .expect("git spawns");
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    async fn fixture(tmp: &Path) -> (PathBuf, Repos, PathBuf) {
        let root = tmp.join("repo");
        std::fs::create_dir_all(&root).expect("repo dir");
        git(&root, &["init", "-b", "main"]).await;
        std::fs::write(root.join("a.txt"), "one\ntwo\n").expect("write a.txt");
        git(&root, &["add", "."]).await;
        git(&root, &["commit", "-m", "initial"]).await;
        let data_dir = tmp.join("data");
        let repos =
            Repos::with_worktrees_root(&data_dir, "device-test", data_dir.join("worktrees"));
        (root, repos, data_dir)
    }

    fn checkout_objects(root: &Path) -> BTreeSet<PathBuf> {
        fn collect(dir: &Path, base: &Path, out: &mut BTreeSet<PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("read objects dir").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect(&path, base, out);
                } else {
                    out.insert(path.strip_prefix(base).expect("under base").to_path_buf());
                }
            }
        }
        let objects = root.join(".git").join("objects");
        let mut out = BTreeSet::new();
        collect(&objects, &objects, &mut out);
        out
    }

    async fn tree_paths(root: &Path, snapshot: &TreeSnapshot) -> BTreeSet<String> {
        let mut cmd = tokio::process::Command::new("git");
        cmd.arg("-C")
            .arg(root)
            .args(["ls-tree", "-r", "--name-only", "-z", snapshot.tree()]);
        snapshot.apply_to(&mut cmd);
        let output = cmd.output().await.expect("git ls-tree spawns");
        assert!(
            output.status.success(),
            "ls-tree failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .map(|path| String::from_utf8_lossy(path).into_owned())
            .collect()
    }

    fn many_files(dir: &Path, count: usize) {
        std::fs::create_dir_all(dir).expect("dir");
        for i in 0..count {
            std::fs::write(dir.join(format!("f{i}.txt")), "x").expect("file");
        }
    }

    fn sized_file(path: &Path, len: u64) {
        std::fs::File::create(path)
            .and_then(|file| file.set_len(len))
            .expect("sized file");
    }

    fn store_dirs(data_dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(data_dir.join(STORE_DIR).join(run_id()))
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn snapshot_writes_nothing_into_the_checkout_object_database() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (root, repos, data_dir) = fixture(tmp.path()).await;
        std::fs::write(root.join("a.txt"), "one\ntwo\nedited\n").expect("edit a.txt");
        std::fs::create_dir_all(root.join("build")).expect("build dir");
        std::fs::write(root.join("build/out.bin"), vec![7u8; 64 * 1024]).expect("out.bin");
        let before = checkout_objects(&root);

        let turn = snapshot_tree(&repos, &root).await.expect("snapshot");
        std::fs::write(root.join("later.txt"), "after the snapshot\n").expect("later.txt");
        let diff = crate::diff_sync::capture_turn_diff(&repos, &root, &turn)
            .await
            .expect("turn diff");

        assert_eq!(
            checkout_objects(&root),
            before,
            "snapshot objects leaked into the checkout's object database"
        );
        assert_eq!(
            tree_paths(&root, &turn).await,
            BTreeSet::from(["a.txt".to_string(), "build/out.bin".to_string()])
        );
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.files[0].path, "later.txt");
        let plain = tokio::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["cat-file", "-e", turn.tree()])
            .output()
            .await
            .expect("git cat-file spawns");
        assert!(!plain.status.success());

        assert_eq!(store_dirs(&data_dir).len(), 1);
        drop(turn);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !store_dirs(&data_dir).is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "snapshot store was not deleted: {:?}",
                store_dirs(&data_dir)
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn oversized_untracked_files_are_left_out() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (root, repos, _data_dir) = fixture(tmp.path()).await;
        std::fs::write(root.join("notes.txt"), "small\n").expect("notes.txt");
        sized_file(&root.join("dump.bin"), MAX_UNTRACKED_FILE_BYTES + 1);
        std::fs::create_dir_all(root.join("assets")).expect("assets dir");
        std::fs::write(root.join("assets/logo.svg"), "<svg/>\n").expect("logo.svg");
        sized_file(&root.join("assets/video.mov"), MAX_UNTRACKED_FILE_BYTES + 1);

        let snapshot = snapshot_tree(&repos, &root).await.expect("snapshot");
        assert_eq!(
            tree_paths(&root, &snapshot).await,
            BTreeSet::from([
                "a.txt".to_string(),
                "assets/logo.svg".to_string(),
                "notes.txt".to_string(),
            ])
        );
    }

    #[tokio::test]
    async fn untracked_directory_over_budget_is_left_out_whole() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (root, repos, _data_dir) = fixture(tmp.path()).await;
        std::fs::write(root.join("a.txt"), "one\ntwo\nedited\n").expect("edit a.txt");
        std::fs::write(root.join("notes.txt"), "small\n").expect("notes.txt");
        std::fs::create_dir_all(root.join("target-app/debug")).expect("build dir");
        for i in 0..=MAX_UNTRACKED_BYTES / MAX_UNTRACKED_FILE_BYTES {
            sized_file(
                &root.join(format!("target-app/debug/lib{i}.rlib")),
                MAX_UNTRACKED_FILE_BYTES,
            );
        }

        let snapshot = snapshot_tree(&repos, &root).await.expect("snapshot");
        assert_eq!(
            tree_paths(&root, &snapshot).await,
            BTreeSet::from(["a.txt".to_string(), "notes.txt".to_string()])
        );
        sized_file(
            &root.join("target-app/debug/late.rlib"),
            MAX_UNTRACKED_FILE_BYTES,
        );
        let diff = crate::diff_sync::capture_turn_diff(&repos, &root, &snapshot)
            .await
            .expect("turn diff");
        assert!(diff.files.is_empty(), "unexpected: {:?}", diff.files);
    }

    #[tokio::test]
    async fn untracked_over_budget_leaves_out_the_largest_units_first() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (root, repos, _data_dir) = fixture(tmp.path()).await;
        std::fs::write(root.join("a.txt"), "one\ntwo\nedited\n").expect("edit a.txt");
        std::fs::create_dir_all(root.join("docs")).expect("docs dir");
        std::fs::write(root.join("docs/readme.md"), "small\n").expect("readme.md");
        let captures = MAX_UNTRACKED_BYTES / MAX_UNTRACKED_FILE_BYTES + 1;
        for i in 0..captures {
            sized_file(
                &root.join(format!("capture-{i}.raw")),
                MAX_UNTRACKED_FILE_BYTES,
            );
        }

        let snapshot = snapshot_tree(&repos, &root).await.expect("snapshot");
        let paths = tree_paths(&root, &snapshot).await;
        assert!(paths.contains("a.txt"));
        assert!(
            paths.contains("docs/readme.md"),
            "small files stay: {paths:?}"
        );
        let kept = paths
            .iter()
            .filter(|path| path.starts_with("capture-"))
            .count();
        assert_eq!(kept as u64, captures - 2, "only the excess is left out");
        let mut cmd = tokio::process::Command::new("git");
        cmd.arg("-C")
            .arg(&root)
            .args(["cat-file", "blob", &format!("{}:a.txt", snapshot.tree())]);
        snapshot.apply_to(&mut cmd);
        let output = cmd.output().await.expect("git cat-file spawns");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "one\ntwo\nedited\n"
        );
    }

    #[tokio::test]
    async fn new_files_show_when_untracked_directories_overrun_the_budget() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (root, repos, _data_dir) = fixture(tmp.path()).await;
        let per_dir = MAX_UNTRACKED_FILES * 2 / 5;
        for (dir, count) in [("a", per_dir + 2), ("b", per_dir + 1), ("c", per_dir)] {
            many_files(&root.join(dir), count);
        }
        let turn = snapshot_tree(&repos, &root).await.expect("turn snapshot");
        std::fs::write(root.join("new.rs"), "fn main() {}\n").expect("new.rs");

        let diff = crate::diff_sync::capture_turn_diff(&repos, &root, &turn)
            .await
            .expect("turn diff");
        let paths: Vec<&str> = diff.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["new.rs"]);
    }

    #[tokio::test]
    async fn a_directory_crossing_the_budget_mid_turn_is_not_a_mass_change() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (root, repos, _data_dir) = fixture(tmp.path()).await;
        let gen_dir = root.join("gen");

        many_files(&gen_dir, MAX_UNTRACKED_FILES);
        let turn = snapshot_tree(&repos, &root).await.expect("turn snapshot");
        std::fs::write(gen_dir.join("extra.txt"), "x").expect("extra");
        std::fs::write(root.join("a.txt"), "one\ntwo\nthree\n").expect("edit a.txt");
        let diff = crate::diff_sync::capture_turn_diff(&repos, &root, &turn)
            .await
            .expect("turn diff");
        let paths: Vec<&str> = diff.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["a.txt"], "grew past the budget");

        let turn = snapshot_tree(&repos, &root).await.expect("turn snapshot");
        std::fs::remove_file(gen_dir.join("extra.txt")).expect("remove extra");
        std::fs::remove_file(gen_dir.join("f0.txt")).expect("remove f0");
        let diff = crate::diff_sync::capture_turn_diff(&repos, &root, &turn)
            .await
            .expect("turn diff");
        assert!(
            diff.files.is_empty(),
            "shrank under the budget: {:?}",
            diff.files.len()
        );
    }

    #[tokio::test]
    async fn turn_start_text_is_read_from_the_snapshot_store() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (root, repos, _data_dir) = fixture(tmp.path()).await;
        std::fs::write(root.join("pre.txt"), "before the turn\n").expect("pre.txt");
        let turn = snapshot_tree(&repos, &root).await.expect("snapshot");
        std::fs::write(root.join("pre.txt"), "before the turn\nedited in turn\n")
            .expect("edit pre.txt");

        let diff = crate::diff_sync::capture_turn_diff(&repos, &root, &turn)
            .await
            .expect("turn diff");
        let file = diff
            .files
            .iter()
            .find(|file| file.path == "pre.txt")
            .expect("pre.txt summary");
        let pair =
            crate::diff_sync::read_diff_file_text_at(&root, turn.tree(), Some(&turn), None, file)
                .await
                .expect("file text");
        assert_eq!(pair.old_text.as_deref(), Some("before the turn\n"));
        assert_eq!(
            pair.new_text.as_deref(),
            Some("before the turn\nedited in turn\n")
        );
    }

    #[tokio::test]
    async fn repository_without_commits_or_files_snapshots_to_the_empty_tree() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(&root).expect("repo dir");
        git(&root, &["init", "-b", "main"]).await;
        let data_dir = tmp.path().join("data");
        let repos =
            Repos::with_worktrees_root(&data_dir, "device-test", data_dir.join("worktrees"));

        let snapshot = snapshot_tree(&repos, &root).await.expect("snapshot");
        assert_eq!(snapshot.tree(), crate::diff_sync::EMPTY_TREE_SHA);
    }

    #[tokio::test]
    async fn linked_worktree_snapshot_borrows_the_shared_object_database() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (root, repos, _data_dir) = fixture(tmp.path()).await;
        let linked = tmp.path().join("linked");
        git(
            &root,
            &["worktree", "add", "-b", "side", &linked.to_string_lossy()],
        )
        .await;
        let before = checkout_objects(&root);

        let turn = snapshot_tree(&repos, &linked).await.expect("snapshot");
        std::fs::write(linked.join("a.txt"), "one\ntwo\nedited in turn\n").expect("edit a.txt");
        let diff = crate::diff_sync::capture_turn_diff(&repos, &linked, &turn)
            .await
            .expect("turn diff");
        assert_eq!(diff.files.len(), 1);
        let pair = crate::diff_sync::read_diff_file_text_at(
            &linked,
            turn.tree(),
            Some(&turn),
            None,
            &diff.files[0],
        )
        .await
        .expect("file text");
        assert_eq!(pair.old_text.as_deref(), Some("one\ntwo\n"));
        assert_eq!(checkout_objects(&root), before);
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn snapshot_works_from_a_data_dir_containing_the_list_separator() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (root, _repos, _data_dir) = fixture(tmp.path()).await;
        let data_dir = tmp.path().join("da:ta");
        let repos =
            Repos::with_worktrees_root(&data_dir, "device-test", data_dir.join("worktrees"));
        std::fs::write(root.join("pre.txt"), "before the turn\n").expect("pre.txt");
        let turn = snapshot_tree(&repos, &root).await.expect("snapshot");
        std::fs::write(root.join("pre.txt"), "before the turn\nedited in turn\n")
            .expect("edit pre.txt");

        let diff = crate::diff_sync::capture_turn_diff(&repos, &root, &turn)
            .await
            .expect("turn diff");
        assert!(diff.patch.contains("+edited in turn"));
        assert!(!diff.patch.contains("+before the turn"));
    }

    #[test]
    fn stale_run_stores_are_removed_and_the_current_run_is_kept() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let parent = tmp.path().join(STORE_DIR);
        let stale = parent.join("4242-1700000000000000").join("snapshot");
        let current = parent.join(run_id()).join("snapshot");
        std::fs::create_dir_all(stale.join("objects")).expect("stale store");
        std::fs::write(stale.join("objects").join("blob"), "left behind").expect("stale blob");
        std::fs::create_dir_all(current.join("objects")).expect("current store");

        remove_other_runs(&parent, std::ffi::OsStr::new(run_id()));
        assert!(!parent.join("4242-1700000000000000").exists());
        assert!(current.join("objects").is_dir());
        remove_other_runs(&tmp.path().join("missing"), std::ffi::OsStr::new(run_id()));
    }

    #[cfg(not(windows))]
    #[test]
    fn alternates_quote_a_directory_containing_the_separator() {
        let plain = Path::new("/repo/.git/objects");
        let colon = Path::new("/data:dir/say \"hi\"/objects");
        assert_eq!(
            alternates_value(&[colon, plain]),
            std::ffi::OsString::from("\"/data:dir/say \\\"hi\\\"/objects\":/repo/.git/objects")
        );
    }
}
