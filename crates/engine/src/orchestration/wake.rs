//! What starts a bot by itself: its triggers ([`Trigger`] rows the person
//! writes), worked by the bot's host, the device its chat lives on, which
//! alone writes how each stands ([`TriggerState`]) and its log.
//!
//! - A schedule (every N minutes, at "HH:MM" times in its IANA zone,
//!   weekdays only if asked) is looked at every [`TICK`]. A time missed by
//!   more than [`LATE_BY_AT_MOST`] (the device was off) is skipped, and the
//!   skip logged.
//! - A GitHub source is polled through `gh` every [`GITHUB_EVERY`]; what it
//!   finds passes the trigger's rule gate first.
//! - A mention, or a message from another bot, is noticed where it is sent:
//!   the event goes into the bot's chat doc as an engine-stamped turn (the
//!   doc's queue is its inbox: durable, run once by the host), and the host
//!   records it when it reads that turn back ([`reconcile`]).
//!
//! Whatever starts it, a bot that is paused or archived, or whose fuses
//! for the day tripped ([`DEFAULT_STARTS_PER_DAY`], [`DEFAULT_TURNS_PER_DAY`]
//! unless its limits say otherwise), is skipped, and the skip logged.
//!
//! A bot's `wake` (its one schedule, before triggers) is read into its
//! schedule trigger [`wake_trigger_id`] by its host, again whenever an older
//! app changes it; firing that trigger stamps `wake.lastWokeAt` for those
//! apps. The Orchestrators switch stops all of it (the loops run only while
//! it's on).

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Datelike, NaiveTime, TimeZone, Utc, Weekday};
use chrono_tz::Tz;
use zeron_doc::{Injected, MessagePart, MessageRole, injected};
use zeron_proto::SessionStatus;
use zeron_proto::orchestration::{
    Orchestrator, OrchestratorKind, Trigger, TriggerLogEntry, TriggerResult, TriggerSource, TriggerState, TriggerThen,
    WakeSchedule,
};

use serde_json::json;
use zeron_rpc::RpcError;

use super::Orchestration;
use super::ops::{When, chat_status, deliver};

/// How often the timer looks.
const TICK: Duration = Duration::from_secs(30);
/// The shortest interval a schedule may have.
pub const MIN_EVERY_MINUTES: u32 = 5;
/// The most times of day a schedule lists (one every five minutes).
pub const MAX_TIMES_A_DAY: usize = 288;
/// A time of day missed by more than this (the device was off) is skipped.
const LATE_BY_AT_MOST: chrono::Duration = chrono::Duration::minutes(30);
/// What a schedule says when it has no prompt: an orchestrator's, a bot's.
const DEFAULT_PROMPT: &str = "Scheduled check-in: look over your board and crew, and move what's stuck.";
const BOT_PROMPT: &str = "Scheduled check-in: look over your board and notes, and do what's due.";
/// The most messages between bots in a row: the one past it is refused.
pub const MAX_HOPS: u8 = 4;
/// The fuses' defaults: starts by a trigger, and turns, a bot has in a day.
pub const DEFAULT_STARTS_PER_DAY: u32 = 200;
pub const DEFAULT_TURNS_PER_DAY: u32 = 500;
/// How often a GitHub source is polled.
const GITHUB_EVERY: chrono::Duration = chrono::Duration::minutes(5);
/// The GitHub events a trigger may wait for.
pub const GITHUB_EVENTS: [&str; 3] = ["pull_request.opened", "issue.opened", "check.failed"];

/// `wake` as stored: an interval no shorter than [`MIN_EVERY_MINUTES`], only
/// well-formed times.
pub(crate) fn normalized(mut wake: WakeSchedule) -> WakeSchedule {
    wake.every_minutes = wake.every_minutes.map(|m| m.max(MIN_EVERY_MINUTES));
    wake.at.retain(|t| NaiveTime::parse_from_str(t, "%H:%M").is_ok());
    wake.at.sort();
    wake.at.dedup();
    wake
}

/// The id of the schedule trigger a bot's `wake` is read into.
pub(crate) fn wake_trigger_id(bot: &str) -> String {
    format!("wake-{bot}")
}

/// The zone a schedule's times are in: its own, else ("" or one this build
/// doesn't know) the host's.
pub(crate) fn zone(tz: &str) -> Tz {
    tz.parse().unwrap_or_else(|_| {
        iana_time_zone::get_timezone().ok().and_then(|name| name.parse().ok()).unwrap_or(Tz::UTC)
    })
}

/// A schedule's times.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Plan<'a> {
    pub every_minutes: Option<u32>,
    pub at: &'a [String],
    pub weekdays_only: bool,
}

impl<'a> Plan<'a> {
    fn of(source: &'a TriggerSource) -> Option<(Self, Tz)> {
        match source {
            TriggerSource::Schedule { every_minutes, at, weekdays_only, tz } => {
                Some((Plan { every_minutes: *every_minutes, at, weekdays_only: *weekdays_only }, zone(tz)))
            }
            _ => None,
        }
    }

    fn every(&self) -> Option<chrono::Duration> {
        self.every_minutes.map(|m| chrono::Duration::minutes(i64::from(m.max(MIN_EVERY_MINUTES))))
    }

    /// The times of `now`'s day (in `tz`), in order.
    fn today<Z: TimeZone>(&self, now: DateTime<Utc>, tz: &Z) -> Vec<DateTime<Utc>> {
        self.on(now.with_timezone(tz).date_naive(), tz)
    }

    /// The times of `day` (in `tz`), in order. A time the clocks skip that
    /// day (a daylight-saving gap) is the first valid time after it.
    fn on<Z: TimeZone>(&self, day: chrono::NaiveDate, tz: &Z) -> Vec<DateTime<Utc>> {
        let mut times: Vec<DateTime<Utc>> = self
            .at
            .iter()
            .filter_map(|at| NaiveTime::parse_from_str(at, "%H:%M").ok())
            .filter_map(|t| {
                let local = day.and_time(t);
                (0..=180).find_map(|m| (local + chrono::Duration::minutes(m)).and_local_timezone(tz.clone()).earliest())
            })
            .map(|t| t.with_timezone(&Utc))
            .collect();
        times.sort();
        times
    }
}

/// Whether a schedule is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Due {
    No,
    Now,
    /// A time of today it slept through by more than [`LATE_BY_AT_MOST`].
    Missed(DateTime<Utc>),
}

/// Whether `plan` (in `tz`), last fired at `last`, is due at `now`.
pub(crate) fn due<Z: TimeZone>(plan: Plan, last: Option<DateTime<Utc>>, now: DateTime<Utc>, tz: &Z) -> Due {
    if plan.weekdays_only && matches!(now.with_timezone(tz).weekday(), Weekday::Sat | Weekday::Sun) {
        return Due::No;
    }
    // (Never twice within the shortest interval, however its times are
    // written: 288 firings a day at most.)
    if last.is_some_and(|last| now - last < chrono::Duration::minutes(i64::from(MIN_EVERY_MINUTES))) {
        return Due::No;
    }
    if let Some(every) = plan.every()
        && last.is_none_or(|last| now - last >= every)
    {
        return Due::Now;
    }
    let mut missed = None;
    for time in plan.today(now, tz) {
        if time > now || last.is_some_and(|last| last >= time) {
            continue;
        }
        if now - time <= LATE_BY_AT_MOST {
            return Due::Now;
        }
        missed = Some(time);
    }
    missed.map_or(Due::No, Due::Missed)
}

