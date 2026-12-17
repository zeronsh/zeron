//! What `board.rs` works out beside the ladder: a card's row from its old
//! column ([`seed_row`]), who keeps a board ([`keeper_of`]), which of a
//! thread's cards it is at work for ([`at_work_elsewhere`]), whether a
//! branch has landed ([`merged_in`]), and what a move says ([`move_words`]).
//! The board end to end (ops, sessions, restarts) is in `tests.rs`; the
//! ladder itself in `derive_tests.rs`.

use chrono::{DateTime, Duration as TimeDelta, Utc};
use zeron_proto::orchestration::{AskOrigin, CloseHow, FinishKind, ReportHead, ReportState};

use super::super::derive::tests::{ask, item, t0};
use super::*;

fn old(state: WorkState) -> WorkItem {
    let mut i = item();
    i.state = state;
    i.threads_at = Some(t0() - TimeDelta::hours(3));
    i.created_at = t0() - TimeDelta::hours(4);
    i.updated_at = t0() - TimeDelta::hours(1);
    i
}

fn report(state: ReportState, at: DateTime<Utc>) -> (String, ReportHead) {
    ("t1".to_owned(), ReportHead { id: "r1".into(), state, summary: "Fixed and tested".into(), at })
}

// ── From the old column (the proposal's table) ──────────────────────────────

#[test]
fn every_old_column_maps_to_its_place() {
    let now = t0();
    let at = |i: &WorkItem, asks: &[Ask], prs: &[Pr]| {
        let row = seed_row(i, asks, prs, &[], now);
        (row.place, row.status)
    };
    let open = [ask("a1", AskOrigin::Tool, now)];
    // Later: planned, held (never starts on its own).
    let later = seed_row(&old(WorkState::Inbox), &[], &[], &[], now);
    assert_eq!((later.place, later.status, later.held), (Place::Planned, CardStatus::Held, true));
    // Up next: planned. With work behind it (a thread on it, or one
    // archived off it), parked by its orchestrator: held. Queued for a
    // crew slot: planned, to start when one frees.
    let mut fresh = old(WorkState::Planned);
    fresh.threads.clear();
    assert_eq!(at(&fresh, &[], &[]), (Place::Planned, CardStatus::Next));
    let parked = seed_row(&old(WorkState::Planned), &[], &[], &[], now);
    assert_eq!((parked.place, parked.status, parked.held), (Place::Planned, CardStatus::Held, true));
    let mut queued = fresh.clone();
    queued.waiting = Some("Auth's crew is full: 2 of 2 working".into());
    assert!(!seed_row(&queued, &[], &[], &[], now).held);
    // Now: running (then worked out like any card).
    let running = seed_row(&old(WorkState::Active), &[], &[], &[], now);
    assert_eq!((running.place, running.status), (Place::Running, CardStatus::Working));
    assert_eq!(running.work_at, Some(t0() - TimeDelta::hours(3)), "started when its thread was put on it");
    // Blocked: needs you (it must have an ask).
    assert_eq!(at(&old(WorkState::Blocked), &open, &[]), (Place::NeedsYou, CardStatus::Asked));
    // Paused: planned, "Paused by you".
    let mut paused = old(WorkState::Blocked);
    paused.paused_at = Some(now);
    assert_eq!(at(&paused, &[], &[]), (Place::Planned, CardStatus::Paused));
    // Review: needs you with an ask or an open PR; otherwise done.
    assert_eq!(at(&old(WorkState::Review), &open, &[]), (Place::NeedsYou, CardStatus::Review));
    let with_pr = seed_row(&old(WorkState::Review), &[], &[Pr { open: Some(true), ci_failed: false }], &[], now);
    assert_eq!((with_pr.place, with_pr.finish.line), (Place::NeedsYou, FinishKind::Pr), "its PR is its finish line");
    assert!(with_pr.closed.is_none());
    let merged = seed_row(&old(WorkState::Review), &[], &[Pr { open: Some(false), ci_failed: false }], &[], now);
    assert_eq!(merged.place, Place::Done, "its PR merged or closed: nothing left to look at");
    let nothing = seed_row(&old(WorkState::Review), &[], &[], &[], now);
    assert_eq!((nothing.place, nothing.closed.as_ref().map(|c| c.how)), (Place::Done, Some(CloseHow::Mapped)));
    // Done: done, when it was done, and nothing shown as new.
    let mut finished = old(WorkState::Done);
    finished.done_at = Some(t0() - TimeDelta::days(2));
    let done = seed_row(&finished, &[], &[], &[], now);
    assert_eq!((done.place, done.since), (Place::Done, t0() - TimeDelta::days(2)));
    assert_eq!(done.closed.as_ref().map(|c| c.at), Some(t0() - TimeDelta::days(2)));
    assert!(!done.unseen());
    // Approved by the person: theirs.
    finished.approved_at = Some(t0() - TimeDelta::days(2));
    let approved = seed_row(&finished, &[], &[], &[], now);
    assert_eq!(approved.closed.as_ref().map(|c| (c.how, c.by)), Some((CloseHow::Accepted, Mover::You)));
    // Dropped: off the board.
    assert_eq!(at(&old(WorkState::Dropped), &[], &[]), (Place::Dropped, CardStatus::Dropped));
    // A move it never made: no number.
    assert_eq!((done.seq, done.cause), (0, MoveCause::Mapped));
}

