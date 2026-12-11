//! What an agent sees of orchestration (`WatchOrchestration`, `WatchComms`
//! with an agent's token): its own part, by its role in the rows. The
//! person's window sees everything.
//!
//! - a plain chat: every orchestrator's id, kind and name (enough to know it
//!   is none of them), nothing else;
//! - an orchestrator: its own row, its crew, its items and the loose ones,
//!   the asks it or its crew raised; no dumps;
//! - a crew thread: its own crew row, its orchestrator's name and crew
//!   rules, its item;
//! - the Brain dump: everything but other orchestrators' rules and notes.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use futures::StreamExt;
use futures::stream::BoxStream;
use zeron_proto::orchestration::{CommEvent, CommKind, CrewPolicy, OrchestrationState, Orchestrator, OrchestratorKind};

use super::Orchestration;
use super::comms::TrackedComm;

/// The role `chat` has in `state`'s rows.
enum Seen<'a> {
    Plain,
    Orchestrator(&'a str),
    BrainDump(&'a str),
    Crew { orchestrator: &'a str, item: Option<&'a str> },
}

fn seen<'a>(state: &'a OrchestrationState, chat: Option<&str>) -> Seen<'a> {
    let Some(chat) = chat else { return Seen::Plain };
    if let Some(o) = state.orchestrators.iter().find(|o| o.id == chat && !o.stood_down()) {
        return match o.kind {
            OrchestratorKind::Standard => Seen::Orchestrator(&o.id),
            OrchestratorKind::BrainDump => Seen::BrainDump(&o.id),
            OrchestratorKind::Other => Seen::Plain,
        };
    }
    match state.crew.iter().find(|m| m.chat_id == chat && !m.released) {
        Some(m) => Seen::Crew {
            orchestrator: &m.orchestrator_id,
            item: m.item_id.as_deref(),
        },
        None => Seen::Plain,
    }
}

/// An orchestrator as anyone may know it: id, kind and name.
fn named(o: &Orchestrator) -> Orchestrator {
    Orchestrator {
        id: o.id.clone(),
        kind: o.kind,
        name: o.name.clone(),
        goal: String::new(),
        rules: String::new(),
        crew_rules: String::new(),
        notes: String::new(),
        hue: o.hue,
        face: o.face.clone(),
        // (Whether it has a crew, not its policy.)
        crew: o.crew.as_ref().map(|_| CrewPolicy::default()),
        wake: None,
        grants: Default::default(),
        limits: Default::default(),
        paused: o.paused,
        archived: o.archived,
        created_at: o.created_at,
        updated_at: o.updated_at,
        workflow: None,
        flow_run: None,
        bot: o.bot,
        crew_since: None,
        stands_down: None,
        ask_before: Vec::new(),
    }
}

/// An orchestrator as a plain chat may know it: [`named`], without its
/// state (paused, archived), look or times, which would show when its
/// private rows change.
fn bare(o: &Orchestrator) -> Orchestrator {
    Orchestrator {
        hue: 0,
        face: None,
        paused: false,
        archived: false,
        updated_at: o.created_at,
        ..named(o)
    }
}

/// The board cards of `items` (each card's place goes where its item does).
fn cards_of(state: &OrchestrationState, items: &[zeron_proto::orchestration::WorkItem]) -> Vec<zeron_proto::orchestration::BoardCard> {
    state.cards.iter().filter(|c| items.iter().any(|i| i.id == c.id)).cloned().collect()
}

/// `state` as the agent of `chat` may see it.
pub(crate) fn scoped(state: &OrchestrationState, chat: Option<&str>) -> OrchestrationState {
    match seen(state, chat) {
        Seen::Plain => OrchestrationState {
            orchestrators: state.orchestrators.iter().map(bare).collect(),
            ..Default::default()
        },
        Seen::Orchestrator(id) => {
            // Released rows stay for its history; only its crew now grants
            // their asks.
            let crew: Vec<_> = state.crew.iter().filter(|m| m.orchestrator_id == id).cloned().collect();
            let mine = |chat: &str| chat == id || crew.iter().any(|m| m.chat_id == chat && !m.released);
            let items: Vec<_> =
                state.items.iter().filter(|i| i.orchestrator_id.as_deref().is_none_or(|o| o == id)).cloned().collect();
            OrchestrationState {
                orchestrators: state.orchestrators.iter().filter(|o| o.id == id).cloned().collect(),
                cards: cards_of(state, &items),
                items,
                asks: state
                    .asks
                    .iter()
                    .filter(|a| match a.orchestrator_id.as_deref() {
                        Some(o) => o == id,
                        None => mine(&a.from_chat),
                    })
                    .cloned()
                    .collect(),
                crew,
                dumps: Vec::new(),
                settings: state.settings.clone(),
                ..Default::default()
            }
        }
        Seen::Crew { orchestrator, item } => {
            let items: Vec<_> = state.items.iter().filter(|i| Some(i.id.as_str()) == item).cloned().collect();
            OrchestrationState {
                orchestrators: state
                    .orchestrators
                    .iter()
                    .filter(|o| o.id == orchestrator)
                    .map(|o| Orchestrator { crew_rules: o.crew_rules.clone(), ..named(o) })
                    .collect(),
                crew: state.crew.iter().filter(|m| Some(m.chat_id.as_str()) == chat).cloned().collect(),
                cards: cards_of(state, &items),
                items,
                asks: Vec::new(),
                dumps: Vec::new(),
                settings: state.settings.clone(),
                ..Default::default()
            }
        }
        Seen::BrainDump(id) => OrchestrationState {
            orchestrators: state
                .orchestrators
                .iter()
                .map(|o| {
                    if o.id == id {
                        o.clone()
                    } else {
                        Orchestrator { goal: o.goal.clone(), crew: o.crew.clone(), ..named(o) }
                    }
                })
                .collect(),
            ..state.clone()
        },
    }
}

/// Whether the agent of `chat` sees `event`: what it (or, for an
/// orchestrator, its crew) sent or was sent; the Brain dump also every route.
#[cfg(test)]
pub(crate) fn sees(event: &CommEvent, state: &OrchestrationState, chat: Option<&str>) -> bool {
    let tracked = TrackedComm { seq: 0, event: event.clone(), membership: None };
    sees_tracked(&tracked, &HashMap::new(), state, chat)
}