/// When `plan` is next due after a firing at `last` (now at the soonest).
pub(crate) fn next_due<Z: TimeZone>(plan: Plan, last: Option<DateTime<Utc>>, now: DateTime<Utc>, tz: &Z) -> Option<DateTime<Utc>> {
    let mut next = plan.every().map(|every| last.map_or(now, |l| (l + every).max(now)));
    // (By the calendar's days in `tz`, so a 23- or 25-hour day is one day.)
    let today = now.with_timezone(tz).date_naive();
    for day in today.iter_days().take(8) {
        if plan.weekdays_only && matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
            continue;
        }
        if let Some(time) = plan.on(day, tz).into_iter().find(|t| *t > now && last.is_none_or(|l| l < *t)) {
            next = Some(next.map_or(time, |n| n.min(time)));
            break;
        }
    }
    next
}

/// `trigger` as it may be stored, or what's wrong with it.
pub(crate) fn checked(mut trigger: Trigger) -> Result<Trigger, String> {
    if trigger.bot_id.trim().is_empty() {
        return Err("A trigger names its bot".into());
    }
    match &mut trigger.source {
        TriggerSource::Schedule { every_minutes, at, tz, .. } => {
            *every_minutes = every_minutes.map(|m| m.max(MIN_EVERY_MINUTES));
            if let Some(bad) = at.iter().find(|t| NaiveTime::parse_from_str(t, "%H:%M").is_err()) {
                return Err(format!("{bad} isn't a time (HH:MM)"));
            }
            // (One way to write each time, so "9:00" and "09:00" are one.)
            for t in at.iter_mut() {
                *t = NaiveTime::parse_from_str(t, "%H:%M").map_or_else(|_| t.clone(), |time| time.format("%H:%M").to_string());
            }
            at.sort();
            at.dedup();
            if at.len() > MAX_TIMES_A_DAY {
                return Err(format!("A schedule runs at {MAX_TIMES_A_DAY} times a day at most"));
            }
            if every_minutes.is_none() && at.is_empty() {
                return Err("A schedule runs every so many minutes, or at times".into());
            }
            if !tz.is_empty() && tz.parse::<Tz>().is_err() {
                return Err(format!("{tz} isn't a time zone"));
            }
        }
        TriggerSource::Mention | TriggerSource::Message { .. } => {}
        TriggerSource::Github { repo, event } => {
            let parts: Vec<&str> = repo.split('/').collect();
            if parts.len() != 2 || parts.iter().any(|p| p.trim().is_empty()) {
                return Err("A GitHub repository is owner/name".into());
            }
            if !GITHUB_EVENTS.contains(&event.as_str()) {
                return Err(format!("A GitHub trigger waits for one of {}", GITHUB_EVENTS.join(", ")));
            }
        }
        TriggerSource::Plugin { .. } | TriggerSource::Webhook { .. } => {
            return Err("Plugin and webhook triggers: not yet in this build of Zeron".into());
        }
        TriggerSource::Other => return Err("An unknown kind of trigger".into()),
    }
    match &trigger.then {
        TriggerThen::Wake { .. } | TriggerThen::StartFlow { .. } => Ok(trigger),
        TriggerThen::Other => Err("A trigger wakes its bot or starts one of its flows".into()),
    }
}

/// The `wake` a schedule trigger is to an older app (`None`: it can't say
/// it: another source or action, a rule, or off).
fn wake_of(trigger: &Trigger, last_woke_at: Option<DateTime<Utc>>) -> Option<WakeSchedule> {
    match (&trigger.source, &trigger.then) {
        (TriggerSource::Schedule { every_minutes, at, weekdays_only, .. }, TriggerThen::Wake { prompt })
            if trigger.enabled && trigger.gate.is_none() =>
        {
            Some(WakeSchedule {
                every_minutes: *every_minutes,
                at: at.clone(),
                weekdays_only: *weekdays_only,
                prompt: prompt.clone(),
                last_woke_at,
            })
        }
        _ => None,
    }
}

/// The schedule trigger a bot's `wake` reads as (`existing`: the one read
/// before, its zone and creation kept).
fn trigger_of_wake(bot: &Orchestrator, wake: &WakeSchedule, existing: Option<&Trigger>, now: DateTime<Utc>) -> Trigger {
    let wake = normalized(wake.clone());
    let tz = existing
        .and_then(|t| match &t.source {
            TriggerSource::Schedule { tz, .. } => Some(tz.clone()),
            _ => None,
        })
        .unwrap_or_else(|| iana_time_zone::get_timezone().unwrap_or_default());
    Trigger {
        id: wake_trigger_id(&bot.id),
        bot_id: bot.id.clone(),
        enabled: true,
        source: TriggerSource::Schedule { every_minutes: wake.every_minutes, at: wake.at, weekdays_only: wake.weekdays_only, tz },
        gate: None,
        then: TriggerThen::Wake { prompt: wake.prompt },
        archived: false,
        created_at: existing.map_or(now, |t| t.created_at),
        updated_at: now,
    }
}

/// Read (and again when an older app changed it): the `wake` of each bot in
/// `bots` into its schedule trigger, and its own flow into its first flow.
/// Each copy is kept equal to the other both ways (`putTrigger` writes the
/// wake back), so neither drifts or loops; one the person deleted stays
/// deleted.
fn read_wakes(orchestration: &Orchestration, bots: &[String], now: DateTime<Utc>) {
    orchestration.workspace().write_orchestration(|doc| {
        for id in bots {
            let Some(bot) = doc.orchestrator(id) else { continue };
            super::flow::read_legacy(doc, &bot, now);
            let Some(wake) = bot.wake.as_ref() else { continue };
            let existing = doc.trigger(&wake_trigger_id(id));
            let mut read = trigger_of_wake(&bot, wake, existing.as_ref(), now);
            // (The same already, or deleted by the person: never brought
            // back; what only the trigger says, its switch and rule, kept.)
            if existing.as_ref().is_some_and(|t| t.archived || (t.source == read.source && t.then == read.then)) {
                continue;
            }
            if let Some(t) = &existing {
                read.enabled = t.enabled;
                read.gate = t.gate.clone();
            }
            doc.upsert_trigger(&read);
            if doc.trigger_state(&read.id).is_none()
                && let Some(last) = wake.last_woke_at
            {
                doc.upsert_trigger_state(&TriggerState {
                    last_fired_at: Some(last),
                    last_result: Some(TriggerResult::Fired),
                    ..blank_state(&read.id, now)
                });
            }
        }
    });
}

/// What one firing is of: the trigger and its bot, as read when it fired.
pub(crate) struct Firing {
    pub trigger: Trigger,
    pub bot: Orchestrator,
}