#[test]
fn a_mapped_card_keeps_its_threads_last_word() {
    // Its thread reported done long ago and nothing moved the card (the old
    // check's most frequent flag): the word is there for the ladder.
    let said = t0() - TimeDelta::hours(2);
    let row = seed_row(&old(WorkState::Active), &[], &[], &[report(ReportState::Done, said)], t0());
    let word = row.word.expect("its word");
    assert_eq!((word.state, word.at, word.from.as_str()), (ReportState::Done, said, "t1"));
    // Progress isn't a word on where it stands.
    assert!(seed_row(&old(WorkState::Active), &[], &[], &[report(ReportState::Progress, said)], t0()).word.is_none());
}

// ── Who keeps a board ───────────────────────────────────────────────────────

fn chat(id: &str, device: &str) -> (String, Chat) {
    let chat: Chat = serde_json::from_value(serde_json::json!({
        "id": id, "deviceId": device, "createdAt": t0(), "updatedAt": t0(), "lastMessageAt": t0(), "archived": false,
    }))
    .unwrap();
    (id.to_owned(), chat)
}

#[test]
fn a_board_is_kept_by_its_orchestrators_host_else_its_threads_else_its_dumps() {
    let all = |_: &str| true;
    let none = |_: &str| false;
    let chats: HashMap<String, Chat> = [chat("o1", "laptop"), chat("t1", "cloud")].into();
    let card = item();
    assert_eq!(keeper_of(&card, None, &chats, "laptop", all), Keeper::Here);
    assert_eq!(keeper_of(&card, None, &chats, "cloud", all), Keeper::Device("laptop".into()), "the orchestrator's host first");
    // No orchestrator: its first thread's host.
    let mut loose = item();
    loose.orchestrator_id = None;
    assert_eq!(keeper_of(&loose, Some("laptop"), &chats, "cloud", all), Keeper::Here);
    assert_eq!(keeper_of(&loose, Some("laptop"), &chats, "laptop", all), Keeper::Device("cloud".into()));
    // A host from before places is passed over for the next in line.
    assert_eq!(keeper_of(&card, None, &chats, "cloud", none), Keeper::Here, "the orchestrator's host can't; the thread's is here");
    assert_eq!(keeper_of(&loose, Some("laptop"), &chats, "phone", |d| d == "laptop"), Keeper::Device("laptop".into()));
    // None of them works places out: nobody keeps it.
    assert_eq!(keeper_of(&card, None, &chats, "phone", none), Keeper::Older);
    // No orchestrator, thread or dump at all: whoever runs an op on it.
    loose.threads.clear();
    assert_eq!(keeper_of(&loose, None, &chats, "phone", all), Keeper::Anyone);
}

