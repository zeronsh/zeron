//! Where a card is on the board, worked out from facts. Pure.
//!
//! Nobody sets a card's column. [`derive`] reads what is known of it (its
//! threads as the engine runs them, the asks on it, its finish line, what
//! the person did) and walks the ladder, first yes wins:
//!
//! 1. **It crossed its finish line: Done.** Closed already (a closing is
//!    recorded once, [`Closed`]), or crossing it now: its thread's done
//!    report stands (no more work sent since, nothing asked, its
//!    orchestrator's turn on it over), its branch landed, its PR merged or
//!    closed. Accept is only the person's.
//! 2. **An open ask to the person, not put off: Needs you.** An agent's
//!    ask, or the engine's own: its thread stopped on an error (Retry /
//!    Drop), a result or PR to look at, nothing moving. A thread waiting
//!    for the person's answer in its own chat counts too.
//! 3. **An agent is provably on it: Running.** One of: a thread of it is
//!    working or held on its own background work or subagents, or stopped
//!    by a usage limit it will be resumed from; work sent to one of its
//!    threads is on its way; a thread is being resumed after a restart; its
//!    orchestrator has a turn on it (its report, the person's answer, a
//!    card made inside the turn), or is in a turn as its thread's turn
//!    ends. "Orchestrator checking" only then, never for an idle
//!    orchestrator. Every one of these ends by itself: none can hold a card
//!    in Running for good. A thread's turn that ended a moment ago while its
//!    orchestrator is idle is not work: Planned, "Thread idle" (waiting on
//!    its orchestrator), on the stall clock as before.
//!    **Stopped on purpose** is read first after a live thread, work on its
//!    way or a resume: a thread the person or its orchestrator stopped,
//!    sent nothing since, is Planned, "Stopped": never checking, never
//!    stalled, never nudged about, until someone sends it on.
//! 4. **Its asks are all put off: Snoozed**, until the first comes back.
//! 5. **Paused by the person, waiting on another card, held, or never
//!    started: Planned.** A held card (kept for later, or left alone after
//!    the engine's question about it was dismissed) is Running only while a
//!    thread of it works, and never stalls: it waits until it is started,
//!    resumed or let go.
//! 6. **None of the above (started, nobody on it, nobody asked): stalled.**
//!    Quietly, in Planned ("Stalled"): never a question to the person. The
//!    engine nudges its orchestrator with the three real choices (continue,
//!    ask, close), every stalled card of that orchestrator in one message,
//!    never while it is in a turn, and again while nothing moves on it:
//!    [`NUDGE_BACKOFF_SECS`] apart, then hourly. Only when the orchestrator
//!    itself can't act (paused, stopped with its queue held, errored,
//!    limited with no switch, silent for [`UNANSWERED_SECS`]) is the person
//!    told, once per orchestrator (`board.rs`, `sync_stall_notice`). Never
//!    while a thread of it is busy by its session (a background task, a
//!    blocked wait, its terminal at work: Running, waiting on that), nor
//!    until [`STALL_SETTLE_SECS`] after the last thing its threads did.
//!
//! [`derive`] also says what the engine must do for the place to be true
//! ([`Act`]): record a closing, raise or resolve one of its own asks, wake
//! the orchestrator. `board.rs` gathers the facts and applies the result.

use chrono::{DateTime, Duration as TimeDelta, Utc};
use zeron_proto::orchestration::{
    Ask, AskOrigin, AskState, BoardCard, CardStatus, CheckWhy, Checking, CloseHow, FinishKind, LinkKind, Mover, Place,
    ReportState, RouteState, WorkItem, prompt_text::one_line,
};

use super::board_checks::{Pr, Thread};

/// How long after a thread's turn ended its card is left where it is: what
/// the turn ended on (a report, a question to the person, its next turn, a
/// usage limit's mark) is on its way.
pub(crate) const HANDOFF_SECS: i64 = 30;
/// How long after the last turn on a card ended (its thread's, or its
/// orchestrator's) the engine waits before it calls the card stalled and
/// wakes its orchestrator: a turn that ends is often a moment from the
/// next (a wait it didn't declare, a reply on its way).
pub(crate) const STALL_SETTLE_SECS: i64 = 90;
/// How long work sent to a thread counts as on its way before the thread
/// shows it (its turn starting, a step).
pub(crate) const IN_FLIGHT_SECS: i64 = 120;
/// How long an orchestrator woken for a card has to start that turn.
pub(crate) const CHECK_HANDOFF_SECS: i64 = 90;
/// How long after a nudge about its stalled cards an orchestrator that
/// hasn't moved them is nudged again: the first gap, the second, the third,
/// then every one after.
pub(crate) const NUDGE_BACKOFF_SECS: [i64; 4] = [2 * 60, 10 * 60, 30 * 60, 60 * 60];
/// How long an orchestrator may leave every nudge unanswered (no turn
/// started since its stalled cards were found) before the person is told it
/// isn't picking them up.
pub(crate) const UNANSWERED_SECS: i64 = 2 * 60 * 60;