/// Claim `trigger_id`'s due schedule on `device` under the registry lock:
/// read again (still on, its bot still here), still due, and its due time
/// stamped as used before anything is sent, so it is never sent twice.
/// With the time it was due at when that was a while ago (missed).
pub(crate) fn claim_due(
    orchestration: &Orchestration,
    trigger_id: &str,
    device: &str,
    now: DateTime<Utc>,
) -> Option<(Firing, Option<DateTime<Utc>>)> {
    orchestration.workspace().write_orchestration(|doc| {
        let trigger = doc.trigger(trigger_id).filter(|t| t.enabled && !t.archived)?;
        let bot = doc.orchestrator(&trigger.bot_id).filter(|b| b.kind == OrchestratorKind::Standard && !b.archived)?;
        doc.chat(&bot.id).ok().flatten().filter(|c| c.device_id == device && !c.archived)?;
        let (plan, tz) = Plan::of(&trigger.source)?;
        let mut state = doc.trigger_state(trigger_id).unwrap_or_else(|| blank_state(trigger_id, now));
        let missed = match due(plan, state.last_fired_at, now, &tz) {
            Due::No => return None,
            Due::Now => None,
            Due::Missed(at) => Some(at),
        };
        roll(&mut state, now);
        state.last_fired_at = Some(missed.unwrap_or(now));
        state.updated_at = now;
        doc.upsert_trigger_state(&state);
        Some((Firing { trigger, bot }, missed))
    })
}

/// `state`'s count for the day started again when `now` is another day (the
/// host's) than the one it was last written on: before anything writes it.
fn roll(state: &mut TriggerState, now: DateTime<Utc>) {
    let tz = zone("");
    if state.updated_at.with_timezone(&tz).date_naive() != now.with_timezone(&tz).date_naive() {
        state.fired_today = 0;
    }
}

fn blank_state(trigger_id: &str, now: DateTime<Utc>) -> TriggerState {
    TriggerState {
        trigger_id: trigger_id.to_owned(),
        last_fired_at: None,
        next_due_at: None,
        last_result: None,
        fired_today: 0,
        updated_at: now,
    }
}

/// Why `bot` can't be started now by `source`, or `None`. Archived, it
/// isn't. Its fuses (the day's starts by events, the day's turns) are
/// counted before whether it is paused, so a paused bot's fuses still
/// refuse. A schedule's firings, bounded by the schedule itself (288 a day
/// at most), trip only a day's turns the person set themselves.
pub(crate) fn refusal(
    orchestration: &Orchestration,
    rpc: &crate::rpc::EngineRpc,
    bot: &Orchestrator,
    source: &TriggerSource,
    now: DateTime<Utc>,
) -> Option<String> {
    if bot.archived {
        return Some("archived".into());
    }
    if let Some(why) = fuse(orchestration, rpc, bot, source, now) {
        return Some(why);
    }
    bot.paused.then(|| "paused".into())
}

/// Which of `bot`'s fuses `source` trips now, if one does.
fn fuse(
    orchestration: &Orchestration,
    rpc: &crate::rpc::EngineRpc,
    bot: &Orchestrator,
    source: &TriggerSource,
    now: DateTime<Utc>,
) -> Option<String> {
    if matches!(source, TriggerSource::Schedule { .. }) {
        let max_turns = bot.limits.turns_per_day?;
        return (turns_today(rpc, &bot.id, now) >= max_turns).then(|| format!("the day's {max_turns} turns are used up"));
    }
    let tz = zone("");
    let today = now.with_timezone(&tz).date_naive();
    let starts: u32 = orchestration.scan(|s| {
        let mine: Vec<&str> = s
            .triggers
            .iter()
            .filter(|t| t.bot_id == bot.id && !matches!(t.source, TriggerSource::Schedule { .. }))
            .map(|t| t.id.as_str())
            .collect();
        s.trigger_states
            .iter()
            .filter(|st| mine.contains(&st.trigger_id.as_str()))
            .filter(|st| st.updated_at.with_timezone(&tz).date_naive() == today)
            .map(|st| st.fired_today)
            .sum()
    });
    let max_starts = bot.limits.starts_per_day.unwrap_or(DEFAULT_STARTS_PER_DAY);
    if starts >= max_starts {
        return Some(format!("the day's {max_starts} starts are used up"));
    }
    let max_turns = bot.limits.turns_per_day.unwrap_or(DEFAULT_TURNS_PER_DAY);
    if turns_today(rpc, &bot.id, now) >= max_turns {
        return Some(format!("the day's {max_turns} turns are used up"));
    }
    None
}

/// `chat`'s messages, as its doc here holds them.
fn entries_of(rpc: &crate::rpc::EngineRpc, chat: &str) -> Vec<std::sync::Arc<zeron_doc::SessionMessageEntry>> {
    rpc.doc_host_ref()
        .open(chat)
        .ok()
        .and_then(|handle| handle.doc().read_entries_shared().ok())
        .unwrap_or_default()
}

/// The turns `chat` had today (the host's day): its messages from the
/// person or the engine.
fn turns_today(rpc: &crate::rpc::EngineRpc, chat: &str, now: DateTime<Utc>) -> u32 {
    let tz = zone("");
    let today = now.with_timezone(&tz).date_naive();
    entries_of(rpc, chat)
        .iter()
        .rev()
        .take_while(|e| DateTime::from_timestamp_millis(e.created_at).is_some_and(|at| at.with_timezone(&tz).date_naive() == today))
        .filter(|e| e.role == MessageRole::User)
        .count() as u32
}

/// What starts `bot` for `trigger`: its prompt (or the default), with what
/// the event was.
fn wake_text(bot: &Orchestrator, trigger: &Trigger, event: Option<&str>) -> String {
    let prompt = match &trigger.then {
        TriggerThen::Wake { prompt } if !prompt.trim().is_empty() => prompt.trim().to_owned(),
        _ if bot.has_crew() => DEFAULT_PROMPT.to_owned(),
        _ => BOT_PROMPT.to_owned(),
    };
    match event {
        Some(event) => format!("{prompt}\n\n{event}"),
        None => prompt,
    }
}

/// Fire `firing` on its bot's host: started (a turn in its chat), or skipped
/// and why; recorded either way. `event`: what happened, for the bot and
/// the log; `busy_skips`: a working bot is skipped (a schedule) rather than
/// sent it after its turn. The result.
pub(crate) fn fire(
    orchestration: &Orchestration,
    rpc: &crate::rpc::EngineRpc,
    firing: &Firing,
    event: Option<&str>,
    taint: &str,
    busy_skips: bool,
    now: DateTime<Utc>,
) -> TriggerResult {
    let Firing { trigger, bot } = firing;
    let skipped = |reason: String| TriggerResult::Skipped { reason };
    let result = if let Some(why) = refusal(orchestration, rpc, bot, &trigger.source, now) {
        skipped(why)
    } else if busy_skips && chat_status(rpc, &bot.id) != SessionStatus::Idle {
        skipped("it was working".into())
    } else {
        match &trigger.then {
            TriggerThen::Wake { .. } => {
                let text = wake_text(bot, trigger, event);
                let said = Injected::trigger(&trigger.id, None, taint, 0);
                match deliver(rpc, &bot.id, &text, None, When::Next, Some(said)) {
                    Ok(_) => TriggerResult::Fired,
                    Err(error) => skipped(format!("not sent: {error}")),
                }
            }
            TriggerThen::StartFlow { flow_id } => {
                let task = event.map_or_else(|| format!("Started by its trigger ({})", source_word(&trigger.source)), str::to_owned);
                let by = zeron_proto::orchestration::flow::StartedBy::Trigger { id: trigger.id.clone() };
                match rpc.start_flow(&bot.id, Some(flow_id), &task, by, super::actions::Taint::of(Some(taint))) {
                    Ok(_) => TriggerResult::Fired,
                    Err(error) => skipped(error.to_string()),
                }
            }
            TriggerThen::Other => skipped("an unknown action".into()),
        }
    };
    record(orchestration, trigger, &result, event.unwrap_or_default(), now);
    result
}