// ── One thread, several cards ───────────────────────────────────────────────

#[test]
fn a_thread_works_for_the_card_last_given_work() {
    let (earlier, later) = (Some(t0()), Some(t0() + TimeDelta::minutes(5)));
    // Alone on its thread: its own.
    assert!(!at_work_elsewhere(earlier, "a", None));
    assert!(!at_work_elsewhere(None, "a", None));
    // Another open card was given work since: that one's.
    assert!(at_work_elsewhere(earlier, "a", Some(&(later, "b".into()))));
    assert!(!at_work_elsewhere(later, "b", Some(&(earlier, "a".into()))));
    // A card planned for a busy thread, never given work: not this one's.
    assert!(at_work_elsewhere(None, "planned", Some(&(earlier, "a".into()))));
    assert!(at_work_elsewhere(None, "planned", Some(&(None, "other".into()))));
    // The other never given work: this one's.
    assert!(!at_work_elsewhere(earlier, "a", Some(&(None, "planned".into()))));
    // The same moment: one of them, always the same one.
    assert_ne!(at_work_elsewhere(earlier, "a", Some(&(earlier, "b".into()))), at_work_elsewhere(earlier, "b", Some(&(earlier, "a".into()))));
}

// ── A branch landed ─────────────────────────────────────────────────────────

fn sh(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_branch_has_landed_when_its_own_work_is_in_its_target() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let dir = repo.to_str().unwrap();
    sh(repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    sh(repo, &["add", "."]);
    sh(repo, &["commit", "-q", "-m", "base"]);
    let made = Utc::now() - TimeDelta::seconds(5);
    sh(repo, &["branch", "work"]);
    // Nobody has committed to it yet: contained in main from the start,
    // which is nothing landing.
    let before_any_work = Utc::now() + TimeDelta::seconds(5);
    assert_eq!(merged_in(dir, "work", "main", before_any_work), None, "no work of the card's own");
    // Its own work, not merged yet.
    sh(repo, &["checkout", "-q", "work"]);
    std::fs::write(repo.join("b.txt"), "two\n").unwrap();
    sh(repo, &["add", "."]);
    sh(repo, &["commit", "-q", "-m", "work"]);
    assert_eq!(merged_in(dir, "work", "main", made), None, "not in main yet");
    // Merged: the commit, short.
    sh(repo, &["checkout", "-q", "main"]);
    sh(repo, &["merge", "-q", "--no-ff", "-m", "merge work", "work"]);
    let sha = merged_in(dir, "work", "main", made).expect("landed");
    assert!(sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit()), "{sha}");
    // A branch or a target that isn't there: not landed, no error.
    assert_eq!(merged_in(dir, "gone", "main", made), None);
    assert_eq!(merged_in(dir, "work", "nowhere", made), None);
    assert_eq!(merged_in("/nonexistent/repo", "work", "main", made), None);
}

// ── What a move says ────────────────────────────────────────────────────────

/// A snooze's time is the person's own, as the app writes times: never UTC.
#[test]
fn a_snooze_says_its_time_in_the_persons_zone() {
    let until = t0() + TimeDelta::hours(3);
    let mut d = derived(Place::Snoozed, Why::Snoozed);
    d.until = Some(until);
    let (reason, cause, by) = move_words(Some(Place::NeedsYou), &d, Mover::You);
    assert_eq!((cause, by), (MoveCause::Snoozed, Mover::You));
    let local = until.with_timezone(&chrono::Local);
    assert_eq!(reason, format!("Snoozed until {}", local.format("%b %-d %-I:%M %p")));
    assert!(!reason.contains("UTC"), "{reason}");
    assert!(reason.ends_with(" AM") || reason.ends_with(" PM"), "{reason}");
}

