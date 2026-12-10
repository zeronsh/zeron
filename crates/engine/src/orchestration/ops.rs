//! The `Orchestrate` RPC: one [`OrchestrateOp`] per call.
//!
//! The person (the app, the CLI, another of their devices) may do every op.
//! An agent (its Zeron MCP server's token) does only what the contract marks
//! `(agent)`, scoped to its own chat as the engine knows it: an orchestrator
//! to its own crew, board and notes; a crew thread reports and asks; the
//! Brain dump creates orchestrators, items and routes. The calling chat is
//! the one its MCP server names (`Caller::Agent { chat }`), never one the
//! params name.

use chrono::Utc;
use serde_json::{Value, json};
use zeron_proto::orchestration::{
    AnswerVia, Ask, AskOrigin, AskState, CheckWhy, Checking, CommKind, CrewChoice, CrewMember, CrewPolicy, Mover, OrchestrateOp,
    Orchestrator, OrchestratorKind, WorkItemPatch, WorkState, seed_hue,
};
use zeron_proto::orchestration::flow::RunState;
use zeron_proto::{AccessMode, ChatConfig, ChildKind, SandboxLevel, SessionStatus, agent_messages};
use zeron_rpc::{Caller, RpcError};

use super::comms::YOU;
use super::ChatRole;
use crate::rpc::EngineRpc;

fn failed(message: impl Into<String>) -> RpcError {
    RpcError::Failed(message.into())
}

fn engine_failed(error: crate::EngineError) -> RpcError {
    RpcError::Failed(error.to_string())
}

/// The row of bot `id` (a standard one, not the Brain dump).
fn standard_bot(doc: &zeron_doc::RegistryDoc, id: &str) -> Result<Orchestrator, RpcError> {
    doc.orchestrator(id)
        .filter(|o| o.kind == OrchestratorKind::Standard)
        .ok_or_else(|| failed(format!("No bot {id}")))
}

/// An ask with a held action is answered with `resolveAction` only: its
/// call is run, sent back or dismissed by its chat's host.
fn held_is_resolved(rpc: &EngineRpc, ask: &str) -> Result<(), RpcError> {
    match rpc.orchestration().workspace().read_orchestration_with(|doc| doc.ask(ask)) {
        Some(a) if a.action.is_some() => Err(failed("A held action is answered with Approve, Edit, Send back or Dismiss")),
        _ => Ok(()),
    }
}

/// Who is calling, as the ops see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Who {
    /// The person (every op).
    Person,
    /// An agent in `chat`, which is `role`.
    Agent { chat: String, role: ChatRole },
}

impl Who {
    fn chat(&self) -> Option<&str> {
        match self {
            Who::Person => None,
            Who::Agent { chat, .. } => Some(chat),
        }
    }
}

/// How a message goes to a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum When {
    /// A turn if idle, into the running turn if working.
    Now,
    /// A turn if idle, else after the running one.
    Next,
}

/// What [`deliver`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delivered {
    Run,
    Steer,
    Queued,
}

impl EngineRpc {
    /// Who `zeron_rpc::caller()` is, its role from the rows.
    pub(crate) fn current_who(&self) -> Result<Who, RpcError> {
        Ok(match zeron_rpc::caller() {
            Caller::Agent { chat: Some(chat) } => {
                let role = self.orchestration().role_of(&chat);
                Who::Agent { chat, role }
            }
            Caller::Agent { chat: None } => {
                return Err(failed(
                    "Only an agent running in a Zeron chat takes part in orchestration",
                ));
            }
            Caller::Local | Caller::Peer { .. } => Who::Person,
        })
    }

    /// One op, from whoever `zeron_rpc::caller()` is.
    pub(crate) async fn orchestrate(&self, params: Value) -> Result<Value, RpcError> {
        let op: OrchestrateOp = serde_json::from_value(params)
            .map_err(|e| RpcError::BadParams(format!("Orchestrate: {e}")))?;
        let who = self.current_who()?;
        // (Another device is the person only when it is one of theirs: a
        // Cloud machine, or one this device doesn't know, isn't.)
        if let Caller::Peer { device } = zeron_rpc::caller()
            && !device.is_some_and(|d| crate::orchestration::actions::person_device(self, &d))
        {
            return Err(failed(
                "Only the person's own devices change bots and orchestration, never a Cloud machine",
            ));
        }
        permitted(&who, &op, self)?;
        self.run_op(&who, op).await
    }