/// What starts `source`, in a word.
fn source_word(source: &TriggerSource) -> &'static str {
    match source {
        TriggerSource::Schedule { .. } => "a schedule",
        TriggerSource::Mention => "a mention",
        TriggerSource::Message { .. } => "a message",
        TriggerSource::Github { .. } => "GitHub",
        TriggerSource::Plugin { .. } => "a plugin",
        TriggerSource::Webhook { .. } => "a webhook",
        TriggerSource::Other => "an event",
    }
}

/// `result` of `trigger` at `now` on its state and log (its host's write).
pub(crate) fn record(orchestration: &Orchestration, trigger: &Trigger, result: &TriggerResult, summary: &str, now: DateTime<Utc>) {
    let fired = *result == TriggerResult::Fired;
    let wake_id = wake_trigger_id(&trigger.bot_id);
    orchestration.workspace().write_orchestration(|doc| {
        let mut state = doc.trigger_state(&trigger.id).unwrap_or_else(|| blank_state(&trigger.id, now));
        roll(&mut state, now);
        if fired {
            state.fired_today += 1;
            state.last_fired_at = Some(state.last_fired_at.map_or(now, |at| at.max(now)));
        }
        state.last_result = Some(result.clone());
        state.next_due_at = Plan::of(&trigger.source).and_then(|(plan, tz)| next_due(plan, state.last_fired_at, now, &tz));
        state.updated_at = now;
        doc.upsert_trigger_state(&state);
        doc.log_trigger(TriggerLogEntry {
            trigger_id: trigger.id.clone(),
            at: now,
            result: result.clone(),
            summary: zeron_proto::orchestration::prompt_text::one_line(summary, 140),
            count: 1,
        });
        // (For an app from before triggers: its bot's wake shows it.)
        if fired
            && trigger.id == wake_id
            && let Some(mut bot) = doc.orchestrator(&trigger.bot_id)
            && let Some(wake) = bot.wake.as_mut()
        {
            wake.last_woke_at = Some(now);
            doc.upsert_orchestrator(&bot);
        }
    });
}

pub(crate) fn start(orchestration: Orchestration) {
    let run = orchestration.clone();
    run.spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut pruned: Option<DateTime<Utc>> = None;
        let mut paused: std::collections::HashSet<String> = Default::default();
        loop {
            tick.tick().await;
            let Some(rpc) = orchestration.rpc() else {
                // (The engine's services are gone, or not built yet.)
                if std::sync::Arc::strong_count(&orchestration.inner) <= 1 {
                    break;
                }
                continue;
            };
            let perf_t = std::time::Instant::now();
            let now = Utc::now();
            wake_due(&orchestration, &rpc, now);
            reconcile(&orchestration, &rpc, now);
            // (Orchestrators that stand down by themselves, when it's time.)
            rpc.stand_down_due(now);
            tracing::debug!(target: "perf", what = "wake_tick", us = perf_t.elapsed().as_micros() as u64);
            super::actions::apply_resolutions(&orchestration, &rpc, now).await;
            // (What bots no longer need, let go of hourly.)
            let hourly = pruned.is_none_or(|at| now - at >= chrono::Duration::hours(1));
            release_inboxes(&orchestration, &rpc, &mut paused, hourly).await;
            if hourly || every_ten(now) {
                super::actions::publish_enforcement(&rpc, now);
            }
            if hourly {
                pruned = Some(now);
                orchestration.workspace().write_orchestration(|doc| doc.prune_bots(now));
            }
        }
    });
    // GitHub's polls, on a loop of their own.
    let polls = run.clone();
    run.spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last = HashMap::new();
        loop {
            tick.tick().await;
            let Some(rpc) = polls.rpc() else {
                if std::sync::Arc::strong_count(&polls.inner) <= 1 {
                    break;
                }
                continue;
            };
            poll_github(&polls, &rpc, &mut last, Utc::now()).await;
        }
    });
}

/// Whether bot `id`'s chat is hosted on this device (and not archived).
fn hosted_here(orchestration: &Orchestration, id: &str) -> bool {
    let device = orchestration.device_id();
    orchestration
        .workspace()
        .chat(id)
        .ok()
        .flatten()
        .is_some_and(|c| c.device_id == device && !c.archived)
}

/// Fire every due schedule of the bots hosted here (their `wake`s read into
/// triggers first). The bots started.
pub(crate) fn wake_due(orchestration: &Orchestration, rpc: &crate::rpc::EngineRpc, now: DateTime<Utc>) -> Vec<String> {
    let device = orchestration.device_id().to_owned();
    // The candidates, from the rows without the registry lock; each one's
    // chat row is looked up alone, and each trigger read and re-checked
    // under the lock before it's claimed.
    let (with_wake, mut schedules): (Vec<String>, Vec<(String, String)>) = orchestration.scan(|s| {
        let with_wake = s
            .orchestrators
            .iter()
            .filter(|o| o.kind == OrchestratorKind::Standard && !o.archived && (o.wake.is_some() || o.workflow.is_some()))
            .map(|o| o.id.clone())
            .collect();
        let last = |id: &str| s.trigger_states.iter().find(|st| st.trigger_id == id).and_then(|st| st.last_fired_at);
        let schedules = s
            .triggers
            .iter()
            .filter(|t| t.enabled)
            .filter(|t| Plan::of(&t.source).is_some_and(|(plan, tz)| due(plan, last(&t.id), now, &tz) != Due::No))
            .map(|t| (t.id.clone(), t.bot_id.clone()))
            .collect();
        (with_wake, schedules)
    });
    let with_wake: Vec<String> = with_wake.into_iter().filter(|id| hosted_here(orchestration, id)).collect();
    if !with_wake.is_empty() {
        read_wakes(orchestration, &with_wake, now);
        // (A wake read just now may be due at once.)
        for bot in &with_wake {
            let id = wake_trigger_id(bot);
            if !schedules.iter().any(|(t, _)| *t == id) {
                schedules.push((id, bot.clone()));
            }
        }
    }
    let mut woken = Vec::new();
    for (trigger_id, bot) in schedules {
        if !hosted_here(orchestration, &bot) {
            continue;
        }
        let Some((firing, missed)) = claim_due(orchestration, &trigger_id, &device, now) else { continue };
        if missed.is_some() {
            let result = TriggerResult::Skipped { reason: "missed by over 30 minutes (the device was off)".into() };
            record(orchestration, &firing.trigger, &result, "", now);
            continue;
        }
        // (Its rule, as every source's: the time is what it sees.)
        if firing.trigger.gate.as_ref().is_some_and(|g| !g.passes(&serde_json::json!({ "at": now }))) {
            record(orchestration, &firing.trigger, &TriggerResult::Skipped { reason: "didn't match its rule".into() }, "", now);
            continue;
        }
        if fire(orchestration, rpc, &firing, None, injected::PERSON, true, now) == TriggerResult::Fired {
            woken.push(firing.bot.id.clone());
        }
    }
    woken
}

