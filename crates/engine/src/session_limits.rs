//! A chat its provider's usage limit stopped, on its session row
//! (`Session::limited`, [`zeron_proto::usage_limit`]): recorded as the turn
//! ends on the limit, in the same row write as its `Errored`, and cleared
//! when its next turn starts. What happens meanwhile (the account it ran on,
//! the reset, the resume, an account switch) is
//! [`crate::usage_limits`]'.

use super::*;
use crate::run_journal::LimitMark;
use crate::usage_limit_text::LimitHit;
use zeron_proto::usage_limit::SessionLimit;

impl Inner {
    /// The run ended `Errored` because the usage limit stopped its turn:
    /// settle the row with the limit. A limit right after a resume of an
    /// earlier one (that limit was cleared as the resumed turn started)
    /// counts on from it (`attempt`).
    pub(super) fn set_status_limited(
        &self,
        chat_id: &str,
        harness: HarnessId,
        completed_turn: Option<String>,
        outcome: Option<DoneStatus>,
        hit: LimitHit,
    ) {
        let now = Utc::now();
        let previous = lock(&self.limit_resumed).remove(chat_id);
        let limit = SessionLimit {
            provider: harness.as_str().to_owned(),
            account_slot: previous.as_ref().and_then(|p| p.account_slot.clone()),
            account_label: previous.as_ref().and_then(|p| p.account_label.clone()),
            window: hit.window,
            until: hit.until,
            since: now,
            attempt: previous.as_ref().map_or(0, |p| p.attempt.saturating_add(1)),
            switched_to: None,
        };
        tracing::info!(chat = %chat_id, until = ?limit.until, window = ?limit.window,
            attempt = limit.attempt, "usage limit stopped the turn");
        // The journal mark is written inside `update_status` under `statuses`,
        // serialized with the row transition and any concurrent limit updates.
        self.update_status(chat_id, SessionStatus::Errored, false, completed_turn, outcome, Some(limit));
    }

    /// Change `chat_id`'s limit in place, publishing and storing the row like
    /// any transition when it changed (and its mark beside the journal:
    /// `resumed_at` with it). Leaves the journal untouched when unchanged.
    /// The limit after; `None` without a row.
    pub(super) fn update_limited(
        &self,
        chat_id: &str,
        change: impl FnOnce(&mut Option<SessionLimit>),
        resumed_at: Option<chrono::DateTime<Utc>>,
    ) -> Option<Option<SessionLimit>> {
        let (session, after) = {
            let mut statuses = lock(&self.statuses);
            let entry = statuses.get_mut(chat_id)?;
            let before = entry.limited.clone();
            change(&mut entry.limited);
            let after = entry.limited.clone();
            if after == before {
                return Some(after);
            }
            match &after {
                Some(limit) => self.journal.note_limited(
                    chat_id,
                    &LimitMark { chat_id: chat_id.to_owned(), limit: limit.clone(), resumed_at },
                ),
                None => self.journal.clear_limited(chat_id),
            }
            entry.updated_at = Utc::now();
            let session = entry.clone();
            let mut list: Vec<Session> = statuses.values().cloned().collect();
            list.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
            self.sessions_tx.send_replace(list);
            (session, after)
        };
        if self.activity_tx.get().is_none()
            && let Some(ws) = self.workspace()
        {
            ws.record_session(&session);
        }
        Some(after)
    }
}

/// `row`, waiting on its usage limit with no turn running, as a stop at
/// `now` leaves it: no limit, its last turn stopped (idle, interrupted).
/// `false` (untouched) when it wasn't waiting on one.
pub(crate) fn stop_waiting_row(row: &mut Session, now: chrono::DateTime<Utc>) -> bool {
    if is_active(row) || !row.limited.as_ref().is_some_and(|l| l.waiting()) {
        return false;
    }
    row.limited = None;
    row.status = SessionStatus::Idle;
    row.started_at = None;
    row.last_turn_outcome = Some(zeron_proto::NativeTurnOutcome { status: DoneStatus::Interrupted, finished_at: now, resumes: false });
    row.updated_at = now;
    true
}

/// Result of atomically rechecking whether a chat is still idle and waiting
/// on a scheduled usage-limit generation right before dispatching its resume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LimitDispatchCheck {
    /// Still idle and waiting on the exact `since` generation.
    StillWaiting,
    /// Same waiting `since` generation, but a turn is currently active.
    TurnActive,
    /// The limit cleared, switched, or was replaced by a newer `since`.
    Changed,
}