    pub(crate) async fn run_op(&self, who: &Who, op: OrchestrateOp) -> Result<Value, RpcError> {
        let orch = self.orchestration().clone();
        let now = Utc::now();
        match op {
            OrchestrateOp::CreateOrchestrator {
                name,
                goal,
                rules,
                crew_rules,
                space_id,
                device_id,
                harness,
                model,
                access,
                crew,
                prompt,
                request_id,
            } => {
                // One request, one orchestrator: the same request id again
                // (a double submit, a retry) is answered with the first's.
                let request_id = request_id.filter(|r| !r.trim().is_empty());
                let mut created = request_id.as_ref().map(|_| orch.created());
                if let (Some(made), Some(request)) = (created.as_ref(), request_id.as_ref())
                    && let Some(id) = made.get(request)
                {
                    return Ok(json!({ "id": id }));
                }
                let id = self.create_orchestrator_chat(NewOrchestrator {
                    name,
                    goal,
                    rules,
                    crew_rules,
                    space_id,
                    device_id,
                    harness,
                    model,
                    access: access.unwrap_or(AccessMode::Supervised),
                    // (Absent: a crew, as every caller from before bots means.)
                    crew: match crew {
                        Some(CrewChoice::On(false)) => None,
                        Some(CrewChoice::Policy(policy)) => Some(policy),
                        Some(CrewChoice::On(true)) | None => Some(CrewPolicy::default()),
                    },
                })?;
                if let (Some(made), Some(request)) = (created.as_mut(), request_id) {
                    made.put(request, id.clone());
                }
                drop(created);
                if let Some(prompt) = prompt.filter(|p| !p.trim().is_empty()) {
                    deliver(self, &id, &prompt, who.chat(), When::Now, None)?;
                }
                Ok(json!({ "id": id }))
            }
            OrchestrateOp::PromoteChat { chat_id, name } => {
                self.make_bot(&chat_id, &name, Some(CrewPolicy::default()))?;
                Ok(json!({ "id": chat_id }))
            }
            OrchestrateOp::MakeBot { chat_id } => {
                self.make_bot(&chat_id, "", None)?;
                Ok(json!({ "id": chat_id }))
            }
            OrchestrateOp::GiveCrew { orchestrator_id } => {
                orch.workspace().write_orchestration(|doc| -> Result<(), RpcError> {
                    let mut row = standard_bot(doc, &orchestrator_id)?;
                    if row.crew.is_none() {
                        row.crew = Some(CrewPolicy::default());
                        row.updated_at = now;
                        doc.upsert_orchestrator(&row);
                    }
                    Ok(())
                })?;
                Ok(json!({ "id": orchestrator_id }))
            }
            OrchestrateOp::RemoveCrew { orchestrator_id } => {
                // Its threads released first (kept for history, top-level
                // chats again), then the crew itself.
                orch.workspace().write_orchestration(|doc| -> Result<Vec<String>, RpcError> {
                    let mut row = standard_bot(doc, &orchestrator_id)?;
                    let live = |r: &zeron_proto::orchestration::flow::FlowRun| {
                        matches!(r.state, RunState::Running | RunState::Blocked) && r.flow.nodes.iter().any(|n| n.kind.is_role())
                    };
                    let running = row.flow_run.as_ref().is_some_and(live)
                        || doc.read_current_flow_runs().iter().any(|r| r.bot_id == orchestrator_id && live(r));
                    if running {
                        return Err(failed("A flow with crew steps is running: stop it first"));
                    }
                    let mut released = Vec::new();
                    for mut member in doc.read_crew().into_iter().filter(|m| m.orchestrator_id == orchestrator_id && !m.released) {
                        member.released = true;
                        doc.upsert_crew_member(&member);
                        doc.set_chat_parent(&member.chat_id, None).map_err(|e| failed(e.to_string()))?;
                        released.push(member.chat_id);
                    }
                    if row.crew.is_some() {
                        row.crew = None;
                        row.updated_at = now;
                        doc.upsert_orchestrator(&row);
                    }
                    Ok(released)
                })
                .and_then(|released| {
                    // A thread at work stops: what it does now was the bot's
                    // to judge, and it is the person's chat again.
                    for chat in released.iter().filter(|c| chat_status(self, c) != SessionStatus::Idle) {
                        self.doc_host_ref()
                            .queue_command_with_transfers(chat, zeron_doc::SessionCommandPayload::Interrupt {}, Vec::new())
                            .map_err(|e| failed(e.to_string()))?;
                    }
                    Ok(())
                })?;
                Ok(json!({ "id": orchestrator_id }))
            }
            OrchestrateOp::UpdateOrchestrator {
                id,
                name,
                goal,
                rules,
                crew_rules,
                notes,
                crew,
                hue,
                face,
                wake,
                paused,
                archived,
                workflow,
                limits,
            } => {
                // (A bot's page is its chat: renamed, its chat is too.)
                let renamed = name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned);
                orch.workspace().write_orchestration(|doc| {
                    if let Who::Agent { chat, .. } = who {
                        let live_role = super::Orchestration::role_in_doc(doc, chat);
                        let own = matches!(
                            live_role,
                            ChatRole::Orchestrator { id: mine } | ChatRole::BrainDump { id: mine } if mine == id
                        );
                        let only_notes = name.is_none()
                            && goal.is_none()
                            && rules.is_none()
                            && crew_rules.is_none()
                            && crew.is_none()
                            && hue.is_none()
                            && face.is_none()
                            && wake.is_none()
                            && paused.is_none()
                            && archived.is_none()
                            && workflow.is_none()
                            && limits.is_none();
                        if !(own && only_notes) {
                            return Err(failed(
                                "An orchestrator changes only its own notes: the person sets the rest",
                            ));
                        }
                    }
                    let mut row = doc
                        .orchestrator(&id)
                        .ok_or_else(|| failed(format!("No orchestrator {id}")))?;
                    if let Some(name) = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty())
                    {
                        row.name = name;
                    }
                    if let Some(goal) = goal {
                        row.goal = goal;
                    }
                    if let Some(rules) = rules {
                        row.rules = rules;
                    }
                    if let Some(crew_rules) = crew_rules {
                        row.crew_rules = crew_rules;
                    }
                    if let Some(notes) = notes {
                        row.notes = notes;
                    }
                    // (A bot without a crew is given one by `giveCrew` only.)
                    if let (Some(crew), Some(policy)) = (crew, row.crew.as_mut()) {
                        *policy = crew;
                    }
                    if let Some(hue) = hue {
                        row.hue = hue % 360;
                    }
                    if let Some(face) = face {
                        let face = face.trim();
                        row.face = (!face.is_empty()).then(|| face.to_owned());
                    }
                    if let Some(wake) = wake {
                        row.wake = wake.map(super::wake::normalized);
                    }
                    if let Some(paused) = paused {
                        row.paused = paused;
                    }
                    if let Some(archived) = archived {
                        row.archived = archived;
                    }
                    if let Some(limits) = limits {
                        if row.kind != zeron_proto::orchestration::OrchestratorKind::Standard {
                            return Err(failed("Only a bot has fuses"));
                        }
                        if limits.starts_per_day == Some(0) || limits.turns_per_day == Some(0) {
                            return Err(RpcError::BadParams("A fuse is at least 1 a day: pause the bot to stop it".into()));
                        }
                        row.limits = limits;
                    }
                    let flow_changed = workflow.is_some();
                    if let Some(workflow) = workflow {
                        row.workflow = workflow;
                    }
                    row.updated_at = now;
                    doc.upsert_orchestrator(&row);
                    // (Its flow shows as a flow row at once.)
                    if flow_changed {
                        super::flow::read_legacy(doc, &row, now);
                    }
                    Ok::<_, RpcError>(())
                })?;
                if let Some(title) = renamed
                    && let Err(error) = self.workspace_host().rename_chat(&id, &title)
                {
                    tracing::warn!(bot = %id, %error, "a renamed bot's chat kept its old title");
                }
                // Resumed: the messages other bots sent it meanwhile go on.
                if paused == Some(false)
                    && let Err(error) = self.doc_host_ref().release_queue(&id).await
                {
                    tracing::warn!(bot = %id, %error, "a resumed bot's held messages weren't released");
                }
                Ok(json!({ "id": id }))
            }
            OrchestrateOp::AddToCrew {
                orchestrator_id,
                chat_id,
                role,
                item_id,
            } => {
                self.add_to_crew_as(who, &orchestrator_id, &chat_id, &role, item_id)?;
                Ok(json!({ "id": chat_id }))
            }
            OrchestrateOp::UpdateSettings { crew_auto_archive, crew_idle_hours } => {
                use zeron_proto::orchestration::{CREW_IDLE_HOURS_MAX, CREW_IDLE_HOURS_MIN};
                if let Some(hours) = crew_idle_hours
                    && !(CREW_IDLE_HOURS_MIN..=CREW_IDLE_HOURS_MAX).contains(&hours)
                {
                    return Err(failed(format!(
                        "The idle window is {CREW_IDLE_HOURS_MIN} to {CREW_IDLE_HOURS_MAX} hours"
                    )));
                }
                let settings = orch.workspace().write_orchestration(|doc| {
                    let mut settings = doc.orchestration_settings();
                    if let Some(on) = crew_auto_archive {
                        settings.crew_auto_archive = on;
                    }
                    if let Some(hours) = crew_idle_hours {
                        settings.crew_idle_hours = hours;
                        settings.crew_idle_hours_set = true;
                    }
                    doc.upsert_orchestration_settings(&settings);
                    settings
                });
                Ok(serde_json::to_value(settings).unwrap_or(Value::Null))
            }
            OrchestrateOp::ApproveItem { id } => self.accept_item(&id, now),
            OrchestrateOp::CloseItem { id, reason, dropped } => {
                self.close_item(who, &id, reason, dropped, now)
            }
            OrchestrateOp::ReopenItem { id } => self.reopen_item(&id, now),
            OrchestrateOp::HoldItem { id, held } => self.hold_item(&id, held, now),
            OrchestrateOp::SeenItem { id } => self.seen_item(&id, now),
            OrchestrateOp::RequestChanges { id, text } => {
                let text = text.trim().to_owned();
                if text.is_empty() {
                    return Err(RpcError::BadParams("Say what to change".into()));
                }
                self.request_changes(&id, &text)?;
                Ok(json!({ "id": id }))
            }
            OrchestrateOp::RemoveItem { id } => {
                self.remove_item(&id)?;
                Ok(json!({ "id": id }))
            }
            OrchestrateOp::AddToBoard { chat_id } => {
                let id = self.add_to_board(&chat_id)?;
                self.derive_cards(std::slice::from_ref(&id), Mover::You, now);
                Ok(json!({ "id": id }))
            }
            OrchestrateOp::ReleaseFromCrew { chat_id } => {
                let released = orch.workspace().write_orchestration(|doc| -> Result<bool, RpcError> {
                    let Some(mut member) = doc.crew_member(&chat_id).filter(|m| !m.released) else {
                        return Ok(false);
                    };
                    if let Who::Agent { chat: caller, .. } = who {
                        let caller_is_orch = doc
                            .orchestrator(caller)
                            .is_some_and(|o| o.kind == OrchestratorKind::Standard);
                        if !caller_is_orch || member.orchestrator_id != *caller {
                            return Err(failed("An orchestrator releases only its own crew"));
                        }
                    }
                    member.released = true;
                    doc.upsert_crew_member(&member);
                    doc.set_chat_parent(&chat_id, None)
                        .map_err(|e| failed(e.to_string()))?;
                    Ok(true)
                })?;
                if !released {
                    return Err(failed("That chat isn't in a crew"));
                }
                Ok(json!({ "id": chat_id }))
            }
            OrchestrateOp::UpsertItem { mut item, mut ask } => {
                // Validate any embedded ask BEFORE modifying or creating the card
                // so a rejected create never leaves an orphaned card behind.
                if let Some(ask_ref) = ask.as_ref() {
                    if ask_ref.question.trim().is_empty() {
                        return Err(RpcError::BadParams("The ask needs a question".into()));
                    }
                    super::ask_images::check_item_ask_image_count(ask_ref)
                        .map_err(RpcError::BadParams)?;
                }
                // Validate and store any option images on embedded card asks
                // through the exact same upload-only ask_images path before
                // entering the authorized registry write.
                if let Some(mut embedded) = ask.take() {
                    if super::ask_images::item_ask_has_images(&embedded) {
                        let cwd = match who {
                            Who::Agent { chat, .. } => super::ask_images::cwd_of(self, chat),
                            Who::Person => None,
                        };
                        let uploads = self.uploads_ref().clone();
                        embedded = tokio::task::spawn_blocking(move || {
                            super::ask_images::store_item_ask(&uploads, cwd.as_deref(), &mut embedded);
                            embedded
                        })
                        .await
                        .map_err(|e| failed(e.to_string()))?;
                    }
                    ask = Some(embedded);
                }
                // An orchestrator's new item is its own unless it says.
                if item.id.is_none()
                    && item.orchestrator_id.is_none()
                    && let Who::Agent {
                        role: ChatRole::Orchestrator { id },
                        ..
                    } = who
                {
                    item.orchestrator_id = Some(Some(id.clone()));
                }
                // Its column is worked out, never set. An agent's `state` is
                // accepted and ignored; the person's (an older app's drag)
                // is what they did, below.
                let wanted = item.state.take().filter(|_| *who == Who::Person);
                let by = if *who == Who::Person { Mover::You } else { Mover::Agent };
                let threads_given = item.threads.is_some();
                let known = self.known_change_requests();
                let agent_turn_in_flight = matches!(
                    who,
                    Who::Agent { chat, role: ChatRole::Orchestrator { .. } }
                        if self.sessions_ref().turn_in_flight(chat)
                );
                // Authorize ownership, validate finish/held rules, apply the
                // item patch, apply board-card hold/finish/guest/checking
                // updates, and commit any embedded ask inside ONE registry
                // write so concurrent reassignment can never let a stale agent
                // update clear another board's hold or raise an unauthorized ask.
                let (id, created, current, ask_raised) = orch
                    .workspace()
                    .write_orchestration(|doc| -> Result<(String, bool, Option<zeron_proto::orchestration::WorkItem>, Option<(String, String, String)>), RpcError> {
                        authorize_upsert_in_doc(doc, who, &item)?;
                        let current = item
                            .id
                            .as_deref()
                            .filter(|id| !id.trim().is_empty())
                            .and_then(|id| doc.work_item(id));
                        let created = current.is_none();
                        // What ends a card, and that it is kept for later, are chosen
                        // when it's made: after that they are the person's. (An agent
                        // that could change a card's finish line could close code
                        // work on its own word; one that could hold a started card
                        // could park it out of the engine's sight. Letting a held
                        // card go only puts it back under the engine's eye: allowed.)
                        let (finish, held) = match (created, who) {
                            (true, _) => (None, None),
                            (false, Who::Person) => (item.finish.take(), item.held.take()),
                            (false, Who::Agent { .. }) => {
                                let row = item.id.as_deref().and_then(|id| doc.board_card(id));
                                if item.finish.as_ref().is_some_and(|f| row.as_ref().is_none_or(|r| r.finish != *f)) {
                                    return Err(failed(
                                        "A card's finish line is chosen when the card is made: only the person changes it after. To end a card another way, close it with the reason (`item_close`).",
                                    ));
                                }
                                if item.held == Some(true) && row.as_ref().is_none_or(|r| !r.held) {
                                    return Err(failed(
                                        "`later: true` is for a new card: only the person holds a card after it's made. If nothing should happen on it now, ask the person or close it with the reason (`item_close`).",
                                    ));
                                }
                                item.finish = None;
                                (None, item.held.take().filter(|held| !held))
                            }
                        };
                        let id = super::apply_item_patch(doc, item).map_err(RpcError::Failed)?;
                        // A thread taken off the card is its guest no longer: put
                        // back by its orchestrator or the person, it is the card's own.
                        if !created && threads_given && doc.board_card(&id).is_some_and(|row| !row.guests.is_empty()) {
                            Self::with_card_in_doc(doc, &known, &id, now, |row, item| {
                                row.guests.retain(|g| item.threads.contains(g));
                            });
                        }
                        if !created && (finish.is_some() || held.is_some()) {
                            Self::with_card_in_doc(doc, &known, &id, now, |row, _| {
                                if let Some(finish) = finish {
                                    row.finish = finish;
                                }
                                if let Some(held) = held {
                                    row.held = held;
                                }
                            });
                        }
                        // Made inside its orchestrator's turn: that turn is on it
                        // until it ends.
                        if created && agent_turn_in_flight {
                            Self::with_card_in_doc(doc, &known, &id, now, |row, _| {
                                row.checking = Some(Checking { since: now, why: CheckWhy::Created });
                            });
                        }
                        let ask_raised = match (ask, who) {
                            (Some(ask), Who::Agent { chat, .. }) => doc.work_item(&id).map(|card| {
                                let row = Self::build_item_ask(chat, &card, ask, None, AskOrigin::Tool, now);
                                doc.upsert_ask(&row);
                                (row.id, chat.clone(), row.question)
                            }),
                            (Some(ask), Who::Person) => doc.work_item(&id).map(|card| {
                                let from = card.orchestrator_id.clone().or(card.threads.first().cloned()).unwrap_or_default();
                                let row = Self::build_item_ask(&from, &card, ask, None, AskOrigin::Tool, now);
                                doc.upsert_ask(&row);
                                (row.id, from, row.question)
                            }),
                            (None, _) => None,
                        };
                        Ok((id, created, current, ask_raised))
                    })?;
                let ask_id = ask_raised.map(|(ask_id, from, question)| {
                    orch.comms().say(CommKind::Ask, &from, YOU, &question);
                    ask_id
                });
                let reply = |extra: Value| match (&ask_id, extra) {
                    (Some(ask_id), Value::Object(mut map)) => {
                        map.insert("askId".into(), json!(ask_id));
                        Value::Object(map)
                    }
                    (_, extra) => extra,
                };
                // What the person did with the card.
                if let Some(to) = wanted {
                    let paused = current.as_ref().is_some_and(|c| c.paused());
                    let closed = self.board_card(&id).is_some_and(|c| c.closed.is_some())
                        || current.as_ref().is_some_and(|c| {
                            self.board_card(&id).is_none() && matches!(c.state, WorkState::Done | WorkState::Dropped)
                        });
                    match to {
                        WorkState::Done => return self.close_item(&Who::Person, &id, None, false, now).map(reply),
                        WorkState::Dropped => return self.close_item(&Who::Person, &id, None, true, now).map(reply),
                        WorkState::Blocked if !paused && !created => return self.pause_item(&id, now).map(reply),
                        WorkState::Active => {
                            if closed {
                                self.reopen_item(&id, now)?;
                            }
                            if paused {
                                return self.resume_item(&id, true, now).await.map(reply);
                            }
                            self.with_card(&id, now, |row, _| row.held = false);
                            // With no thread, it starts.
                            if orch.item(&id).is_some_and(|i| i.threads.is_empty()) {
                                let started = self.start_item(&id, true);
                                self.derive_cards(std::slice::from_ref(&id), Mover::You, now);
                                return started.map(reply);
                            }
                        }
                        WorkState::Planned | WorkState::Inbox => {
                            if closed {
                                self.reopen_item(&id, now)?;
                            }
                            if paused {
                                self.resume_item(&id, false, now).await?;
                            }
                            self.with_card(&id, now, |row, _| row.held = to == WorkState::Inbox);
                        }
                        WorkState::Blocked | WorkState::Review | WorkState::Other => {}
                    }
                }
                self.derive_cards(std::slice::from_ref(&id), by, now);
                Ok(reply(json!({ "id": id })))
            }
            OrchestrateOp::PauseItem { id } => self.pause_item(&id, now),
            // (`state`: where an older app dragged it out of Paused to.)
            OrchestrateOp::ResumeItem { id, state } => match state {
                Some(WorkState::Done) => {
                    self.resume_item(&id, false, now).await?;
                    self.close_item(&Who::Person, &id, None, false, now)
                }
                Some(WorkState::Dropped) => {
                    self.resume_item(&id, false, now).await?;
                    self.close_item(&Who::Person, &id, None, true, now)
                }
                Some(WorkState::Inbox) => {
                    self.resume_item(&id, false, now).await?;
                    self.hold_item(&id, true, now)
                }
                Some(WorkState::Planned) => self.resume_item(&id, false, now).await,
                // (A closed card: reopened and started, the board's drop on Running.)
                _ if self.board_card(&id).is_some_and(|row| row.closed.is_some()) => self.reopen_start(&id, now).await,
                _ => self.resume_item(&id, true, now).await,
            },
            OrchestrateOp::StartItem { id } => {
                let by = if *who == Who::Person { Mover::You } else { Mover::Agent };
                let started = self.start_item_for(who, &id);
                self.derive_cards(std::slice::from_ref(&id), by, now);
                started
            }
            OrchestrateOp::StartFlow { orchestrator_id, flow_id, task } => {
                self.start_flow(&orchestrator_id, flow_id.as_deref(), &task, Default::default(), super::actions::Taint::Person)
            }
            OrchestrateOp::StopFlow { orchestrator_id, run_id } => self.stop_flow(&orchestrator_id, run_id.as_deref()),
            OrchestrateOp::PutTrigger { trigger } => self.put_trigger(trigger, now),
            OrchestrateOp::DeleteTrigger { id } => self.delete_trigger(&id, now),
            OrchestrateOp::FireTrigger { id } => self.fire_trigger(&id, now),
            OrchestrateOp::TriggerLog { trigger_id, before } => {
                let entries = orch.workspace().read_orchestration_with(|doc| doc.trigger_log(&trigger_id));
                let entries: Vec<_> = entries.into_iter().filter(|e| before.is_none_or(|b| e.at < b)).collect();
                Ok(json!({ "entries": entries }))
            }
            OrchestrateOp::PutFlow { mut flow } => {
                if flow.id.trim().is_empty() {
                    flow.id = uuid::Uuid::new_v4().simple().to_string();
                }
                orch.workspace().write_orchestration(|doc| -> Result<(), RpcError> {
                    let mut bot = standard_bot(doc, &flow.bot_id)?;
                    let existing = doc.flow(&flow.id);
                    if existing.as_ref().is_some_and(|f| f.bot_id != flow.bot_id) {
                        return Err(failed("That flow is another bot's"));
                    }
                    flow.created_at = existing.map_or(now, |f| f.created_at);
                    flow.updated_at = now;
                    flow.archived = false;
                    doc.upsert_flow(&flow);
                    // (Its first flow: its row shows it to older apps.)
                    if flow.id == super::flow::legacy_flow_id(&bot.id) {
                        bot.workflow = Some(flow.workflow.clone());
                        bot.updated_at = now;
                        doc.upsert_orchestrator(&bot);
                    }
                    Ok(())
                })?;
                Ok(json!({ "id": flow.id }))
            }
            OrchestrateOp::DeleteFlow { id } => {
                orch.workspace().write_orchestration(|doc| -> Result<(), RpcError> {
                    let mut flow = doc.flow(&id).ok_or_else(|| failed(format!("No flow {id}")))?;
                    if doc.read_current_flow_runs().iter().any(|r| r.flow_id == id && matches!(r.state, RunState::Running | RunState::Blocked)) {
                        return Err(failed("It is running: stop it first"));
                    }
                    flow.archived = true;
                    flow.updated_at = now;
                    doc.upsert_flow(&flow);
                    if let Some(mut bot) = doc.orchestrator(&flow.bot_id).filter(|b| id == super::flow::legacy_flow_id(&b.id)) {
                        bot.workflow = None;
                        bot.updated_at = now;
                        doc.upsert_orchestrator(&bot);
                    }
                    Ok(())
                })?;
                Ok(json!({ "id": id }))
            }
            OrchestrateOp::SetGrants { orchestrator_id, grants } => self.set_grants(orchestrator_id.as_deref(), grants, now),
            OrchestrateOp::HeldArgs { ask_id, action_id } => self.held_args(&ask_id, &action_id),
            OrchestrateOp::ResolveAction { ask_id, action_id, digest, verdict, args } => {
                self.resolve_action(&ask_id, &action_id, &digest, verdict, args, now).await
            }
            OrchestrateOp::AskAgain { ask_id, action_id } => {
                self.ask_action_again(&ask_id, &action_id, now).await
            }
            OrchestrateOp::ProposeBot { text } => {
                Ok(super::propose::propose_bot(self, &text).await)
            }
            OrchestrateOp::Report {
                state,
                summary,
                detail,
                item_id,
                links,
                progress,
                result,
            } => {
                // A bot ends its own flow's bot step with a report.
                if let Who::Agent { chat, role: ChatRole::Orchestrator { id } } = who {
                    let card = item_id.as_deref().and_then(|i| orch.item(i));
                    if !card.as_ref().is_some_and(|c| {
                        c.orchestrator_id.as_deref() == Some(id.as_str())
                            && c.flow.as_ref().is_some_and(|f| f.kind == zeron_proto::orchestration::flow::NodeKind::Bot)
                    }) {
                        return Err(failed("A bot reports only on a step of its own flow"));
                    }
                    let report = zeron_proto::orchestration::Report {
                        id: uuid::Uuid::new_v4().simple().to_string(),
                        orchestrator_id: id.clone(),
                        from_chat: chat.clone(),
                        item_id,
                        state,
                        summary,
                        detail,
                        links,
                        progress,
                        at: now,
                        result,
                    };
                    self.flow_on_report(&report);
                    return Ok(json!({ "id": report.id }));
                }
                let Who::Agent {
                    chat,
                    role: ChatRole::Crew { orchestrator_id, .. },
                } = who
                else {
                    return Err(failed("Only a crew thread reports"));
                };
                let Some(member) = orch
                    .crew_of(chat)
                    .filter(|m| m.orchestrator_id == *orchestrator_id)
                else {
                    return Err(failed(
                        "Your crew membership changed while filing this report; please retry",
                    ));
                };
                super::report::file_report_for(
                    self,
                    chat,
                    &member,
                    super::report::ReportParams {
                        state,
                        summary,
                        detail,
                        item_id,
                        links,
                        progress,
                        result,
                    },
                )
                .await
            }
            OrchestrateOp::Ask {
                kind,
                question,
                options,
                urgent,
                item_id,
                images,
                recommendation,
                links,
                context,
            } => {
                let Who::Agent { chat, role } = who else {
                    return Err(failed("An ask comes from an agent's chat"));
                };
                if question.trim().is_empty() {
                    return Err(RpcError::BadParams("An ask needs a question".into()));
                }
                let explicit_item_id = item_id.clone();
                let item_id = item_id.or_else(|| match role {
                    ChatRole::Crew { item_id, .. } => item_id.clone(),
                    _ => None,
                });
                if let Some(i) = recommendation.as_ref().and_then(|r| r.option)
                    && i >= options.len()
                {
                    return Err(RpcError::BadParams(format!("The recommendation names option {i}; there are {}", options.len())));
                }
                let mut ask = Ask {
                    id: uuid::Uuid::new_v4().simple().to_string(),
                    from_chat: chat.clone(),
                    orchestrator_id: role.orchestrator_id().map(str::to_owned),
                    item_id,
                    kind,
                    question,
                    options,
                    urgent,
                    state: AskState::Open,
                    answer: None,
                    created_at: now,
                    answered_at: None,
                    dump_id: None,
                    route_id: None,
                    quiet: Default::default(),
                    origin: Default::default(),
                    turn_id: None,
                    updated_at: None,
                    escalated_at: None,
                    answered_via: None,
                    images,
                    recommendation: recommendation.filter(|r| !r.is_empty()),
                    links,
                    context: context.filter(|c| !c.trim().is_empty()),
                    deferred_until: None,
                    action: None,
                };
                super::ask_images::check_ask_image_count(&ask).map_err(RpcError::BadParams)?;
                // Its pictures, kept in the uploads store (off the runtime,
                // bounded by aggregate count and byte budgets across the ask
                // and all its options).
                if super::ask_images::any(&ask) {
                    let cwd = super::ask_images::cwd_of(self, chat);
                    let uploads = self.uploads_ref().clone();
                    ask = tokio::task::spawn_blocking(move || {
                        super::ask_images::store_in(&uploads, cwd.as_deref(), &mut ask);
                        ask
                    })
                    .await
                    .map_err(|e| failed(e.to_string()))?;
                }
                // Reauthorize caller's live role and target card scope inside
                // the registry write so a crew release/transfer or card
                // reassignment during image storage can never land an ask on a
                // former board.
                let ask = orch.workspace().write_orchestration(|doc| -> Result<Ask, RpcError> {
                    let live_role = super::Orchestration::role_in_doc(doc, chat);
                    if live_role.orchestrator_id() != role.orchestrator_id() {
                        return Err(failed("Your role changed while filing the ask; retry"));
                    }
                    let live_owner = live_role.orchestrator_id();
                    let target_item = match (&explicit_item_id, &live_role) {
                        (Some(id), _) => Some(id.clone()),
                        (None, ChatRole::Crew { item_id, .. }) => item_id.clone(),
                        (None, _) => None,
                    };
                    if let Some(ref item_id) = target_item {
                        let in_scope = live_owner.is_some()
                            && doc
                                .work_item(item_id)
                                .is_some_and(|i| !i.removed && i.orchestrator_id.as_deref() == live_owner);
                        if !in_scope {
                            return Err(failed("An ask names only a board item of your own orchestrator"));
                        }
                    }
                    ask.orchestrator_id = live_owner.map(str::to_owned);
                    ask.item_id = target_item;
                    doc.upsert_ask(&ask);
                    Ok(ask)
                })?;
                // Its card needs the person.
                self.derive_asked(&ask, Mover::Agent, now);
                // Its banner shows on every device as the row arrives
                // (orchestration/watchers.rs), this one too.
                orch.comms().say(CommKind::Ask, chat, YOU, &ask.question);
                Ok(json!({ "id": ask.id }))
            }
            OrchestrateOp::AnswerAsk { id, answer, option } => {
                held_is_resolved(self, &id)?;
                self.answer_ask(who, id, answer, option).await
            }
            OrchestrateOp::DeferAsk { id, until } => {
                if !matches!(who, Who::Person) {
                    return Err(failed("Only the person puts an ask off"));
                }
                let asker = orch.workspace().write_orchestration(|doc| {
                    let mut ask = doc.ask(&id).ok_or_else(|| failed(format!("No ask {id}")))?;
                    if ask.state != AskState::Open {
                        return Err(failed("That ask was already answered or dismissed"));
                    }
                    // A time already past is "back now".
                    ask.deferred_until = until.filter(|u| *u > now);
                    doc.upsert_ask(&ask);
                    Ok::<_, RpcError>(ask)
                })?;
                self.derive_asked(&asker, Mover::You, now);
                Ok(json!({ "id": id }))
            }
            OrchestrateOp::DismissAsk { id } => {
                held_is_resolved(self, &id)?;
                let asker = orch.workspace().write_orchestration(|doc| {
                    let mut ask = doc.ask(&id).ok_or_else(|| failed(format!("No ask {id}")))?;
                    if ask.state == AskState::Open {
                        ask.state = AskState::Dismissed;
                        ask.answered_at = Some(now);
                        doc.upsert_ask(&ask);
                    }
                    Ok::<_, RpcError>(ask)
                })?;
                // The engine's own question about a card, dismissed: the
                // card is left alone (held) until the person lets it go or
                // work is sent to it.
                if asker.origin.engine()
                    && let Some(item) = asker.item_id.as_deref()
                {
                    self.with_card(item, now, |row, _| {
                        row.held = true;
                        row.stall = None;
                    });
                }
                self.derive_asked(&asker, Mover::You, now);
                Ok(json!({ "id": id }))
            }
            OrchestrateOp::Dump { text, attachments, transfers, config, refs } => {
                let id = self.dump(&text, attachments, transfers, config, refs).await?;
                Ok(json!({ "id": id }))
            }
            OrchestrateOp::Route {
                dump_id,
                excerpt,
                target,
                intent,
                message,
                title,
                candidates,
                progress,
                space_id,
                device_id,
                attachments,
                item_state,
                reference,
            } => {
                let id = self
                    .route(
                        &dump_id,
                        excerpt,
                        target,
                        intent,
                        message,
                        title,
                        candidates,
                        progress,
                        space_id,
                        device_id,
                        attachments,
                        item_state,
                        reference,
                    )
                    .await?;
                Ok(json!({ "id": id }))
            }
            OrchestrateOp::ProgressCheck { chat_id } => {
                super::progress::check_reply(self, &chat_id).await
            }
            OrchestrateOp::DumpDone { dump_id, summary } => {
                self.dump_done(&dump_id, summary)?;
                Ok(json!({ "id": dump_id }))
            }
            OrchestrateOp::Reroute {
                dump_id,
                route_id,
                target,
            } => {
                let id = self.reroute(&dump_id, &route_id, target).await?;
                Ok(json!({ "id": id }))
            }
        }
    }

    /// `who` answers ask `id`: it is marked answered and the answer goes to
    /// the asker (a Brain dump's "where does this go?" moves its route
    /// instead). The person's `answerAsk` op, and a dump's reply on an
    /// `@ask` reference (brain.rs `route`).
    pub(crate) async fn answer_ask(
        &self,
        who: &Who,
        id: String,
        answer: String,
        option: Option<usize>,
    ) -> Result<Value, RpcError> {
        let orch = self.orchestration().clone();
        let now = Utc::now();
        let text = answer.trim().to_owned();
        if text.is_empty() && option.is_none() {
            return Err(RpcError::BadParams("An answer can't be empty".into()));
        }
        // With an option: its label, for a route's ask; the full answer
        // names it and any words.
        let mut picked: Option<String> = None;
        let mut answer = text.clone();
        let ask = orch.workspace().write_orchestration(|doc| {
            let mut ask = doc.ask(&id).ok_or_else(|| failed(format!("No ask {id}")))?;
            if ask.state != AskState::Open {
                return Err(failed("That ask was already answered or dismissed"));
            }
            if let Some(i) = option {
                let label = ask
                    .options
                    .get(i)
                    .map(|o| o.label.clone())
                    .ok_or_else(|| RpcError::BadParams(format!("That ask has no option {i}")))?;
                answer = zeron_proto::orchestration::prompt_text::picked_answer(i, &label, &text);
                picked = Some(label);
            }
            if let Who::Agent { role: ChatRole::Orchestrator { id: mine }, .. } = who
                && !orchestrator_may_answer(&ask, mine, doc.crew_member(&ask.from_chat).as_ref())
            {
                return Err(failed("Only the person answers that ask"));
            }
            ask.state = AskState::Answered;
            ask.answer = Some(answer.clone());
            ask.answered_at = Some(now);
            ask.answered_via = Some(match who {
                Who::Agent { .. } => AnswerVia::Orchestrator,
                _ => AnswerVia::Person,
            });
            doc.upsert_ask(&ask);
            Ok(ask)
        })?;
        // Who answered: the person, or (its crew's ask) an orchestrator.
        let answerer = match who {
            Who::Agent { chat, .. } => chat.as_str(),
            _ => YOU,
        };
        let actor = match who {
            Who::Agent { .. } => Mover::Agent,
            _ => Mover::You,
        };
        // One of the engine's own questions about a card (Retry / Drop,
        // Continue / Close / Drop, Looks good): the engine does what the
        // person picked.
        if *who == Who::Person && self.answer_engine_ask(&ask, picked.as_deref(), &text, now)? {
            orch.comms().say(CommKind::Answer, YOU, &ask.from_chat, &answer);
            self.derive_asked(&ask, actor, now);
            return Ok(json!({ "id": id }));
        }
        // "Where should this go?" moves its route to the pick; "hasn't
        // answered" asks again or lets it be. A thread's own question
        // on a route goes back to it, below.
        let route_answer = picked.unwrap_or_else(|| answer.clone());
        // A flow's ask (a gate, a step's pass or fail, a return limit): the
        // answer leads its run on.
        if ask.item_id.as_deref().and_then(|i| orch.item(i)).is_some_and(|c| c.flow.is_some()) {
            zeron_rpc::with_caller(zeron_rpc::Caller::Local, async { self.flow_on_answer(&ask, &route_answer) }).await;
        }
        if self.answer_route_ask(&ask, &route_answer).await? {
            orch.comms().say(CommKind::Answer, YOU, &ask.from_chat, &answer);
            self.derive_asked(&ask, actor, now);
            return Ok(json!({ "id": id }));
        }
        // One line each: an ask's text can't pass for another message.
        let text =
            zeron_proto::orchestration::prompt_text::answer_delivery(&ask.question, &answer);
        let text = match who {
            Who::Agent { .. } => text.replacen("[Answer from you]", "[Answer from your orchestrator]", 1),
            _ => text,
        };
        let said = zeron_doc::Injected::answer(
            &ask.id,
            &ask.from_chat,
            ask.turn_id.as_deref(),
            matches!(who, Who::Agent { .. }),
        );
        deliver(self, &ask.from_chat, &text, None, When::Now, Some(said))?;
        orch.comms()
            .say(CommKind::Answer, answerer, &ask.from_chat, &answer);
        // Answered to its orchestrator: that turn is on the card.
        if let Some(item) = ask.item_id.as_deref()
            && orch.item(item).is_some_and(|c| c.orchestrator_id.as_deref() == Some(ask.from_chat.as_str()))
        {
            self.with_card(item, now, |row, _| row.checking = Some(Checking { since: now, why: CheckWhy::Answer }));
        }
        self.derive_asked(&ask, actor, now);
        Ok(json!({ "id": id }))
    }

    /// The cards `ask` is about (the one it names, else its asker's),
    /// worked out now.
    pub(crate) fn derive_asked(&self, ask: &Ask, actor: Mover, now: chrono::DateTime<Utc>) {
        let cards = match ask.item_id.clone() {
            Some(item) => vec![item],
            None => self.cards_of_chat(&ask.from_chat),
        };
        self.derive_cards(&cards, actor, now);
    }

    /// Put `chat_id` in `orchestrator_id`'s crew (moving it from another),
    /// its chat row under the orchestrator's as kind crew, onto `item_id`'s
    /// threads when given. Engine/person path (may transfer across crews).
    pub(crate) fn add_to_crew(
        &self,
        orchestrator_id: &str,
        chat_id: &str,
        role: &str,
        item_id: Option<String>,
    ) -> Result<(), RpcError> {
        self.add_to_crew_as(&Who::Person, orchestrator_id, chat_id, role, item_id)
    }

    /// Like [`Self::add_to_crew`], enforcing `who`'s authority inside the same
    /// registry write transaction that commits the crew row and chat parent so
    /// a previously authorized agent request can never reverse a person's
    /// transfer.
    pub(crate) fn add_to_crew_as(
        &self,
        who: &Who,
        orchestrator_id: &str,
        chat_id: &str,
        role: &str,
        item_id: Option<String>,
    ) -> Result<(), RpcError> {
        let orch = self.orchestration();
        if chat_id == orchestrator_id {
            return Err(failed("An orchestrator isn't in its own crew"));
        }
        if zeron_proto::voice::is_orchestrator_chat(chat_id)
            || zeron_proto::orchestration::is_brain_dump_chat(chat_id)
        {
            return Err(failed("Zeron's own chats aren't in a crew"));
        }
        // Validate caller authority, role, parent, and board item AND commit
        // both the crew row and the chat parent inside one registry transaction
        // so concurrent transfers can never leave crew membership and chat
        // parent out of sync or let a former orchestrator reclaim a moved chat,
        // and so the comm visibility cutoff is stamped atomically at commit.
        let title = orch.workspace().write_orchestration(|doc| -> Result<Option<String>, RpcError> {
            let orchestrator = doc
                .orchestrator(orchestrator_id)
                .ok_or_else(|| failed(format!("No orchestrator {orchestrator_id}")))?;
            if orchestrator.kind != OrchestratorKind::Standard {
                return Err(failed("Only a standard orchestrator has a crew"));
            }
            if !orchestrator.has_crew() {
                return Err(failed(format!("{} has no crew: give it one first", orchestrator.name)));
            }
            if doc.orchestrator(chat_id).is_some() {
                return Err(failed("An orchestrator isn't in a crew"));
            }
            let chat = doc
                .chat(chat_id)
                .map_err(|e| failed(e.to_string()))?
                .ok_or_else(|| failed(format!("No chat {chat_id}")))?;
            let previous = doc.crew_member(chat_id);
            match who {
                Who::Agent { chat: caller, .. } => {
                    let caller_ok = caller == orchestrator_id
                        && doc
                            .orchestrator(caller)
                            .is_some_and(|o| o.kind == OrchestratorKind::Standard);
                    if !caller_ok {
                        return Err(failed("Only an orchestrator adds threads, to its own crew"));
                    }
                    if chat.parent_chat_id.as_deref() != Some(orchestrator_id) {
                        return Err(failed(
                            "An orchestrator's crew is threads it started: the person adds others",
                        ));
                    }
                    if previous
                        .as_ref()
                        .is_some_and(|m| !m.released && m.orchestrator_id != orchestrator_id)
                    {
                        return Err(failed("That thread is in another orchestrator's crew"));
                    }
                    if let Some(item) = item_id.as_deref()
                        && !doc.work_item(item).is_some_and(|i| {
                            !i.removed && i.orchestrator_id.as_deref() == Some(orchestrator_id)
                        })
                    {
                        return Err(failed("That board item isn't yours"));
                    }
                }
                Who::Person => {
                    if let Some(parent) = chat.parent_chat_id.as_deref()
                        && parent != orchestrator_id
                        && chat.child_kind != Some(ChildKind::Crew)
                    {
                        return Err(failed("A chat delegated by another chat can't join a crew"));
                    }
                    if let Some(item) = item_id.as_deref()
                        && doc.work_item(item).filter(|i| !i.removed).is_none()
                    {
                        return Err(failed(format!("No board item {item}")));
                    }
                }
            }
            let same_crew = previous
                .as_ref()
                .is_some_and(|m| !m.released && m.orchestrator_id == orchestrator_id);
            let mut comm_guard = (!same_crew).then(|| orch.comms().lock_for_transfer());
            let now = match comm_guard.as_mut() {
                Some(guard) => guard.mark_crew_joined(orchestrator_id, chat_id),
                None => Utc::now(),
            };
            let member = CrewMember {
                chat_id: chat_id.to_owned(),
                orchestrator_id: orchestrator_id.to_owned(),
                item_id: item_id.clone().or_else(|| {
                    previous
                        .as_ref()
                        .filter(|_| same_crew)
                        .and_then(|m| m.item_id.clone())
                }),
                role: if role.trim().is_empty() {
                    previous
                        .as_ref()
                        .filter(|_| same_crew)
                        .map(|m| m.role.clone())
                        .unwrap_or_default()
                } else {
                    role.trim().to_owned()
                },
                last_report: previous
                    .as_ref()
                    .filter(|_| same_crew)
                    .and_then(|m| m.last_report.clone()),
                released: false,
                joined_at: previous
                    .as_ref()
                    .filter(|_| same_crew)
                    .map_or(now, |m| m.joined_at),
                // (Its archive marks are its chat's, whatever crew it's in.)
                archived_seen_at: previous.as_ref().and_then(|m| m.archived_seen_at),
                revived_at: previous.as_ref().and_then(|m| m.revived_at),
            };
            doc.upsert_crew_member(&member);
            if let Some(item) = member.item_id.as_deref().and_then(|id| doc.work_item(id).filter(|i| !i.removed))
                && !item.threads.iter().any(|t| t == chat_id)
            {
                let mut item = item;
                item.threads.push(chat_id.to_owned());
                item.updated_at = now;
                doc.upsert_work_item(&item);
            }
            doc.set_chat_parent(chat_id, Some((orchestrator_id, ChildKind::Crew)))
                .map_err(|e| failed(e.to_string()))?;
            drop(comm_guard);
            Ok(chat.title)
        })?;
        orch.comms().say(
            CommKind::Spawn,
            orchestrator_id,
            chat_id,
            title.as_deref().unwrap_or("joined the crew"),
        );
        Ok(())
    }

    /// Make an existing top-level chat a bot (`crew`: an orchestrator), named
    /// `name` (empty: as the chat is).
    fn make_bot(&self, chat_id: &str, name: &str, crew: Option<CrewPolicy>) -> Result<(), RpcError> {
        let orch = self.orchestration();
        let chat = self
            .workspace_host()
            .chat(chat_id)
            .map_err(engine_failed)?
            .ok_or_else(|| failed(format!("No chat {chat_id}")))?;
        if chat.parent_chat_id.is_some() {
            return Err(failed("Only a top-level chat becomes a bot"));
        }
        if orch.orchestrator(chat_id).is_some() {
            return Err(failed("That chat is already a bot"));
        }
        if orch.crew_of(chat_id).is_some() {
            return Err(failed("That chat is in a crew: release it first"));
        }
        let name = name.trim();
        let name = if name.is_empty() {
            chat.title.clone().unwrap_or_else(|| if crew.is_some() { "Orchestrator" } else { "Bot" }.into())
        } else {
            name.to_owned()
        };
        let now = Utc::now();
        let row = Orchestrator {
            id: chat_id.to_owned(),
            kind: OrchestratorKind::Standard,
            name,
            goal: String::new(),
            rules: String::new(),
            crew_rules: String::new(),
            notes: String::new(),
            hue: seed_hue(chat_id),
            face: None,
            crew,
            wake: None,
            grants: Default::default(),
            limits: Default::default(),
            paused: false,
            archived: false,
            created_at: now,
            updated_at: now,
            workflow: None,
            flow_run: None,
        };
        orch.workspace().write_orchestration(|doc| doc.upsert_orchestrator(&row));
        Ok(())
    }

    /// A new orchestrator: its chat, created as `createChat` creates any,
    /// named, and its row. The id (the chat's).
    pub(crate) fn create_orchestrator_chat(
        &self,
        new: NewOrchestrator,
    ) -> Result<String, RpcError> {
        let name = new.name.trim().to_owned();
        if name.is_empty() {
            return Err(RpcError::BadParams("An orchestrator needs a name".into()));
        }
        let id = uuid::Uuid::new_v4().to_string();
        self.create_chat_for(
            &id,
            new.space_id.as_deref(),
            new.device_id.as_deref(),
            new.harness,
            new.model,
            None,
            Some(new.access),
        )?;
        self.workspace_host()
            .rename_chat(&id, &name)
            .map_err(engine_failed)?;
        let now = Utc::now();
        let row = Orchestrator {
            id: id.clone(),
            kind: OrchestratorKind::Standard,
            name,
            goal: new.goal,
            rules: new.rules,
            crew_rules: new.crew_rules,
            notes: String::new(),
            hue: seed_hue(&id),
            face: None,
            crew: new.crew,
            wake: None,
            grants: Default::default(),
            limits: Default::default(),
            paused: false,
            archived: false,
            created_at: now,
            updated_at: now,
            workflow: None,
            flow_run: None,
        };
        self.orchestration()
            .workspace()
            .write_orchestration(|doc| doc.upsert_orchestrator(&row));
        Ok(id)
    }

    /// A chat created through `createChat` (the agent gate caps an agent's),
    /// in `space_id`, else on `device_id`, else here, in `access` (`None`:
    /// Full access). A crew thread runs with no more than its
    /// orchestrator's sandbox and access, whoever starts it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_chat_for(
        &self,
        chat_id: &str,
        space_id: Option<&str>,
        device_id: Option<&str>,
        harness: Option<String>,
        model: Option<String>,
        parent: Option<(&str, ChildKind)>,
        access: Option<AccessMode>,
    ) -> Result<(), RpcError> {
        let harness = match harness.as_deref().filter(|h| !h.trim().is_empty()) {
            Some(slug) => zeron_proto::HarnessId::from_slug(slug)
                .ok_or_else(|| RpcError::BadParams(format!("Unknown harness {slug}")))?,
            None => self.doc_host_ref().default_harness(),
        };
        let (mut sandbox, mut access) = (SandboxLevel::WorkspaceWrite, access.unwrap_or_default());
        if let Some((orchestrator, ChildKind::Crew)) = parent
            && let Ok(Some(row)) = self.workspace_host().chat(orchestrator)
            && let Some(ceiling) = row.config
        {
            (sandbox, access, _) = zeron_proto::cap_access((sandbox, access), (ceiling.sandbox, ceiling.access));
        }
        let config = ChatConfig {
            harness,
            model: model.filter(|m| !m.trim().is_empty()),
            reasoning: None,
            model_options: Default::default(),
            sandbox,
            access,
            plan: false,
        };
        let mut params = json!({
            "op": "createChat",
            "chatId": chat_id,
            "config": config,
        });
        match (
            space_id.filter(|s| !s.is_empty()),
            device_id.filter(|d| !d.is_empty()),
        ) {
            (Some(space), device) => {
                params["spaceId"] = json!(space);
                if let Some(device) = device {
                    params["deviceId"] = json!(device);
                }
            }
            (None, device) => {
                params["deviceId"] = json!(device.unwrap_or(self.doc_host_ref().device_id()));
            }
        }
        if let Some((parent, kind)) = parent {
            params["parentChatId"] = json!(parent);
            params["childKind"] = json!(kind.as_str());
        }
        self.create_chat_gated(params)
    }
}