/// Record what reached the bots hosted here through their chat docs (a
/// mention, a message from another bot, a trigger fired by hand on another
/// device): each turn stamped with one of their triggers by another chat,
/// once (by the message's id).
pub(crate) fn reconcile(orchestration: &Orchestration, rpc: &crate::rpc::EngineRpc, now: DateTime<Utc>) {
    let triggers: Vec<Trigger> = orchestration.scan(|s| s.triggers.clone());
    let mut by_bot: HashMap<String, Vec<Trigger>> = HashMap::new();
    for t in triggers {
        by_bot.entry(t.bot_id.clone()).or_default().push(t);
    }
    for (bot, triggers) in by_bot {
        if !hosted_here(orchestration, &bot) {
            continue;
        }
        let Ok(handle) = rpc.doc_host_ref().open(&bot) else { continue };
        let Ok(entries) = handle.doc().read_entries_shared() else { continue };
        // (By the message's id, never by comparing clocks: a sender's clock
        // ahead or behind the host's neither counts it twice nor drops it.)
        let recorded = handle.doc().triggered();
        let mut arrived: Vec<(&Trigger, String, String)> = Vec::new();
        for e in entries.iter().rev().take(100).filter(|e| e.role == MessageRole::User && !recorded.contains(&e.id)) {
            let Some((said, text)) = stamped(&e.parts) else { continue };
            // (A firing here is recorded as it's sent: only another chat's
            // are read back.)
            let Some(trigger) = triggers.iter().find(|t| said.trigger_id.as_deref() == Some(t.id.as_str()) && said.by.is_some()) else {
                continue;
            };
            arrived.push((trigger, e.id.clone(), text));
        }
        arrived.reverse();
        if arrived.is_empty() {
            continue;
        }
        let ids: Vec<String> = arrived.iter().map(|(_, id, _)| id.clone()).collect();
        if handle.doc().note_triggered(&ids).is_err() {
            continue;
        }
        for (trigger, _, text) in arrived {
            let summary = text.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or_default().to_owned();
            record(orchestration, trigger, &TriggerResult::Fired, &summary, now);
        }
    }
}

