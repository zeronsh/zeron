//! What the board reads of a card's threads, and the person's own hold on
//! a card.
//!
//! - [`Thread::of`]: how a card's thread stands (working, held on its own
//!   work, stopped by a usage limit it will be resumed from, finished,
//!   errored, stopped, gone), from this engine's own runs for the chats it
//!   hosts, else its host's row while that host's heartbeat is fresh, and
//!   its progress row. `derive.rs` reads it; nothing here places a card.
//! - **After a restart**: the chats the stop left at work are resumed
//!   (`crate::restart_resume`, whatever Orchestrators is), and their cards
//!   left alone for [`RESUMED_GRACE_SECS`]: the stop marked their turn
//!   interrupted or errored, which is nobody's word on any card.
//! - **Pause**: only the person pauses or resumes a card; its threads are
//!   stopped and their queued messages held meanwhile, and an agent never
//!   changes a paused card's threads ([`agent_edit_allowed`]).

use chrono::{DateTime, Duration as TimeDelta, Utc};
use serde_json::{Value, json};
use zeron_proto::orchestration::{
    Ask, AskKind, AskOrigin, AskState, CheckKind, CommKind, ItemAsk, LinkKind, Mover, PROGRESS_LIVE_SECS, Place, WorkItem,
    WorkState, prompt_text::one_line,
};
use zeron_proto::{Chat, ChildKind, DoneStatus, Session, SessionStatus};
use std::collections::HashMap;

/// Beside the engine's data: the start-up pass gave the open cards back the
/// crew threads auto-archive took ([`EngineRpc::reattach_archived_threads`]).
pub(crate) const REATTACHED_MARK: &str = "orchestration-crew-threads-reattached";
use zeron_rpc::RpcError;

use super::Orchestration;
use super::comms::YOU;
pub(crate) use crate::restart_resume::RESUMED_GRACE_SECS;
use crate::rpc::EngineRpc;

/// How a card's thread stands, for its card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Thread {
    /// Working, waiting on the person's input, or held on background work
    /// or subagents. `started_at`: when its turn started.
    Live { started_at: Option<DateTime<Utc>> },
    /// Never ran (no session yet).
    Idle,
    /// Its last turn completed.
    Finished,
    /// Its last turn failed.
    Errored { at: Option<DateTime<Utc>> },
    /// Its last turn was stopped.
    Stopped { at: DateTime<Utc> },
    /// Archived or gone.
    Gone,
}

impl Thread {
    /// How `chat`'s thread stands at `now`: from its session (`None`: never
    /// ran) and its progress row, the same truth `progress` reads.
    ///
    /// Live:
    /// - working or waiting on input: by this engine's own run when it hosts
    ///   the chat (`local`: no heartbeat gate, its run is the truth, a long
    ///   silent tool call included), else by its host's row while that
    ///   host's heartbeat is fresh;
    /// - its turn ended into a wait it will be woken from, or subagents still
    ///   running ([`zeron_proto::view`], which drops what a gone engine left);
    /// - its progress row says it's on it (working, waiting, asking) with a
    ///   tool running or a step in the last [`PROGRESS_LIVE_SECS`]: a host
    ///   whose row reached here late still counts.
    ///
    /// A process merely left running in the background (a dev server, a
    /// watcher) isn't work on the card.
    pub(crate) fn of(
        chat: Option<&Chat>,
        session: Option<&Session>,
        progress: Option<&zeron_proto::orchestration::Progress>,
        local: bool,
        now: DateTime<Utc>,
    ) -> Thread {
        use zeron_proto::view;
        if chat.is_none() {
            return Thread::Gone;
        }
        let progressing = progress.filter(|p| {
            p.state.active()
                && (p.tool_since.is_some()
                    || [p.last_step_at, Some(p.updated_at)]
                        .into_iter()
                        .flatten()
                        .any(|at| now - at < TimeDelta::seconds(PROGRESS_LIVE_SECS)))
        });
        let fresh = |s: &Session| local || !view::session_stale(s, now);
        let held = |s: &Session| {
            if local {
                s.waiting.is_some() || s.running_subagents > 0
            } else {
                view::waiting(Some(s), now).is_some() || view::running_subagents(Some(s), now) > 0
            }
        };
        let live = session
            .filter(|s| (matches!(s.status, SessionStatus::Working | SessionStatus::AwaitingInput) && fresh(s)) || held(s))
            .map(|s| s.started_at)
            .or(progressing.map(|p| p.started_at.or(session.and_then(|s| s.started_at))));
        if let Some(started_at) = live {
            // (Archived or not: a crew thread messaged out of the archive
            // works before its row says it's back.)
            return Thread::Live { started_at };
        }
        if chat.is_some_and(|c| c.archived) {
            return Thread::Gone;
        }
        // Stopped by its usage limit: waiting for the reset (its host resumes
        // it then) or running on another account meanwhile. At work: no
        // stale flag, no Blocked, no ask. At work since the limit stopped
        // it, so a card paused after that stays paused.
        if let Some(limit) = session.and_then(|s| s.limited.as_ref()) {
            return Thread::Live { started_at: Some(limit.since) };
        }
        let Some(s) = session else { return Thread::Idle };
        let fresh = fresh(s);
        if s.status == SessionStatus::Errored {
            return Thread::Errored { at: s.last_turn_outcome.map(|o| o.finished_at).or(Some(s.updated_at)) };
        }
        match s.last_turn_outcome {
            Some(o) if o.status == DoneStatus::Errored => Thread::Errored { at: Some(o.finished_at) },
            Some(o) if o.status == DoneStatus::Interrupted => Thread::Stopped { at: o.finished_at },
            None if s.last_completed_turn.is_none() && fresh && s.status == SessionStatus::Idle => Thread::Idle,
            _ => Thread::Finished,
        }
    }

