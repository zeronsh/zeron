#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::{Value, json};
use zeron_doc::SessionCommandPayload;
use zeron_engine::commands::Commands;
use zeron_engine::project_actions::run_project_teardown_action;
use zeron_engine::{EngineCore, HarnessRegistry};
use zeron_harness::{Harness, HarnessError, RunControls};
use zeron_proto::{
    AgentEvent, HarnessId, Model, ProjectAction, ProjectActionIcon, ReasoningLevel, RunRequest,
    SteeringMode, WorktreeTeardownReason,
};
use zeron_rpc::{RpcClient, methods};

const SPACE: &str = "space-teardown";

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// The user's shell runs an action; these tests' scripts are for sh, whatever shell that is.
fn sh(script: &str) -> String {
    format!("sh -c '{}'", script.replace('\'', "'\\''"))
}

struct NeverDone;

#[async_trait]
impl Harness for NeverDone {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Never done"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let started = AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: request.cwd,
            session_id: "never-done".into(),
            assistant_message_id: "a-1".into(),
        };
        Ok(futures::stream::iter([Ok(started)])
            .chain(futures::stream::pending())
            .boxed())
    }
}

fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "user.email", "t@example.com"]);
    git(dir, &["config", "user.name", "Test"]);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-m", "init"]);
}

struct Rig {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    core: EngineCore,
    client: RpcClient,
}