/// `createOrchestrator`'s fields.
pub(crate) struct NewOrchestrator {
    pub name: String,
    pub goal: String,
    pub rules: String,
    pub crew_rules: String,
    pub space_id: Option<String>,
    pub device_id: Option<String>,
    pub harness: Option<String>,
    pub model: Option<String>,
    /// Its chat's access mode.
    pub access: AccessMode,
    /// `None`: a bot without a crew.
    pub crew: Option<CrewPolicy>,
}

/// Whether `who` may do `op`. The person may do everything.
pub(crate) fn permitted(who: &Who, op: &OrchestrateOp, rpc: &EngineRpc) -> Result<(), RpcError> {
    let Who::Agent { chat, role } = who else {
        return Ok(());
    };
    let refuse = |why: &str| Err(failed(why.to_owned()));
    let orch = rpc.orchestration();
    match op {
        OrchestrateOp::CreateOrchestrator { .. } => match role {
            ChatRole::BrainDump { .. } => Ok(()),
            _ => refuse("Only the Brain dump creates orchestrators: ask the person"),
        },
        OrchestrateOp::PromoteChat { .. } | OrchestrateOp::MakeBot { .. } => {
            refuse("Only the person makes a chat a bot or an orchestrator")
        }
        OrchestrateOp::GiveCrew { .. } | OrchestrateOp::RemoveCrew { .. } => refuse("Only the person gives or takes a crew"),
        OrchestrateOp::PutTrigger { .. }
        | OrchestrateOp::DeleteTrigger { .. }
        | OrchestrateOp::FireTrigger { .. }
        | OrchestrateOp::TriggerLog { .. } => refuse("Only the person sets or fires a trigger"),
        OrchestrateOp::PutFlow { .. } | OrchestrateOp::DeleteFlow { .. } => refuse("Only the person writes a flow"),
        OrchestrateOp::SetGrants { .. } => refuse("Only the person sets what a bot may use"),
        OrchestrateOp::ResolveAction { .. } | OrchestrateOp::HeldArgs { .. } | OrchestrateOp::AskAgain { .. } => {
            refuse("Only the person approves a held action")
        }
        OrchestrateOp::ProposeBot { .. } => refuse("Only the person asks for a bot to be proposed"),
        OrchestrateOp::StartFlow { .. } | OrchestrateOp::StopFlow { .. } => refuse("Only the person runs or stops a flow"),
        OrchestrateOp::AddToBoard { .. } => refuse("Only the person puts a chat on the board"),
        OrchestrateOp::RemoveItem { .. } => refuse("Only the person takes a card off the board"),
        OrchestrateOp::UpdateSettings { .. } => refuse("Only the person changes orchestration settings"),
        OrchestrateOp::ApproveItem { .. } | OrchestrateOp::RequestChanges { .. } => {
            refuse("Only the person approves a card or asks for changes")
        }
        OrchestrateOp::ReopenItem { .. } | OrchestrateOp::HoldItem { .. } | OrchestrateOp::SeenItem { .. } => {
            refuse("Only the person reopens, holds or opens a card")
        }
        OrchestrateOp::CloseItem { id, .. } => match (role, orch.item(id)) {
            (ChatRole::Orchestrator { id: mine }, Some(card)) if card.orchestrator_id.as_deref() == Some(mine.as_str()) => Ok(()),
            (ChatRole::BrainDump { .. }, Some(card)) if card.orchestrator_id.is_none() => Ok(()),
            _ => refuse("An orchestrator closes only its own cards, with the reason: the person closes the rest"),
        },
        OrchestrateOp::UpdateOrchestrator {
            id,
            name,
            goal,
            rules,
            crew_rules,
            crew,
            hue,
            face,
            wake,
            paused,
            archived,
            notes: _,
            workflow,
            limits,
        } => {
            let own = matches!(role, ChatRole::Orchestrator { id: mine } | ChatRole::BrainDump { id: mine } if mine == id);
            let only_notes = name.is_none()
                && goal.is_none()
                && rules.is_none()
                && crew_rules.is_none()
                && crew.is_none()
                && hue.is_none()
                && face.is_none()
                && wake.is_none()
                && paused.is_none()
                && archived.is_none()
                && workflow.is_none()
                && limits.is_none();
            if own && only_notes {
                Ok(())
            } else {
                refuse("An orchestrator changes only its own notes: the person sets the rest")
            }
        }
        OrchestrateOp::AddToCrew {
            orchestrator_id,
            chat_id,
            item_id,
            ..
        } => crew_join_permitted(who, orchestrator_id, chat_id, item_id.as_deref(), false, rpc),
        OrchestrateOp::ReleaseFromCrew { chat_id } => match (role, orch.crew_of(chat_id)) {
            (ChatRole::Orchestrator { id }, Some(member)) if member.orchestrator_id == *id => Ok(()),
            _ => refuse("Only an orchestrator releases threads, from its own crew"),
        },
        OrchestrateOp::UpsertItem { item, ask } => {
            upsert_permitted(role, item, rpc)?;
            let _ = ask;
            let current = item.id.as_deref().and_then(|id| orch.item(id));
            let threads_changed = item.threads.as_ref().is_some_and(|t| current.as_ref().is_none_or(|c| &c.threads != t));
            super::board_checks::agent_edit_allowed(current.as_ref(), threads_changed).map_err(failed)
        }
        OrchestrateOp::PauseItem { .. } | OrchestrateOp::ResumeItem { .. } => {
            refuse("Only the person pauses or resumes a card")
        }
        OrchestrateOp::StartItem { id } => match (role, orch.item(id)) {
            (ChatRole::Orchestrator { .. }, Some(card)) if card.flow.is_some() => {
                refuse("That card is a step of its flow's run: the engine starts it when its turn comes")
            }
            (ChatRole::Orchestrator { id: mine }, Some(card)) if card.orchestrator_id.as_deref() == Some(mine.as_str()) => Ok(()),
            _ => refuse("An orchestrator starts only its own cards: the person starts the rest"),
        },
        OrchestrateOp::Report { .. } => match role {
            // (A bot: on a step of its own flow, checked as it files.)
            ChatRole::Crew { .. } | ChatRole::Orchestrator { .. } => Ok(()),
            _ => refuse("Only a crew thread reports"),
        },
        OrchestrateOp::Ask { item_id, .. } => match (item_id.as_deref(), role.orchestrator_id()) {
            (None, _) => Ok(()),
            (Some(item), Some(owner)) if item_is_of(rpc, Some(item), owner) => Ok(()),
            _ => refuse("An ask names only a board item of your own orchestrator"),
        },
        // An orchestrator answers its own crew's open turn-end asks (a
        // [Crew ask]); an `ask` a thread raised itself is the person's.
        // (Checked again where the answer is written.)
        OrchestrateOp::AnswerAsk { id, .. } => {
            let ask = orch.workspace().read_orchestration_with(|doc| doc.ask(id));
            match (role, ask) {
                (ChatRole::Orchestrator { id: mine }, Some(ask))
                    if orchestrator_may_answer(&ask, mine, orch.crew_of(&ask.from_chat).as_ref()) =>
                {
                    Ok(())
                }
                _ => refuse("Only the person answers an ask (an orchestrator: its own crew's open turn-end ones)"),
            }
        }
        OrchestrateOp::DismissAsk { .. } => refuse("Only the person dismisses an ask"),
        OrchestrateOp::DeferAsk { .. } => refuse("Only the person puts an ask off"),
        OrchestrateOp::Dump { .. } => refuse("Only the person dumps"),
        OrchestrateOp::Route { .. } | OrchestrateOp::DumpDone { .. } => match role {
            ChatRole::BrainDump { .. } => Ok(()),
            _ => refuse("Only the Brain dump routes"),
        },
        OrchestrateOp::Reroute { .. } => refuse("Only the person moves a route"),
        OrchestrateOp::ProgressCheck { chat_id } => {
            if super::progress::may_check(rpc, who, chat_id) {
                Ok(())
            } else {
                refuse("You may check the progress of your own chat, the chats you started and your crew")
            }
        }
    }
    .map_err(|e: RpcError| {
        tracing::info!(chat = %chat, %e, "orchestrate: an agent's op refused");
        e
    })
}