fn derived(place: Place, why: Why) -> Derived {
    Derived { place, status: CardStatus::Working, note: None, until: None, asks: vec![], why, acts: vec![], recheck: None }
}

#[test]
fn a_move_says_why_and_who() {
    let says = |from: Option<Place>, to: Place, why: Why, actor: Mover| move_words(from, &derived(to, why), actor);
    // The engine's own moves.
    assert_eq!(
        says(Some(Place::Planned), Place::Running, Why::ThreadLive, Mover::Engine),
        ("Thread started".into(), MoveCause::Started, Mover::Engine)
    );
    assert_eq!(says(Some(Place::Running), Place::Running, Why::Settling, Mover::Engine).0, "Thread finished");
    assert_eq!(
        says(Some(Place::Running), Place::Done, Why::Closed { how: CloseHow::Merged, by: Mover::Engine, note: Some("e99f817".into()) }, Mover::Engine),
        ("Merged in e99f817".into(), MoveCause::Merged, Mover::Engine)
    );
    assert_eq!(
        says(Some(Place::Running), Place::Done, Why::Closed { how: CloseHow::Report, by: Mover::Engine, note: Some("48 conflicts resolved".into()) }, Mover::Engine).0,
        "Reported done: 48 conflicts resolved"
    );
    assert_eq!(says(Some(Place::Done), Place::Running, Why::WorkSent, Mover::Engine).1, MoveCause::Reopened);
    // The person's: theirs whatever the ladder's reason.
    assert_eq!(
        says(Some(Place::NeedsYou), Place::Running, Why::ThreadLive, Mover::You),
        ("You answered".into(), MoveCause::Answered, Mover::You)
    );
    assert_eq!(
        says(Some(Place::Running), Place::Done, Why::Closed { how: CloseHow::Accepted, by: Mover::You, note: None }, Mover::You),
        ("You approved it".into(), MoveCause::Accepted, Mover::You)
    );
    assert_eq!(says(Some(Place::Running), Place::Planned, Why::Paused, Mover::You).2, Mover::You);
    // An orchestrator's closing, with its reason.
    assert_eq!(
        says(Some(Place::Running), Place::Done, Why::Closed { how: CloseHow::Closed, by: Mover::Agent, note: Some("superseded by #1503".into()) }, Mover::Agent),
        ("Closed: superseded by #1503".into(), MoveCause::Closed, Mover::Agent)
    );
}

#[test]
fn a_cards_chip_is_its_merge_its_pr_or_its_report() {
    let now = t0();
    let mut i = item();
    let mut row = BoardCard::new("c1", now);
    assert_eq!(chip_of(&i, &row), None);
    i.links.push(WorkLink { kind: LinkKind::Pr, label: "PR".into(), target: "https://github.com/zeronsh/zeron/pull/1503/".into() });
    assert_eq!(chip_of(&i, &row).map(|c| c.label), Some("PR #1503".into()));
    row.closed = Some(Closed { at: now, by: Mover::Engine, how: CloseHow::Merged, note: Some("e99f817".into()) });
    assert_eq!(chip_of(&i, &row).map(|c| (c.kind, c.label)), Some((ChipKind::Merged, "merged e99f817".into())));
    row.closed = Some(Closed { at: now, by: Mover::Engine, how: CloseHow::Report, note: None });
    assert_eq!(chip_of(&i, &row).map(|c| c.label), Some("report".into()));
}

#[test]
fn the_stall_wake_names_each_card_and_the_three_choices() {
    let text = stall_text(&[
        ("c1".into(), "Phase 1:\nship".into(), "its thread ended without a report".into()),
        ("c2".into(), "Phase 2".into(), "its thread last reported done: Fixed".into()),
    ]);
    assert!(text.starts_with("[Board] Nothing is moving on these cards of yours."));
    for choice in ["`send_message`", "`ask`", "`item_close`"] {
        assert!(text.contains(choice), "{choice}: {text}");
    }
    assert!(text.contains("\n- \"Phase 1: ship\" (c1): its thread ended without a report"));
    assert!(text.contains("\n- \"Phase 2\" (c2): its thread last reported done: Fixed"));
    assert_eq!(text.lines().count(), 3);
}