    /// What a thread that isn't [`Thread::Live`] is still busy with, by its
    /// session, so its card is never called stalled under it: a background
    /// task it started (a long test suite, a build), a tool call blocked on
    /// a wait, or its terminal program at work. `local`: this engine hosts
    /// it (its row is the truth); else only while its host's heartbeat is
    /// fresh. `None`: truly idle. `Some("")`: busy with nothing to name.
    ///
    /// Not work on the card the way [`Thread::of`] reads it (a done report
    /// still closes it, a dev server left running doesn't keep it open):
    /// only what stops the stall check flagging it.
    pub(crate) fn busy(session: Option<&Session>, local: bool, now: DateTime<Utc>) -> Option<String> {
        use zeron_proto::view;
        let s = session?;
        let fresh = local || now - s.updated_at <= TimeDelta::milliseconds(view::SESSION_STALE_MS);
        if !fresh {
            return None;
        }
        if let Some(task) = s.background_tasks.first() {
            let label = task.description.as_deref().filter(|d| !d.trim().is_empty()).unwrap_or(&task.command);
            return Some(match s.background_tasks.len() {
                1 => one_line(label, 60),
                n => format!("{} and {} more", one_line(label, 60), n - 1),
            });
        }
        if s.blocked_on_wait || s.waiting.is_some() || s.running_subagents > 0 {
            return Some(String::new());
        }
        if s.terminal_activity
            .as_ref()
            .is_some_and(|a| matches!(a.report.state, zeron_proto::ProgramState::Working | zeron_proto::ProgramState::Blocked))
        {
            return Some("its terminal".to_owned());
        }
        None
    }

    /// When `chat`'s thread last did anything, as its session and progress
    /// row say: a turn started or ended, a wait began, its terminal program
    /// reported, a step, a tool.
    pub(crate) fn active_at(
        session: Option<&Session>,
        progress: Option<&zeron_proto::orchestration::Progress>,
    ) -> Option<DateTime<Utc>> {
        let s = session.into_iter().flat_map(|s| {
            [
                s.started_at,
                s.last_turn_outcome.map(|o| o.finished_at),
                s.waiting.as_ref().map(|w| w.since),
                s.terminal_activity.as_ref().map(|a| a.updated_at),
            ]
        });
        let p = progress.into_iter().flat_map(|p| [p.started_at, p.last_step_at, p.tool_since]);
        s.chain(p).flatten().max()
    }

    pub(crate) fn live(&self) -> bool {
        matches!(self, Thread::Live { .. })
    }

    /// A thread stopped on purpose at `halted_at` (its host's mark, kept
    /// until its next turn starts) is Stopped, whatever its session row
    /// still says after a restart: no outcome, or no row at all. A thread
    /// at work again, or gone, stays as it is.
    pub(crate) fn or_halted(self, halted_at: Option<DateTime<Utc>>) -> Thread {
        match (self, halted_at) {
            (Thread::Live { started_at }, _) => Thread::Live { started_at },
            (Thread::Gone, _) => Thread::Gone,
            (Thread::Stopped { at }, Some(mark)) => Thread::Stopped { at: at.max(mark) },
            (_, Some(at)) => Thread::Stopped { at },
            (t, None) => t,
        }
    }
}