/// When an orchestrator told about stalled cards `nudges` times already is
/// nudged again: [`NUDGE_BACKOFF_SECS`] after `last`.
pub(crate) fn next_nudge(last: DateTime<Utc>, nudges: u32) -> DateTime<Utc> {
    let i = (nudges.max(1) as usize - 1).min(NUDGE_BACKOFF_SECS.len() - 1);
    last + TimeDelta::seconds(NUDGE_BACKOFF_SECS[i])
}

/// One of a card's threads, as the ladder reads it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ThreadFact {
    pub id: String,
    pub standing: Thread,
    /// Its turn ended into a wait on its own background work or subagents:
    /// what on.
    pub waiting: Option<String>,
    /// Waiting for the person's answer in its own chat.
    pub awaiting_input: bool,
    /// Stopped by its usage limit and waiting for the reset (when known).
    pub limited: Option<Option<DateTime<Utc>>>,
    /// When it last did anything.
    pub active_at: Option<DateTime<Utc>>,
    /// When its last turn ended.
    pub ended_at: Option<DateTime<Utc>>,
    /// It was last given work for another open card: its being at work says
    /// nothing of this one.
    pub elsewhere: bool,
    /// At work when the engine stopped, its resume on its way.
    pub resuming: bool,
    /// Not live, but its session says it isn't idle either: a background
    /// task of its own, a blocked wait, its terminal at work
    /// ([`Thread::busy`]): what on. Never stalled under it.
    pub busy: Option<String>,
}

impl ThreadFact {
    fn live(&self) -> bool {
        matches!(self.standing, Thread::Live { .. }) && !self.elsewhere
    }

    fn gone(&self) -> bool {
        self.standing == Thread::Gone
    }
}

/// A card's orchestrator, as the ladder reads it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Owner {
    /// It can be woken for the card: a standard orchestrator, not paused or
    /// archived, its chat there.
    pub wakeable: bool,
    /// It has a crew. A bot without one works its cards in its own chat:
    /// one it isn't on waits for its next turn, never stalled.
    pub crew: bool,
    /// In a turn now.
    pub live: bool,
    /// When its latest turn started, and when its last one ended.
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    /// When it was last nudged about any stalled card of its (the nudge is
    /// one message for all of them).
    pub nudged_at: Option<DateTime<Utc>>,
}

/// The Brain dump route a card came from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RouteFact {
    pub state: RouteState,
    /// What its route left the person to look at.
    pub review: Option<String>,
    /// The route's target does the card's work itself (its thread, or its
    /// orchestrator with no thread on the card): the route's end is the
    /// card's report. Not once other threads were put on it.
    pub ends_it: bool,
}

/// Everything [`derive`] reads of one card.
#[derive(Debug, Clone)]
pub(crate) struct Facts<'a> {
    pub item: &'a WorkItem,
    /// Its row: only the facts in it are read (the finish line, how it
    /// closed, its thread's last word…), never the place it gave before.
    pub card: &'a BoardCard,
    pub threads: Vec<ThreadFact>,
    /// Every ask about it: on it, or from one of its threads on no card.
    pub asks: Vec<&'a Ask>,
    pub owner: Option<Owner>,
    /// The cards it waits on that aren't closed (their titles).
    pub waits_on: Vec<String>,
    pub route: Option<RouteFact>,
    /// Its PR links, as last looked up.
    pub prs: Vec<Pr>,
    /// Its branch has landed in its target: the commit, short.
    pub merged: Option<String>,
    /// The ask the engine keeps for its orchestrator's open PRs.
    pub pr_ask: Option<&'a Ask>,
}

/// An ask the engine raises for a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Raise {
    /// Its thread stopped on an error: Retry / Drop.
    Failed,
    /// A result to accept (its line, when its route left one): Looks good,
    /// or what to change.
    Review(Option<String>),
}

/// What the engine does for the place to be true.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Act {
    /// The closing no longer stands (more work was sent): cleared.
    Reopen,
    /// It crossed its finish line: recorded.
    Close { how: CloseHow, note: Option<String> },
    /// Its orchestrator's turn on it is over (or never came).
    ClearChecking,
    Raise(Raise),
    /// Its PR is open and its thread finished: it joins its orchestrator's
    /// PR ask.
    JoinPrAsk,
    /// An ask of the engine's own whose condition cleared: closed
    /// "resolved: why".
    Resolve { ask: String, why: String },
    /// Nothing is moving on it: it is stalled from now.
    StallBegin,
    /// Its orchestrator is nudged about it now (with every other stalled
    /// card of its, in one message).
    Nudge,
    /// Something moves on it again.
    ClearStall,
    /// Its thread works again, started after the pause: no longer paused.
    Unpause,
    /// Threads archived or gone: off the card, kept as chat links.
    DropThreads(Vec<String>),
}