/// What an orchestrator is told to send a thread on with: `queue` or `auto`
/// (neither cuts a turn the thread is in), never `run`.
fn suggests_no_run_mode(text: &str) {
    let lower = text.to_ascii_lowercase();
    for run in ["`run`", "\"run\"", "'run'", "mode run", "run mode", "mode: run", "mode=run"] {
        assert!(!lower.contains(run), "{run}: {text}");
    }
}

#[test]
fn the_stall_wake_suggests_queue_or_auto_never_run() {
    let text = stall_text(&[("c1".into(), "Phase 1".into(), "its thread ended without a report".into())]);
    assert!(text.contains("`queue`") && text.contains("`auto`"), "{text}");
    suggests_no_run_mode(&text);
    let brief = zeron_proto::orchestration::role_prompts::orchestrator("Ship", "ship it", "");
    let line = brief.lines().find(|l| l.contains("[Board]")).expect("the brief explains [Board] messages");
    assert!(line.contains("`queue`") && line.contains("`auto`"), "{line}");
    suggests_no_run_mode(&brief);
}

#[test]
fn the_stall_wake_never_promises_the_person_a_question() {
    let text = stall_text(&[("c1".into(), "Phase 1".into(), "its thread ended without a report".into())]);
    assert!(!text.contains("2 minutes") && !text.contains("as a question"), "{text}");
    assert!(text.contains("the person isn't asked about them"), "{text}");
    let brief = zeron_proto::orchestration::role_prompts::orchestrator("Ship", "ship it", "");
    let line = brief.lines().find(|l| l.contains("[Board]")).unwrap();
    assert!(line.contains("never asks the person about them"), "{line}");
}

fn owner_state(standing: Thread) -> OwnerState {
    OwnerState {
        name: "Brain AI".into(),
        paused: false,
        archived: false,
        standing,
        limited: None,
        started_at: None,
        queue_held: false,
    }
}

#[test]
fn an_orchestrator_cant_act_only_when_stopped_errored_limited_paused_or_silent() {
    let since = t0();
    let later = since + TimeDelta::seconds(NOTICE_AFTER_SECS + 1);
    let soon = since + TimeDelta::seconds(NOTICE_AFTER_SECS - 1);
    let finished = owner_state(Thread::Finished);
    let live = owner_state(Thread::Live { started_at: Some(since) });
    // At work, or idle and answering: it can.
    assert_eq!(cant_act(&live, since, true, later + TimeDelta::hours(5)), None);
    assert_eq!(cant_act(&finished, since, true, later), None);
    assert_eq!(cant_act(&OwnerState { started_at: Some(since + TimeDelta::minutes(3)), ..finished.clone() }, since, true, since + TimeDelta::hours(3)), None);
    // Each way it can't, once its cards have waited a while.
    let cases = [
        (OwnerState { paused: true, ..finished.clone() }, CantAct::Paused),
        (OwnerState { archived: true, ..finished.clone() }, CantAct::Archived),
        (owner_state(Thread::Errored { at: Some(since) }), CantAct::Errored),
        (OwnerState { queue_held: true, ..owner_state(Thread::Stopped { at: since }) }, CantAct::Stopped),
        (OwnerState { limited: Some(None), ..live.clone() }, CantAct::Limited(None)),
    ];
    for (state, why) in cases {
        assert_eq!(cant_act(&state, since, true, soon), None, "{why:?}: too soon");
        assert_eq!(cant_act(&state, since, true, later), Some(why));
    }
    // Stopped with its queue free: a nudge starts it, so it can.
    assert_eq!(cant_act(&owner_state(Thread::Stopped { at: since }), since, true, later), None);
    // Limited but switched to another account: it isn't limited.
    // (`limited` is only set while it waits on its own account.)
    // Silent: nudged, no turn since its cards stalled, for two hours.
    let silent = OwnerState { started_at: Some(since - TimeDelta::minutes(5)), ..finished };
    assert_eq!(cant_act(&silent, since, true, since + TimeDelta::seconds(derive::UNANSWERED_SECS - 1)), None);
    assert_eq!(cant_act(&silent, since, true, since + TimeDelta::seconds(derive::UNANSWERED_SECS)), Some(CantAct::Silent));
    assert_eq!(cant_act(&silent, since, false, since + TimeDelta::hours(5)), None, "never nudged: not silent");
}