/// A card's PR link as the app last saw it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Pr {
    /// Open, or merged/closed; `None` when the app hasn't resolved it.
    pub open: Option<bool>,
    /// Its checks failed.
    pub ci_failed: bool,
}

/// `card`'s PR links, each as `known` (the app's resolved change requests)
/// has it.
pub(crate) fn prs_of(card: &WorkItem, known: &[zeron_proto::ChangeRequestSummary]) -> Vec<Pr> {
    let norm = |u: &str| u.trim().trim_end_matches('/').to_ascii_lowercase();
    card.links
        .iter()
        .filter(|l| l.kind == LinkKind::Pr)
        .map(|l| match known.iter().find(|k| norm(&k.url) == norm(&l.target)) {
            Some(k) => Pr {
                open: Some(k.state == zeron_proto::ChangeRequestState::Open),
                ci_failed: k.signals.as_ref().is_some_and(|s| s.ci == zeron_proto::change_request_assessment::CiState::Failed),
            },
            None => Pr::default(),
        })
        .collect()
}

/// The board's rule for an agent's `upsertItem` on `current` (`None`: a new
/// card): never a paused card's threads (they are what keeps their messages
/// held), nor a flow step's (its run puts them on). The refusal says what to
/// do instead.
pub(crate) fn agent_edit_allowed(current: Option<&WorkItem>, threads_changed: bool) -> Result<(), String> {
    if current.is_some_and(WorkItem::paused) && threads_changed {
        return Err("That card is paused by the person: it stays paused, with its threads, until they resume it. Don't change its threads or message them.".into());
    }
    if current.is_some_and(|c| c.flow.is_some()) && threads_changed {
        return Err("That card is a step of its flow's run: the engine starts its thread when its turn comes. Leave its threads; add to its outcome if you need to.".into());
    }
    Ok(())
}

impl EngineRpc {
    /// The cards the old board check paused itself (an engine shutdown or
    /// recovery read as a Stop, before only the person could pause): no
    /// longer paused, and their threads' held messages sent. Run once at
    /// start; logged. The ones un-paused.
    pub(crate) async fn unpause_engine_pauses(&self, now: DateTime<Utc>) -> Vec<String> {
        let orch = self.orchestration();
        let cards: Vec<WorkItem> = orch.state().items.into_iter().filter(|i| !i.removed && engine_paused(i)).collect();
        let mut done = Vec::new();
        for card in cards {
            orch.workspace().write_orchestration(|doc| {
                if let Some(mut c) = doc.work_item(&card.id) {
                    c.paused_at = None;
                    c.check = None;
                    c.updated_at = now;
                    doc.upsert_work_item(&c);
                }
            });
            for t in &card.threads {
                match self.doc_host_ref().release_queue(t).await {
                    Ok(Some(n)) if n > 0 => tracing::info!(thread = %t, held = n, "board: held messages released"),
                    Ok(_) => {}
                    Err(error) => tracing::warn!(%error, thread = %t, "board: held messages weren't released"),
                }
            }
            tracing::warn!(card = %card.id, title = %card.title, "board: un-paused a card the engine had paused");
            done.push(card.id);
        }
        done
    }