/// Whether orchestrator `mine` may answer `ask`: open, raised from a turn's
/// end (not the `ask` tool), by a thread still in its crew (`member`).
pub(crate) fn orchestrator_may_answer(ask: &Ask, mine: &str, member: Option<&CrewMember>) -> bool {
    ask.state == AskState::Open
        && ask.origin == AskOrigin::TurnEnd
        && ask.orchestrator_id.as_deref() == Some(mine)
        && ask.from_chat != mine
        && member.is_some_and(|m| !m.released && m.orchestrator_id == mine)
}

/// Whether `who` may put `chat_id` in `orchestrator_id`'s crew. The person
/// may add any plain thread. An agent only its own orchestrator's, and
/// only threads it started: a chat whose parent is already the calling
/// orchestrator (`new_child`: one `createChat` is making with that parent
/// now). Joining sets the chat's parent, which would take the person's own
/// chat, or another chat's subagent, off where they keep it.
pub(crate) fn crew_join_permitted(
    who: &Who,
    orchestrator_id: &str,
    chat_id: &str,
    item_id: Option<&str>,
    new_child: bool,
    rpc: &EngineRpc,
) -> Result<(), RpcError> {
    let Who::Agent { chat: caller, role } = who else {
        return Ok(());
    };
    let refuse = |why: &str| Err(failed(why.to_owned()));
    let ChatRole::Orchestrator { id } = role else {
        return refuse("Only an orchestrator adds threads, to its own crew");
    };
    if id != orchestrator_id || caller != id {
        return refuse("Only an orchestrator adds threads, to its own crew");
    }
    if !rpc.orchestration().orchestrator(id).is_some_and(|o| o.has_crew()) {
        return refuse("You have no crew: do the work yourself, or ask the person to give you one");
    }
    if zeron_proto::voice::is_orchestrator_chat(chat_id)
        || zeron_proto::orchestration::is_brain_dump_chat(chat_id)
        || !matches!(
            rpc.orchestration().role_of(chat_id),
            ChatRole::Plain | ChatRole::Crew { .. }
        )
    {
        return refuse("An orchestrator or Zeron's own chat isn't in a crew");
    }
    if !new_child {
        let parent = rpc
            .workspace_host()
            .chat(chat_id)
            .ok()
            .flatten()
            .and_then(|c| c.parent_chat_id);
        if parent.as_deref() != Some(id.as_str()) {
            return refuse("An orchestrator's crew is threads it started: the person adds others");
        }
    }
    if rpc
        .orchestration()
        .crew_of(chat_id)
        .is_some_and(|m| m.orchestrator_id != *id)
    {
        return refuse("That thread is in another orchestrator's crew");
    }
    if !item_is_of(rpc, item_id, id) {
        return refuse("That board item isn't yours");
    }
    Ok(())
}