impl SessionsEngine {
    /// Every row here holding a limit.
    pub(crate) fn limited_rows(&self) -> Vec<Session> {
        lock(&self.inner.statuses).values().filter(|row| row.limited.is_some()).cloned().collect()
    }

    /// Atomically verify whether `chat_id` is still idle and waiting on the
    /// exact usage-limit generation `since`.
    pub(crate) fn check_limit_waiting(
        &self,
        chat_id: &str,
        since: chrono::DateTime<Utc>,
    ) -> LimitDispatchCheck {
        let statuses = lock(&self.inner.statuses);
        let Some(row) = statuses.get(chat_id) else {
            return LimitDispatchCheck::Changed;
        };
        let same_waiting = row
            .limited
            .as_ref()
            .is_some_and(|l| l.waiting() && l.since == since);
        if !same_waiting {
            return LimitDispatchCheck::Changed;
        }
        if is_active(row) {
            return LimitDispatchCheck::TurnActive;
        }
        LimitDispatchCheck::StillWaiting
    }

    /// Record `resumed_at` in the restart journal only if `chat_id` still
    /// holds the exact waiting limit generation `since` (never stamping a
    /// newer limit).
    pub(crate) fn mark_limit_resumed(
        &self,
        chat_id: &str,
        since: chrono::DateTime<Utc>,
        resumed_at: chrono::DateTime<Utc>,
    ) -> bool {
        let statuses = lock(&self.inner.statuses);
        let Some(limit) = statuses
            .get(chat_id)
            .and_then(|row| row.limited.as_ref())
            .filter(|l| l.waiting() && l.since == since)
        else {
            return false;
        };
        self.inner.journal.note_limited(
            chat_id,
            &LimitMark {
                chat_id: chat_id.to_owned(),
                limit: limit.clone(),
                resumed_at: Some(resumed_at),
            },
        );
        true
    }

    /// Atomically install `switched` (and optionally a freshly discovered
    /// `until`) on `chat_id` only if the row is still idle and waiting on the
    /// exact limit generation `since`. Returns `true` when installed.
    pub(crate) fn install_limit_switch(
        &self,
        chat_id: &str,
        since: chrono::DateTime<Utc>,
        switched: zeron_proto::usage_limit::SwitchedAccount,
        until: Option<chrono::DateTime<Utc>>,
    ) -> bool {
        let session = {
            let mut statuses = lock(&self.inner.statuses);
            let Some(entry) = statuses.get_mut(chat_id) else {
                return false;
            };
            if is_active(entry) {
                return false;
            }
            let Some(limit) = entry
                .limited
                .as_mut()
                .filter(|l| l.waiting() && l.since == since)
            else {
                return false;
            };
            if limit.until.is_none() && until.is_some() {
                limit.until = until;
            }
            limit.switched_to = Some(switched);
            let after = limit.clone();
            self.inner.journal.note_limited(
                chat_id,
                &LimitMark { chat_id: chat_id.to_owned(), limit: after, resumed_at: None },
            );
            entry.updated_at = Utc::now();
            let session = entry.clone();
            let mut list: Vec<Session> = statuses.values().cloned().collect();
            list.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
            self.inner.sessions_tx.send_replace(list);
            session
        };
        if self.inner.activity_tx.get().is_none()
            && let Some(ws) = self.inner.workspace()
        {
            ws.record_session(&session);
        }
        true
    }

    /// The person or its orchestrator stopped `chat_id` while it waited on
    /// its usage limit (no turn running): the wait ends with no resume. Its
    /// limit and its mark beside the journal go, so neither the limit task
    /// (a resume scheduled already finds the limit changed) nor a restart
    /// resumes it, and its row reads as a turn stopped now (idle,
    /// interrupted): the board's Stopped, not a failure. Anyone's message
    /// starts it again. `false`: it wasn't waiting on a limit here (one
    /// running on another account meanwhile keeps its limit: its turn's
    /// stop is the run's own).
    pub(crate) fn stop_limit_wait(&self, chat_id: &str) -> bool {
        let session = {
            let mut statuses = lock(&self.inner.statuses);
            let Some(row) = statuses.get_mut(chat_id) else {
                return false;
            };
            if !stop_waiting_row(row, Utc::now()) {
                return false;
            }
            self.inner.journal.clear_limited(chat_id);
            let session = row.clone();
            let mut list: Vec<Session> = statuses.values().cloned().collect();
            list.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
            self.inner.sessions_tx.send_replace(list);
            session
        };
        // (A limit it runs straight back into next counts from zero.)
        lock(&self.inner.limit_resumed).remove(chat_id);
        if self.inner.activity_tx.get().is_none()
            && let Some(ws) = self.inner.workspace()
        {
            ws.record_session(&session);
        }
        tracing::info!(chat = %chat_id, "usage limit: stopped while waiting; no resume");
        true
    }