    /// Once per data dir, at start: the open cards whose crew thread an
    /// engine from before auto-archived and took off them (a chat link left
    /// in its place) get it back, unarchived: a thread stopped on purpose
    /// (its mark here) waits on its card for the person's Continue, and a
    /// card left with no thread at all has its way to go on again. Only the
    /// threads this engine hosts; a closed card's stay as they are. Marked
    /// done ([`REATTACHED_MARK`]) so a thread archived by hand later is never
    /// brought back. The threads given back.
    pub(crate) fn reattach_archived_threads(&self, now: DateTime<Utc>) -> Vec<String> {
        let mark = self.data_dir().join(REATTACHED_MARK);
        if mark.exists() {
            return Vec::new();
        }
        let orch = self.orchestration();
        let here = orch.device_id().to_owned();
        let chats: HashMap<String, Chat> = match orch.workspace().read_chats() {
            Ok(chats) => chats.into_iter().map(|c| (c.id.clone(), c)).collect(),
            Err(error) => {
                tracing::warn!(%error, "board: archived crew threads not looked at (chats unreadable)");
                return Vec::new();
            }
        };
        let state = orch.workspace().orchestration_state();
        let mut give: Vec<(String, String)> = Vec::new();
        for item in state.items.iter().filter(|i| !i.removed) {
            let open = match state.cards.iter().find(|c| c.id == item.id) {
                Some(row) => row.closed.is_none() && !matches!(row.place, Place::Done | Place::Dropped),
                None => !matches!(item.state, WorkState::Done | WorkState::Dropped),
            };
            if !open {
                continue;
            }
            let linked = item
                .links
                .iter()
                .filter(|l| l.kind == LinkKind::Chat)
                .map(|l| l.target.as_str())
                .chain(state.crew.iter().filter(|m| m.item_id.as_deref() == Some(item.id.as_str())).map(|m| m.chat_id.as_str()));
            for t in linked {
                if item.threads.iter().any(|x| x == t) || give.iter().any(|(_, x)| x == t) {
                    continue;
                }
                let Some(chat) = chats.get(t) else { continue };
                let crew = state.crew.iter().any(|m| {
                    m.chat_id == t && (item.orchestrator_id.is_none() || item.orchestrator_id.as_deref() == Some(m.orchestrator_id.as_str()))
                });
                if !chat.archived || chat.device_id != here || chat.child_kind != Some(ChildKind::Crew) || !crew {
                    continue;
                }
                if self.sessions_ref().halted_at(t).is_some() || item.threads.is_empty() {
                    give.push((item.id.clone(), t.to_owned()));
                }
            }
        }
        let mut given = Vec::new();
        for (card, t) in give {
            match orch.workspace().set_chat_archived(&t, false) {
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, thread = %t, card = %card, "board: an archived crew thread couldn't be unarchived");
                    continue;
                }
            }
            orch.workspace().write_orchestration(|doc| {
                if let Some(mut item) = doc.work_item(&card).filter(|i| !i.removed)
                    && !item.threads.contains(&t)
                {
                    item.threads.push(t.clone());
                    item.updated_at = now;
                    doc.upsert_work_item(&item);
                }
                if let Some(mut member) = doc.crew_member(&t) {
                    member.archived_seen_at = None;
                    member.revived_at = Some(now);
                    doc.upsert_crew_member(&member);
                }
            });
            tracing::warn!(thread = %t, card = %card, "board: gave an open card back the crew thread auto-archive took");
            given.push(t);
        }
        if let Err(error) = std::fs::write(&mark, now.to_rfc3339()) {
            tracing::warn!(%error, "board: the reattach pass's mark wasn't written");
        }
        given
    }

    /// The start-up pass with Orchestrators on: the cards the engine had
    /// paused itself un-paused, the chats the stop left at work resumed
    /// ([`EngineRpc::restart_resume_pass`], the same pass as with it off),
    /// then every card this engine keeps worked out (`board.rs`; a card from
    /// before places gets its row from its old column). `(resumed, moved)`.
    pub(crate) async fn start_up_pass(&self) -> (Vec<String>, Vec<super::board::Moved>) {
        let given = self.reattach_archived_threads(Utc::now());
        if !given.is_empty() {
            tracing::warn!(threads = ?given, "board: open cards given back the crew threads auto-archive took");
        }
        let unpaused = self.unpause_engine_pauses(Utc::now()).await;
        if !unpaused.is_empty() {
            tracing::warn!(cards = ?unpaused, "board: cards the engine had paused (not the person) un-paused");
        }
        let resumed = self.restart_resume_pass().await;
        let moved = self.board_pass(true, Utc::now());
        (resumed, moved)
    }

    /// The start-up pass's orchestration part, when Orchestrators is turned
    /// on after the engine's start-up resume ran: the cards the engine had
    /// paused itself un-paused, then every card worked out.
    pub(crate) async fn start_up_pass_on(&self) -> (Vec<String>, Vec<super::board::Moved>) {
        let given = self.reattach_archived_threads(Utc::now());
        if !given.is_empty() {
            tracing::warn!(threads = ?given, "board: open cards given back the crew threads auto-archive took");
        }
        let unpaused = self.unpause_engine_pauses(Utc::now()).await;
        if !unpaused.is_empty() {
            tracing::warn!(cards = ?unpaused, "board: cards the engine had paused (not the person) un-paused");
        }
        (Vec::new(), self.board_pass(true, Utc::now()))
    }

    /// Paused cards' threads hosted here keep their queues held (a doc
    /// reopened since lost the hold).
    pub(crate) fn hold_paused_queues(&self) {
        let paused: Vec<String> = self.orchestration().scan(|state| {
            state.items.iter().filter(|i| !i.removed && i.paused()).flat_map(|i| i.threads.iter().cloned()).collect()
        });
        for t in paused {
            self.doc_host_ref().hold_queue(&t);
        }
    }

    /// Construct an open [`Ask`] row for `card` without writing it yet.
    pub(crate) fn build_item_ask(
        from: &str,
        card: &WorkItem,
        ask: ItemAsk,
        kind: Option<AskKind>,
        origin: AskOrigin,
        now: DateTime<Utc>,
    ) -> Ask {
        let default_kind = if ask.options.is_empty() { AskKind::Question } else { AskKind::Decision };
        Ask {
            id: uuid::Uuid::new_v4().simple().to_string(),
            from_chat: from.to_owned(),
            orchestrator_id: card.orchestrator_id.clone(),
            item_id: Some(card.id.clone()),
            kind: kind.unwrap_or(default_kind),
            question: ask.question.trim().to_owned(),
            options: ask.options.into_iter().filter(|o| !o.label.trim().is_empty()).collect(),
            urgent: ask.urgent,
            state: AskState::Open,
            answer: None,
            created_at: now,
            answered_at: None,
            dump_id: None,
            route_id: None,
            quiet: false,
            origin,
            turn_id: None,
            updated_at: None,
            escalated_at: None,
            answered_via: None,
            images: Vec::new(),
            recommendation: ask.recommendation.filter(|r| !r.is_empty()),
            links: Vec::new(),
            context: ask.context.filter(|c| !c.trim().is_empty()),
            deferred_until: None,
            action: None,
            proposal: None,
        }
    }

    /// The person pauses card `id`: its threads stopped (the stop button's
    /// command) and their queues held; it waits in Planned, "Paused by you".
    pub(crate) fn pause_item(&self, id: &str, now: DateTime<Utc>) -> Result<Value, RpcError> {
        let orch = self.orchestration();
        let initial = orch
            .item(id)
            .filter(|c| !c.removed)
            .ok_or_else(|| RpcError::Failed(format!("No board item {id}")))?;
        let mut locked_threads = initial.threads.clone();
        locked_threads.sort_unstable();
        locked_threads.dedup();
        enum PauseAttempt {
            AlreadyPaused,
            Paused(WorkItem),
        }
        enum PauseRetry {
            ThreadsChanged(Vec<String>),
            Err(RpcError),
        }
        let known = self.known_change_requests();
        // Acquire sorted `queue_gate`s for the card's threads, verify inside the
        // registry write that the normalized thread set matches in BOTH
        // directions (retrying on any addition OR removal), commit `paused_at`,
        // and atomically hold + queue pause-bound interrupts on every locally
        // hosted thread before releasing the gates. An already-paused card is a
        // complete no-op for queue holds.
        let card = loop {
            let result = self.doc_host_ref().hold_queues_during_checked(&locked_threads, || {
                orch.workspace().write_orchestration(|doc| {
                    let Some(item) = doc.work_item(id).filter(|c| !c.removed) else {
                        return Err(PauseRetry::Err(RpcError::Failed(format!("No board item {id}"))));
                    };
                    if item.paused() {
                        return Ok((PauseAttempt::AlreadyPaused, None));
                    }
                    if doc.board_card(id).is_some_and(|c| c.closed.is_some()) {
                        return Err(PauseRetry::Err(RpcError::Failed(
                            "That card is done: reopen it first".into(),
                        )));
                    }
                    let mut current_threads = item.threads.clone();
                    current_threads.sort_unstable();
                    current_threads.dedup();
                    if current_threads != locked_threads {
                        return Err(PauseRetry::ThreadsChanged(current_threads));
                    }
                    let mut paused_item = item.clone();
                    Self::with_card_in_doc(doc, &known, id, now, |row, item| {
                        item.paused_at = Some(now);
                        item.waiting = None;
                        // (Paused, nothing is checked or on its way.)
                        row.stall = None;
                        row.checking = None;
                        row.work_at = row.work_at.filter(|sent| *sent < now);
                        paused_item = item.clone();
                    });
                    Ok((PauseAttempt::Paused(paused_item), Some((id.to_owned(), now))))
                })
            });
            match result {
                Ok(PauseAttempt::AlreadyPaused) => return Ok(json!({ "id": id })),
                Ok(PauseAttempt::Paused(card)) => break card,
                Err(PauseRetry::ThreadsChanged(next_threads)) => locked_threads = next_threads,
                Err(PauseRetry::Err(err)) => return Err(err),
            }
        };
        for t in &card.threads {
            // Locally hosted threads already had pause-bound interrupts queued
            // atomically under `queue_gate`; forward a pause-bound request to
            // remote threads so the host validates this exact pause under its
            // own queue gate and ignores delayed/superseded pauses. A host
            // that can't (an older engine drops the command, a Cloud machine
            // can't read the card) is sent the plain stop it always took.
            if self.doc_host_ref().is_host(t) {
                continue;
            }
            let stop = if self.validates_pause(t) {
                zeron_doc::SessionCommandPayload::PauseInterrupt { item_id: id.to_owned(), paused_at: now }
            } else {
                zeron_doc::SessionCommandPayload::Interrupt {}
            };
            if let Err(error) = self.doc_host_ref().queue_command(t, stop) {
                tracing::warn!(%error, thread = %t, "board: a paused card's thread wasn't stopped");
            }
        }
        orch.comms().say(CommKind::Message, YOU, card.orchestrator_id.as_deref().unwrap_or(YOU), &format!("Paused: {}", one_line(&card.title, 80)));
        tracing::info!(card = %id, title = %card.title, threads = ?card.threads, "board: the person paused a card");
        self.derive_cards(&[id.to_owned()], Mover::You, now);
        Ok(json!({ "id": id }))
    }

    /// Whether `chat`'s host checks a `PauseInterrupt` against its card
    /// (`ORCHESTRATION_PAUSE_V1`, never a Cloud machine: it can't read the
    /// cards).
    fn validates_pause(&self, chat: &str) -> bool {
        let Some(host) = self.workspace_host().chat(chat).ok().flatten().map(|c| c.device_id) else {
            return false;
        };
        self.orchestration().workspace().read_devices().unwrap_or_default().iter().any(|d| {
            d.id == host
                && !zeron_proto::is_cloud_device(&d.id, &d.platform)
                && d.supports(zeron_proto::capabilities::ORCHESTRATION_PAUSE_V1)
        })
    }

    /// The person resumes paused card `id`: its threads' held messages
    /// sent, else each told to carry on; with no thread, it is started. A
    /// card that isn't paused but Stopped (its thread stopped on purpose) is
    /// continued the same way: Continue on the board.
    /// `carry_on: false` only takes the pause off (an older app's drag to a
    /// waiting column): its held messages still go, nothing else is sent.
    pub(crate) async fn resume_item(&self, id: &str, carry_on: bool, now: DateTime<Utc>) -> Result<Value, RpcError> {
        self.resume_card(id, carry_on, false, now).await
    }

    /// The person reopens closed card `id` and starts it again (dropped on
    /// Running): open, then resumed as a paused card is, in one move said
    /// as both ("You reopened and started it").
    pub(crate) async fn reopen_start(&self, id: &str, now: DateTime<Utc>) -> Result<Value, RpcError> {
        let known = self.known_change_requests();
        let reopened = self.orchestration().workspace().write_orchestration(|doc| -> Result<bool, RpcError> {
            let Some(item) = doc.work_item(id).filter(|c| !c.removed) else {
                return Err(RpcError::Failed(format!("No board item {id}")));
            };
            let was_closed = doc.board_card(id).is_some_and(|c| c.closed.is_some())
                || (doc.board_card(id).is_none()
                    && matches!(item.state, WorkState::Done | WorkState::Dropped));
            if !was_closed {
                return Ok(false);
            }
            Self::with_card_in_doc(doc, &known, id, now, |row, item| {
                row.closed = None;
                // (Its thread's old word doesn't close it again.)
                row.word = None;
                row.stall = None;
                item.approved_at = None;
            });
            Ok(true)
        })?;
        if !reopened {
            return Ok(json!({ "id": id }));
        }
        self.orchestration().board().reopened(id);
        self.resume_card(id, true, true, now).await
    }

    async fn resume_card(&self, id: &str, carry_on: bool, reopened: bool, now: DateTime<Utc>) -> Result<Value, RpcError> {
        let orch = self.orchestration();
        let initial = orch
            .item(id)
            .filter(|c| !c.removed)
            .ok_or_else(|| RpcError::Failed(format!("No board item {id}")))?;
        let mut locked_threads = initial.threads.clone();
        locked_threads.sort_unstable();
        locked_threads.dedup();
        // Stopped on purpose (not paused): Continue sends its threads on.
        let stopped = carry_on
            && !reopened
            && self
                .board_card(id)
                .is_some_and(|c| c.status == zeron_proto::orchestration::CardStatus::Stopped && c.closed.is_none());
        enum ResumeOutcome {
            AlreadyUnpaused,
            Resumed(WorkItem),
        }
        enum ResumeRetry {
            ThreadsChanged(Vec<String>),
            Err(RpcError),
        }
        let known = self.known_change_requests();
        // Claim the paused->unpaused transition (for explicit Resume) and
        // capture each locally hosted thread's `hold_gen` under their sorted
        // `queue_gate` mutexes so:
        // 1. At most one overlapping explicit Resume consumes a card's pause.
        // 2. Any later `Pause` bumps `hold_gen` strictly past our captured
        //    values and supersedes this Resume.
        let (card, hold_gens) = loop {
            let result = self.doc_host_ref().capture_hold_gens_during(&locked_threads, || {
                orch.workspace().write_orchestration(|doc| {
                    let Some(item) = doc.work_item(id).filter(|c| !c.removed) else {
                        return Err(ResumeRetry::Err(RpcError::Failed(format!("No board item {id}"))));
                    };
                    if !reopened && !item.paused() && !stopped {
                        return Ok(ResumeOutcome::AlreadyUnpaused);
                    }
                    let mut current_threads = item.threads.clone();
                    current_threads.sort_unstable();
                    current_threads.dedup();
                    if current_threads != locked_threads {
                        return Err(ResumeRetry::ThreadsChanged(current_threads));
                    }
                    let mut resumed_item = item.clone();
                    Self::with_card_in_doc(doc, &known, id, now, |row, item| {
                        item.paused_at = None;
                        row.held = false;
                        resumed_item = item.clone();
                    });
                    Ok(ResumeOutcome::Resumed(resumed_item))
                })
            });
            match result {
                Ok((ResumeOutcome::AlreadyUnpaused, _)) => return Ok(json!({ "id": id })),
                Ok((ResumeOutcome::Resumed(card), hold_gens)) => break (card, hold_gens),
                Err(ResumeRetry::ThreadsChanged(next_threads)) => locked_threads = next_threads,
                Err(ResumeRetry::Err(err)) => return Err(err),
            }
        };
        // Sent on: a thread of it archived meanwhile (by hand, or an engine
        // from before) is brought back first, so the card goes on with it.
        if carry_on {
            for t in &card.threads {
                if self.workspace_host().chat(t).ok().flatten().is_some_and(|c| c.archived) {
                    match orch.workspace().set_chat_archived(t, false) {
                        Ok(_) => tracing::info!(card = %id, thread = %t, "board: unarchived a thread to send it on"),
                        Err(error) => tracing::warn!(%error, card = %id, thread = %t, "board: a thread couldn't be unarchived"),
                    }
                }
            }
        }
        let live: Vec<String> = card
            .threads
            .iter()
            .filter(|t| self.workspace_host().chat(t).ok().flatten().is_some_and(|c| !c.archived))
            .cloned()
            .collect();
        let said = if reopened {
            "Reopened and started"
        } else if stopped {
            "Continued"
        } else {
            "Resumed"
        };
        orch.comms().say(CommKind::Message, YOU, card.orchestrator_id.as_deref().unwrap_or(YOU), &format!("{said}: {}", one_line(&card.title, 80)));
        tracing::info!(card = %id, title = %card.title, carry_on, threads = ?card.threads, "board: the person resumed a paused card");
        // Its threads' held messages go now, bound to the hold_gen captured when
        // this Resume cleared the pause AND requiring that no other paused card
        // still holds a shared thread.
        let mut released = std::collections::HashSet::new();
        let mut superseded = std::collections::HashSet::new();
        for t in &live {
            let expected_gen = hold_gens.get(t).copied();
            let orch_check = orch.clone();
            let card_id = id.to_owned();
            let thread_check = t.clone();
            match self
                .doc_host_ref()
                .release_queue_for_hold_gen(t, expected_gen, move || {
                    orch_check.item(&card_id).is_some_and(|c| !c.removed && !c.paused())
                        && !paused_thread(&orch_check, &thread_check)
                })
                .await
            {
                Ok(Some(n)) if n > 0 => {
                    released.insert(t.clone());
                }
                Ok(Some(_)) => {}
                Ok(None) => {
                    if self.doc_host_ref().is_host(t) {
                        superseded.insert(t.clone());
                    }
                }
                Err(error) => tracing::warn!(%error, thread = %t, "board: a resumed card's held messages weren't sent"),
            }
        }
        if !carry_on {
            self.derive_cards(&[id.to_owned()], Mover::You, now);
            return Ok(json!({ "id": id }));
        }
        if live.is_empty() {
            // Nothing to resume: started afresh (or queued for its crew).
            let started = self.start_item(id, true);
            self.derive_cards(&[id.to_owned()], Mover::You, now);
            return started;
        }
        // Each thread carries on (its held messages, else told to), skipping
        // any thread superseded by a later Pause or still held by another paused card.
        for t in &live {
            if superseded.contains(t) {
                continue;
            }
            if released.contains(t) {
                self.work_sent(t, now);
            } else {
                let text = if reopened {
                    format!("[Reopened] The person reopened \"{}\" and started it again: carry on with it.", one_line(&card.title, 80))
                } else if stopped {
                    format!("[Continue] The person asked you to continue \"{}\": carry on where you were stopped.", one_line(&card.title, 80))
                } else {
                    format!("[Resumed] The person resumed \"{}\": carry on where you stopped.", one_line(&card.title, 80))
                };
                if self.doc_host_ref().is_host(t) {
                    let expected_gen = hold_gens.get(t).copied();
                    let admitted = self
                        .doc_host_ref()
                        .with_unheld_queue_for_hold_gen(
                            t,
                            expected_gen,
                            || {
                                orch.item(id).is_some_and(|c| !c.removed && !c.paused())
                                    && !paused_thread(&orch, t)
                            },
                            || {
                                super::ops::deliver(
                                    self,
                                    t,
                                    &text,
                                    None,
                                    super::ops::When::Next,
                                    Some(zeron_doc::Injected::resumed(&card.id)),
                                )
                            },
                        )
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    if let Some(res) = admitted {
                        res?;
                    }
                } else if orch.item(id).is_some_and(|c| !c.removed && !c.paused())
                    && !paused_thread(&orch, t)
                {
                    super::ops::deliver(self, t, &text, None, super::ops::When::Next, Some(zeron_doc::Injected::resumed(&card.id)))?;
                }
            }
        }
        self.derive_cards(&[id.to_owned()], Mover::You, now);
        Ok(json!({ "id": id }))
    }
}