/// What decided the place (the move's reason is made from it).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Why {
    Closed { how: CloseHow, by: Mover, note: Option<String> },
    /// An ask is open: its question.
    Asked(String),
    /// Its thread waits for the person in its own chat.
    AwaitingInput,
    Failed,
    /// Nothing moves on it: its orchestrator is nudged.
    Stalled,
    Review,
    ThreadLive,
    WorkSent,
    Resuming,
    OwnerChecking(CheckWhy),
    /// A thread's turn just ended, or the engine's own check runs.
    Settling,
    Snoozed,
    Paused,
    /// Its thread was stopped on purpose and nothing was sent to it since.
    Stopped,
    After(String),
    Held,
    NotStarted,
}

/// A card's place and what goes with it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Derived {
    pub place: Place,
    pub status: CardStatus,
    pub note: Option<String>,
    pub until: Option<DateTime<Utc>>,
    /// Its open asks, the one to answer first first.
    pub asks: Vec<String>,
    pub why: Why,
    pub acts: Vec<Act>,
    /// When to work it out again though nothing changed (a timed fact runs
    /// out).
    pub recheck: Option<DateTime<Utc>>,
}

impl Derived {
    fn at(place: Place, status: CardStatus, why: Why) -> Self {
        Derived { place, status, note: None, until: None, asks: Vec::new(), why, acts: Vec::new(), recheck: None }
    }
}