    /// Write a limit mark directly for tests that arm a waiting row via `restore_limited`.
    #[cfg(test)]
    pub(crate) fn note_limit_mark_for_test(&self, mark: &LimitMark) {
        let _statuses = lock(&self.inner.statuses);
        self.inner.journal.note_limited(&mark.chat_id, mark);
    }

    /// Change `chat_id`'s limit in place (see [`Inner::update_limited`]).
    pub(crate) fn update_limited(
        &self,
        chat_id: &str,
        change: impl FnOnce(&mut Option<SessionLimit>),
        resumed_at: Option<chrono::DateTime<Utc>>,
    ) -> Option<Option<SessionLimit>> {
        self.inner.update_limited(chat_id, change, resumed_at)
    }

    /// Bring back a limit marked before the engine restarted: on the chat's
    /// row when it has one with no limit of its own (one that ran since
    /// moved on: its mark goes), else a row as the limit left it (its turn
    /// failed on it).
    pub(crate) fn restore_limited(&self, mark: &LimitMark) -> bool {
        let chat_id = mark.chat_id.as_str();
        let session = {
            let mut statuses = lock(&self.inner.statuses);
            match statuses.get_mut(chat_id) {
                Some(row) if row.limited.is_some() => return true,
                Some(row) if is_active(row) || row.last_turn_outcome.is_some_and(|o| o.finished_at > mark.limit.since + chrono::Duration::seconds(5)) => {
                    self.inner.journal.clear_limited(chat_id);
                    return false;
                }
                Some(row) => {
                    row.limited = Some(mark.limit.clone());
                    row.updated_at = Utc::now();
                }
                None => {
                    statuses.insert(
                        chat_id.to_owned(),
                        Session {
                            last_completed_turn: None,
                            chat_id: chat_id.to_owned(),
                            device_id: self.inner.device_id.clone(),
                            status: SessionStatus::Errored,
                            started_at: None,
                            updated_at: Utc::now(),
                            last_turn_outcome: Some(zeron_proto::NativeTurnOutcome {
                                status: DoneStatus::Errored,
                                finished_at: mark.limit.since,
                                resumes: false,
                            }),
                            terminal_activity: None,
                            running_subagents: 0,
                            background_tasks: Vec::new(),
                            waiting: None,
                            live: zeron_proto::SessionLive { activity: None, todo: None, limited: Some(mark.limit.clone()) },
                            blocked_on_wait: false,
                        },
                    );
                }
            }
            let row = statuses.get(chat_id).cloned();
            let mut list: Vec<Session> = statuses.values().cloned().collect();
            list.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
            self.inner.sessions_tx.send_replace(list);
            row
        };
        if self.inner.activity_tx.get().is_none()
            && let (Some(ws), Some(session)) = (self.inner.workspace(), session)
        {
            ws.record_session(&session);
        }
        true
    }

    /// The limits marked beside the journal (see [`RunJournal::note_limited`]).
    pub(crate) fn limit_marks(&self) -> Vec<LimitMark> {
        self.inner.journal.limited_marks().unwrap_or_default()
    }

    /// `chat_id` was stopped on purpose now (the stop button,
    /// `interrupt_chat`, an orchestrator's interrupt): marked beside its
    /// journal until its next turn starts ([`RunJournal::note_halted`]).
    pub(crate) fn note_halted(&self, chat_id: &str) {
        self.inner.journal.note_halted(chat_id, Utc::now().timestamp_millis());
    }

    /// When `chat_id` was stopped on purpose, if no turn started since: the
    /// board's Stopped, with or without its session row.
    pub(crate) fn halted_at(&self, chat_id: &str) -> Option<chrono::DateTime<Utc>> {
        self.inner.journal.halted_at(chat_id).and_then(chrono::DateTime::from_timestamp_millis)
    }
}