/// The threads of a paused card: an agent's message to one waits in its
/// queue until the person resumes the card.
pub(crate) fn paused_thread(orch: &Orchestration, chat: &str) -> bool {
    paused_card_of(orch, chat).is_some()
}

/// The paused card `chat` is a thread of, if any (its id).
pub(crate) fn paused_card_of(orch: &Orchestration, chat: &str) -> Option<String> {
    orch.workspace().read_orchestration_with(|doc| {
        doc.work_items_where(|i| !i.removed && i.paused() && i.threads.iter().any(|t| t == chat))
            .into_iter()
            .next()
            .map(|i| i.id)
    })
}

/// What a paused card's held sends say why: the person paused it.
pub(crate) fn held_reason(card: &str) -> String {
    format!("card {card} is paused by the person")
}

/// The note the board check set when it paused a card itself (before only
/// the person could): such a pause had no person behind it.
pub(crate) const ENGINE_PAUSE_NOTE: &str = "Paused: its thread was stopped";

/// Whether `card`'s pause was the board check's own, not the person's: it
/// carries the check's note (the person's Pause clears any note).
pub(crate) fn engine_paused(card: &WorkItem) -> bool {
    card.paused()
        && card.check.as_ref().is_some_and(|c| c.kind == CheckKind::Moved && c.note == ENGINE_PAUSE_NOTE)
}

#[cfg(test)]
#[path = "board_checks_tests.rs"]
mod tests;