/// A message's engine stamp for a trigger, and its text.
fn stamped(parts: &[MessagePart]) -> Option<(&Injected, String)> {
    let said = parts.iter().find_map(|p| match p {
        MessagePart::Injected { injected, .. } if injected.kind == injected::TRIGGER => Some(injected),
        _ => None,
    })?;
    let text = parts
        .iter()
        .filter_map(|p| match p {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    Some((said, text))
}

/// How many messages between bots led to `chat`'s current turn: the most
/// stamped on any message its turn was given (one without a stamp, an
/// answer or a card, doesn't start the count again), 0 when none did.
pub(crate) fn hops_of(rpc: &crate::rpc::EngineRpc, chat: &str) -> u8 {
    super::actions::stamps_of(rpc, chat).iter().filter_map(|s| s.hops).max().unwrap_or(0)
}

/// Whether `now` is in the first tick of a ten-minute slot (what bots'
/// enforcement is published on, between the hourly looks).
fn every_ten(now: DateTime<Utc>) -> bool {
    now.timestamp() % 600 < TICK.as_secs() as i64
}

/// The queues of the bots hosted here that were resumed since the last look
/// (`paused`: those seen paused), and once an hour all of them (a fuse that
/// rolled over), drained again: what waited in them goes on.
async fn release_inboxes(
    orchestration: &Orchestration,
    rpc: &crate::rpc::EngineRpc,
    paused: &mut std::collections::HashSet<String>,
    hourly: bool,
) {
    let bots: Vec<Orchestrator> =
        orchestration.scan(|s| s.orchestrators.iter().filter(|o| o.kind == OrchestratorKind::Standard && !o.archived).cloned().collect());
    for bot in bots {
        if !super::actions::hosted_here(rpc, &bot.id) {
            continue;
        }
        if bot.paused {
            paused.insert(bot.id.clone());
            continue;
        }
        if !paused.remove(&bot.id) && !hourly {
            continue;
        }
        let waiting = rpc.doc_host_ref().open(&bot.id).ok().and_then(|h| h.doc().read_queue().ok()).is_some_and(|q| !q.is_empty());
        if waiting && let Err(error) = rpc.doc_host_ref().unhold_queue_for_hold_gen(&bot.id, None, || true).await {
            tracing::warn!(bot = %bot.id, %error, "a resumed bot's waiting messages weren't let go");
        }
    }
}

/// Whether a message stamped `stamp` waits in bot `chat`'s queue, judged by
/// its host as it drains: the bot is paused, or the message's source is
/// past its fuses.
pub(crate) fn inbox_waits(
    orchestration: &Orchestration,
    rpc: &crate::rpc::EngineRpc,
    chat: &str,
    stamp: &zeron_doc::Injected,
    now: DateTime<Utc>,
) -> bool {
    let Some(bot) = orchestration.orchestrator(chat).filter(|o| o.kind == OrchestratorKind::Standard) else {
        return false;
    };
    let source = stamp
        .trigger_id
        .as_deref()
        .and_then(|id| orchestration.scan(|s| s.triggers.iter().find(|t| t.id == id).map(|t| t.source.clone())))
        .unwrap_or_else(|| TriggerSource::Message { from: stamp.bots.first().cloned() });
    refusal(orchestration, rpc, &bot, &source, now).is_some_and(|why| why != "archived")
}

/// An event for `trigger` from another chat (`by`): sent into its bot's
/// chat doc, the bot's inbox, as a turn stamped with the trigger, for its
/// host to run once and record; a trigger that starts a flow starts it now
/// (as the person's start does, from any device) and records it. Not sent
/// while the bot is paused or archived or the trigger off.
pub(crate) fn send_event(
    rpc: &crate::rpc::EngineRpc,
    trigger: &Trigger,
    bot: &Orchestrator,
    by: &str,
    event: &str,
    taint: &str,
    hops: u8,
) -> Result<(), RpcError> {
    if bot.paused || bot.archived || !trigger.enabled {
        return Ok(());
    }
    if let TriggerThen::StartFlow { flow_id } = &trigger.then {
        let by = zeron_proto::orchestration::flow::StartedBy::Trigger { id: trigger.id.clone() };
        let result = match rpc.start_flow(&bot.id, Some(flow_id), event, by, super::actions::Taint::of(Some(taint))) {
            Ok(_) => TriggerResult::Fired,
            Err(error) => TriggerResult::Skipped { reason: error.to_string() },
        };
        record(rpc.orchestration(), trigger, &result, event, Utc::now());
        return Ok(());
    }
    let text = wake_text(bot, trigger, Some(event));
    let said = Injected::trigger(&trigger.id, Some(by), taint, hops);
    deliver(rpc, &bot.id, &text, None, When::Next, Some(said)).map(|_| ())
}

// ── The person's ops ────────────────────────────────────────────────────────

impl crate::rpc::EngineRpc {
    /// `putTrigger`: `trigger` checked and kept (made when it has no id).
    /// Writing a bot's `wake` trigger lets go of its `wake`: the person edits
    /// the trigger from then on.
    pub(crate) fn put_trigger(&self, trigger: Trigger, now: DateTime<Utc>) -> Result<serde_json::Value, RpcError> {
        let mut trigger = checked(trigger).map_err(RpcError::BadParams)?;
        if trigger.id.trim().is_empty() {
            trigger.id = uuid::Uuid::new_v4().simple().to_string();
        }
        self.orchestration().workspace().write_orchestration(|doc| -> Result<(), RpcError> {
            let mut bot = doc
                .orchestrator(&trigger.bot_id)
                .filter(|b| b.kind == OrchestratorKind::Standard)
                .ok_or_else(|| failed(format!("No bot {}", trigger.bot_id)))?;
            // (Routines are a bot's: an orchestrating chat is made one first.)
            if !bot.bot {
                return Err(failed(format!("{} isn't a bot: make it one first", bot.name)));
            }
            let existing = doc.trigger(&trigger.id);
            if existing.as_ref().is_some_and(|t| t.bot_id != trigger.bot_id) {
                return Err(failed("That trigger is another bot's"));
            }
            if let TriggerThen::StartFlow { flow_id } = &trigger.then
                && !doc.flow(flow_id).is_some_and(|f| f.bot_id == bot.id && !f.archived)
            {
                return Err(failed(format!("{} has no flow {flow_id}", bot.name)));
            }
            trigger.created_at = existing.map_or(now, |t| t.created_at);
            trigger.updated_at = now;
            trigger.archived = false;
            doc.upsert_trigger(&trigger);
            // (Its bot's wake, for older apps, says the same.)
            if trigger.id == wake_trigger_id(&bot.id) {
                let wake = wake_of(&trigger, bot.wake.as_ref().and_then(|w| w.last_woke_at));
                if wake != bot.wake {
                    bot.wake = wake;
                    bot.updated_at = now;
                    doc.upsert_orchestrator(&bot);
                }
            }
            Ok(())
        })?;
        Ok(json!({ "id": trigger.id }))
    }

    /// `deleteTrigger`: kept, archived (a bot's `wake` with it).
    pub(crate) fn delete_trigger(&self, id: &str, now: DateTime<Utc>) -> Result<serde_json::Value, RpcError> {
        self.orchestration().workspace().write_orchestration(|doc| -> Result<(), RpcError> {
            let mut trigger = doc.trigger(id).ok_or_else(|| failed(format!("No trigger {id}")))?;
            trigger.archived = true;
            trigger.updated_at = now;
            doc.upsert_trigger(&trigger);
            if let Some(mut bot) = doc.orchestrator(&trigger.bot_id).filter(|b| id == wake_trigger_id(&b.id))
                && bot.wake.take().is_some()
            {
                bot.updated_at = now;
                doc.upsert_orchestrator(&bot);
            }
            Ok(())
        })?;
        Ok(json!({ "id": id }))
    }

    /// `fireTrigger`: the trigger fired now, as its source would. On its
    /// bot's host it fires here (`result` says how it went); from another
    /// device it is sent into the bot's chat doc for the host to run.
    pub(crate) fn fire_trigger(&self, id: &str, now: DateTime<Utc>) -> Result<serde_json::Value, RpcError> {
        let orchestration = self.orchestration();
        let (trigger, bot) = orchestration.workspace().read_orchestration_with(|doc| {
            let trigger = doc.trigger(id).filter(|t| !t.archived)?;
            let bot = doc.orchestrator(&trigger.bot_id)?;
            Some((trigger, bot))
        })
        .ok_or_else(|| failed(format!("No trigger {id}")))?;
        const BY_HAND: &str = "Fired by hand";
        if hosted_here(orchestration, &bot.id) {
            let result = fire(orchestration, self, &Firing { trigger, bot }, Some(BY_HAND), injected::PERSON, false, now);
            return Ok(json!({ "id": id, "result": result }));
        }
        send_event(self, &trigger, &bot, super::comms::YOU, BY_HAND, injected::PERSON, 0)?;
        Ok(json!({ "id": id }))
    }
}

fn failed(message: impl Into<String>) -> RpcError {
    RpcError::Failed(message.into())
}

// ── GitHub ──────────────────────────────────────────────────────────────────

/// Poll every GitHub trigger of the bots hosted here, each at most every
/// [`GITHUB_EVERY`], all at once: on a loop of their own, so a slow `gh`
/// never holds up schedules or approvals.
async fn poll_github(orchestration: &Orchestration, rpc: &crate::rpc::EngineRpc, last: &mut HashMap<String, DateTime<Utc>>, now: DateTime<Utc>) {
    let triggers: Vec<Trigger> = orchestration.scan(|s| {
        s.triggers.iter().filter(|t| t.enabled && matches!(t.source, TriggerSource::Github { .. })).cloned().collect()
    });
    last.retain(|id, _| triggers.iter().any(|t| t.id == *id));
    let due: Vec<Trigger> = triggers
        .into_iter()
        .filter(|t| hosted_here(orchestration, &t.bot_id) && last.get(&t.id).is_none_or(|at| now - *at >= GITHUB_EVERY))
        .collect();
    for t in &due {
        last.insert(t.id.clone(), now);
    }
    let polls = due.into_iter().map(|trigger| async move {
        let TriggerSource::Github { repo, event } = &trigger.source else { return };
        let found = github_events(repo, event).await;
        github_found(orchestration, rpc, &trigger, found, now);
    });
    // (A few `gh` at a time, however many triggers there are.)
    use futures::StreamExt as _;
    futures::stream::iter(polls).buffer_unordered(GH_AT_ONCE).collect::<Vec<()>>().await;
}

/// The most `gh` processes the polls run at once.
const GH_AT_ONCE: usize = 4;

/// What a poll of `trigger` found, worked through on its bot's host: each
/// event it hasn't seen (by its own id, kept in the bot's chat doc), from
/// after the trigger was made, past its rule (whose dedupe keys are kept
/// there too, across polls), fires, oldest first. While its bot is paused
/// or past its fuses, what is left isn't marked seen: the next poll after
/// finds it again. `gh` failing shows on the trigger as why it couldn't
/// look.
pub(crate) fn github_found(orchestration: &Orchestration, rpc: &crate::rpc::EngineRpc, trigger: &Trigger, found: Result<Vec<Found>, String>, now: DateTime<Utc>) {
    let skipped = |reason: String| TriggerResult::Skipped { reason };
    let found = match found {
        Ok(found) => found,
        Err(why) => return record(orchestration, trigger, &skipped(why), "", now),
    };
    let Some(bot) = orchestration.orchestrator(&trigger.bot_id) else { return };
    let Ok(handle) = rpc.doc_host_ref().open(&bot.id) else { return };
    let seen: std::collections::HashSet<String> = handle.doc().seen_events(&trigger.id).into_iter().collect();
    let gate = trigger.gate.clone().unwrap_or_default();
    let mut fresh: Vec<Found> = found.into_iter().filter(|f| f.at > trigger.created_at && !seen.contains(&f.key)).collect();
    fresh.sort_by_key(|f| f.at);
    let mut keys: std::collections::HashSet<String> = handle.doc().seen_keys(&trigger.id).into_iter().collect();
    for f in fresh {
        // (Kept for later: said once on the trigger, not on every poll.)
        if let Some(why) = refusal(orchestration, rpc, &bot, &trigger.source, now) {
            let said = skipped(format!("waiting: {why}"));
            let last = orchestration
                .scan(|s| s.trigger_states.iter().find(|st| st.trigger_id == trigger.id).and_then(|st| st.last_result.clone()));
            if last.as_ref() != Some(&said) {
                record(orchestration, trigger, &said, &f.summary, now);
            }
            return;
        }
        // Seen before it fires: a restart in between never fires it twice.
        if handle.doc().note_seen_events(&trigger.id, std::slice::from_ref(&f.key)).is_err() {
            return;
        }
        let rule_key = gate.key(&f.payload);
        if rule_key.as_ref().is_some_and(|k| keys.contains(k)) {
            record(orchestration, trigger, &skipped("a repeat".into()), &f.summary, now);
        } else if !gate.passes(&f.payload) {
            record(orchestration, trigger, &skipped("didn't match its rule".into()), &f.summary, now);
        } else {
            if let Some(key) = rule_key {
                if handle.doc().note_seen_keys(&trigger.id, std::slice::from_ref(&key)).is_err() {
                    return;
                }
                keys.insert(key);
            }
            let TriggerSource::Github { repo, event } = &trigger.source else { return };
            let firing = Firing { trigger: trigger.clone(), bot: bot.clone() };
            let event = format!("[GitHub {event} on {repo}] {}", f.summary);
            fire(orchestration, rpc, &firing, Some(&event), injected::EXTERNAL, false, now);
        }
    }
}

/// One thing a GitHub source found: when (a run's last change, else its
/// creation), its own id, a line on it, and the whole of it for the rule.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    pub at: DateTime<Utc>,
    pub key: String,
    pub summary: String,
    pub payload: serde_json::Value,
}

/// The most pages of a hundred a poll reads.
const GITHUB_PAGES: usize = 3;

/// The newest of `event` on `repo`, as `gh` lists them (up to
/// [`GITHUB_PAGES`] pages of a hundred). `Err`: why `gh` couldn't, in
/// plain words.
async fn github_events(repo: &str, event: &str) -> Result<Vec<Found>, String> {
    let mut out = Vec::new();
    for page in 1..=GITHUB_PAGES {
        let path = match event {
            "pull_request.opened" => format!("repos/{repo}/pulls?state=all&sort=created&direction=desc&per_page=100&page={page}"),
            "issue.opened" => format!("repos/{repo}/issues?state=all&sort=created&direction=desc&per_page=100&page={page}"),
            "check.failed" => format!("repos/{repo}/actions/runs?status=failure&per_page=100&page={page}"),
            other => return Err(format!("unknown GitHub event {other}")),
        };
        let run = tokio::process::Command::new("gh").args(["api", &path]).kill_on_drop(true).output();
        let output = match tokio::time::timeout(Duration::from_secs(30), run).await {
            Err(_) => return Err("gh didn't answer within 30 s".into()),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err("gh isn't installed on this machine: install GitHub's CLI".into());
            }
            Ok(Err(e)) => return Err(format!("gh couldn't run: {e}")),
            Ok(Ok(output)) => output,
        };
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(if said.contains("gh auth login") || said.contains("not logged") {
                "gh isn't signed in on this machine: run gh auth login".into()
            } else {
                format!("gh: {}", zeron_proto::orchestration::prompt_text::one_line(&said, 200))
            });
        }
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
        // (A full page, counted before the issues' pull requests are left
        // out: there may be more.)
        let listed = match event {
            "check.failed" => json["workflow_runs"].as_array(),
            _ => json.as_array(),
        };
        let full = listed.is_some_and(|items| items.len() >= 100);
        out.extend(found_in(event, &json));
        if !full {
            break;
        }
    }
    Ok(out)
}