#[test]
fn the_stall_notice_is_one_plain_line_with_the_actions_that_fit() {
    let cards = vec!["Phase 1".to_owned(), "Phase 2".to_owned()];
    let (question, context, options) = stall_notice("Brain AI", CantAct::Paused, &cards);
    assert_eq!(question, "Brain AI isn't picking up its stalled cards (2)");
    assert_eq!(context, "It's paused.\n- Phase 1\n- Phase 2");
    assert_eq!(options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), ["Resume Brain AI"]);
    for why in [CantAct::Errored, CantAct::Stopped, CantAct::Silent] {
        assert_eq!(stall_notice("Brain AI", why, &cards).2.len(), 1, "{why:?}");
    }
    // Nothing the person can resume: the notice alone (its Open button).
    for why in [CantAct::Limited(None), CantAct::Archived] {
        assert!(stall_notice("Brain AI", why, &cards).2.is_empty(), "{why:?}");
    }
    for text in [&question, &context] {
        assert!(!text.contains('\u{b7}'), "{text}");
    }
    assert_eq!(stall_notice_id("o1"), "stalls-o1");
}

#[test]
fn the_pr_ask_has_one_id_per_orchestrator() {
    assert_eq!(pr_ask_id(Some("o1")), "prs-o1");
    assert_eq!(pr_ask_id(None), "prs-loose");
}

#[tokio::test]
async fn stale_automatic_unpause_does_not_clear_newer_user_pause() {
    let temp = tempfile::tempdir().unwrap();
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(temp.path()).unwrap(),
        std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
        zeron_proto::HarnessId::Codex,
        None,
    )
    .unwrap();
    core.set_orchestrators(true).await;
    let rpc = core.rpc_service();
    let here = core.doc_host.device_id().to_owned();
    let chat_id = "stale-unpause-thread";
    core.workspace
        .create_chat(chat_id, None, Some(&here), None, None)
        .unwrap();

    let t1 = Utc::now() - TimeDelta::minutes(5);
    let t2 = Utc::now() - TimeDelta::seconds(5);
    let mut item_at_t1 = item();
    item_at_t1.id = "card-stale-unpause".into();
    item_at_t1.threads = vec![chat_id.into()];
    item_at_t1.paused_at = Some(t1);
    item_at_t1.created_at = t1;
    item_at_t1.updated_at = t1;

    // Commit a NEWER pause timestamp `t2` to the live registry (simulating user
    // resuming and re-pausing between derivation and write).
    let mut live_item = item_at_t1.clone();
    live_item.paused_at = Some(t2);
    live_item.updated_at = t2;
    core.workspace.write_orchestration(|doc| {
        doc.upsert_work_item(&live_item);
    });
    assert!(core.doc_host.hold_queue(chat_id));

    let seed = BoardCard::new(&item_at_t1.id, t1);
    let rows = Rows {
        item: item_at_t1,
        row: Some(seed.clone()),
        asks: Vec::new(),
        owner: None,
        waits_on: Vec::new(),
        route: None,
        shared: HashMap::new(),
        pr_ask: None,
        progress: HashMap::new(),
        reports: Vec::new(),
    };
    let derived = Derived {
        place: Place::Running,
        status: CardStatus::Working,
        note: None,
        until: None,
        asks: Vec::new(),
        why: super::derive::Why::ThreadLive,
        acts: vec![Act::Unpause],
        recheck: None,
    };

    let applied = rpc.apply_derived(&rows, seed, false, &derived, Mover::Engine, Utc::now());
    assert!(applied.recheck_stale, "changed pause_at must be flagged stale for recheck");
    assert!(
        applied.release.is_empty(),
        "stale automatic Unpause must not schedule any queue release"
    );
    let after = core
        .orchestration
        .item("card-stale-unpause")
        .expect("card still exists");
    assert_eq!(
        after.paused_at,
        Some(t2),
        "stale automatic Unpause must leave the newer user pause intact"
    );
    assert!(
        core.doc_host.queue_held(chat_id),
        "held queue for the newer pause must stay held"
    );

    drop(rpc);
    core.shutdown().await;
}