impl Rig {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let repo = root.join("repo");
        init_repo(&repo);
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(NeverDone));
        let core = EngineCore::assemble(
            &root.join("data"),
            Arc::new(registry),
            HarnessId::Mock,
            None,
        )
        .expect("engine core assembles");
        core.workspace
            .create_space(SPACE, &core.device_id, &repo.to_string_lossy(), None, true)
            .unwrap();
        let client = zeron_rpc::memory_client(core.rpc_service());
        client
            .call(
                methods::SET_WORKTREE_SETTINGS,
                json!({ "useCustomDirectory": true, "customDirectory": root.join("worktrees") }),
            )
            .await
            .expect("worktrees stay in the temp folder");
        Self {
            _tmp: tmp,
            root,
            repo,
            core,
            client,
        }
    }

    async fn teardown(&self, command: &str) {
        self.client
            .call(
                methods::UPSERT_PROJECT_ACTION,
                json!({ "spaceId": SPACE, "action": {
                    "name": "Teardown",
                    "command": sh(command),
                    "icon": "configure",
                    "runOnWorktreeDelete": true,
                }}),
            )
            .await
            .expect("save teardown");
    }

    async fn worktree(&self) -> (PathBuf, String) {
        let made = self
            .client
            .call(
                methods::CREATE_WORKTREE,
                json!({ "repoPath": self.repo, "branch": "main" }),
            )
            .await
            .expect("create worktree");
        let path = PathBuf::from(made["path"].as_str().unwrap());
        assert!(path.starts_with(&self.root));
        (path, made["branch"].as_str().unwrap().to_owned())
    }

    async fn delete(&self, worktree: &Path) -> Result<Value, String> {
        self.delete_with(worktree, json!({ "spaceId": SPACE }))
            .await
    }

    async fn delete_with(&self, worktree: &Path, extra: Value) -> Result<Value, String> {
        let mut params = json!({ "repoPath": self.repo, "worktreePath": worktree });
        for (key, value) in extra.as_object().unwrap() {
            params[key] = value.clone();
        }
        self.client
            .call(methods::DELETE_WORKTREE, params)
            .await
            .map_err(|error| error.to_string())
    }

    fn has_branch(&self, branch: &str) -> bool {
        !git(&self.repo, &["branch", "--list", branch]).is_empty()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn teardown_runs_in_the_worktree_before_it_is_removed() {
    let rig = Rig::new().await;
    let log = rig.root.join("teardown.log");
    rig.teardown(&format!(
        "set -e\nread line || line=closed\nprintf '%s\\n' \"$PWD\" \"$ZERON_PROJECT_ROOT\" \"$ZERON_WORKTREE_PATH\" \"$ZERON_WORKTREE_BRANCH\" \"$GIT_TERMINAL_PROMPT\" \"$line\" \"$(cat README.md)\" > '{}'",
        log.display()
    ))
    .await;
    let (worktree, branch) = rig.worktree().await;
    let deleted = rig.delete(&worktree).await.expect("deleted");
    assert_eq!(deleted, json!({ "ok": true }));
    let path = worktree.display().to_string();
    assert_eq!(
        std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            &path,
            &rig.repo.display().to_string(),
            &path,
            &branch,
            "0",
            "closed",
            "hello"
        ]
    );
    assert!(!worktree.exists() && !rig.has_branch(&branch));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_teardown_keeps_everything_until_it_is_skipped() {
    let rig = Rig::new().await;
    rig.teardown("echo dropping; echo 'db is busy' >&2; exit 3")
        .await;
    let (worktree, branch) = rig.worktree().await;
    std::fs::write(worktree.join("work.txt"), "unsaved").unwrap();
    let terminal = rig
        .core
        .terminals
        .open(&worktree.to_string_lossy(), 80, 24)
        .unwrap();

    let refused = rig.delete(&worktree).await.expect("a reply, not an error");
    assert_eq!(refused["ok"], false);
    let failure = &refused["teardownFailure"];
    assert_eq!(failure["actionName"], "Teardown");
    assert_eq!(failure["reason"], "exit");
    assert_eq!(failure["exitCode"], 3);
    let output = failure["output"].as_str().unwrap();
    assert!(output.contains("dropping") && output.contains("db is busy"));
    assert!(worktree.join("work.txt").exists() && rig.has_branch(&branch));
    assert!(
        rig.core.terminals.status(&terminal.id).is_ok(),
        "a refused deletion closes no terminal"
    );

    let deleted = rig
        .delete_with(&worktree, json!({ "spaceId": SPACE, "skipTeardown": true }))
        .await
        .unwrap();
    assert_eq!(deleted["ok"], true);
    assert!(!worktree.exists() && !rig.has_branch(&branch));
    assert!(rig.core.terminals.status(&terminal.id).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_folder_and_an_older_client_run_no_teardown() {
    let rig = Rig::new().await;
    let marker = rig.root.join("ran");
    rig.teardown(&format!("touch '{}'; exit 1", marker.display()))
        .await;
    let (gone, _) = rig.worktree().await;
    std::fs::remove_dir_all(&gone).unwrap();
    assert_eq!(rig.delete(&gone).await.unwrap()["ok"], true);
    assert!(!git(&rig.repo, &["worktree", "list"]).contains(&*gone.to_string_lossy()));

    let (legacy, _) = rig.worktree().await;
    assert_eq!(
        rig.delete_with(&legacy, json!({})).await.unwrap(),
        json!({ "ok": true })
    );
    assert!(!legacy.exists() && !marker.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_unlocked_worktree_of_the_project_is_ever_deleted() {
    let rig = Rig::new().await;
    let marker = rig.root.join("ran");
    rig.teardown(&format!("touch '{}'", marker.display())).await;
    let plain = rig.root.join("plain");
    std::fs::create_dir(&plain).unwrap();
    let other = rig.root.join("other");
    init_repo(&other);
    let foreign = rig.root.join("foreign");
    git(
        &other,
        &["worktree", "add", "-b", "wt", foreign.to_str().unwrap()],
    );
    let (locked, _) = rig.worktree().await;
    git(
        &rig.repo,
        &[
            "worktree",
            "lock",
            "--reason",
            "on a usb disk",
            locked.to_str().unwrap(),
        ],
    );
    let (outer, _) = rig.worktree().await;
    let inner = outer.join("inner");
    git(
        &rig.repo,
        &["worktree", "add", "-b", "inner", inner.to_str().unwrap()],
    );
    let (own_project, _) = rig.worktree().await;
    rig.core
        .workspace
        .create_space(
            "space-in-worktree",
            &rig.core.device_id,
            &own_project.to_string_lossy(),
            None,
            true,
        )
        .unwrap();

    for (folder, why) in [
        (&rig.repo, "own checkout"),
        (&rig.root, "own checkout"),
        (&plain, "not a worktree"),
        (&other, "not a worktree"),
        (&foreign, "not a worktree"),
        (&locked, "locked"),
        (&outer, "inside this one"),
        (&own_project, "project of its own"),
    ] {
        for extra in [
            json!({ "spaceId": SPACE }),
            json!({ "spaceId": SPACE, "skipTeardown": true }),
            json!({}),
        ] {
            let error = rig.delete_with(folder, extra).await.expect_err("refused");
            assert!(error.contains(why), "{}: {error}", folder.display());
        }
        assert!(folder.exists(), "{} was touched", folder.display());
    }
    assert!(inner.join("README.md").exists() && rig.repo.join("README.md").exists());
    assert!(!marker.exists(), "a refused deletion runs no teardown");

    // The project itself lives in a linked worktree: the repository's main checkout is not its.
    let error = rig
        .client
        .call(
            methods::DELETE_WORKTREE,
            json!({ "repoPath": own_project, "worktreePath": rig.repo }),
        )
        .await
        .expect_err("refused")
        .to_string();
    assert!(error.contains("own checkout"), "{error}");
    let error = rig
        .client
        .call(
            methods::DELETE_WORKTREE,
            json!({ "repoPath": other, "worktreePath": foreign, "spaceId": SPACE }),
        )
        .await
        .expect_err("refused")
        .to_string();
    assert!(error.contains("does not match"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn work_in_progress_refuses_the_deletion_and_idle_chats_stay() {
    let rig = Rig::new().await;
    let (worktree, branch) = rig.worktree().await;
    let cwd = worktree.to_string_lossy().into_owned();
    for chat in ["chat-one", "chat-two"] {
        rig.core
            .workspace
            .create_chat(chat, Some(SPACE), None, None, None)
            .unwrap();
        rig.core.workspace.set_chat_cwd(chat, &cwd).unwrap();
    }

    let command = rig
        .core
        .commands
        .start(&cwd, "sleep 60", Some("chat-two"))
        .unwrap();
    let error = rig.delete(&worktree).await.expect_err("command running");
    assert!(error.contains("background command"), "{error}");
    rig.core.commands.stop(&command.id).await.unwrap();

    let terminal = rig.core.terminals.open(&cwd, 80, 24).unwrap();
    rig.core
        .terminals
        .write(&terminal.id, "sleep 60\r")
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        // A login shell's own startup also counts as busy, so look for the command itself.
        let ps = Command::new("ps")
            .args(["-A", "-o", "command="])
            .output()
            .unwrap();
        let started = String::from_utf8_lossy(&ps.stdout)
            .lines()
            .any(|line| line == "sleep 60");
        if started && rig.core.terminals.status(&terminal.id).unwrap().busy {
            break;
        }
        assert!(Instant::now() < deadline, "the terminal never got busy");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let error = rig
        .delete_with(&worktree, json!({ "spaceId": SPACE, "skipTeardown": true }))
        .await
        .expect_err("terminal busy");
    assert!(error.contains("terminal"), "{error}");
    assert!(worktree.exists() && rig.has_branch(&branch));
    rig.core.terminals.close(&terminal.id).unwrap();

    assert_eq!(rig.delete(&worktree).await.unwrap()["ok"], true);
    for chat in ["chat-one", "chat-two"] {
        let chat = rig.core.workspace.chat(chat).unwrap().expect("chat kept");
        assert_eq!(chat.cwd.as_deref(), Some(cwd.as_str()));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_working_agent_refuses_the_deletion_until_it_is_stopped() {
    let rig = Rig::new().await;
    let marker = rig.root.join("ran");
    rig.teardown(&format!("touch '{}'", marker.display())).await;
    let (worktree, _) = rig.worktree().await;
    let chat = "chat-working";
    rig.core
        .workspace
        .create_chat(chat, Some(SPACE), None, None, None)
        .unwrap();
    rig.core
        .workspace
        .set_chat_cwd(chat, &worktree.to_string_lossy())
        .unwrap();
    let request: RunRequest = serde_json::from_value(json!({
        "prompt": "work", "cwd": worktree, "sandbox": "workspace-write", "autoApprove": true,
    }))
    .unwrap();
    rig.core
        .doc_host
        .queue_command(
            chat,
            SessionCommandPayload::Run {
                request,
                message_id: "m-1".into(),
            },
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !rig.core.sessions.turn_in_flight(chat) {
        assert!(Instant::now() < deadline, "the turn never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for skip in [false, true] {
        let error = rig
            .delete_with(&worktree, json!({ "spaceId": SPACE, "skipTeardown": skip }))
            .await
            .expect_err("agent working");
        assert!(error.contains("session is still working"), "{error}");
    }
    assert!(worktree.exists() && !marker.exists());
    rig.core.sessions.interrupt(chat).await.unwrap();
    while rig.core.sessions.turn_in_flight(chat) {
        assert!(Instant::now() < deadline, "the turn never stopped");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(rig.delete(&worktree).await.unwrap()["ok"], true);
    assert!(marker.exists() && !worktree.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_deletion_waits_for_no_one_and_runs_nothing() {
    let rig = Rig::new().await;
    let runs = rig.root.join("runs");
    let go = rig.root.join("go");
    rig.teardown(&format!(
        "echo run >> '{}'; while [ ! -e '{}' ]; do sleep 0.05; done",
        runs.display(),
        go.display()
    ))
    .await;
    let (worktree, _) = rig.worktree().await;
    let (first, ()) = tokio::join!(rig.delete(&worktree), async {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !runs.exists() {
            assert!(Instant::now() < deadline, "teardown never started");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let error = rig.delete(&worktree).await.expect_err("already deleting");
        assert!(error.contains("already being deleted"), "{error}");
        std::fs::write(&go, "").unwrap();
    });
    assert_eq!(first.unwrap()["ok"], true);
    assert_eq!(std::fs::read_to_string(&runs).unwrap(), "run\n");
}

#[tokio::test]
async fn a_teardown_out_of_time_ends_with_all_it_started_and_one_that_cannot_run_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("survived");
    let mut action = ProjectAction {
        id: "teardown".into(),
        name: "Teardown".into(),
        command: sh(&format!(
            "echo waiting; (sleep 2; touch '{}') & sleep 30",
            marker.display()
        )),
        icon: ProjectActionIcon::Configure,
        run_on_worktree_create: false,
        run_on_worktree_delete: true,
    };
    let commands = Commands::default();
    let run = |action: ProjectAction, folder: PathBuf| {
        let commands = commands.clone();
        async move {
            run_project_teardown_action(
                &commands,
                &action,
                &folder,
                &folder,
                "zeron/x",
                Duration::from_millis(1000),
            )
            .await
        }
    };
    let failure = run(action.clone(), dir.path().into()).await.unwrap_err();
    assert_eq!(failure.reason, WorktreeTeardownReason::Timeout);
    assert_eq!(failure.exit_code, None);
    assert!(failure.output.contains("waiting"));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!marker.exists(), "a child outlived the timeout");

    action.command = "true".into();
    let failure = run(action.clone(), dir.path().join("gone"))
        .await
        .unwrap_err();
    assert_eq!(failure.reason, WorktreeTeardownReason::Error);

    action.command = sh("head -c 1000000 /dev/zero | tr '\\0' x; exit 1");
    let failure = run(action, dir.path().into()).await.unwrap_err();
    assert!(failure.output.len() < 70_000, "{}", failure.output.len());
}
