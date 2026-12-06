//! What agents (and the person) say to each other, as this engine sees it:
//! messages, reports, asks, answers, routes and spawns, for the live map and
//! the comms feed (`WatchComms`). Ephemeral: the newest [`RING`] in memory.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Duration, Utc};
use tokio::sync::broadcast;
use zeron_proto::orchestration::{CommEvent, CommKind};

/// Events kept for a new subscriber.
pub const RING: usize = 100;

/// "you" in `CommEvent::from`/`to`: the person.
pub const YOU: &str = "you";

/// Crew membership scope that authorized a comm event (e.g., a crew report).
/// When present, crew-inherited visibility only matches that exact membership
/// `(orchestrator_id, joined_at)`, while direct participants still see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommMembership {
    pub(crate) orchestrator_id: String,
    pub(crate) joined_at: DateTime<Utc>,
}

/// A [`CommEvent`] stamped with its monotonic publication sequence on this bus.
#[derive(Clone, Debug)]
pub(crate) struct TrackedComm {
    pub(crate) seq: u64,
    pub(crate) event: CommEvent,
    pub(crate) membership: Option<CommMembership>,
}

#[derive(Default)]
struct RingState {
    ring: VecDeque<TrackedComm>,
    next_seq: u64,
    last_at: Option<DateTime<Utc>>,
    /// Per `(orchestrator_id, chat_id)` visibility cutoff `(cutoff_seq, joined_at)`
    /// recorded atomically when the crew membership commit happens.
    crew_cutoffs: HashMap<(String, String), (u64, DateTime<Utc>)>,
}

/// Guard holding the comm bus lock across a crew membership commit so no comm
/// event can interleave between recording the cutoff and committing the row.
pub(crate) struct CommTransferGuard<'a>(MutexGuard<'a, RingState>);

impl CommTransferGuard<'_> {
    /// Record that `chat_id` is joining `orchestrator_id`'s crew at this exact
    /// point in the comm sequence and return the strictly monotonic `joined_at`
    /// timestamp to store on the [`zeron_proto::orchestration::CrewMember`] row.
    pub(crate) fn mark_crew_joined(&mut self, orchestrator_id: &str, chat_id: &str) -> DateTime<Utc> {
        let cutoff = self.0.next_seq;
        let now = Utc::now();
        let joined_at = self
            .0
            .last_at
            .map_or(now, |prev| now.max(prev + Duration::nanoseconds(1)));
        self.0.last_at = Some(joined_at);
        self.0.crew_cutoffs.insert(
            (orchestrator_id.to_owned(), chat_id.to_owned()),
            (cutoff, joined_at),
        );
        joined_at
    }
}

#[derive(Clone)]
pub struct CommBus {
    state: Arc<Mutex<RingState>>,
    tx: broadcast::Sender<CommEvent>,
    tracked_tx: broadcast::Sender<TrackedComm>,
}

impl Default for CommBus {
    fn default() -> Self {
        Self::new()
    }
}