/// Whether `item` (when named) is on `orchestrator`'s board.
fn item_is_of(rpc: &EngineRpc, item: Option<&str>, orchestrator: &str) -> bool {
    item.is_none_or(|item| {
        rpc.orchestration()
            .item(item)
            .is_some_and(|i| i.orchestrator_id.as_deref() == Some(orchestrator))
    })
}

/// Authorize a board item create/update/claim inside the registry write lock
/// so concurrent claims of a loose card or thread transfers can never bypass
/// ownership checks.
fn authorize_upsert_in_doc(
    doc: &zeron_doc::RegistryDoc,
    who: &Who,
    item: &WorkItemPatch,
) -> Result<(), RpcError> {
    let Who::Agent { chat, .. } = who else {
        return Ok(());
    };
    // The board's rule on what it is now: a card paused (or made a flow
    // step) since `permitted` looked keeps its threads.
    let live = item.id.as_deref().filter(|id| !id.trim().is_empty()).and_then(|id| doc.work_item(id)).filter(|i| !i.removed);
    let threads_changed = item.threads.as_ref().is_some_and(|t| live.as_ref().is_none_or(|c| &c.threads != t));
    super::board_checks::agent_edit_allowed(live.as_ref(), threads_changed).map_err(failed)?;
    let refuse = || Err(failed("An orchestrator keeps only its own board"));
    let Some(orch) = doc.orchestrator(chat) else {
        return refuse();
    };
    match orch.kind {
        OrchestratorKind::BrainDump => Ok(()),
        OrchestratorKind::Standard => {
            let id = orch.id.as_str();
            let mine = Some(id);
            let claims = item.orchestrator_id.as_ref().map(|o| o.as_deref() == mine);
            let current = match item.id.as_deref().filter(|id| !id.trim().is_empty()) {
                Some(item_id) => match doc.work_item(item_id).filter(|i| !i.removed) {
                    Some(current) => Some(current),
                    None => return Err(failed(format!("No board item {item_id}"))),
                },
                None => None,
            };
            let allowed = match &current {
                Some(current) if current.orchestrator_id.as_deref() == mine => claims != Some(false),
                Some(current) if current.orchestrator_id.is_none() => claims == Some(true),
                Some(_) => false,
                None => claims != Some(false),
            };
            if !allowed {
                return refuse();
            }
            if let Some(threads) = &item.threads {
                let known = current.as_ref().map(|c| c.threads.as_slice()).unwrap_or(&[]);
                let all_crew = threads.iter().all(|t| {
                    known.iter().any(|k| k == t)
                        || doc
                            .crew_member(t)
                            .is_some_and(|m| !m.released && m.orchestrator_id == id)
                });
                if !all_crew {
                    return Err(failed("An item's threads are its orchestrator's crew"));
                }
            }
            Ok(())
        }
        OrchestratorKind::Other => refuse(),
    }
}