#[tokio::test]
async fn a_cloud_hosts_crash_recovery_keeps_a_paused_cards_queue_held() {
    let temp = tempfile::tempdir().unwrap();
    // A Cloud host.
    std::fs::write(temp.path().join("device-id"), "cloud-recovery-test").unwrap();
    // (A harness that runs: a row let out is gone from the queue.)
    let assemble = || {
        let registry = crate::registry::HarnessRegistry::new();
        registry.register(std::sync::Arc::new(zeron_harness::mock::MockHarness { script: Vec::new() }));
        crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(registry),
            zeron_proto::HarnessId::Mock,
            None,
        )
        .unwrap()
    };
    let chat_id = "paused-on-cloud";
    // Before the crash: a paused card's thread with a message held for it.
    {
        let core = assemble();
        core.set_orchestrators(true).await;
        let here = core.doc_host.device_id().to_owned();
        assert!(zeron_proto::is_cloud_device(&here, ""));
        core.workspace.create_chat(chat_id, None, Some(&here), None, None).unwrap();
        let mut card = item();
        card.id = "card-paused-on-cloud".into();
        card.threads = vec![chat_id.into()];
        card.paused_at = Some(Utc::now());
        core.workspace.write_orchestration(|doc| doc.upsert_work_item(&card));
        assert!(core.doc_host.hold_queue(chat_id));
        let handle = core.doc_host.open(chat_id).unwrap();
        handle
            .doc()
            .insert_queued(
                0,
                &zeron_doc::QueuedMessage {
                    id: "q-held".into(),
                    text: "wait for the person".into(),
                    attachments: Vec::new(),
                    hold_for_turn_end: false,
                    issued_by: here.clone(),
                    issued_at: Utc::now().timestamp_millis(),
                    edited_at: None,
                    delivery_gate: None,
                    injected: None,
                    config: None,
                },
            )
            .unwrap();
        drop(handle);
        core.shutdown().await;
    }
    // Booted again: recovery is over, and the doc opens with its queue.
    let core = assemble();
    core.set_orchestrators(true).await;
    core.doc_host.boot_recovery_finished();
    let handle = core.doc_host.open(chat_id).unwrap();
    assert_eq!(handle.doc().read_queue().unwrap().len(), 1);
    core.doc_host.drain_queue(&handle).await;
    assert!(core.doc_host.queue_held(chat_id), "the card is still paused");
    assert_eq!(handle.doc().read_queue().unwrap().len(), 1, "nothing dispatched");
    core.shutdown().await;
}

