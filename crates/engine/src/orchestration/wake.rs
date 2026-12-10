//! Scheduled wakes: an orchestrator hosted on this device with a
//! [`WakeSchedule`] is sent its wake prompt as a run at the scheduled times
//! (every N minutes, or at local "HH:MM" times, weekdays only if asked).
//! Skipped while it's paused, archived or already working; `lastWokeAt`
//! records each due time either way, so one is never sent twice.

use std::time::Duration;

use chrono::{DateTime, Datelike, Local, NaiveTime, TimeZone, Utc, Weekday};
use zeron_proto::SessionStatus;
use zeron_proto::orchestration::{OrchestratorKind, WakeSchedule};

use super::Orchestration;
use super::ops::{When, chat_status, deliver};

/// How often the timer looks.
const TICK: Duration = Duration::from_secs(30);
/// The shortest interval a schedule may have.
pub const MIN_EVERY_MINUTES: u32 = 5;
/// A time of day missed by more than this (the device was off) is skipped.
const LATE_BY_AT_MOST: chrono::Duration = chrono::Duration::minutes(30);
/// What a wake says when its schedule has no prompt.
const DEFAULT_PROMPT: &str =
    "Scheduled check-in: look over your board and crew, and move what's stuck.";

/// `wake` as stored: an interval no shorter than [`MIN_EVERY_MINUTES`], only
/// well-formed times.
pub(crate) fn normalized(mut wake: WakeSchedule) -> WakeSchedule {
    wake.every_minutes = wake.every_minutes.map(|m| m.max(MIN_EVERY_MINUTES));
    wake.at
        .retain(|t| NaiveTime::parse_from_str(t, "%H:%M").is_ok());
    wake.at.sort();
    wake.at.dedup();
    wake
}

/// Whether `wake` is due at `now` (local time zone `tz`).
pub(crate) fn due<Tz: TimeZone>(wake: &WakeSchedule, now: DateTime<Utc>, tz: &Tz) -> bool {
    let local = now.with_timezone(tz);
    if wake.weekdays_only && matches!(local.weekday(), Weekday::Sat | Weekday::Sun) {
        return false;
    }
    let last = wake.last_woke_at;
    if let Some(every) = wake.every_minutes.map(|m| m.max(MIN_EVERY_MINUTES)) {
        let every = chrono::Duration::minutes(i64::from(every));
        if last.is_none_or(|last| now - last >= every) {
            return true;
        }
    }
    wake.at.iter().any(|at| {
        let Ok(time) = NaiveTime::parse_from_str(at, "%H:%M") else {
            return false;
        };
        let Some(today) = local
            .date_naive()
            .and_time(time)
            .and_local_timezone(tz.clone())
            .earliest()
        else {
            return false;
        };
        let today = today.with_timezone(&Utc);
        today <= now && now - today <= LATE_BY_AT_MOST && last.is_none_or(|last| last < today)
    })
}

pub(crate) fn start(orchestration: Orchestration) {
    let run = orchestration.clone();
    run.spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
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
            wake_due(&orchestration, &rpc, Utc::now());
            tracing::debug!(target: "perf", what = "wake_tick", us = perf_t.elapsed().as_micros() as u64);
        }
    });
}

/// Atomically claim a due scheduled wake for `id` on `device` under the
/// registry write lock, rechecking `paused`, `archived`, `kind`, host device,
/// and schedule freshness, and returning the claimed row's prompt.
pub(crate) fn claim_due_wake(
    orchestration: &Orchestration,
    id: &str,
    device: &str,
    now: DateTime<Utc>,
) -> Option<String> {
    orchestration.workspace().write_orchestration(|doc| {
        let mut row = doc.orchestrator(id)?;
        if row.paused || row.archived || row.kind != OrchestratorKind::Standard {
            return None;
        }
        if !doc
            .chat(id)
            .ok()
            .flatten()
            .is_some_and(|c| c.device_id == device && !c.archived)
        {
            return None;
        }
        let wake = row.wake.as_mut()?;
        if !due(wake, now, &Local) {
            return None;
        }
        let prompt = wake.prompt.clone();
        wake.last_woke_at = Some(now);
        doc.upsert_orchestrator(&row);
        Some(prompt)
    })
}