/// An orchestrator keeps its own board: its items, and loose ones it
/// claims, with its own crew as their threads. The Brain dump keeps any.
fn upsert_permitted(
    role: &ChatRole,
    item: &WorkItemPatch,
    rpc: &EngineRpc,
) -> Result<(), RpcError> {
    let refuse = || Err(failed("An orchestrator keeps only its own board"));
    match role {
        ChatRole::BrainDump { .. } => Ok(()),
        ChatRole::Orchestrator { id } => {
            let mine = Some(id.as_str());
            let claims = item.orchestrator_id.as_ref().map(|o| o.as_deref() == mine);
            let current = match item.id.as_deref() {
                Some(item_id) => match rpc.orchestration().item(item_id) {
                    Some(current) => Some(current),
                    None => return Err(failed(format!("No board item {item_id}"))),
                },
                None => None,
            };
            let allowed = match &current {
                // Its own: kept its own.
                Some(current) if current.orchestrator_id.as_deref() == mine => {
                    claims != Some(false)
                }
                // Loose: only by claiming it.
                Some(current) if current.orchestrator_id.is_none() => claims == Some(true),
                Some(_) => false,
                // New: its own (the default).
                None => claims != Some(false),
            };
            if !allowed {
                return refuse();
            }
            if let Some(threads) = &item.threads {
                let known = current
                    .as_ref()
                    .map(|c| c.threads.clone())
                    .unwrap_or_default();
                let all_crew = threads.iter().all(|t| {
                    known.contains(t)
                        || rpc
                            .orchestration()
                            .crew_of(t)
                            .is_some_and(|m| m.orchestrator_id == *id)
                });
                if !all_crew {
                    return Err(failed("An item's threads are its orchestrator's crew"));
                }
            }
            Ok(())
        }
        _ => Err(failed(
            "Only orchestrators and the Brain dump keep the board",
        )),
    }
}