/// The earlier of two optional times.
fn sooner(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Whether `checking` still holds for `owner` at `now`: `Ok(until)` while it
/// does (`until`: when to look again, for a turn still to come), `Err(())`
/// once its turn is over or never came.
fn checking_holds(checking: &Checking, owner: Option<&Owner>, now: DateTime<Utc>) -> Result<Option<DateTime<Utc>>, ()> {
    let Some(owner) = owner.filter(|o| o.wakeable) else { return Err(()) };
    if owner.live {
        return Ok(None);
    }
    // The turn that was on it has ended: one started after the check began;
    // or, for a card made inside a turn, that turn itself.
    let ran_since = owner.started_at.is_some_and(|s| s > checking.since);
    let ended_since = owner.ended_at.is_some_and(|e| e > checking.since);
    if ran_since || (checking.why == CheckWhy::Created && ended_since) {
        return Err(());
    }
    // A turn still to come (a wake waits out its debounce, a message is on
    // its way): it has this long to start.
    let from = owner.ended_at.map_or(checking.since, |e| e.max(checking.since));
    let until = from + TimeDelta::seconds(CHECK_HANDOFF_SECS);
    if now < until { Ok(Some(until)) } else { Err(()) }
}

/// Where `f`'s card is at `now`, and what the engine does about it. Pure.
pub(crate) fn derive(f: &Facts, now: DateTime<Utc>) -> Derived {
    let (item, card) = (f.item, f.card);
    let mut acts: Vec<Act> = Vec::new();
    let mut recheck: Option<DateTime<Utc>> = None;

    // ── Facts, read once ────────────────────────────────────────────────────
    let here: Vec<&ThreadFact> = f.threads.iter().filter(|t| !t.gone()).collect();
    let live: Vec<&ThreadFact> = here.iter().copied().filter(|t| t.live()).collect();
    let last_active = f.threads.iter().filter_map(|t| t.active_at).max();
    // Work sent to a thread that hasn't shown it yet (by its session, a
    // report, an outcome of its route).
    let shown = [last_active, card.heard_at].into_iter().flatten().max();
    let in_flight = card.work_at.is_some_and(|sent| {
        shown.is_none_or(|a| a < sent) && now - sent < TimeDelta::seconds(IN_FLIGHT_SECS) && !item.paused()
    });
    if in_flight {
        recheck = sooner(recheck, card.work_at.map(|s| s + TimeDelta::seconds(IN_FLIGHT_SECS)));
    }
    let resuming = here.iter().any(|t| t.resuming && !t.elsewhere);
    let working = !live.is_empty() || in_flight || resuming;
    // A thread of it was stopped on purpose (the person, or its orchestrator)
    // and nothing was sent to it since. (A turn the engine's own stop cut
    // off is being resumed instead.)
    let stopped = here
        .iter()
        .filter(|t| !t.elsewhere && !t.resuming)
        .filter_map(|t| match t.standing {
            Thread::Stopped { at } => Some(at),
            _ => None,
        })
        .max()
        .filter(|at| card.work_at.is_none_or(|sent| sent <= *at));
    // Its orchestrator is in a turn now.
    let owner_live = f.owner.as_ref().is_some_and(|o| o.live);
    // What an idle card waits on, when it has an orchestrator: what its
    // thread reported, or its thread's turn, for that orchestrator's next
    // turn.
    let idle_note = f.owner.as_ref().map(|_| {
        let reported = card.word.as_ref().is_some_and(|w| card.work_at.is_none_or(|sent| w.at >= sent));
        if reported { REPORTED_WAITING } else { IDLE_WAITING }.to_owned()
    });
    // A thread's turn ended a moment ago.
    let just_ended = here
        .iter()
        .filter(|t| !t.elsewhere)
        .filter_map(|t| t.ended_at)
        .max()
        .map(|e| e + TimeDelta::seconds(HANDOFF_SECS))
        .filter(|until| now < *until);
    // Its orchestrator's turn on it.
    let mut checking = card.checking.as_ref();
    let mut checking_until = None;
    if let Some(c) = checking {
        match checking_holds(c, f.owner.as_ref(), now) {
            Ok(until) => checking_until = until,
            Err(()) => {
                acts.push(Act::ClearChecking);
                checking = None;
            }
        }
    }
    recheck = sooner(recheck, checking_until);

    // ── 0. A closing that no longer stands ──────────────────────────────────
    // More work was sent to its thread after an agent's word closed it. (A
    // closing the engine checked itself, or the person's own, stands.)
    let mut closed = card.closed.as_ref();
    if let Some(c) = closed
        && c.by != Mover::You
        && matches!(c.how, CloseHow::Report | CloseHow::Closed | CloseHow::Mapped | CloseHow::Other)
        && card.work_at.is_some_and(|sent| sent > c.at)
    {
        acts.push(Act::Reopen);
        closed = None;
    }

    // ── Asks ────────────────────────────────────────────────────────────────
    let mine = |a: &Ask| a.item_id.as_deref() == Some(item.id.as_str());
    let mut open: Vec<&Ask> = f.asks.iter().copied().filter(|a| a.state == AskState::Open).collect();
    // The engine's own asks whose condition cleared close themselves.
    let resolve = |open: &mut Vec<&Ask>, acts: &mut Vec<Act>, origin: AskOrigin, why: &str| {
        open.retain(|a| {
            let gone = a.origin == origin && mine(a);
            if gone {
                acts.push(Act::Resolve { ask: a.id.clone(), why: why.to_owned() });
            }
            !gone
        });
    };
    // A card done or dropped: every question about it closes with it,
    // whoever asked (nothing is left to decide).
    let resolve_every = |open: &mut Vec<&Ask>, acts: &mut Vec<Act>, why: &str| {
        open.retain(|a| {
            if mine(a) {
                acts.push(Act::Resolve { ask: a.id.clone(), why: why.to_owned() });
            }
            !mine(a)
        });
    };

    // A question about its stall the engine asked the person before stalls
    // became its orchestrator's alone: superseded, closed. (Its stall starts
    // over, with nudges.)
    let mut superseded = false;
    open.retain(|a| {
        let old = a.origin == AskOrigin::Stall && mine(a);
        if old {
            acts.push(Act::Resolve { ask: a.id.clone(), why: SUPERSEDED.to_owned() });
            superseded = true;
        }
        !old
    });
    let stall = card.stall.as_ref().filter(|s| !superseded && s.ask.is_none());
    if card.stall.is_some() && stall.is_none() {
        acts.push(Act::ClearStall);
    }
    let clear_stall = |acts: &mut Vec<Act>| {
        if stall.is_some() && !acts.contains(&Act::ClearStall) {
            acts.push(Act::ClearStall);
        }
    };

    // ── 1. Its finish line ──────────────────────────────────────────────────
    if let Some(c) = closed {
        resolve_every(&mut open, &mut acts, if c.dropped() { CARD_DROPPED } else { CARD_DONE });
        clear_stall(&mut acts);
        if card.checking.is_some() && !acts.contains(&Act::ClearChecking) {
            acts.push(Act::ClearChecking);
        }
        let (place, status) =
            if c.dropped() { (Place::Dropped, CardStatus::Dropped) } else { (Place::Done, CardStatus::Done) };
        return Derived {
            acts,
            ..Derived::at(place, status, Why::Closed { how: c.how, by: c.by, note: c.note.clone() })
        };
    }
    let reports = f.owner.is_some();
    // Its thread's word, standing: done, and no work sent since.
    let said_done =
        card.word.as_ref().is_some_and(|w| w.state == ReportState::Done && card.work_at.is_none_or(|sent| w.at >= sent));
    // A routed card whose route's target does its work: the route's end.
    // A thread that reports to nobody: its turn completed with nothing left.
    let route_done = f.route.as_ref().is_some_and(|r| r.ends_it && r.state == RouteState::Done);
    // (A turn that ended since the card was made: a chat put on the board
    // after its last turn hasn't done the card's work.)
    let turns_done = !here.is_empty()
        && here.iter().all(|t| {
            t.standing == Thread::Finished && !t.elsewhere && t.ended_at.or(t.active_at).is_some_and(|e| e >= item.created_at)
        })
        && just_ended.is_none();
    let finished = said_done || route_done || (!reports && f.route.is_none() && turns_done);
    // A route that ended (done or failed) says its target went to rest; its
    // session may show the turn a moment longer. Unless work was sent since.
    let route_rests = f.route.as_ref().is_some_and(|r| r.ends_it && matches!(r.state, RouteState::Done | RouteState::Failed))
        && card.work_at.is_none_or(|sent| card.heard_at.is_some_and(|heard| heard >= sent));
    let working = working && !route_rests;
    let just_ended = just_ended.filter(|_| !route_rests);
    let at_rest = !working && checking.is_none();
    let crossing = match card.finish.line {
        // (Checked by the engine itself, once nothing works on it: a branch
        // nobody has committed to yet is contained in its target too.)
        FinishKind::Merged => f.merged.as_ref().filter(|_| !working).map(|sha| (CloseHow::Merged, Some(sha.clone()))),
        FinishKind::Pr => {
            (!working && !f.prs.is_empty() && f.prs.iter().all(|p| p.open == Some(false))).then_some((CloseHow::Pr, None))
        }
        FinishKind::Accept => None,
        FinishKind::Report | FinishKind::Other => {
            let review = f.route.as_ref().is_some_and(|r| r.ends_it && r.review.is_some());
            // (A paused card is the person's: no agent's word closes it.)
            (finished && !review && at_rest && open.is_empty() && !item.paused())
                .then(|| (CloseHow::Report, card.word.as_ref().filter(|_| said_done).map(|w| w.summary.clone())))
        }
    };
    if let Some((how, note)) = crossing {
        resolve_every(&mut open, &mut acts, CARD_DONE);
        clear_stall(&mut acts);
        if card.checking.is_some() && !acts.contains(&Act::ClearChecking) {
            acts.push(Act::ClearChecking);
        }
        acts.push(Act::Close { how, note: note.clone() });
        return Derived {
            acts,
            ..Derived::at(Place::Done, CardStatus::Done, Why::Closed { how, by: Mover::Engine, note })
        };
    }

    // ── 2. Needs the person ─────────────────────────────────────────────────
    if working {
        resolve(&mut open, &mut acts, AskOrigin::BoardCheck, "its thread is working again");
        resolve(&mut open, &mut acts, AskOrigin::Review, "its thread is working again");
    }
    let mut raised: Option<(CardStatus, Why)> = None;
    if !working && just_ended.is_none() && !card.held && !item.paused() {
        // What the card last did: an ask of the engine's raised since then
        // and closed was its one question about that (asked once: a
        // dismissal isn't asked again).
        let last_change = [card.work_at, shown].into_iter().flatten().max();
        let has = |origin: AskOrigin| {
            f.asks.iter().any(|a| {
                a.origin == origin
                    && mine(a)
                    && (a.state == AskState::Open || last_change.is_none_or(|then| a.created_at >= then))
            })
        };
        // Its thread stopped on an error (and nothing was sent to it since),
        // or the route whose target does its work failed.
        let errored = here.iter().any(|t| {
            !t.elsewhere
                && matches!(t.standing, Thread::Errored { at } if card.work_at.is_none_or(|sent| at.is_none_or(|a| a >= sent)))
        }) || f.route.as_ref().is_some_and(|r| r.ends_it && r.state == RouteState::Failed);
        if errored {
            if !has(AskOrigin::BoardCheck) {
                acts.push(Act::Raise(Raise::Failed));
                raised = Some((CardStatus::Failed, Why::Failed));
            }
        } else if checking.is_none() {
            // Something for the person to look at, once its work rests.
            let review_line = f.route.as_ref().filter(|r| r.ends_it).and_then(|r| r.review.clone());
            let to_accept = (card.finish.line == FinishKind::Accept && (finished || turns_done))
                || (route_done && review_line.is_some());
            // (Its PR open, or not looked up yet, and nothing working on it:
            // its thread done, stopped or gone.)
            let pr_open =
                card.finish.line == FinishKind::Pr && !f.prs.is_empty() && f.prs.iter().any(|p| p.open != Some(false));
            if to_accept && !has(AskOrigin::Review) {
                acts.push(Act::Raise(Raise::Review(review_line)));
                raised = Some((CardStatus::Review, Why::Review));
            } else if pr_open {
                acts.push(Act::JoinPrAsk);
                // Its orchestrator's PR ask stands for it: put off, the card
                // is too.
                match f.pr_ask.filter(|a| a.state == AskState::Open) {
                    Some(a) if !open.iter().any(|o| o.id == a.id) => open.push(a),
                    Some(_) => {}
                    None => raised = Some((CardStatus::Review, Why::Review)),
                }
            }
        }
    }
    let (mut awake, mut snoozed): (Vec<&Ask>, Vec<&Ask>) = open.iter().copied().partition(|a| !a.deferred(now));
    // The one to answer first: urgent, then the oldest.
    awake.sort_by(|a, b| b.urgent.cmp(&a.urgent).then(a.created_at.cmp(&b.created_at)).then(a.id.cmp(&b.id)));
    snoozed.sort_by(|a, b| a.deferred_until.cmp(&b.deferred_until).then(a.id.cmp(&b.id)));
    let ask_ids: Vec<String> = awake.iter().chain(snoozed.iter()).map(|a| a.id.clone()).collect();
    let status_of = |a: &Ask| match a.origin {
        AskOrigin::BoardCheck => CardStatus::Failed,
        AskOrigin::Review => CardStatus::Review,
        _ => CardStatus::Asked,
    };
    let why_of = |a: &Ask| match a.origin {
        AskOrigin::BoardCheck => Why::Failed,
        AskOrigin::Review => Why::Review,
        _ => Why::Asked(one_line(&a.question, 100)),
    };
    // (The first put-off ask to come back moves it.)
    let returns = snoozed.first().and_then(|a| a.deferred_until);
    if let Some(first) = awake.first() {
        clear_stall(&mut acts);
        return Derived {
            asks: ask_ids,
            acts,
            recheck: sooner(recheck, returns),
            ..Derived::at(Place::NeedsYou, status_of(first), why_of(first))
        };
    }
    if let Some((status, why)) = raised {
        clear_stall(&mut acts);
        return Derived { asks: ask_ids, acts, recheck, ..Derived::at(Place::NeedsYou, status, why) };
    }
    if let Some(t) = here.iter().find(|t| t.awaiting_input && !t.elsewhere) {
        let _ = t;
        clear_stall(&mut acts);
        return Derived {
            asks: ask_ids,
            note: Some("Answer in its thread".into()),
            acts,
            recheck,
            ..Derived::at(Place::NeedsYou, CardStatus::Asked, Why::AwaitingInput)
        };
    }

    // ── 3. An agent is provably on it ───────────────────────────────────────
    let running = |status: CardStatus, why: Why, note: Option<String>, until: Option<DateTime<Utc>>, mut acts: Vec<Act>| {
        // Something moves on it: a stall is over. (Not by the engine's own
        // check: the wake turn, a turn that just ended.) A held card stays
        // held: its thread answering a question isn't the card started, and
        // it goes back to Planned when the thread rests.
        let moving = !matches!(why, Why::OwnerChecking(CheckWhy::Stall) | Why::Settling);
        if moving {
            clear_stall(&mut acts);
        }
        Derived { note, until, asks: ask_ids.clone(), acts, recheck: sooner(recheck, returns), ..Derived::at(Place::Running, status, why) }
    };
    if !live.is_empty() {
        // Paused, and its thread started again after: the person's doing
        // (an agent's message to it would have been held).
        if let Some(paused) = item.paused_at
            && live.iter().any(|t| matches!(t.standing, Thread::Live { started_at } if started_at.is_none_or(|s| s > paused)))
        {
            acts.push(Act::Unpause);
        }
        let paused = item.paused() && !acts.contains(&Act::Unpause);
        if !paused {
            let working_now = live.iter().find(|t| t.waiting.is_none() && t.limited.is_none());
            let waiting = live.iter().find_map(|t| t.waiting.clone().filter(|_| t.limited.is_none()));
            let limited = live.iter().find_map(|t| t.limited);
            return match (working_now, waiting, limited) {
                (Some(_), _, _) => running(CardStatus::Working, Why::ThreadLive, None, None, acts),
                (None, Some(on), _) => running(CardStatus::Waiting, Why::ThreadLive, Some(on).filter(|s| !s.is_empty()), None, acts),
                // (Its reset passed: its resume is queued behind the others',
                // never "until" a time gone by.)
                (None, None, Some(Some(until))) if until <= now => {
                    running(CardStatus::Limited, Why::ThreadLive, Some(RESUMING_SHORTLY.to_owned()), None, acts)
                }
                (None, None, Some(until)) => {
                    let mut d = running(CardStatus::Limited, Why::ThreadLive, None, until, acts);
                    d.recheck = sooner(d.recheck, until);
                    d
                }
                (None, None, None) => running(CardStatus::Working, Why::ThreadLive, None, None, acts),
            };
        }
    }
    if in_flight {
        return running(CardStatus::Queued, Why::WorkSent, None, None, acts);
    }
    if resuming && !item.paused() {
        return running(CardStatus::Working, Why::Resuming, Some("Resuming".into()), None, acts);
    }
    // Stopped on purpose: it waits for someone to send it on. Not its
    // orchestrator's turn on it, not stalled, never nudged about.
    if stopped.is_some() && !item.paused() && !card.held {
        clear_stall(&mut acts);
        return Derived {
            asks: ask_ids,
            acts,
            recheck: sooner(recheck, returns),
            ..Derived::at(Place::Planned, CardStatus::Stopped, Why::Stopped)
        };
    }
    if let Some(c) = checking {
        return running(CardStatus::Checking, Why::OwnerChecking(c.why), None, None, acts);
    }
    if let Some(until) = just_ended
        && !item.paused()
        && !card.held
    {
        // Its orchestrator in a turn sees it now; idle, nothing runs on it.
        let mut d = if owner_live {
            running(CardStatus::Checking, Why::Settling, None, None, acts)
        } else {
            Derived { note: idle_note.clone(), acts, recheck, ..Derived::at(Place::Planned, CardStatus::Idle, Why::Settling) }
        };
        d.recheck = sooner(d.recheck, Some(until));
        return d;
    }

    // ── 4. Its asks are all put off ─────────────────────────────────────────
    if let Some(first) = snoozed.first() {
        clear_stall(&mut acts);
        return Derived {
            until: first.deferred_until,
            asks: ask_ids,
            acts,
            recheck: sooner(recheck, returns),
            ..Derived::at(Place::Snoozed, status_of(first), Why::Snoozed)
        };
    }

    // ── 5. Planned ──────────────────────────────────────────────────────────
    let planned = |status: CardStatus, why: Why, note: Option<String>, mut acts: Vec<Act>| {
        clear_stall(&mut acts);
        Derived { note, acts, recheck, ..Derived::at(Place::Planned, status, why) }
    };
    if item.paused() {
        return planned(CardStatus::Paused, Why::Paused, None, acts);
    }
    if let Some(first) = f.waits_on.first() {
        let note = match f.waits_on.len() - 1 {
            0 => one_line(first, 60),
            more => format!("{} and {more} more", one_line(first, 60)),
        };
        return planned(CardStatus::After, Why::After(first.clone()), Some(note), acts);
    }
    if card.held {
        return planned(CardStatus::Held, Why::Held, None, acts);
    }
    let gone: Vec<String> = f.threads.iter().filter(|t| t.gone()).map(|t| t.id.clone()).collect();
    // (A chat link is a thread the crew archive took off it.)
    let started = card.work_at.is_some()
        || !gone.is_empty()
        || here.iter().any(|t| t.standing != Thread::Idle && t.active_at.is_none_or(|a| a >= item.created_at))
        || f.route.as_ref().is_some_and(|r| r.ends_it)
        || item.links.iter().any(|l| l.kind == LinkKind::Chat);
    if !started {
        return planned(CardStatus::Next, Why::NotStarted, item.waiting.clone(), acts);
    }

    // ── 6. Stalled: started, nobody on it, nobody asked ─────────────────────
    // (Its archived threads come off it now: nothing is on its way to them.)
    if !gone.is_empty() {
        acts.push(Act::DropThreads(gone));
    }
    // (Its orchestrator in a turn: checking; idle: nothing runs on it.)
    let checking_d = |acts: Vec<Act>, until: DateTime<Utc>| {
        let (place, status, note) = if owner_live {
            (Place::Running, CardStatus::Checking, None)
        } else {
            (Place::Planned, CardStatus::Idle, idle_note.clone())
        };
        Derived { acts, note, recheck: sooner(recheck, Some(until)), ..Derived::at(place, status, Why::Settling) }
    };
    // A thread of it is busy with work of its own (a test suite in the
    // background, a blocked wait, its terminal): not stalled, and its
    // orchestrator isn't told to send it on, which could cut that work.
    if let Some(on) = here.iter().filter(|t| !t.elsewhere).find_map(|t| t.busy.clone()) {
        let mut d = running(CardStatus::Waiting, Why::ThreadLive, Some(on).filter(|s| !s.is_empty()), None, acts);
        d.recheck = sooner(d.recheck, Some(now + TimeDelta::seconds(STALL_SETTLE_SECS)));
        return d;
    }
    // The last turn on it (its thread's, or its orchestrator's), or the
    // last thing its threads did.
    let last_end = here
        .iter()
        .filter(|t| !t.elsewhere)
        .flat_map(|t| [t.ended_at, t.active_at])
        .flatten()
        .chain(f.owner.as_ref().and_then(|o| o.ended_at))
        .max();
    let settles = last_end.map(|e| e + TimeDelta::seconds(STALL_SETTLE_SECS)).filter(|until| now < *until);
    // A turn on it ended a moment ago: what it ended on (a route's outcome,
    // a thread it started, the next turn) may be on its way.
    if stall.is_none()
        && let Some(until) = settles
    {
        return checking_d(acts, until);
    }
    // A bot without a crew: its card waits for its next turn (its own
    // chat is the card's worker), never nudged about.
    if f.owner.as_ref().is_some_and(|o| !o.crew) {
        clear_stall(&mut acts);
        let note = Some(BOT_WAITING.to_owned());
        return Derived { note, acts, recheck, ..Derived::at(Place::Planned, CardStatus::Idle, Why::Settling) };
    }
    if stall.is_none() {
        acts.push(Act::StallBegin);
    }
    // Its orchestrator is nudged: first as soon as it can be (a nudge about
    // another card a moment ago waits out the first gap), then again with
    // backoff while nothing moves. Never while it is in a turn: when that
    // turn ends its cards are worked out again.
    let mut until = None;
    if let Some(owner) = f.owner.as_ref().filter(|o| o.wakeable) {
        let due = match stall.and_then(|s| s.woken_at) {
            Some(woken) => Some(next_nudge(woken, stall.map_or(1, |s| s.nudges))),
            None => owner.nudged_at.map(|n| next_nudge(n, 1)),
        };
        if owner.live {
            // (Its turn's end touches this card.)
        } else if due.is_none_or(|at| at <= now) {
            acts.push(Act::Nudge);
            until = Some(next_nudge(now, stall.map_or(0, |s| s.nudges) + 1));
        } else {
            until = due;
        }
    }
    Derived { acts, recheck: sooner(recheck, until), ..Derived::at(Place::Planned, CardStatus::Stalled, Why::Stalled) }
}

/// The question an engine-raised ask puts for `card`.
pub(crate) fn raised_question(item: &WorkItem, raise: &Raise) -> (String, Vec<(&'static str, &'static str)>, Option<String>) {
    let title = one_line(&item.title, 80);
    match raise {
        Raise::Failed => (
            format!("\"{title}\" stopped on an error. What now?"),
            vec![(RETRY, "Run its thread again"), (DROP, "Take it off the plan")],
            None,
        ),
        Raise::Review(line) => (
            format!("\"{title}\" is ready for you to look at."),
            vec![(LOOKS_GOOD, "It's done")],
            line.as_ref().map(|l| format!("To look at: {}", one_line(l, 300))),
        ),
    }
}

/// A limited card's note once its reset passed: its resume is queued.
pub(crate) const RESUMING_SHORTLY: &str = "Resuming shortly";
/// An idle card's note: its thread reported, its orchestrator hasn't
/// picked that up (it isn't in a turn).
pub(crate) const REPORTED_WAITING: &str = "Reported, waiting on its orchestrator";
/// An idle card's note: its thread's turn ended without a report.
pub(crate) const IDLE_WAITING: &str = "Waiting on its orchestrator";
/// What a started card of a bot without a crew waits on.
pub(crate) const BOT_WAITING: &str = "Waiting on its bot's next turn";

/// How a question about a stall asked of the person before stalls became
/// the orchestrator's alone is closed.
pub(crate) const SUPERSEDED: &str = "superseded: its orchestrator looks after stalled cards now";

/// Why a question closed with its card, or with its chat.
pub(crate) const CARD_DONE: &str = "the card is done";
pub(crate) const CARD_DROPPED: &str = "the card was dropped";
pub(crate) const CHAT_ARCHIVED: &str = "the chat was archived";

/// The engine's asks' options. (Continue and Close it answer the stall
/// questions of before, still open in an app that hasn't seen them closed.)
pub(crate) const RETRY: &str = "Retry";
pub(crate) const DROP: &str = "Drop it";
pub(crate) const CONTINUE: &str = "Continue";
pub(crate) const CLOSE: &str = "Close it";
pub(crate) const LOOKS_GOOD: &str = "Looks good";

#[cfg(test)]
#[path = "derive_tests.rs"]
pub(crate) mod tests;
