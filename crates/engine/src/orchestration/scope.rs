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

use futures::StreamExt;
use futures::stream::BoxStream;
use zeron_proto::orchestration::{CommEvent, CommKind, CrewPolicy, OrchestrationState, Orchestrator, OrchestratorKind};

use super::Orchestration;

/// The role `chat` has in `state`'s rows.
enum Seen<'a> {
    Plain,
    Orchestrator(&'a str),
    BrainDump(&'a str),
    Crew { orchestrator: &'a str, item: Option<&'a str> },
}

fn seen<'a>(state: &'a OrchestrationState, chat: Option<&str>) -> Seen<'a> {
    let Some(chat) = chat else { return Seen::Plain };
    if let Some(o) = state.orchestrators.iter().find(|o| o.id == chat) {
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
        crew: CrewPolicy::default(),
        wake: None,
        paused: o.paused,
        archived: o.archived,
        created_at: o.created_at,
        updated_at: o.updated_at,
        workflow: None,
        flow_run: None,
    }
}

/// An orchestrator as a plain chat may know it: [`named`], without its
/// state (paused, archived), look or times, which would show when its
/// private rows change.
fn bare(o: &Orchestrator) -> Orchestrator {
    Orchestrator {
        hue: 0,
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
pub(crate) fn sees(event: &CommEvent, state: &OrchestrationState, chat: Option<&str>) -> bool {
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
            .any(|m| touches(&m.chat_id) && event.at >= m.joined_at),
        Seen::BrainDump(_) => event.kind == CommKind::Route,
        _ => false,
    }
}

impl Orchestration {
    /// [`Self::stream`], as the agent of `chat` may see it.
    pub(crate) fn scoped_stream(&self, chat: Option<String>) -> BoxStream<'static, serde_json::Value> {
        let mut rx = self.subscribe();
        rx.mark_unchanged();
        let first = serde_json::to_value(scoped(&self.state(), chat.as_deref())).ok();
        // A frame only when what it may see changed: a change it may not see
        // sends nothing, so its timing tells nothing either.
        let last = first.clone();
        futures::stream::iter(first)
            .chain(futures::stream::unfold((rx, chat, last), |(mut rx, chat, mut last)| async move {
                loop {
                    rx.changed().await.ok()?;
                    let value = serde_json::to_value(scoped(&rx.borrow_and_update(), chat.as_deref())).ok()?;
                    if last.as_ref() != Some(&value) {
                        last = Some(value.clone());
                        return Some((value, (rx, chat, last)));
                    }
                }
            }))
            .boxed()
    }

    /// The comms stream, as the agent of `chat` may see it (frames that
    /// would be empty are left out after the first).
    pub(crate) fn scoped_comms(&self, chat: Option<String>) -> BoxStream<'static, serde_json::Value> {
        let orchestration = self.clone();
        super::comms::stream(self.comms())
            .enumerate()
            .filter_map(move |(index, frame)| {
                let state = orchestration.state();
                let kept: Vec<CommEvent> = serde_json::from_value::<Vec<CommEvent>>(frame)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|e| sees(e, &state, chat.as_deref()))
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
            crew: CrewPolicy::default(),
            wake: None,
            paused: false,
            workflow: None,
            flow_run: None,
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
}