/// What `chat_id`'s agent is doing, freshest first: this engine's own runs
/// (all there is for a chat hosted here), else its host's synced status row.
pub(crate) fn chat_status(rpc: &EngineRpc, chat_id: &str) -> SessionStatus {
    if let Some(session) = rpc
        .sessions_ref()
        .watch_sessions()
        .borrow()
        .iter()
        .find(|s| s.chat_id == chat_id)
    {
        return session.status;
    }
    // Hosted here: this engine's runs are the truth; a stored row is what an
    // earlier run of this engine left (a stop, a restart), not a turn now.
    let here = rpc.orchestration().device_id();
    if rpc.workspace_host().chat(chat_id).ok().flatten().is_some_and(|c| c.device_id == here) {
        return SessionStatus::Idle;
    }
    rpc.workspace_host()
        .read_sessions()
        .unwrap_or_default()
        .into_iter()
        .find(|s| s.chat_id == chat_id)
        .map_or(SessionStatus::Idle, |s| s.status)
}

/// Send `text` to `chat_id` as a message from `from` (a chat; `None`: the
/// person, or the engine), running as the chat is set. A turn when it's
/// idle; when it's working, into that turn ([`When::Now`]) or after it
/// ([`When::Next`]); after the question when it waits on one.
pub(crate) fn deliver(
    rpc: &EngineRpc,
    chat_id: &str,
    text: &str,
    from: Option<&str>,
    when: When,
    injected: Option<zeron_doc::Injected>,
) -> Result<Delivered, RpcError> {
    deliver_with(rpc, chat_id, text, from, when, &[], Vec::new(), injected)
}