/// What a `gh api` reply for `event` lists.
pub(crate) fn found_in(event: &str, json: &serde_json::Value) -> Vec<Found> {
    let items = match event {
        "check.failed" => json["workflow_runs"].as_array(),
        _ => json.as_array(),
    };
    items
        .into_iter()
        .flatten()
        // (The issues list has pull requests in it too.)
        .filter(|item| event != "issue.opened" || item.get("pull_request").is_none())
        .filter_map(|item| {
            let time = |k: &str| item[k].as_str().and_then(|s| s.parse::<DateTime<Utc>>().ok());
            let (at, key, summary) = match event {
                // (A run fails when it ends, whenever it began.)
                // (A re-run keeps its run's id: each attempt is its own.)
                "check.failed" => (
                    time("updated_at").or_else(|| time("created_at"))?,
                    format!("run-{}-{}", item["id"], item["run_attempt"].as_u64().unwrap_or(1)),
                    format!("{} failed on {}", item["name"].as_str().unwrap_or("A run"), item["head_branch"].as_str().unwrap_or("?")),
                ),
                _ => (
                    time("created_at")?,
                    format!("#{}", item["number"]),
                    format!("#{} {}", item["number"], item["title"].as_str().unwrap_or_default()),
                ),
            };
            Some(Found { at, key, summary, payload: item.clone() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;
    use zeron_proto::orchestration::{FieldMatch, Rule};

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn plan(every: Option<u32>, times: &[String], weekdays_only: bool) -> Plan<'_> {
        Plan { every_minutes: every, at: times, weekdays_only }
    }

    fn schedule() -> WakeSchedule {
        WakeSchedule { every_minutes: None, at: vec![], weekdays_only: false, prompt: String::new(), last_woke_at: None }
    }

    #[test]
    fn every_n_minutes_counts_from_the_last_wake_and_never_below_five() {
        let utc = FixedOffset::east_opt(0).unwrap();
        let p = plan(Some(1), &[], false);
        let now = at("2026-11-11T10:00:00Z");
        assert_eq!(due(p, None, now, &utc), Due::Now, "never woke");
        assert_eq!(due(p, Some(at("2026-11-11T09:57:00Z")), now, &utc), Due::No, "1 min reads as 5");
        assert_eq!(due(p, Some(at("2026-11-11T09:55:00Z")), now, &utc), Due::Now);
        assert_eq!(normalized(WakeSchedule { every_minutes: Some(1), ..schedule() }).every_minutes, Some(5));
    }

    #[test]
    fn a_time_of_day_wakes_once_in_local_time_and_not_hours_late() {
        let tz = FixedOffset::east_opt(2 * 3600).unwrap();
        let times = vec!["09:00".to_owned(), "bad".to_owned()];
        let p = plan(None, &times, false);
        // 09:05 local = 07:05 UTC.
        assert_eq!(due(p, None, at("2026-11-11T07:05:00Z"), &tz), Due::Now);
        assert_eq!(due(p, None, at("2026-11-11T06:55:00Z"), &tz), Due::No, "not yet");
        assert_eq!(due(p, Some(at("2026-11-11T07:05:00Z")), at("2026-11-11T07:10:00Z"), &tz), Due::No, "once");
        assert_eq!(due(p, None, at("2026-11-11T11:00:00Z"), &tz), Due::Missed(at("2026-11-11T07:00:00Z")), "missed by hours");
        assert_eq!(normalized(WakeSchedule { at: times, ..schedule() }).at, vec!["09:00"]);
    }

    #[test]
    fn weekdays_only_skips_the_weekend() {
        let utc = FixedOffset::east_opt(0).unwrap();
        let p = plan(Some(30), &[], true);
        // 2026-11-14 is a Saturday.
        assert_eq!(due(p, None, at("2026-11-14T10:00:00Z"), &utc), Due::No);
        assert_eq!(due(p, None, at("2026-11-13T10:00:00Z"), &utc), Due::Now);
    }

    #[test]
    fn a_schedule_keeps_its_own_zone_and_says_when_it_is_next() {
        let paris = zone("Europe/Paris");
        let times = vec!["09:00".to_owned()];
        let p = plan(None, &times, true);
        // 09:00 in Paris (winter) is 08:00 UTC, whatever the host's zone.
        assert_eq!(due(p, None, at("2026-12-10T08:01:00Z"), &paris), Due::Now);
        assert_eq!(due(p, None, at("2026-12-10T09:01:00Z"), &zone("UTC")), Due::Now);
        // Fired Thursday: next is Friday 09:00, then Monday past the weekend.
        let thu = at("2026-12-10T08:01:00Z");
        assert_eq!(next_due(p, Some(thu), thu, &paris), Some(at("2026-12-11T08:00:00Z")));
        let fri = at("2026-12-11T08:01:00Z");
        assert_eq!(next_due(p, Some(fri), fri, &paris), Some(at("2026-12-14T08:00:00Z")));
        let every = plan(Some(60), &[], false);
        assert_eq!(next_due(every, Some(thu), thu, &paris), Some(thu + chrono::Duration::hours(1)));
    }

    #[test]
    fn a_time_the_clocks_skip_fires_at_the_next_valid_time_and_the_next_is_right_across_a_short_day() {
        let paris = zone("Europe/Paris");
        // 2027-03-28: Paris skips 02:00 to 03:00.
        let times = vec!["02:30".to_owned()];
        let p = plan(None, &times, false);
        let gap_day = at("2027-03-28T01:05:00Z"); // 03:05 local.
        assert_eq!(due(p, None, gap_day, &paris), Due::Now, "fired at 03:00, not skipped");
        // Next after the 23-hour day: the next day's 02:30 (local), once.
        let fired = at("2027-03-28T01:00:00Z");
        assert_eq!(next_due(p, Some(fired), fired, &paris), Some(at("2027-03-29T00:30:00Z")));
    }

    #[test]
    fn a_trigger_is_checked_before_it_is_kept() {
        let t = |source: TriggerSource| Trigger {
            id: "t".into(),
            bot_id: "b".into(),
            enabled: true,
            source,
            gate: None,
            then: TriggerThen::Wake { prompt: String::new() },
            archived: false,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let schedule = |every: Option<u32>, at: &[&str], tz: &str| TriggerSource::Schedule {
            every_minutes: every,
            at: at.iter().map(|s| (*s).to_owned()).collect(),
            weekdays_only: false,
            tz: tz.into(),
        };
        let ok = checked(t(schedule(Some(1), &["09:00", "08:00", "09:00"], "Europe/Paris"))).unwrap();
        assert_eq!(ok.source, schedule(Some(5), &["08:00", "09:00"], "Europe/Paris"));
        assert!(checked(t(schedule(None, &[], ""))).is_err());
        assert!(checked(t(schedule(None, &["9am"], ""))).unwrap_err().contains("9am"));
        assert!(checked(t(schedule(Some(5), &[], "Mars/Olympus"))).is_err());
        assert!(checked(t(TriggerSource::Github { repo: "zeronsh/zeron".into(), event: "issue.opened".into() })).is_ok());
        assert!(checked(t(TriggerSource::Github { repo: "zeron".into(), event: "issue.opened".into() })).is_err());
        assert!(checked(t(TriggerSource::Github { repo: "a/b".into(), event: "push".into() })).is_err());
        assert!(checked(t(TriggerSource::Webhook { hook_id: "h".into() })).unwrap_err().contains("not yet"));
        assert!(checked(t(TriggerSource::Mention)).is_ok());
    }

    #[test]
    fn github_replies_read_as_events_for_the_gate() {
        let prs = serde_json::json!([
            { "number": 7, "title": "Fix login", "created_at": "2026-12-10T08:00:00Z", "user": { "login": "ana" } },
            { "number": 6, "title": "Docs", "created_at": "2026-12-09T08:00:00Z", "user": { "login": "bob" } },
        ]);
        let found = found_in("pull_request.opened", &prs);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].key.as_str(), found[0].summary.as_str()), ("#7", "#7 Fix login"));
        let issues = serde_json::json!([
            { "number": 9, "title": "Crash", "created_at": "2026-12-10T08:00:00Z" },
            { "number": 7, "title": "Fix login", "created_at": "2026-12-10T08:00:00Z", "pull_request": {} },
        ]);
        assert_eq!(found_in("issue.opened", &issues).len(), 1, "pull requests aren't issues");
        let runs = serde_json::json!({ "workflow_runs": [
            { "id": 55, "name": "CI", "head_branch": "main", "created_at": "2026-12-10T08:00:00Z" } ] });
        assert_eq!(found_in("check.failed", &runs)[0].summary, "CI failed on main");
        let rule = Rule { dedupe_key: None, matches: vec![FieldMatch { field: "user.login".into(), value: "ana".into() }] };
        assert!(rule.passes(&found[0].payload) && !rule.passes(&found[1].payload));
    }

    #[tokio::test]
    async fn claim_due_wake_rechecks_pause_archive_and_returns_current_prompt() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            zeron_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        core.set_orchestrators(true).await;

        let now = Utc::now();
        let id = "orch-wake-claim";
        core.workspace.create_chat(id, None, Some(&core.device_id), None, None).unwrap();
        let wake = WakeSchedule { every_minutes: Some(30), prompt: "old prompt".into(), ..schedule() };
        let mut row = zeron_proto::orchestration::Orchestrator {
            id: id.into(),
            kind: OrchestratorKind::Standard,
            name: "Wake Test".into(),
            goal: String::new(),
            rules: String::new(),
            crew_rules: String::new(),
            notes: String::new(),
            hue: 1,
            face: None,
            crew: Some(Default::default()),
            wake: Some(wake),
            grants: Default::default(),
            limits: Default::default(),
            paused: true,
            archived: false,
            created_at: now,
            updated_at: now,
            workflow: None,
            flow_run: None,
            bot: true,
            crew_since: None,
            stands_down: None,
            ask_before: Vec::new(),
        };
        core.workspace.write_orchestration(|doc| doc.upsert_orchestrator(&row));
        let rpc = core.rpc_service();
        let trigger = wake_trigger_id(id);
        let result = |core: &crate::EngineCore| {
            core.workspace.read_orchestration_with(|doc| doc.trigger_state(&trigger)).and_then(|s| s.last_result)
        };

        // Paused: its wake read into a trigger, skipped, never marked woken.
        assert!(wake_due(&core.orchestration, &rpc, now).is_empty());
        assert_eq!(result(&core), Some(TriggerResult::Skipped { reason: "paused".into() }));
        assert_eq!(core.orchestration.orchestrator(id).unwrap().wake.unwrap().last_woke_at, None);

        // Archived: nothing claimed.
        row.paused = false;
        row.archived = true;
        core.workspace.write_orchestration(|doc| doc.upsert_orchestrator(&row));
        let later = now + chrono::Duration::minutes(31);
        assert!(wake_due(&core.orchestration, &rpc, later).is_empty());

        // Unarchived + unpaused with an updated prompt: the CURRENT prompt,
        // marked woken once.
        row.archived = false;
        row.wake.as_mut().unwrap().prompt = "fresh updated prompt".into();
        core.workspace.write_orchestration(|doc| doc.upsert_orchestrator(&row));
        assert_eq!(wake_due(&core.orchestration, &rpc, later), vec![id.to_owned()]);
        let t = core.workspace.read_orchestration_with(|doc| doc.trigger(&trigger)).unwrap();
        assert_eq!(t.then, TriggerThen::Wake { prompt: "fresh updated prompt".into() });
        assert_eq!(core.orchestration.orchestrator(id).unwrap().wake.unwrap().last_woke_at, Some(later));
        assert!(claim_due(&core.orchestration, &trigger, &core.device_id, later).is_none(), "once");
        let log = core.workspace.read_orchestration_with(|doc| doc.trigger_log(&trigger));
        assert_eq!(log[0].result, TriggerResult::Fired);

        core.shutdown().await;
    }
}