/// A message held for a paused card's thread, on a core whose harness runs:
/// the core, the thread, the card.
async fn paused_with_a_held_message(temp: &std::path::Path) -> (crate::EngineCore, String, String) {
    let registry = crate::registry::HarnessRegistry::new();
    registry.register(std::sync::Arc::new(zeron_harness::mock::MockHarness { script: Vec::new() }));
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(temp).unwrap(),
        std::sync::Arc::new(registry),
        zeron_proto::HarnessId::Mock,
        None,
    )
    .unwrap();
    core.set_orchestrators(true).await;
    let here = core.doc_host.device_id().to_owned();
    let chat_id = "person-turn-thread".to_owned();
    core.workspace.create_chat(&chat_id, None, Some(&here), None, None).unwrap();
    let mut card = item();
    card.id = "card-person-turn".into();
    card.orchestrator_id = None;
    card.threads = vec![chat_id.clone()];
    card.paused_at = Some(Utc::now() - TimeDelta::minutes(1));
    core.workspace.write_orchestration(|doc| doc.upsert_work_item(&card));
    assert!(core.doc_host.hold_queue(&chat_id));
    core.doc_host
        .open(&chat_id)
        .unwrap()
        .doc()
        .insert_queued(
            0,
            &zeron_doc::QueuedMessage {
                id: "q-agent".into(),
                text: "from the orchestrator".into(),
                attachments: Vec::new(),
                hold_for_turn_end: false,
                issued_by: here,
                issued_at: Utc::now().timestamp_millis(),
                edited_at: None,
                delivery_gate: None,
                injected: None,
                config: None,
            },
        )
        .unwrap();
    (core, chat_id, card.id)
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("never: {what}");
}

#[tokio::test]
async fn the_boards_unpause_never_interrupts_the_persons_own_turn() {
    let temp = tempfile::tempdir().unwrap();
    let (core, chat_id, card) = paused_with_a_held_message(temp.path()).await;
    let rpc = core.rpc_service();
    // The person starts a turn on the paused card's thread.
    core.sessions.seed_status(&chat_id, zeron_proto::SessionStatus::Working);
    let watch = core.sessions.watch_sessions();
    let shows = |status| {
        let (watch, chat_id) = (watch.clone(), chat_id.clone());
        move || watch.borrow().iter().any(|s| s.chat_id == chat_id && s.status == status)
    };
    until("its row says it works", shows(zeron_proto::SessionStatus::Working)).await;
    rpc.derive_all(std::slice::from_ref(&card), Utc::now());
    assert!(core.orchestration.item(&card).unwrap().paused_at.is_none(), "unpaused");
    until("the hold is cleared", || !core.doc_host.queue_held(&chat_id)).await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(core.sessions.turn_in_flight(&chat_id), "the person's turn goes on");
    let handle = core.doc_host.open(&chat_id).unwrap();
    assert_eq!(handle.doc().read_queue().unwrap().len(), 1, "held till the turn ends");
    // Its turn ends: the held message goes.
    core.sessions.seed_status(&chat_id, zeron_proto::SessionStatus::Idle);
    until("the held message is sent", || handle.doc().read_queue().unwrap().is_empty()).await;
    drop(rpc);
    core.shutdown().await;
}

#[tokio::test]
async fn switching_orchestrators_off_never_interrupts_the_persons_own_turn() {
    let temp = tempfile::tempdir().unwrap();
    let (core, chat_id, _card) = paused_with_a_held_message(temp.path()).await;
    // (What the switch-off cleanup releases through.)
    let rpc = core.rpc_service();
    core.sessions.seed_status(&chat_id, zeron_proto::SessionStatus::Working);
    core.set_orchestrators(false).await;
    until("the hold is cleared", || !core.doc_host.queue_held(&chat_id)).await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(core.sessions.turn_in_flight(&chat_id), "the person's turn goes on");
    let handle = core.doc_host.open(&chat_id).unwrap();
    assert_eq!(handle.doc().read_queue().unwrap().len(), 1, "held till the turn ends");
    core.sessions.seed_status(&chat_id, zeron_proto::SessionStatus::Idle);
    until("the held message is sent", || handle.doc().read_queue().unwrap().is_empty()).await;
    drop(rpc);
    core.shutdown().await;
}