fn sees_tracked(
    tracked: &TrackedComm,
    cutoffs: &HashMap<(String, String), (u64, DateTime<Utc>)>,
    state: &OrchestrationState,
    chat: Option<&str>,
) -> bool {
    let event = &tracked.event;
    let Some(chat) = chat else { return false };
    let touches = |id: &str| event.from == id || event.to == id;
    if touches(chat) {
        return true;
    }
    match seen(state, Some(chat)) {
        Seen::Orchestrator(id) => state
            .crew
            .iter()
            .filter(|m| m.orchestrator_id == id && !m.released)
            .any(|m| {
                if !touches(&m.chat_id) {
                    return false;
                }
                if let Some(bound) = &tracked.membership
                    && (bound.orchestrator_id != m.orchestrator_id || bound.joined_at != m.joined_at)
                {
                    return false;
                }
                match cutoffs.get(&(id.to_owned(), m.chat_id.clone())) {
                    Some(&(cutoff_seq, joined_at)) if joined_at == m.joined_at => tracked.seq >= cutoff_seq,
                    _ => event.at >= m.joined_at,
                }
            }),
        Seen::BrainDump(_) => event.kind == CommKind::Route,
        _ => false,
    }
}

impl Orchestration {
    /// [`Self::stream`], as the agent of `chat` may see it.
    pub(crate) fn scoped_stream(&self, chat: Option<String>) -> BoxStream<'static, serde_json::Value> {
        let orchestration = self.clone();
        let mut rx = self.subscribe();
        rx.mark_unchanged();
        // Defer the initial authoritative snapshot and projection until the
        // first poll so a crew transfer committed before the stream is polled
        // cannot leak former orchestrator rules or items on the first frame.
        // A frame is emitted only when what the agent may see changed: a change
        // it may not see sends nothing, so its timing tells nothing either.
        futures::stream::unfold(
            (orchestration, rx, chat, None::<serde_json::Value>),
            |(orchestration, mut rx, chat, mut last)| async move {
                loop {
                    if last.is_none() {
                        rx.mark_unchanged();
                        let current = orchestration.state();
                        let value = serde_json::to_value(scoped(&current, chat.as_deref())).ok()?;
                        last = Some(value.clone());
                        return Some((value, (orchestration, rx, chat, last)));
                    }
                    rx.changed().await.ok()?;
                    // Use the coalesced watch only as a change notification;
                    // authorize and project every frame from a fresh authoritative
                    // snapshot so a delayed pre-transfer coalescer clone can never
                    // leak former orchestrator data (such as crew_rules).
                    let _ = rx.borrow_and_update();
                    let current = orchestration.state();
                    let value = serde_json::to_value(scoped(&current, chat.as_deref())).ok()?;
                    if last.as_ref() != Some(&value) {
                        last = Some(value.clone());
                        return Some((value, (orchestration, rx, chat, last)));
                    }
                }
            },
        )
        .boxed()
    }

    /// The comms stream, as the agent of `chat` may see it (frames that
    /// would be empty are left out after the first).
    pub(crate) fn scoped_comms(&self, chat: Option<String>) -> BoxStream<'static, serde_json::Value> {
        let orchestration = self.clone();
        super::comms::tracked_stream(self.comms())
            .enumerate()
            .filter_map(move |(index, frame)| {
                let state = orchestration.state();
                let cutoffs = orchestration.comms().crew_cutoffs();
                let kept: Vec<CommEvent> = frame
                    .into_iter()
                    .filter(|e| sees_tracked(e, &cutoffs, &state, chat.as_deref()))
                    .map(|e| e.event)
                    .collect();
                let value = (index == 0 || !kept.is_empty()).then(|| serde_json::to_value(kept).ok()).flatten();
                futures::future::ready(value)
            })
            .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use zeron_proto::orchestration::{
        Ask, AskKind, AskState, CrewMember, Dump, DumpState, Priority, WorkItem, WorkState,
    };

    fn orch(id: &str, kind: OrchestratorKind) -> Orchestrator {
        Orchestrator {
            id: id.into(),
            kind,
            name: format!("{id} name"),
            goal: format!("{id} goal"),
            rules: format!("{id} rules"),
            crew_rules: format!("{id} crew rules"),
            notes: format!("{id} notes"),
            hue: 1,
            face: None,
            crew: Some(CrewPolicy::default()),
            wake: None,
            grants: Default::default(),
            limits: Default::default(),
            paused: false,
            workflow: None,
            flow_run: None,
            bot: true,
            crew_since: None,
            stands_down: None,
            ask_before: Vec::new(),
            archived: false,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn member(chat: &str, o: &str, item: Option<&str>) -> CrewMember {
        CrewMember {
            chat_id: chat.into(),
            orchestrator_id: o.into(),
            item_id: item.map(Into::into),
            role: String::new(),
            last_report: None,
            released: false,
            joined_at: Utc::now(),
            archived_seen_at: None,
            revived_at: None,
        }
    }

    fn item(id: &str, o: Option<&str>) -> WorkItem {
        WorkItem {
            id: id.into(),
            orchestrator_id: o.map(Into::into),
            title: id.into(),
            detail: String::new(),
            state: WorkState::Active,
            priority: Priority::Normal,
            progress: None,
            threads: vec![],
            links: vec![],
            outcome: None,
            source: None,
            order: 0.0,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            done_at: None,
            removed: Default::default(),
            removed_at: Default::default(),
            space_id: None,
            device_id: None,
            waiting: None,
            moved_at: None,
            moved_route_state: None,
            approved_at: None,
            paused_at: None,
            check: None,
            threads_at: None,
            flow: None,
            depends_on: Vec::new(),
        }
    }

    fn ask(id: &str, from: &str, o: Option<&str>) -> Ask {
        Ask {
            id: id.into(),
            from_chat: from.into(),
            orchestrator_id: o.map(Into::into),
            item_id: None,
            kind: AskKind::Question,
            question: "?".into(),
            options: vec![],
            urgent: false,
            state: AskState::Open,
            answer: None,
            created_at: Utc::now(),
            answered_at: None,
            dump_id: None,
            route_id: None,
            quiet: Default::default(),
            origin: Default::default(),
            turn_id: None,
            updated_at: None,
            escalated_at: None,
            answered_via: None,
            images: Vec::new(),
            recommendation: None,
            links: Vec::new(),
            context: None,
            deferred_until: None,
            action: None,
            proposal: None,
        }
    }

    fn state() -> OrchestrationState {
        OrchestrationState {
            orchestrators: vec![
                orch("a", OrchestratorKind::Standard),
                orch("b", OrchestratorKind::Standard),
                orch("brain", OrchestratorKind::BrainDump),
            ],
            crew: vec![member("a1", "a", Some("ia")), member("b1", "b", Some("ib"))],
            items: vec![item("ia", Some("a")), item("ib", Some("b")), item("loose", None)],
            asks: vec![ask("q-a", "a1", Some("a")), ask("q-b", "b1", Some("b")), ask("q-plain", "x", None)],
            dumps: vec![Dump {
                id: "d".into(),
                text: "secret plans".into(),
                state: DumpState::Routed,
                routes: vec![],
                summary: None,
                device_id: "dev".into(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
                attachments: Default::default(),
                refs: Vec::new(),
            }],
            settings: Default::default(),
            cards: Vec::new(),
            ..Default::default()
        }
    }

    fn ids<T>(rows: &[T], id: impl Fn(&T) -> &str) -> Vec<String> {
        rows.iter().map(|r| id(r).to_owned()).collect()
    }

    #[test]
    fn a_plain_chat_sees_only_who_orchestrates() {
        let s = scoped(&state(), Some("x"));
        assert_eq!(ids(&s.orchestrators, |o| &o.id), ["a", "b", "brain"]);
        assert!(s.orchestrators.iter().all(|o| o.rules.is_empty() && o.notes.is_empty() && o.goal.is_empty()));
        assert!(s.crew.is_empty() && s.items.is_empty() && s.asks.is_empty() && s.dumps.is_empty());
        assert_eq!(scoped(&state(), None).crew.len(), 0);
    }

    #[test]
    fn an_orchestrator_sees_its_own_part() {
        let s = scoped(&state(), Some("a"));
        assert_eq!(ids(&s.orchestrators, |o| &o.id), ["a"]);
        assert_eq!(s.orchestrators[0].notes, "a notes");
        assert_eq!(ids(&s.crew, |m| &m.chat_id), ["a1"]);
        assert_eq!(ids(&s.items, |i| &i.id), ["ia", "loose"]);
        assert_eq!(ids(&s.asks, |a| &a.id), ["q-a"]);
        assert!(s.dumps.is_empty());
    }

    #[test]
    fn a_crew_thread_sees_its_row_its_orchestrators_name_and_rules_and_its_item() {
        let s = scoped(&state(), Some("a1"));
        assert_eq!(ids(&s.orchestrators, |o| &o.id), ["a"]);
        assert_eq!(s.orchestrators[0].crew_rules, "a crew rules");
        assert!(s.orchestrators[0].rules.is_empty() && s.orchestrators[0].notes.is_empty());
        assert_eq!(ids(&s.crew, |m| &m.chat_id), ["a1"]);
        assert_eq!(ids(&s.items, |i| &i.id), ["ia"]);
        assert!(s.asks.is_empty() && s.dumps.is_empty());
    }

    #[test]
    fn the_brain_dump_sees_all_but_others_rules_and_notes() {
        let s = scoped(&state(), Some("brain"));
        assert_eq!(s.orchestrators.len(), 3);
        let a = s.orchestrators.iter().find(|o| o.id == "a").unwrap();
        assert_eq!(a.goal, "a goal");
        assert!(a.rules.is_empty() && a.notes.is_empty() && a.crew_rules.is_empty());
        let own = s.orchestrators.iter().find(|o| o.id == "brain").unwrap();
        assert_eq!(own.notes, "brain notes");
        assert_eq!(s.crew.len(), 2);
        assert_eq!(s.items.len(), 3);
        assert_eq!(s.dumps.len(), 1);
    }

    #[test]
    fn comms_show_an_agent_its_own_traffic() {
        let state = state();
        let event = |kind, from: &str, to: &str| CommEvent {
            id: "e".into(),
            kind,
            from: from.into(),
            to: to.into(),
            summary: String::new(),
            at: Utc::now(),
        };
        let report = event(CommKind::Report, "a1", "a");
        assert!(sees(&report, &state, Some("a")));
        assert!(sees(&report, &state, Some("a1")));
        assert!(!sees(&report, &state, Some("b")));
        assert!(!sees(&report, &state, Some("b1")));
        let crew_talk = event(CommKind::Message, "a1", "x");
        assert!(sees(&crew_talk, &state, Some("a")), "its crew's traffic");
        let route = event(CommKind::Route, "brain", "b");
        assert!(sees(&route, &state, Some("brain")));
        assert!(sees(&event(CommKind::Route, "y", "z"), &state, Some("brain")));
        assert!(!sees(&event(CommKind::Message, "y", "z"), &state, Some("brain")));
        assert!(!sees(&report, &state, None));
    }

    #[test]
    fn a_released_thread_no_longer_reaches_its_former_orchestrator() {
        let mut state = state();
        state.crew[0].released = true;
        state.crew.push(member("a1", "b", None));
        state.asks.push(ask("q-new", "a1", Some("b")));
        state.asks.push(ask("q-loose", "a1", None));
        let event = |from: &str, to: &str| CommEvent {
            id: "e".into(),
            kind: CommKind::Message,
            from: from.into(),
            to: to.into(),
            summary: String::new(),
            at: Utc::now(),
        };
        assert!(!sees(&event("a1", "b"), &state, Some("a")), "its new traffic is b's");
        assert!(sees(&event("a1", "b"), &state, Some("b")));
        let a = scoped(&state, Some("a"));
        assert!(a.crew.iter().any(|m| m.chat_id == "a1" && m.released), "its history stays");
        let asks = ids(&a.asks, |q| &q.id);
        assert!(asks.contains(&"q-a".to_owned()), "what it was asked as a's");
        assert!(!asks.contains(&"q-new".to_owned()) && !asks.contains(&"q-loose".to_owned()));
        assert!(ids(&scoped(&state, Some("b")).asks, |q| &q.id).contains(&"q-loose".to_owned()));
    }

    #[test]
    fn a_plain_chat_sees_no_orchestrator_state_or_times() {
        let mut state = state();
        state.orchestrators[0].paused = true;
        state.orchestrators[0].archived = true;
        state.orchestrators[0].updated_at = state.orchestrators[0].created_at + chrono::TimeDelta::hours(1);
        let s = scoped(&state, Some("x"));
        let a = &s.orchestrators[0];
        assert!(!a.paused && !a.archived && a.hue == 0);
        assert_eq!(a.updated_at, a.created_at);
    }

    #[tokio::test]
    async fn an_open_subscription_stops_seeing_a_released_crew_thread_and_hides_private_board_changes() {
        use std::time::Duration;
        use zeron_proto::HarnessId;
        use zeron_rpc::{Caller, RpcReply, RpcService, methods, with_caller};

        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        core.set_orchestrators(true).await;
        let call = |params: serde_json::Value| {
            let rpc = core.rpc_service();
            async move {
                match with_caller(Caller::Local, rpc.handle(methods::ORCHESTRATE, params)).await {
                    Ok(RpcReply::Value(v)) => v,
                    Ok(RpcReply::Stream(_)) => serde_json::Value::Null,
                    Err(error) => panic!("orchestrate failed: {error}"),
                }
            }
        };
        let create_chat = |id: &str| {
            let rpc = core.rpc_service();
            let id = id.to_owned();
            async move {
                with_caller(
                    Caller::Local,
                    rpc.handle(
                        methods::MUTATE,
                        serde_json::json!({
                            "op": "createChat",
                            "chatId": id,
                            "deviceId": "dev-remote",
                            "config": {"harness": "codex", "sandbox": "workspace-write"}
                        }),
                    ),
                )
                .await
                .unwrap();
            }
        };

        let orch_a = call(serde_json::json!({
            "op": "createOrchestrator",
            "name": "Alpha",
            "goal": "g",
            "deviceId": "dev-remote"
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let orch_b = call(serde_json::json!({
            "op": "createOrchestrator",
            "name": "Beta",
            "goal": "g",
            "deviceId": "dev-remote"
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        create_chat("crew-1").await;
        create_chat("plain-1").await;
        call(serde_json::json!({"op": "addToCrew", "orchestratorId": orch_a, "chatId": "crew-1"})).await;

        // Open both subscriptions BEFORE release and private mutations.
        let mut comms_a = core.orchestration.scoped_comms(Some(orch_a.clone()));
        let mut stream_plain = core.orchestration.scoped_stream(Some("plain-1".into()));

        // Drain initial frames.
        let _ = comms_a.next().await.expect("initial comms backlog");
        let first_plain: OrchestrationState =
            serde_json::from_value(stream_plain.next().await.expect("initial plain state")).unwrap();
        assert!(first_plain.items.is_empty());

        // Before release: orch_a sees comms involving crew-1 (including a private report to orch_a).
        core.orchestration.comms().say(CommKind::Message, "crew-1", "external", "before release");
        core.orchestration.comms().say(CommKind::Report, "crew-1", &orch_a, "private report to A");
        let before_frame: Vec<CommEvent> =
            serde_json::from_value(tokio::time::timeout(Duration::from_secs(2), comms_a.next()).await.unwrap().unwrap())
                .unwrap();
        assert!(before_frame.iter().any(|e| e.summary == "before release"));
        assert!(before_frame.iter().any(|e| e.summary == "private report to A"));

        // Release crew-1 from orch_a and attach it to orch_b while orch_a's
        // subscription remains open.
        call(serde_json::json!({"op": "releaseFromCrew", "chatId": "crew-1"})).await;
        call(serde_json::json!({"op": "addToCrew", "orchestratorId": orch_b, "chatId": "crew-1"})).await;

        // New comms involving crew-1 and orch_b must NOT arrive on orch_a's open stream.
        core.orchestration.comms().say(CommKind::Message, "crew-1", &orch_b, "after release");
        assert!(
            tokio::time::timeout(Duration::from_millis(200), comms_a.next()).await.is_err(),
            "former orchestrator must not receive comms for a released crew thread"
        );

        // Opening orch_b's WatchComms AFTER transfer must exclude crew-1's
        // pre-transfer comms ("before release" and "private report to A"),
        // while keeping post-transfer comms ("after release").
        let mut comms_b = core.orchestration.scoped_comms(Some(orch_b.clone()));
        let backlog_b: Vec<CommEvent> = serde_json::from_value(
            tokio::time::timeout(Duration::from_secs(2), comms_b.next())
                .await
                .expect("initial backlog for orch_b")
                .unwrap(),
        )
        .unwrap();
        assert!(
            !backlog_b.iter().any(|e| e.summary == "before release" || e.summary == "private report to A"),
            "receiving orchestrator backlog must not include pre-transfer crew comms"
        );
        assert!(
            backlog_b.iter().any(|e| e.summary == "after release"),
            "receiving orchestrator backlog must include post-transfer comms"
        );

        // Private board activity and orchestrator pause must emit NO frame to plain-1.
        call(serde_json::json!({"op": "upsertItem", "item": {"title": "Private", "orchestratorId": orch_a}})).await;
        call(serde_json::json!({"op": "updateOrchestrator", "id": orch_a, "paused": true})).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(350), stream_plain.next()).await.is_err(),
            "plain chat stream must stay silent when its authorized projection did not change"
        );

        // Renaming an orchestrator changes plain-1's permitted projection and DOES emit a frame.
        call(serde_json::json!({"op": "updateOrchestrator", "id": orch_a, "name": "Alpha Renamed"})).await;
        let next_plain: OrchestrationState = serde_json::from_value(
            tokio::time::timeout(Duration::from_secs(2), stream_plain.next())
                .await
                .expect("plain chat receives permitted name update")
                .unwrap(),
        )
        .unwrap();
        let a = next_plain.orchestrators.iter().find(|o| o.id == orch_a).unwrap();
        assert_eq!(a.name, "Alpha Renamed");
        assert!(!a.paused && !a.archived && a.hue == 0);
        assert_eq!(a.updated_at, a.created_at);

        core.shutdown().await;
    }

    #[tokio::test]
    async fn scoped_stream_ignores_stale_coalesced_snapshot_after_crew_transfer() {
        use std::time::Duration;
        use zeron_rpc::{Caller, RpcReply, RpcService, methods, with_caller};

        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            zeron_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        core.set_orchestrators(true).await;

        let call = |params: serde_json::Value| {
            let rpc = core.rpc_service();
            async move {
                match with_caller(Caller::Local, rpc.handle(methods::ORCHESTRATE, params)).await.unwrap() {
                    RpcReply::Value(v) => v,
                    RpcReply::Stream(_) => panic!("expected value"),
                }
            }
        };
        with_caller(
            Caller::Local,
            core.rpc_service().handle(
                methods::MUTATE,
                serde_json::json!({
                    "op": "createChat",
                    "chatId": "crew-1",
                    "deviceId": "dev-remote",
                    "config": {"harness": "codex", "sandbox": "workspace-write"}
                }),
            ),
        )
        .await
        .unwrap();

        let orch_a = call(serde_json::json!({
            "op": "createOrchestrator",
            "name": "Alpha",
            "goal": "g",
            "crewRules": "ALPHA PRIVATE CREW RULES",
            "deviceId": "dev-remote"
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let orch_b = call(serde_json::json!({
            "op": "createOrchestrator",
            "name": "Beta",
            "goal": "g",
            "crewRules": "BETA CREW RULES",
            "deviceId": "dev-remote"
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();

        call(serde_json::json!({"op": "addToCrew", "orchestratorId": orch_a, "chatId": "crew-1"})).await;

        // Capture a pre-transfer snapshot (simulating a coalescer clone holding old
        // membership and an updated private crew_rules string before the transfer).
        let mut stale_pre_transfer = core.orchestration.state();
        for o in &mut stale_pre_transfer.orchestrators {
            if o.id == orch_a {
                o.crew_rules = "ALPHA UPDATED SECRET RULES".into();
            }
        }

        // Commit transfer to Beta, then open crew-1's WatchOrchestration stream.
        call(serde_json::json!({"op": "addToCrew", "orchestratorId": orch_b, "chatId": "crew-1"})).await;
        let mut stream = core.orchestration.scoped_stream(Some("crew-1".into()));
        let initial: OrchestrationState =
            serde_json::from_value(stream.next().await.expect("initial frame")).unwrap();
        assert_eq!(initial.orchestrators.len(), 1);
        assert_eq!(initial.orchestrators[0].id, orch_b);
        assert_eq!(initial.orchestrators[0].crew_rules, "BETA CREW RULES");

        // Publish the delayed pre-transfer snapshot into `state_tx` as a lagged coalescer
        // would: scoped_stream must re-authorize from authoritative state and emit nothing.
        core.orchestration.inner.state_tx.send_replace(stale_pre_transfer);
        assert!(
            tokio::time::timeout(Duration::from_millis(200), stream.next()).await.is_err(),
            "stale coalescer snapshot must never disclose former orchestrator crew_rules"
        );

        core.shutdown().await;
    }

    #[tokio::test]
    async fn crew_transfer_commits_parent_and_comm_cutoff_atomically() {
        use std::time::Duration;
        use zeron_proto::ChildKind;
        use zeron_rpc::{Caller, RpcReply, RpcService, methods, with_caller};

        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            zeron_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        core.set_orchestrators(true).await;

        let call = |params: serde_json::Value| {
            let rpc = core.rpc_service();
            async move {
                match with_caller(Caller::Local, rpc.handle(methods::ORCHESTRATE, params)).await.unwrap() {
                    RpcReply::Value(v) => v,
                    RpcReply::Stream(_) => panic!("expected value"),
                }
            }
        };
        with_caller(
            Caller::Local,
            core.rpc_service().handle(
                methods::MUTATE,
                serde_json::json!({
                    "op": "createChat",
                    "chatId": "crew-atomic",
                    "deviceId": "dev-remote",
                    "config": {"harness": "codex", "sandbox": "workspace-write"}
                }),
            ),
        )
        .await
        .unwrap();

        let orch_a = call(serde_json::json!({
            "op": "createOrchestrator",
            "name": "Alpha",
            "goal": "g",
            "deviceId": "dev-remote"
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let orch_b = call(serde_json::json!({
            "op": "createOrchestrator",
            "name": "Beta",
            "goal": "g",
            "deviceId": "dev-remote"
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();

        call(serde_json::json!({"op": "addToCrew", "orchestratorId": orch_a, "chatId": "crew-atomic"})).await;

        // Emit a pre-transfer comm with a future wall-clock timestamp right before
        // committing the transfer to Beta: sequence cutoff must still exclude it.
        core.orchestration.comms().emit(CommEvent {
            id: "pre-transfer-skewed".into(),
            kind: CommKind::Message,
            from: "crew-atomic".into(),
            to: "external".into(),
            summary: "pre-transfer with skewed clock".into(),
            at: Utc::now() + chrono::Duration::seconds(60),
        });

        call(serde_json::json!({"op": "addToCrew", "orchestratorId": orch_b, "chatId": "crew-atomic"})).await;
        let chat = core.workspace.chat("crew-atomic").unwrap().unwrap();
        assert_eq!(chat.parent_chat_id.as_deref(), Some(orch_b.as_str()));
        assert_eq!(chat.child_kind, Some(ChildKind::Crew));
        assert_eq!(
            core.orchestration.role_of("crew-atomic"),
            super::super::ChatRole::Crew { orchestrator_id: orch_b.clone(), item_id: None }
        );

        core.orchestration.comms().say(CommKind::Message, "crew-atomic", "external", "post-transfer");
        let mut comms_b = core.orchestration.scoped_comms(Some(orch_b.clone()));
        let backlog_b: Vec<CommEvent> = serde_json::from_value(
            tokio::time::timeout(Duration::from_secs(2), comms_b.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(
            !backlog_b.iter().any(|e| e.summary == "pre-transfer with skewed clock"),
            "pre-transfer comm must be excluded even with skewed wall clock"
        );
        assert!(
            backlog_b.iter().any(|e| e.summary == "post-transfer"),
            "post-transfer comm must be visible"
        );

        // Concurrent transfers between Alpha and Beta must always leave crew row
        // and chat parent pointing to the same orchestrator.
        let rpc1 = core.rpc_service();
        let rpc2 = core.rpc_service();
        let (a1, b1) = (orch_a.clone(), orch_b.clone());
        let t1 = std::thread::spawn(move || {
            for _ in 0..20 {
                let _ = rpc1.add_to_crew(&a1, "crew-atomic", "", None);
            }
        });
        let t2 = std::thread::spawn(move || {
            for _ in 0..20 {
                let _ = rpc2.add_to_crew(&b1, "crew-atomic", "", None);
            }
        });
        t1.join().unwrap();
        t2.join().unwrap();
        let final_role = core.orchestration.role_of("crew-atomic");
        let final_chat = core.workspace.chat("crew-atomic").unwrap().unwrap();
        let super::super::ChatRole::Crew { orchestrator_id, .. } = final_role else {
            panic!("expected crew role after concurrent transfers, got {final_role:?}");
        };
        assert_eq!(
            final_chat.parent_chat_id.as_deref(),
            Some(orchestrator_id.as_str()),
            "chat parent must always match crew membership after concurrent transfers"
        );
        assert_eq!(final_chat.child_kind, Some(ChildKind::Crew));

        // Release clears BOTH crew role and chat parent atomically.
        call(serde_json::json!({"op": "releaseFromCrew", "chatId": "crew-atomic"})).await;
        assert_eq!(core.orchestration.role_of("crew-atomic"), super::super::ChatRole::Plain);
        assert_eq!(core.workspace.chat("crew-atomic").unwrap().unwrap().parent_chat_id, None);

        core.shutdown().await;
    }

    #[tokio::test]
    async fn scoped_stream_defers_initial_frame_authorization_until_first_poll() {
        use zeron_rpc::{Caller, RpcReply, RpcService, methods, with_caller};

        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            zeron_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        core.set_orchestrators(true).await;

        let call = |params: serde_json::Value| {
            let rpc = core.rpc_service();
            async move {
                match with_caller(Caller::Local, rpc.handle(methods::ORCHESTRATE, params)).await.unwrap() {
                    RpcReply::Value(v) => v,
                    RpcReply::Stream(_) => panic!("expected value"),
                }
            }
        };
        with_caller(
            Caller::Local,
            core.rpc_service().handle(
                methods::MUTATE,
                serde_json::json!({
                    "op": "createChat",
                    "chatId": "crew-unpolled",
                    "deviceId": "dev-remote",
                    "config": {"harness": "codex", "sandbox": "workspace-write"}
                }),
            ),
        )
        .await
        .unwrap();

        let orch_a = call(serde_json::json!({
            "op": "createOrchestrator",
            "name": "Alpha",
            "goal": "g",
            "crewRules": "ALPHA PRIVATE UNPOLLED RULES",
            "deviceId": "dev-remote"
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let orch_b = call(serde_json::json!({
            "op": "createOrchestrator",
            "name": "Beta",
            "goal": "g",
            "crewRules": "BETA CURRENT RULES",
            "deviceId": "dev-remote"
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();

        call(serde_json::json!({"op": "addToCrew", "orchestratorId": orch_a, "chatId": "crew-unpolled"})).await;

        // Open stream while assigned to Alpha, but DO NOT poll it yet.
        let mut stream = core.orchestration.scoped_stream(Some("crew-unpolled".into()));

        // Transfer crew-unpolled to Beta BEFORE the stream's first poll.
        call(serde_json::json!({"op": "addToCrew", "orchestratorId": orch_b, "chatId": "crew-unpolled"})).await;

        // First poll MUST authorize against current membership (Beta), never Alpha.
        let first: OrchestrationState =
            serde_json::from_value(stream.next().await.expect("first frame")).unwrap();
        assert_eq!(first.orchestrators.len(), 1);
        assert_eq!(first.orchestrators[0].id, orch_b);
        assert_eq!(first.orchestrators[0].crew_rules, "BETA CURRENT RULES");

        core.shutdown().await;
    }

    #[tokio::test]
    async fn former_orchestrator_cannot_reclaim_transferred_crew_steal_card_or_land_stale_report() {
        use zeron_proto::orchestration::{OrchestrateOp, ReportState, WorkItemPatch};
        use zeron_rpc::{Caller, RpcReply, RpcService, methods, with_caller};

        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            zeron_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        core.set_orchestrators(true).await;

        let call = |params: serde_json::Value| {
            let rpc = core.rpc_service();
            async move {
                match with_caller(Caller::Local, rpc.handle(methods::ORCHESTRATE, params)).await.unwrap() {
                    RpcReply::Value(v) => v,
                    RpcReply::Stream(_) => panic!("expected value"),
                }
            }
        };
        with_caller(
            Caller::Local,
            core.rpc_service().handle(
                methods::MUTATE,
                serde_json::json!({
                    "op": "createChat",
                    "chatId": "crew-moved",
                    "deviceId": "dev-remote",
                    "config": {"harness": "codex", "sandbox": "workspace-write"}
                }),
            ),
        )
        .await
        .unwrap();

        let orch_a = call(serde_json::json!({
            "op": "createOrchestrator",
            "name": "Alpha",
            "goal": "g",
            "deviceId": "dev-remote"
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let orch_b = call(serde_json::json!({
            "op": "createOrchestrator",
            "name": "Beta",
            "goal": "g",
            "deviceId": "dev-remote"
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let item_a = call(serde_json::json!({
            "op": "upsertItem",
            "item": {"title": "Alpha card", "orchestratorId": orch_a}
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        call(serde_json::json!({
            "op": "addToCrew",
            "orchestratorId": orch_a,
            "chatId": "crew-moved",
            "itemId": item_a
        }))
        .await;
        let old_membership = core.orchestration.crew_of("crew-moved").unwrap();

        // Person transfers crew-moved from Alpha to Beta.
        call(serde_json::json!({
            "op": "addToCrew",
            "orchestratorId": orch_b,
            "chatId": "crew-moved"
        }))
        .await;

        // 1. A previously authorized Agent AddToCrew from Alpha must be rejected inside the write.
        let rpc = core.rpc_service();
        let stale_agent_a = super::super::ops::Who::Agent {
            chat: orch_a.clone(),
            role: super::super::ChatRole::Orchestrator { id: orch_a.clone() },
        };
        assert!(
            rpc.add_to_crew_as(&stale_agent_a, &orch_a, "crew-moved", "hijack", None).is_err(),
            "former orchestrator must not reclaim a transferred crew thread"
        );
        assert_eq!(
            core.orchestration.role_of("crew-moved"),
            super::super::ChatRole::Crew { orchestrator_id: orch_b.clone(), item_id: None }
        );
        assert_eq!(
            core.workspace.chat("crew-moved").unwrap().unwrap().parent_chat_id.as_deref(),
            Some(orch_b.as_str())
        );

        // 2. A stale report bound to Alpha's membership must fail without writing to Beta's crew row
        //    or mutating Alpha's board item.
        let stale_report = super::super::report::commit_report(
            &core.orchestration,
            "crew-moved",
            &old_membership.orchestrator_id,
            old_membership.joined_at,
            "secret report meant for Alpha".into(),
            super::super::report::ReportParams {
                state: ReportState::Progress,
                summary: "secret report meant for Alpha".into(),
                detail: "details".into(),
                item_id: Some(item_a.clone()),
                links: Vec::new(),
                progress: Some(0.9),
                result: None,
            },
        );
        assert!(stale_report.is_err(), "stale report after transfer must fail");
        assert!(
            core.orchestration.crew_of("crew-moved").unwrap().last_report.is_none(),
            "receiving orchestrator's crew row must not receive former orchestrator's report"
        );
        assert_eq!(
            core.orchestration.item(&item_a).unwrap().progress,
            None,
            "stale report must not mutate previous orchestrator's item"
        );

        // 3. A competing loose-card claim from Beta after Alpha already claimed it must be rejected
        //    inside the locked write.
        let loose = call(serde_json::json!({
            "op": "upsertItem",
            "item": {"title": "Loose card"}
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        call(serde_json::json!({
            "op": "upsertItem",
            "item": {"id": loose, "orchestratorId": orch_a, "detail": "Alpha private detail"}
        }))
        .await;
        let agent_b = super::super::ops::Who::Agent {
            chat: orch_b.clone(),
            role: super::super::ChatRole::Orchestrator { id: orch_b.clone() },
        };
        let steal = rpc
            .run_op(
                &agent_b,
                OrchestrateOp::UpsertItem {
                    item: WorkItemPatch {
                        id: Some(loose.clone()),
                        orchestrator_id: Some(Some(orch_b.clone())),
                        detail: Some("Beta overwrite".into()),
                        ..Default::default()
                    },
                    ask: None,
                },
            )
            .await;
        assert!(steal.is_err(), "competing claim must be rejected once another orchestrator claimed the card");
        let card = core.orchestration.item(&loose).unwrap();
        assert_eq!(card.orchestrator_id.as_deref(), Some(orch_a.as_str()));
        assert_eq!(card.detail, "Alpha private detail");

        // 4. A stale agent ReleaseFromCrew from Alpha after transfer to Beta must be
        //    rejected inside the write transaction, leaving Beta's crew and parent intact.
        let stale_release = rpc
            .run_op(
                &stale_agent_a,
                OrchestrateOp::ReleaseFromCrew { chat_id: "crew-moved".into() },
            )
            .await;
        assert!(stale_release.is_err(), "former orchestrator must not release a transferred crew thread");
        assert_eq!(
            core.orchestration.role_of("crew-moved"),
            super::super::ChatRole::Crew { orchestrator_id: orch_b.clone(), item_id: None }
        );
        assert_eq!(
            core.workspace.chat("crew-moved").unwrap().unwrap().parent_chat_id.as_deref(),
            Some(orch_b.as_str())
        );

        // 5. A delayed report comm event published AFTER transfer to Beta, bound to Alpha's
        //    authorizing membership, must NOT be visible to Beta via crew-inherited scope,
        //    while remaining visible to direct participant Alpha.
        core.orchestration.comms().say_for_membership(
            CommKind::Report,
            "crew-moved",
            &orch_a,
            "delayed private report for Alpha",
            &old_membership.orchestrator_id,
            old_membership.joined_at,
        );
        let mut comms_b = core.orchestration.scoped_comms(Some(orch_b.clone()));
        let backlog_b: Vec<CommEvent> =
            serde_json::from_value(comms_b.next().await.expect("Beta backlog")).unwrap();
        assert!(
            !backlog_b.iter().any(|e| e.summary == "delayed private report for Alpha"),
            "receiving orchestrator must not see a delayed report bound to former membership"
        );
        let mut comms_a = core.orchestration.scoped_comms(Some(orch_a.clone()));
        let backlog_a: Vec<CommEvent> =
            serde_json::from_value(comms_a.next().await.expect("Alpha backlog")).unwrap();
        assert!(
            backlog_a.iter().any(|e| e.summary == "delayed private report for Alpha"),
            "direct recipient orchestrator must still see its own report event"
        );

        // 6. Creating a card with a whitespace embedded ask must return BadParams
        //    WITHOUT creating an orphaned card on the board.
        let items_before = core.orchestration.state().items.len();
        let bad_create = rpc
            .run_op(
                &stale_agent_a,
                OrchestrateOp::UpsertItem {
                    item: WorkItemPatch {
                        title: Some("Should not be created".into()),
                        orchestrator_id: Some(Some(orch_a.clone())),
                        ..Default::default()
                    },
                    ask: Some(zeron_proto::orchestration::ItemAsk {
                        question: "   ".into(),
                        ..Default::default()
                    }),
                },
            )
            .await;
        assert!(
            matches!(bad_create, Err(zeron_rpc::RpcError::BadParams(_))),
            "empty embedded ask must fail with BadParams"
        );
        assert_eq!(
            core.orchestration.state().items.len(),
            items_before,
            "rejected embedded ask must leave the board completely unchanged"
        );

        // 7. Reassigning a held card from Alpha to Beta prevents Alpha from clearing
        //    its hold (`held: false`) because hold updates run inside the authorized write.
        let held_item = call(serde_json::json!({
            "op": "upsertItem",
            "item": {"title": "Held Alpha card", "orchestratorId": orch_a, "held": true}
        }))
        .await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        rpc.with_card(&held_item, chrono::Utc::now(), |row, _| row.held = true);
        assert!(rpc.board_card(&held_item).is_some_and(|r| r.held));
        // Person reassigns the card to Beta.
        call(serde_json::json!({
            "op": "upsertItem",
            "item": {"id": held_item, "orchestratorId": orch_b}
        }))
        .await;
        let stale_unhold = rpc
            .run_op(
                &stale_agent_a,
                OrchestrateOp::UpsertItem {
                    item: WorkItemPatch {
                        id: Some(held_item.clone()),
                        held: Some(false),
                        ..Default::default()
                    },
                    ask: None,
                },
            )
            .await;
        assert!(stale_unhold.is_err(), "former orchestrator must not clear hold on reassigned card");
        assert!(
            rpc.board_card(&held_item).is_some_and(|r| r.held),
            "reassigned card must remain held"
        );

        // 8. A stale crew Ask with the pre-transfer role (e.g. after image upload
        //    awaited while the person transferred the thread to Beta) must be
        //    rejected inside the registry write, leaving zero asks on Alpha.
        let asks_before_stale = core.orchestration.state().asks.len();
        let stale_crew = super::super::ops::Who::Agent {
            chat: "crew-moved".into(),
            role: super::super::ChatRole::Crew {
                orchestrator_id: orch_a.clone(),
                item_id: Some(item_a.clone()),
            },
        };
        let stale_ask = rpc
            .run_op(
                &stale_crew,
                OrchestrateOp::Ask {
                    kind: zeron_proto::orchestration::AskKind::Question,
                    question: "Should Alpha merge this?".into(),
                    options: Vec::new(),
                    urgent: false,
                    item_id: Some(item_a.clone()),
                    images: Vec::new(),
                    recommendation: None,
                    links: Vec::new(),
                    context: None,
                    proposal: None,
                },
            )
            .await;
        assert!(stale_ask.is_err(), "transferred crew thread must not file an ask on former orchestrator");
        assert_eq!(core.orchestration.state().asks.len(), asks_before_stale);

        // 9. Embedded card asks in UpsertItem must sanitize option images through
        //    the upload-only ask_images path, stripping remote URLs.
        let embedded_reply = rpc
            .run_op(
                &stale_agent_a,
                OrchestrateOp::UpsertItem {
                    item: WorkItemPatch {
                        title: Some("Card with embedded ask images".into()),
                        orchestrator_id: Some(Some(orch_a.clone())),
                        ..Default::default()
                    },
                    ask: Some(zeron_proto::orchestration::ItemAsk {
                        question: "Pick option?".into(),
                        options: vec![zeron_proto::orchestration::AskOption {
                            label: "A".into(),
                            detail: String::new(),
                            images: vec![
                                "https://x.dev/remote.png".into(),
                                "https://127.0.0.1/private.png".into(),
                            ],
                            scores: Default::default(),
                        }],
                        ..Default::default()
                    }),
                },
            )
            .await
            .unwrap();
        let embedded_ask_id = embedded_reply["askId"].as_str().unwrap();
        let embedded_ask = core
            .orchestration
            .state()
            .asks
            .into_iter()
            .find(|a| a.id == embedded_ask_id)
            .expect("embedded ask stored");
        assert!(
            embedded_ask.options[0].images.is_empty(),
            "embedded card ask must strip remote URLs from option images: {:?}",
            embedded_ask.options[0].images
        );

        // 10. A former orchestrator calling CloseItem on a card reassigned to
        //     Beta must be rejected inside the registry write, leaving the card open.
        let stale_close = rpc
            .run_op(
                &stale_agent_a,
                OrchestrateOp::CloseItem {
                    id: held_item.clone(),
                    reason: Some("stale close".into()),
                    dropped: false,
                },
            )
            .await;
        assert!(
            stale_close.is_err(),
            "former orchestrator must not close a card reassigned to another board"
        );
        assert!(
            rpc.board_card(&held_item).is_some_and(|r| r.closed.is_none()),
            "reassigned card must remain open after rejected stale close"
        );

        // 11. Brain dump may still close loose cards (orchestrator_id = None),
        //     while a standard orchestrator may not.
        let loose_id = rpc
            .run_op(
                &super::super::ops::Who::Person,
                OrchestrateOp::UpsertItem {
                    item: WorkItemPatch {
                        title: Some("Loose card".into()),
                        ..Default::default()
                    },
                    ask: None,
                },
            )
            .await
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            rpc.run_op(
                &stale_agent_a,
                OrchestrateOp::CloseItem {
                    id: loose_id.clone(),
                    reason: Some("not mine".into()),
                    dropped: false,
                },
            )
            .await
            .is_err(),
            "orchestrator must not close a loose card"
        );
        let bd_id = "brain-dump-close-check".to_owned();
        core.workspace.write_orchestration(|doc| {
            doc.upsert_orchestrator(&zeron_proto::orchestration::Orchestrator {
                id: bd_id.clone(),
                kind: zeron_proto::orchestration::OrchestratorKind::BrainDump,
                name: "Brain dump".into(),
                goal: String::new(),
                rules: String::new(),
                crew_rules: String::new(),
                notes: String::new(),
                hue: 0,
                face: None,
                crew: Some(Default::default()),
                wake: None,
                grants: Default::default(),
                limits: Default::default(),
                paused: false,
                archived: false,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
                workflow: None,
                flow_run: None,
                bot: true,
                crew_since: None,
                stands_down: None,
                ask_before: Vec::new(),
            });
        });
        let brain_dump_who = super::super::ops::Who::Agent {
            chat: bd_id.clone(),
            role: super::super::ChatRole::BrainDump { id: bd_id },
        };
        rpc.run_op(
            &brain_dump_who,
            OrchestrateOp::CloseItem {
                id: loose_id.clone(),
                reason: Some("handled".into()),
                dropped: false,
            },
        )
        .await
        .expect("Brain dump must be able to close loose cards");
        assert!(rpc.board_card(&loose_id).is_some_and(|r| r.closed.is_some()));

        // 12. Excessive image references across ask + options (and embedded card
        //     asks) are rejected with BadParams before blocking work starts.
        let too_many_refs: Vec<String> = (0..17).map(|i| format!("img-{i}.png")).collect();
        let over_cap_ask = rpc
            .run_op(
                &stale_agent_a,
                OrchestrateOp::Ask {
                    kind: zeron_proto::orchestration::AskKind::Question,
                    question: "Too many?".into(),
                    options: Vec::new(),
                    urgent: false,
                    item_id: None,
                    images: too_many_refs.clone(),
                    recommendation: None,
                    links: Vec::new(),
                    context: None,
                    proposal: None,
                },
            )
            .await;
        assert!(
            matches!(over_cap_ask, Err(zeron_rpc::RpcError::BadParams(_))),
            "Ask exceeding MAX_IMAGES_PER_ASK must fail with BadParams: {over_cap_ask:?}"
        );
        let over_cap_embedded = rpc
            .run_op(
                &stale_agent_a,
                OrchestrateOp::UpsertItem {
                    item: WorkItemPatch {
                        title: Some("Too many embedded images".into()),
                        orchestrator_id: Some(Some(orch_a.clone())),
                        ..Default::default()
                    },
                    ask: Some(zeron_proto::orchestration::ItemAsk {
                        question: "Pick?".into(),
                        options: vec![zeron_proto::orchestration::AskOption {
                            label: "A".into(),
                            detail: String::new(),
                            images: too_many_refs,
                            scores: Default::default(),
                        }],
                        ..Default::default()
                    }),
                },
            )
            .await;
        assert!(
            matches!(over_cap_embedded, Err(zeron_rpc::RpcError::BadParams(_))),
            "Embedded card ask exceeding MAX_IMAGES_PER_ASK must fail with BadParams: {over_cap_embedded:?}"
        );

        core.shutdown().await;
    }
}