impl CommBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(RING);
        let (tracked_tx, _) = broadcast::channel(RING);
        Self {
            state: Arc::new(Mutex::new(RingState {
                ring: VecDeque::with_capacity(RING),
                next_seq: 0,
                last_at: None,
                crew_cutoffs: HashMap::new(),
            })),
            tx,
            tracked_tx,
        }
    }

    fn record_locked(
        &self,
        state: &mut RingState,
        event: CommEvent,
        membership: Option<CommMembership>,
    ) {
        let seq = state.next_seq;
        state.next_seq += 1;
        state.last_at = Some(state.last_at.map_or(event.at, |prev| prev.max(event.at)));
        let tracked = TrackedComm {
            seq,
            event: event.clone(),
            membership,
        };
        if state.ring.len() == RING {
            state.ring.pop_front();
        }
        state.ring.push_back(tracked.clone());
        // (Under the ring's lock, so a subscriber's backlog and its live
        // events never overlap or miss one.)
        let _ = self.tracked_tx.send(tracked);
        let _ = self.tx.send(event);
    }

    /// Hold the bus lock across a crew-membership commit so comm publication
    /// cannot interleave with recording the transfer cutoff.
    pub(crate) fn lock_for_transfer(&self) -> CommTransferGuard<'_> {
        CommTransferGuard(self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Snapshot of recorded `(orchestrator_id, chat_id) -> (cutoff_seq, joined_at)`.
    pub(crate) fn crew_cutoffs(&self) -> HashMap<(String, String), (u64, DateTime<Utc>)> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .crew_cutoffs
            .clone()
    }

    /// Record and broadcast one event.
    pub fn emit(&self, event: CommEvent) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.record_locked(&mut state, event, None);
    }

    /// A new event of `kind`, stamped now, emitted.
    pub fn say(&self, kind: CommKind, from: &str, to: &str, summary: &str) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Utc::now();
        let at = state.last_at.map_or(now, |prev| now.max(prev));
        let event = CommEvent {
            id: uuid::Uuid::new_v4().simple().to_string(),
            kind,
            from: from.to_owned(),
            to: to.to_owned(),
            summary: super::excerpt(summary, 140),
            at,
        };
        self.record_locked(&mut state, event, None);
    }

    /// Like [`Self::say`], bound to the crew membership `(orchestrator_id,
    /// joined_at)` that authorized the event so a transfer committed before
    /// publication can never disclose it to a different orchestrator.
    pub(crate) fn say_for_membership(
        &self,
        kind: CommKind,
        from: &str,
        to: &str,
        summary: &str,
        orchestrator_id: &str,
        joined_at: DateTime<Utc>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Utc::now();
        let at = state.last_at.map_or(now, |prev| now.max(prev));
        let event = CommEvent {
            id: uuid::Uuid::new_v4().simple().to_string(),
            kind,
            from: from.to_owned(),
            to: to.to_owned(),
            summary: super::excerpt(summary, 140),
            at,
        };
        self.record_locked(
            &mut state,
            event,
            Some(CommMembership {
                orchestrator_id: orchestrator_id.to_owned(),
                joined_at,
            }),
        );
    }

    /// The newest events, oldest first.
    pub fn recent(&self) -> Vec<CommEvent> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ring
            .iter()
            .map(|t| t.event.clone())
            .collect()
    }

    /// The newest sequenced events, oldest first.
    pub(crate) fn recent_tracked(&self) -> Vec<TrackedComm> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ring
            .iter()
            .cloned()
            .collect()
    }

    /// Live events from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<CommEvent> {
        self.tx.subscribe()
    }

    /// The backlog and the live events after it, with none lost between.
    pub fn subscribe_with_recent(&self) -> (Vec<CommEvent>, broadcast::Receiver<CommEvent>) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        (
            state.ring.iter().map(|t| t.event.clone()).collect(),
            self.tx.subscribe(),
        )
    }

    /// The sequenced backlog and live events after it, with none lost between.
    pub(crate) fn subscribe_tracked_with_recent(
        &self,
    ) -> (Vec<TrackedComm>, broadcast::Receiver<TrackedComm>) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        (
            state.ring.iter().cloned().collect(),
            self.tracked_tx.subscribe(),
        )
    }
}

/// Sequenced `WatchComms` batches for scoped filtering (`scope.rs`).
pub(crate) fn tracked_stream(
    bus: &CommBus,
) -> futures::stream::BoxStream<'static, Vec<TrackedComm>> {
    use futures::StreamExt;
    use tokio::sync::broadcast::error::RecvError;
    let (backlog, rx) = bus.subscribe_tracked_with_recent();
    let bus = bus.clone();
    futures::stream::unfold(
        (Some(backlog), rx, bus),
        |(backlog, mut rx, bus)| async move {
            if let Some(backlog) = backlog {
                return Some((backlog, (None, rx, bus)));
            }
            let events = match rx.recv().await {
                Ok(event) => {
                    let mut events = vec![event];
                    while let Ok(more) = rx.try_recv() {
                        events.push(more);
                    }
                    events
                }
                Err(RecvError::Lagged(_)) => bus.recent_tracked(),
                Err(RecvError::Closed) => return None,
            };
            Some((events, (None, rx, bus)))
        },
    )
    .boxed()
}

/// `WatchComms`: every frame a JSON array of events, oldest first; the first
/// is the backlog (≤ [`RING`]), each later one what happened since. A
/// subscriber that falls behind gets the whole ring again (clients key
/// events by id).
pub(crate) fn stream(bus: &CommBus) -> futures::stream::BoxStream<'static, serde_json::Value> {
    use futures::StreamExt;
    use tokio::sync::broadcast::error::RecvError;
    let (backlog, rx) = bus.subscribe_with_recent();
    let bus = bus.clone();
    futures::stream::unfold(
        (Some(backlog), rx, bus),
        |(backlog, mut rx, bus)| async move {
            if let Some(backlog) = backlog {
                let value = serde_json::to_value(&backlog).ok()?;
                return Some((value, (None, rx, bus)));
            }
            let events = match rx.recv().await {
                Ok(event) => {
                    let mut events = vec![event];
                    while let Ok(more) = rx.try_recv() {
                        events.push(more);
                    }
                    events
                }
                Err(RecvError::Lagged(_)) => bus.recent(),
                Err(RecvError::Closed) => return None,
            };
            let value = serde_json::to_value(&events).ok()?;
            Some((value, (None, rx, bus)))
        },
    )
    .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_ring_keeps_the_newest_hundred_and_subscribers_miss_nothing() {
        let bus = CommBus::new();
        for i in 0..150 {
            bus.say(CommKind::Message, "a", "b", &format!("m{i}"));
        }
        let (backlog, mut live) = bus.subscribe_with_recent();
        assert_eq!(backlog.len(), RING);
        assert_eq!(backlog[0].summary, "m50");
        assert_eq!(backlog[RING - 1].summary, "m149");
        bus.say(CommKind::Report, "c", YOU, "done");
        assert_eq!(live.recv().await.unwrap().summary, "done");
    }
}
