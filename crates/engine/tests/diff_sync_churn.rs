use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use zeron_engine::{CheckoutDiffSync, EngineCore, HarnessRegistry};
use zeron_proto::CheckoutDiff;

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

async fn init_dirty_repo(dir: &Path) {
    std::fs::create_dir_all(dir).expect("repo dir");
    git(dir, &["init", "-b", "main"]).await;
    std::fs::write(dir.join("a.txt"), "one\ntwo\n").expect("write a.txt");
    git(dir, &["add", "."]).await;
    git(dir, &["commit", "-m", "initial"]).await;
    std::fs::write(dir.join("a.txt"), "one\ntwo\nedited\n").expect("dirty tree");
}

fn assemble(dir: &Path) -> EngineCore {
    std::fs::create_dir_all(dir).expect("data dir");
    EngineCore::assemble(
        dir,
        Arc::new(HarnessRegistry::new()),
        zeron_proto::HarnessId::Mock,
        None,
    )
    .expect("engine assembles")
}

async fn wait_for_diff(sync: &CheckoutDiffSync) -> CheckoutDiff {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(diff) = sync.watch_diffs().borrow().first().cloned() {
            return diff;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "diff published before timeout"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn current_diffs(sync: &CheckoutDiffSync) -> Vec<CheckoutDiff> {
    sync.watch_diffs().borrow().clone()
}

async fn wait_chat_state(core: &EngineCore, chat_id: &str, present: bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let found = core
            .workspace
            .watch_chats()
            .borrow()
            .iter()
            .any(|c| c.id == chat_id);
        if found == present {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "chat watch settled before timeout"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entry_survives_transient_identity_failure() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path().join("repo");
    init_dirty_repo(&repo_dir).await;

    let core = assemble(&tmp.path().join("data"));
    core.workspace
        .create_space(
            "space-1",
            &core.device_id,
            &repo_dir.to_string_lossy(),
            None,
            true,
        )
        .expect("space row");
    core.workspace
        .create_chat("chat-1", Some("space-1"), None, None, None)
        .expect("chat row");
    wait_chat_state(&core, "chat-1", true).await;
    let _interest = core.diff_sync.retain_chat("chat-1");
    core.diff_sync.reconcile_now().await;
    let before = wait_for_diff(&core.diff_sync).await;

    let live = std::fs::metadata(&repo_dir).expect("meta").permissions();
    let mut dead = live.clone();
    dead.set_mode(0o000);
    std::fs::set_permissions(&repo_dir, dead).expect("chmod 000");

    core.diff_sync.reconcile_now().await;
    core.diff_sync.reconcile_now().await;
    core.diff_sync.repair_now().await;

    std::fs::set_permissions(&repo_dir, live).expect("chmod back");
    core.diff_sync.reconcile_now().await;

    tokio::time::sleep(Duration::from_secs(3)).await;
    let after = current_diffs(&core.diff_sync);
    assert_eq!(after.len(), 1, "diff must survive the outage");
    assert_eq!(after[0].checkout_id, before.checkout_id);
    assert_eq!(after[0].checksum, before.checksum);
    assert_eq!(
        after[0].updated_at, before.updated_at,
        "entry must not be torn down and re-captured"
    );
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_flap_keeps_entry_and_sustained_absence_removes_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path().join("repo");
    init_dirty_repo(&repo_dir).await;

    let core = assemble(&tmp.path().join("data"));
    let sync = CheckoutDiffSync::start_with_orphan_grace(
        core.repos.clone(),
        core.workspace.clone(),
        &core.device_id,
        None,
        Duration::from_millis(300),
    );
    core.workspace
        .create_space(
            "space-1",
            &core.device_id,
            &repo_dir.to_string_lossy(),
            None,
            true,
        )
        .expect("space row");
    core.workspace
        .create_chat("chat-1", Some("space-1"), None, None, None)
        .expect("chat row");
    wait_chat_state(&core, "chat-1", true).await;
    let _interest = sync.retain_chat("chat-1");
    sync.reconcile_now().await;
    let before = wait_for_diff(&sync).await;

    core.workspace.delete_chat("chat-1").expect("delete chat");
    wait_chat_state(&core, "chat-1", false).await;
    sync.reconcile_now().await;
    let during = current_diffs(&sync);
    assert_eq!(
        during.len(),
        1,
        "one pass without the chat must only mark the entry, not remove it"
    );

    core.workspace
        .create_chat("chat-1", Some("space-1"), None, None, None)
        .expect("chat row again");
    wait_chat_state(&core, "chat-1", true).await;
    sync.reconcile_now().await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let after = current_diffs(&sync);
    assert_eq!(after.len(), 1);
    assert_eq!(
        after[0].updated_at, before.updated_at,
        "flap-back must not re-capture or re-publish"
    );

    core.workspace.delete_chat("chat-1").expect("delete chat");
    wait_chat_state(&core, "chat-1", false).await;
    sync.reconcile_now().await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    sync.reconcile_now().await;
    assert!(
        current_diffs(&sync).is_empty(),
        "sustained absence must remove the entry and its diff"
    );
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_checkout_is_evicted_after_grace() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path().join("repo");
    init_dirty_repo(&repo_dir).await;

    let core = assemble(&tmp.path().join("data"));
    let sync = CheckoutDiffSync::start_with_orphan_grace(
        core.repos.clone(),
        core.workspace.clone(),
        &core.device_id,
        None,
        Duration::from_millis(300),
    );
    core.workspace
        .create_space(
            "space-1",
            &core.device_id,
            &repo_dir.to_string_lossy(),
            None,
            true,
        )
        .expect("space row");
    core.workspace
        .create_chat("chat-1", Some("space-1"), None, None, None)
        .expect("chat row");
    wait_chat_state(&core, "chat-1", true).await;
    let _interest = sync.retain_chat("chat-1");
    sync.reconcile_now().await;
    wait_for_diff(&sync).await;

    std::fs::remove_dir_all(&repo_dir).expect("remove repo");

    sync.repair_now().await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    sync.repair_now().await;
    assert!(
        current_diffs(&sync).is_empty(),
        "vanished checkout must be evicted once absence outlasts the grace"
    );
    core.shutdown().await;
}

async fn wait_chat_archived(core: &EngineCore, chat_id: &str, archived: bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let settled = core
            .workspace
            .watch_chats()
            .borrow()
            .iter()
            .any(|c| c.id == chat_id && c.archived == archived);
        if settled {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "chat archive state settled before timeout"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_watched(sync: &CheckoutDiffSync, root: &Path) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if sync
            .tracked_checkouts()
            .iter()
            .any(|(tracked, watches)| tracked == root && *watches > 0)
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "checkout watched before timeout"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unopened_chats_stay_idle_and_shared_checkout_lasts_until_last_viewer() {
    let tmp = tempfile::tempdir().unwrap();
    let core = assemble(&tmp.path().join("data"));
    let sync = CheckoutDiffSync::start_with_timings(
        core.repos.clone(),
        core.workspace.clone(),
        &core.device_id,
        None,
        Duration::from_secs(3600),
        Duration::from_millis(300),
    );
    for id in ["active", "old"] {
        let dir = tmp.path().join(id);
        init_dirty_repo(&dir).await;
        core.workspace
            .create_space(id, &core.device_id, &dir.to_string_lossy(), None, true)
            .unwrap();
        core.workspace
            .create_chat(id, Some(id), None, None, None)
            .unwrap();
        wait_chat_state(&core, id, true).await;
    }
    core.workspace
        .create_chat("second", Some("active"), None, None, None)
        .unwrap();
    wait_chat_state(&core, "second", true).await;
    sync.repair_now().await;
    assert!(
        sync.tracked_checkouts().is_empty(),
        "no viewers: no watchers or captures"
    );
    assert!(current_diffs(&sync).is_empty());
    assert_eq!(
        chat_row(&core, "old").checkout_id,
        None,
        "unopened checkout was never resolved"
    );

    let first = sync.retain_chat("active");
    let second = sync.retain_chat("second");
    let root = std::fs::canonicalize(tmp.path().join("active")).unwrap();
    wait_watched(&sync, &root).await;
    wait_for_diff(&sync).await;
    sync.repair_now().await;
    assert_eq!(
        sync.tracked_checkouts().len(),
        1,
        "only the viewed checkout is scanned"
    );
    assert_eq!(chat_row(&core, "old").checkout_id, None);

    drop(first);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        sync.tracked_checkouts().len(),
        1,
        "second chat still viewing this checkout"
    );
    drop(second);
    sync.reconcile_now().await;
    assert_eq!(
        sync.tracked_checkouts().len(),
        1,
        "brief switches retain the checkout"
    );
    eventually("last viewer releases watchers, diffs and statuses", || {
        sync.tracked_checkouts().is_empty()
            && current_diffs(&sync).is_empty()
            && sync.watch_git_statuses().borrow().is_empty()
    })
    .await;
    std::fs::write(root.join("a.txt"), "edited while closed\n").unwrap();
    sync.repair_now().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(sync.tracked_checkouts().is_empty());
    assert!(
        current_diffs(&sync).is_empty(),
        "edits and repairs cannot reactivate a closed chat"
    );

    let _reopened = sync.retain_chat("active");
    assert!(
        wait_for_diff(&sync)
            .await
            .patch
            .contains("edited while closed")
    );
    sync.shutdown().await;
    core.shutdown().await;
}

fn chat_row(core: &EngineCore, chat_id: &str) -> zeron_proto::Chat {
    core.workspace
        .watch_chats()
        .borrow()
        .iter()
        .find(|c| c.id == chat_id)
        .cloned()
        .expect("chat row")
}

async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !check() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_archived_chat_is_tracked_until_interest_lapses() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path().join("folder");
    std::fs::create_dir_all(&dir).unwrap();

    let core = assemble(&tmp.path().join("data"));
    let sync = CheckoutDiffSync::start_with_timings(
        core.repos.clone(),
        core.workspace.clone(),
        &core.device_id,
        None,
        Duration::from_secs(3600),
        Duration::from_millis(300),
    );
    core.workspace
        .create_space(
            "space-1",
            &core.device_id,
            &dir.to_string_lossy(),
            None,
            true,
        )
        .expect("space row");
    core.workspace
        .create_chat("chat-1", Some("space-1"), None, None, None)
        .expect("chat row");
    core.workspace
        .set_chat_archived("chat-1", true)
        .expect("archive");
    wait_chat_archived(&core, "chat-1", true).await;
    init_dirty_repo(&dir).await;
    let root = std::fs::canonicalize(&dir).unwrap();
    sync.repair_now().await;
    assert!(
        sync.tracked_checkouts().is_empty(),
        "archived and unopened: free"
    );
    assert_eq!(chat_row(&core, "chat-1").checkout_id, None);

    let interest = sync.retain_chat("chat-1");
    wait_watched(&sync, &root).await;
    let diff = wait_for_diff(&sync).await;
    assert_eq!(
        Path::new(&diff.cwd),
        root,
        "the open chat's live diff is published"
    );
    eventually("checkoutId stamped for the open archived chat", || {
        chat_row(&core, "chat-1").checkout_id.as_deref() == Some(diff.checkout_id.as_str())
    })
    .await;

    std::fs::write(dir.join("a.txt"), "changed while open\n").unwrap();
    eventually("live diff follows edits", || {
        current_diffs(&sync)
            .first()
            .is_some_and(|d| d.checksum != diff.checksum)
    })
    .await;

    drop(interest);
    eventually("released once the linger lapses", || {
        sync.tracked_checkouts().is_empty() && current_diffs(&sync).is_empty()
    })
    .await;
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn discard_works_for_an_untracked_checkout() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path().join("repo");
    init_dirty_repo(&dir).await;
    let core = assemble(&tmp.path().join("data"));
    let sync = CheckoutDiffSync::start_with_orphan_grace(
        core.repos.clone(),
        core.workspace.clone(),
        &core.device_id,
        None,
        Duration::from_secs(3600),
    );
    let identity = core.repos.checkout_identity(&dir).await.expect("identity");
    assert!(sync.tracked_checkouts().is_empty());

    let stale = sync
        .discard_working_tree(&identity, "not-the-checksum")
        .await;
    assert!(stale.is_err(), "a stale checksum is refused");
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "one\ntwo\nedited\n"
    );

    let snapshot = zeron_engine::capture_diff(&core.repos, &identity.root)
        .await
        .expect("capture");
    sync.discard_working_tree(&identity, &snapshot.checksum)
        .await
        .expect("discard without an entry");
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "one\ntwo\n"
    );
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn orphaned_entry_skips_captures_and_catches_up_on_return() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path().join("repo");
    init_dirty_repo(&dir).await;
    let core = assemble(&tmp.path().join("data"));
    let sync = CheckoutDiffSync::start_with_orphan_grace(
        core.repos.clone(),
        core.workspace.clone(),
        &core.device_id,
        None,
        Duration::from_secs(3600),
    );
    core.workspace
        .create_space(
            "space-1",
            &core.device_id,
            &dir.to_string_lossy(),
            None,
            true,
        )
        .expect("space row");
    core.workspace
        .create_chat("chat-1", Some("space-1"), None, None, None)
        .expect("chat row");
    wait_chat_state(&core, "chat-1", true).await;
    let _interest = sync.retain_chat("chat-1");
    sync.reconcile_now().await;
    let root = std::fs::canonicalize(&dir).unwrap();
    wait_watched(&sync, &root).await;
    let before = wait_for_diff(&sync).await;

    core.workspace.delete_chat("chat-1").expect("delete chat");
    wait_chat_state(&core, "chat-1", false).await;
    sync.reconcile_now().await;
    std::fs::write(dir.join("a.txt"), "edited while orphaned\n").unwrap();
    sync.sync_all();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        current_diffs(&sync)[0].checksum,
        before.checksum,
        "no capture for a chat-less checkout"
    );

    core.workspace
        .create_chat("chat-1", Some("space-1"), None, None, None)
        .expect("chat row again");
    wait_chat_state(&core, "chat-1", true).await;
    sync.reconcile_now().await;
    eventually("skipped capture caught up on return", || {
        current_diffs(&sync)
            .first()
            .is_some_and(|d| d.checksum != before.checksum)
    })
    .await;
    core.shutdown().await;
}