/// Send every due wake on this device. The orchestrators woken.
pub(crate) fn wake_due(
    orchestration: &Orchestration,
    rpc: &crate::rpc::EngineRpc,
    now: DateTime<Utc>,
) -> Vec<String> {
    let device = orchestration.device_id().to_owned();
    // The ones due, from the rows without the registry lock; each one's chat
    // row is looked up alone (not every chat), and the row + wake are read and
    // re-checked under the lock before it's claimed.
    let due_now: Vec<String> = orchestration.scan(|s| {
        s.orchestrators
            .iter()
            .filter(|o| !o.paused && !o.archived && o.kind == OrchestratorKind::Standard)
            .filter(|o| o.wake.as_ref().is_some_and(|wake| due(wake, now, &Local)))
            .map(|o| o.id.clone())
            .collect()
    });
    let mut woken = Vec::new();
    for id in due_now {
        let here = orchestration
            .workspace()
            .chat(&id)
            .ok()
            .flatten()
            .is_some_and(|c| c.device_id == device && !c.archived);
        if !here {
            continue;
        }
        let Some(claimed_prompt) = claim_due_wake(orchestration, &id, &device, now) else {
            continue;
        };
        if chat_status(rpc, &id) != SessionStatus::Idle {
            continue;
        }
        let prompt = if claimed_prompt.trim().is_empty() {
            DEFAULT_PROMPT
        } else {
            claimed_prompt.as_str()
        };
        match deliver(rpc, &id, prompt, None, When::Next, Some(zeron_doc::Injected::scheduled())) {
            Ok(_) => woken.push(id),
            Err(error) => tracing::warn!(orchestrator = %id, %error, "scheduled wake not sent"),
        }
    }
    woken
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn schedule() -> WakeSchedule {
        WakeSchedule {
            every_minutes: None,
            at: vec![],
            weekdays_only: false,
            prompt: String::new(),
            last_woke_at: None,
        }
    }

    #[test]
    fn every_n_minutes_counts_from_the_last_wake_and_never_below_five() {
        let utc = FixedOffset::east_opt(0).unwrap();
        let mut wake = schedule();
        wake.every_minutes = Some(1);
        let now = at("2026-11-11T10:00:00Z");
        assert!(due(&wake, now, &utc), "never woke");
        wake.last_woke_at = Some(at("2026-11-11T09:57:00Z"));
        assert!(!due(&wake, now, &utc), "1 min reads as 5");
        wake.last_woke_at = Some(at("2026-11-11T09:55:00Z"));
        assert!(due(&wake, now, &utc));
        assert_eq!(normalized(wake).every_minutes, Some(5));
    }

    #[test]
    fn a_time_of_day_wakes_once_in_local_time_and_not_hours_late() {
        let tz = FixedOffset::east_opt(2 * 3600).unwrap();
        let mut wake = schedule();
        wake.at = vec!["09:00".into(), "bad".into()];
        // 09:05 local = 07:05 UTC.
        assert!(due(&wake, at("2026-11-11T07:05:00Z"), &tz));
        assert!(!due(&wake, at("2026-11-11T06:55:00Z"), &tz), "not yet");
        wake.last_woke_at = Some(at("2026-11-11T07:05:00Z"));
        assert!(!due(&wake, at("2026-11-11T07:10:00Z"), &tz), "once");
        wake.last_woke_at = None;
        assert!(
            !due(&wake, at("2026-11-11T11:00:00Z"), &tz),
            "missed by hours"
        );
        assert_eq!(normalized(wake).at, vec!["09:00"]);
    }

    #[test]
    fn weekdays_only_skips_the_weekend() {
        let utc = FixedOffset::east_opt(0).unwrap();
        let mut wake = schedule();
        wake.every_minutes = Some(30);
        wake.weekdays_only = true;
        // 2026-11-14 is a Saturday.
        assert!(!due(&wake, at("2026-11-14T10:00:00Z"), &utc));
        assert!(due(&wake, at("2026-11-13T10:00:00Z"), &utc));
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
        core.workspace
            .create_chat(id, None, Some(&core.device_id), None, None)
            .unwrap();
        let mut wake = schedule();
        wake.every_minutes = Some(30);
        wake.prompt = "old prompt".into();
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
        };
        core.workspace.write_orchestration(|doc| doc.upsert_orchestrator(&row));

        // Paused orchestrator must NOT be claimed or marked woken.
        assert_eq!(claim_due_wake(&core.orchestration, id, &core.device_id, now), None);
        assert_eq!(
            core.orchestration.orchestrator(id).unwrap().wake.unwrap().last_woke_at,
            None
        );

        // Archived orchestrator must NOT be claimed or marked woken.
        row.paused = false;
        row.archived = true;
        core.workspace.write_orchestration(|doc| doc.upsert_orchestrator(&row));
        assert_eq!(claim_due_wake(&core.orchestration, id, &core.device_id, now), None);
        assert_eq!(
            core.orchestration.orchestrator(id).unwrap().wake.unwrap().last_woke_at,
            None
        );

        // Unarchived + unpaused with updated prompt returns the CURRENT prompt and marks woken once.
        row.archived = false;
        row.wake.as_mut().unwrap().prompt = "fresh updated prompt".into();
        core.workspace.write_orchestration(|doc| doc.upsert_orchestrator(&row));
        assert_eq!(
            claim_due_wake(&core.orchestration, id, &core.device_id, now).as_deref(),
            Some("fresh updated prompt")
        );
        assert_eq!(
            core.orchestration.orchestrator(id).unwrap().wake.unwrap().last_woke_at,
            Some(now)
        );
        assert_eq!(claim_due_wake(&core.orchestration, id, &core.device_id, now), None);

        core.shutdown().await;
    }
}