/// Send `text` as a `Run` to an idle `chat_id` ONLY if `allow` succeeds under
/// the chat's synchronous `enqueue_gate` (atomic against concurrent user prompt
/// enqueue). Returns `Ok(Some(Delivered::Run))` when admitted, `Ok(None)` when
/// skipped by `allow`.
pub(crate) fn deliver_if_idle(
    rpc: &EngineRpc,
    chat_id: &str,
    text: &str,
    injected: Option<zeron_doc::Injected>,
    allow: impl FnOnce(&std::sync::Arc<crate::doc_host::ChatDocHandle>) -> bool,
) -> Result<Option<Delivered>, RpcError> {
    let workspace = rpc.workspace_host();
    let chat = workspace
        .chat(chat_id)
        .map_err(engine_failed)?
        .ok_or_else(|| failed(format!("No chat {chat_id}")))?;
    let doc_host = rpc.doc_host_ref();
    let config = chat.config.clone();
    let cwd = chat
        .cwd
        .clone()
        .or_else(|| {
            chat.space_id
                .as_deref()
                .and_then(|id| workspace.space(id).ok().flatten())
                .map(|space| space.path)
        })
        .unwrap_or_else(|| "~".into());
    let request = zeron_proto::RunRequest {
        mcp: None,
        prompt: text.to_owned(),
        harness: Some(
            config
                .as_ref()
                .map_or_else(|| doc_host.default_harness(), |c| c.harness),
        ),
        model: config.as_ref().and_then(|c| c.model.clone()),
        reasoning: config.as_ref().and_then(|c| c.reasoning),
        model_options: config
            .as_ref()
            .map(|c| c.model_options.clone())
            .unwrap_or_default(),
        cwd,
        sandbox: config
            .as_ref()
            .map_or(SandboxLevel::WorkspaceWrite, |c| c.sandbox),
        auto_approve: false,
        access: config.as_ref().map(|c| c.access).unwrap_or_default(),
        plan: config.as_ref().is_some_and(|c| c.plan),
        code_mode: false,
        zeron_mcp_only: false,
        resume: None,
        attachments: Vec::new(),
        worktree: None,
        env: Default::default(),
        extra_mcp: Vec::new(),
        system_instructions: None,
        disable_native_subagents: false,
    };
    let kind = injected.as_ref().map(|i| i.kind.clone());
    let about = injected.as_ref().and_then(|i| i.item_id.clone());
    let admitted = doc_host
        .queue_command_if(
            chat_id,
            zeron_doc::SessionCommandPayload::Run {
                request,
                message_id: uuid::Uuid::new_v4().to_string(),
                injected,
            },
            allow,
        )
        .map_err(engine_failed)?;
    if admitted.is_none() {
        return Ok(None);
    }
    if kind.as_deref() != Some(zeron_doc::injected::RETRACTION) {
        rpc.work_sent_on(chat_id, about.as_deref(), Utc::now());
    }
    Ok(Some(Delivered::Run))
}

/// [`deliver`] with files: `attachments` as a chat send carries them (paths
/// on the chat's host, or `pending://` refs whose bytes `transfers` push
/// there), named after the words and given to the run.
pub(crate) fn deliver_with(
    rpc: &EngineRpc,
    chat_id: &str,
    text: &str,
    from: Option<&str>,
    when: When,
    attachments: &[String],
    transfers: Vec<crate::uploads::AttachmentTransfer>,
    // The engine's message this is (a crew ask, an answer…), for the
    // transcript: carried beside `text`, which the agent gets unchanged.
    injected: Option<zeron_doc::Injected>,
) -> Result<Delivered, RpcError> {
    let workspace = rpc.workspace_host();
    let chat = workspace
        .chat(chat_id)
        .map_err(engine_failed)?
        .ok_or_else(|| failed(format!("No chat {chat_id}")))?;
    let prompt = match from {
        Some(from) => {
            let sender = workspace.chat(from).ok().flatten();
            let short: String = from.chars().take(8).collect();
            let label = match sender
                .as_ref()
                .and_then(|c| c.title.as_deref())
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                Some(title) => format!("{title} ({short})"),
                None => short,
            };
            agent_messages::attributed(Some((from, &label)), chat_id, text, false)
        }
        None => text.to_owned(),
    };
    let status = chat_status(rpc, chat_id);
    let doc_host = rpc.doc_host_ref();
    // A thread of a card the person paused: an agent's message waits in its
    // held queue until they resume the card.
    let paused = from.is_some()
        && rpc.active_orchestration().is_some_and(|orch| super::board_checks::paused_thread(orch, chat_id));
    if paused {
        doc_host.hold_queue(chat_id);
    }
    // (A queued row keeps its files apart; a run and a steer name them.)
    let with_files = crate::doc_host::queued_message_prompt(&prompt, attachments);
    let queued = |doc_host: &crate::DocHost| {
        doc_host
            .queue_injected(chat_id, &prompt, attachments.to_vec(), true, transfers.clone(), injected.clone())
            .map(|_| Delivered::Queued)
            .map_err(engine_failed)
    };
    let kind = injected.as_ref().map(|i| i.kind.clone());
    let about = injected.as_ref().and_then(|i| i.item_id.clone());
    let delivered = match (status, when) {
        _ if paused => queued(doc_host),
        (SessionStatus::Working, When::Now) => doc_host
            .queue_command_with_transfers(
                chat_id,
                zeron_doc::SessionCommandPayload::Steer {
                    prompt: with_files.clone(),
                    message_id: Some(uuid::Uuid::new_v4().to_string()),
                    injected: injected.clone(),
                },
                transfers.clone(),
            )
            .map(|_| Delivered::Steer)
            .map_err(engine_failed),
        (SessionStatus::Working | SessionStatus::AwaitingInput, _) => queued(doc_host),
        (SessionStatus::Idle | SessionStatus::Errored, _) => {
            let config = chat.config.clone();
            // A project's chat with no folder of its own runs in the project's.
            let cwd = chat
                .cwd
                .clone()
                .or_else(|| {
                    chat.space_id
                        .as_deref()
                        .and_then(|id| workspace.space(id).ok().flatten())
                        .map(|space| space.path)
                })
                .unwrap_or_else(|| "~".into());
            let request = zeron_proto::RunRequest {
                mcp: None,
                prompt: with_files.clone(),
                harness: Some(
                    config
                        .as_ref()
                        .map_or_else(|| doc_host.default_harness(), |c| c.harness),
                ),
                model: config.as_ref().and_then(|c| c.model.clone()),
                reasoning: config.as_ref().and_then(|c| c.reasoning),
                model_options: config
                    .as_ref()
                    .map(|c| c.model_options.clone())
                    .unwrap_or_default(),
                cwd,
                sandbox: config
                    .as_ref()
                    .map_or(SandboxLevel::WorkspaceWrite, |c| c.sandbox),
                auto_approve: false,
                access: config.as_ref().map(|c| c.access).unwrap_or_default(),
                plan: config.as_ref().is_some_and(|c| c.plan),
                code_mode: false,
                zeron_mcp_only: false,
                resume: None,
                attachments: attachments.to_vec(),
                worktree: None,
                env: Default::default(),
                extra_mcp: Vec::new(),
                system_instructions: None,
                disable_native_subagents: false,
            };
            doc_host
                .queue_command_with_transfers(
                    chat_id,
                    zeron_doc::SessionCommandPayload::Run {
                        request,
                        message_id: uuid::Uuid::new_v4().to_string(),
                        injected,
                    },
                    transfers,
                )
                .map(|_| Delivered::Run)
                .map_err(engine_failed)
        }
    }?;
    // Work is on its way to a card's thread (a retraction isn't work; a
    // paused card's message waits in its held queue).
    if !paused && kind.as_deref() != Some(zeron_doc::injected::RETRACTION) {
        rpc.work_sent_on(chat_id, about.as_deref(), Utc::now());
    }
    Ok(delivered)
}

#[cfg(test)]
mod upsert_tests {
    use super::*;

    #[tokio::test]
    async fn an_agents_edit_is_held_to_the_board_rule_inside_its_write() {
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
        let rpc = core.rpc_service();
        let RpcReply::Value(v) = with_caller(
            Caller::Local,
            rpc.handle(methods::ORCHESTRATE, json!({"op":"createOrchestrator","name":"Ops","goal":"g","deviceId":"dev-remote"})),
        )
        .await
        .unwrap() else {
            panic!("expected value")
        };
        let o = v["id"].as_str().unwrap().to_owned();
        let mut card = super::super::derive::tests::item();
        card.id = "c-paused".into();
        card.orchestrator_id = Some(o.clone());
        card.threads = vec!["t1".into()];
        // Paused by the person after the agent's call was let through.
        card.paused_at = Some(Utc::now());
        core.workspace.write_orchestration(|doc| doc.upsert_work_item(&card));
        let who = Who::Agent { chat: o.clone(), role: ChatRole::Orchestrator { id: o.clone() } };
        let patch = WorkItemPatch { id: Some(card.id.clone()), threads: Some(Vec::new()), ..Default::default() };
        let refused = core.workspace.read_orchestration_with(|doc| authorize_upsert_in_doc(doc, &who, &patch)).unwrap_err();
        assert!(refused.to_string().contains("paused by the person"), "{refused}");
        let notes = WorkItemPatch { id: Some(card.id.clone()), detail: Some("notes".into()), ..Default::default() };
        assert!(core.workspace.read_orchestration_with(|doc| authorize_upsert_in_doc(doc, &who, &notes)).is_ok());
        core.shutdown().await;
    }
}
