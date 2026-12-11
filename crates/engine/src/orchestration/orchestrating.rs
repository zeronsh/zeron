//! Orchestrating chats, and what a chat's agent proposes.
//!
//! Any chat can start orchestrating (`orchestrateChat`): a crew and a board,
//! its own context kept, in the Control room. It stays a plain chat, not a
//! bot (its row's `bot: false`), and stands down (`standDown`, or by itself
//! when all its work is done) to a plain chat again: its crew released, its
//! open cards dropped, all of it kept. A bot orchestrates the same way and
//! stays a bot, its cards its own.
//!
//! A chat's agent proposes, as an ask of kind `proposal` in its
//! conversation, to orchestrate the chat or to create a bot. The person's
//! first option does it here; the second is the app's (it opens the limits,
//! or the New bot dialog) and leaves the ask open until the op the app then
//! sends closes it (`askId`); the third goes back to the agent as any answer.

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use zeron_proto::orchestration::{
    AnswerVia, Ask, AskState, CommKind, CrewPolicy, Mover, Orchestrator, OrchestratorKind, Place,
    Proposal, ReportState, StandDownMode, StandsDown, Trigger, TriggerThen, WorkState, flow,
    seed_hue,
};
use zeron_proto::{AccessMode, SessionStatus};
use zeron_rpc::RpcError;

use super::ChatRole;
use super::comms::YOU;
use super::ops::{NewOrchestrator, When, chat_status, deliver};
use crate::rpc::EngineRpc;

fn failed(message: impl Into<String>) -> RpcError {
    RpcError::Failed(message.into())
}

/// The note an orchestrating chat's dropped cards carry.
const STOOD_DOWN: &str = "Stood down: its chat went back to a normal chat";

/// What `orchestrateChat` sets; an absent field is left as it is.
#[derive(Default)]
pub(crate) struct Start {
    pub chat_id: String,
    pub name: Option<String>,
    pub crew: Option<CrewPolicy>,
    pub workflow: Option<flow::Workflow>,
    pub until_done: Option<bool>,
    pub ask_before: Option<Vec<String>>,
}

/// Which proposal an op answers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Proposed {
    Orchestrate,
    Bot,
}

impl Proposed {
    fn of(proposal: &Proposal) -> Option<Self> {
        match proposal {
            Proposal::Orchestrate { .. } => Some(Proposed::Orchestrate),
            Proposal::Bot { .. } => Some(Proposed::Bot),
            Proposal::Other => None,
        }
    }
}

/// Whether a crew thread of `chat` is at work (or waits on the person).
fn running(rpc: &EngineRpc, chat: &str) -> bool {
    matches!(
        chat_status(rpc, chat),
        SessionStatus::Working | SessionStatus::AwaitingInput
    )
}

/// Whether a card is still open: not closed, not Done or Dropped.
fn open(
    item: &zeron_proto::orchestration::WorkItem,
    card: Option<&zeron_proto::orchestration::BoardCard>,
) -> bool {
    !item.removed
        && match card {
            Some(row) => row.closed.is_none() && !matches!(row.place, Place::Done | Place::Dropped),
            None => !matches!(item.state, WorkState::Done | WorkState::Dropped),
        }
}

impl EngineRpc {
    /// `chat_id` starts orchestrating with `start`'s limits, or (already
    /// orchestrating) has them changed; a stand-down under way is called
    /// off. `ask_id`: the orchestrate proposal of that chat it answers.
    pub(crate) fn orchestrate_chat(
        &self,
        start: Start,
        ask_id: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<(), RpcError> {
        let chat_id = start.chat_id.as_str();
        if let Some(ask) = ask_id {
            self.open_proposal(ask, Proposed::Orchestrate, Some(chat_id))?;
        }
        let chat = self
            .workspace_host()
            .chat(chat_id)
            .map_err(|e| failed(e.to_string()))?
            .ok_or_else(|| failed(format!("No chat {chat_id}")))?;
        if chat.parent_chat_id.is_some() {
            return Err(failed("Only a top-level chat orchestrates"));
        }
        if zeron_proto::voice::is_orchestrator_chat(chat_id)
            || zeron_proto::orchestration::is_brain_dump_chat(chat_id)
        {
            return Err(failed("Zeron's own chats don't orchestrate"));
        }
        let ask_before = start.ask_before.map(|lines| {
            lines
                .iter()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        });
        self.orchestration()
            .workspace()
            .write_orchestration(|doc| -> Result<(), RpcError> {
                if doc.crew_member(chat_id).is_some_and(|m| !m.released) {
                    return Err(failed("That chat is in a crew: release it first"));
                }
                let mut row = match doc.orchestrator(chat_id) {
                    Some(row) if row.kind != OrchestratorKind::Standard => {
                        return Err(failed("Zeron's own chats don't orchestrate"));
                    }
                    Some(row) if row.bot && row.archived => {
                        return Err(failed("That bot is archived: unarchive it first"));
                    }
                    Some(row) => row,
                    None => new_row(chat_id, chat.title.as_deref(), now),
                };
                if !row.has_crew() {
                    row.crew = Some(start.crew.clone().unwrap_or_default());
                    row.crew_since = Some(now);
                    row.stands_down = None;
                    // (A chat that stood down was kept, archived, for its history.)
                    if !row.bot {
                        row.archived = false;
                    }
                } else if let Some(crew) = start.crew.clone() {
                    row.crew = Some(crew);
                }
                if let Some(name) = start
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                {
                    row.name = name.to_owned();
                }
                row.stands_down = match start.until_done {
                    Some(until) => until.then_some(StandsDown::WhenDone),
                    // (Asked again to orchestrate, it no longer stands down.)
                    None => row.stands_down.filter(|s| *s == StandsDown::WhenDone),
                };
                if let Some(lines) = ask_before.clone() {
                    row.ask_before = lines;
                }
                let flow_changed = start.workflow.is_some();
                if let Some(workflow) = start.workflow.clone() {
                    row.workflow = Some(workflow);
                }
                row.updated_at = now;
                doc.upsert_orchestrator(&row);
                if flow_changed {
                    super::flow::read_legacy(doc, &row, now);
                }
                Ok(())
            })?;
        if let Some(ask) = ask_id {
            self.accept_proposal(ask, "", now)?;
        }
        Ok(())
    }

    /// `standDown`: `now`, at once; `finish`, once the threads at work
    /// finish (at once when none is). Replies `{ id, done }`.
    pub(crate) fn stand_down(
        &self,
        id: &str,
        mode: StandDownMode,
        now: DateTime<Utc>,
    ) -> Result<Value, RpcError> {
        let row = self
            .orchestration()
            .orchestrator(id)
            .filter(|o| o.kind == OrchestratorKind::Standard && o.has_crew())
            .ok_or_else(|| failed(format!("{id} isn't orchestrating")))?;
        let busy = self.orchestration().scan(|s| {
            s.crew
                .iter()
                .filter(|m| m.orchestrator_id == id && !m.released)
                .map(|m| m.chat_id.clone())
                .collect::<Vec<_>>()
        });
        if mode == StandDownMode::Finish && busy.iter().any(|c| running(self, c)) {
            self.orchestration().workspace().write_orchestration(|doc| {
                if let Some(mut row) = doc.orchestrator(id) {
                    row.stands_down = Some(StandsDown::AfterCrew);
                    row.updated_at = now;
                    doc.upsert_orchestrator(&row);
                }
            });
            return Ok(json!({ "id": row.id, "done": false }));
        }
        self.take_crew(id, now)?;
        Ok(json!({ "id": row.id, "done": true }))
    }

    /// Its crew taken away: its threads released (kept for history,
    /// top-level chats again; one at work is stopped), its crew gone. An
    /// orchestrating chat is a plain chat again, its row archived and its
    /// open cards closed (but the ones waiting on the person): done when
    /// their thread said so, else dropped. A bot stays a bot, its cards its
    /// own. Refused while a flow with crew steps runs.
    pub(crate) fn take_crew(&self, id: &str, now: DateTime<Utc>) -> Result<(), RpcError> {
        use zeron_proto::orchestration::flow::RunState;
        let (released, cards) =
            self.orchestration()
                .workspace()
                .write_orchestration(|doc| -> Result<_, RpcError> {
                    let mut row = doc
                        .orchestrator(id)
                        .filter(|o| o.kind == OrchestratorKind::Standard)
                        .ok_or_else(|| failed(format!("No bot {id}")))?;
                    let live = |r: &flow::FlowRun| {
                        matches!(r.state, RunState::Running | RunState::Blocked)
                            && r.flow.nodes.iter().any(|n| n.kind.is_role())
                    };
                    let running = row.flow_run.as_ref().is_some_and(live)
                        || doc
                            .read_current_flow_runs()
                            .iter()
                            .any(|r| r.bot_id == id && live(r));
                    if running {
                        return Err(failed("A flow with crew steps is running: stop it first"));
                    }
                    let mut released = Vec::new();
                    for mut member in doc
                        .read_crew()
                        .into_iter()
                        .filter(|m| m.orchestrator_id == id && !m.released)
                    {
                        member.released = true;
                        doc.upsert_crew_member(&member);
                        doc.set_chat_parent(&member.chat_id, None)
                            .map_err(|e| failed(e.to_string()))?;
                        released.push(member.chat_id);
                    }
                    // (id, what its thread said when it said it was done.)
                    let mut cards: Vec<(String, Option<String>)> = Vec::new();
                    if !row.bot {
                        for item in doc
                            .read_work_items()
                            .into_iter()
                            .filter(|i| i.orchestrator_id.as_deref() == Some(id))
                        {
                            let card = doc.board_card(&item.id);
                            let waits_on_you = card.as_ref().is_some_and(|c| {
                                matches!(c.place, Place::NeedsYou | Place::Snoozed)
                            });
                            if open(&item, card.as_ref()) && !waits_on_you {
                                let said_done = card.as_ref().and_then(|c| {
                                    c.word.as_ref().filter(|w| {
                                        w.state == ReportState::Done
                                            && c.work_at.is_none_or(|sent| w.at >= sent)
                                    })
                                });
                                cards.push((item.id, said_done.map(|w| w.summary.clone())));
                            }
                        }
                        row.archived = true;
                    }
                    row.crew = None;
                    row.crew_since = None;
                    row.stands_down = None;
                    row.updated_at = now;
                    doc.upsert_orchestrator(&row);
                    Ok((released, cards))
                })?;
        // A thread at work stops: what it does now was the orchestrator's to
        // judge, and it is the person's chat again.
        for chat in released
            .iter()
            .filter(|c| chat_status(self, c) != SessionStatus::Idle)
        {
            self.doc_host_ref()
                .queue_command_with_transfers(
                    chat,
                    zeron_doc::SessionCommandPayload::Interrupt {},
                    Vec::new(),
                )
                .map_err(|e| failed(e.to_string()))?;
        }
        // Done by its thread's word, else dropped: kept either way.
        for (card, done) in cards {
            let dropped = done.is_none();
            let reason = done.unwrap_or_else(|| STOOD_DOWN.into());
            if let Err(error) =
                self.close_item(&super::ops::Who::Person, &card, Some(reason), dropped, now)
            {
                tracing::warn!(orchestrator = %id, %card, %error, "a card of a chat that stood down stayed open");
            }
        }
        Ok(())
    }

    /// `makeBot`: a plain chat, an orchestrating one (with its crew) or one
    /// that stood down becomes a bot, named as the chat is.
    pub(crate) fn make_bot(&self, chat_id: &str, now: DateTime<Utc>) -> Result<(), RpcError> {
        let chat = self
            .workspace_host()
            .chat(chat_id)
            .map_err(|e| failed(e.to_string()))?
            .ok_or_else(|| failed(format!("No chat {chat_id}")))?;
        if chat.parent_chat_id.is_some() {
            return Err(failed("Only a top-level chat becomes a bot"));
        }
        self.orchestration()
            .workspace()
            .write_orchestration(|doc| -> Result<(), RpcError> {
                if doc.crew_member(chat_id).is_some_and(|m| !m.released) {
                    return Err(failed("That chat is in a crew: release it first"));
                }
                let mut row = match doc.orchestrator(chat_id) {
                    Some(row) if row.bot || row.kind != OrchestratorKind::Standard => {
                        return Err(failed("That chat is already a bot"));
                    }
                    Some(mut row) => {
                        if row.stood_down() {
                            row.archived = false;
                        }
                        row
                    }
                    None => {
                        let mut row = new_row(chat_id, chat.title.as_deref(), now);
                        (row.crew, row.crew_since) = (None, None);
                        row
                    }
                };
                row.bot = true;
                if let Some(title) = chat
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                {
                    row.name = title.to_owned();
                } else if row.name == "Orchestrating chat" {
                    row.name = "Bot".into();
                }
                row.updated_at = now;
                doc.upsert_orchestrator(&row);
                Ok(())
            })
    }

    /// Stand down the orchestrators hosted here whose time has come: one
    /// finishing whose threads are done, one that stands down when done
    /// whose work all is. The ones stood down.
    pub(crate) fn stand_down_due(&self, now: DateTime<Utc>) -> Vec<String> {
        let here = self.orchestration().device_id().to_owned();
        // (Most ticks, none stands down by itself: only those are read.)
        let candidates: Vec<(Orchestrator, Vec<zeron_proto::orchestration::CrewMember>)> =
            self.orchestration().scan(|s| {
                s.orchestrators
                    .iter()
                    .filter(|o| {
                        o.kind == OrchestratorKind::Standard
                            && !o.archived
                            && o.has_crew()
                            && o.stands_down.is_some()
                    })
                    .map(|o| {
                        (
                            o.clone(),
                            s.crew
                                .iter()
                                .filter(|m| m.orchestrator_id == o.id)
                                .cloned()
                                .collect(),
                        )
                    })
                    .collect()
            });
        let mut done = Vec::new();
        for (o, crew) in candidates {
            let Some(when) = o.stands_down else { continue };
            // (Its host's to do, once.)
            let host = self.workspace_host().chat(&o.id).ok().flatten();
            if host.is_none_or(|c| c.device_id != here) {
                continue;
            }
            if crew
                .iter()
                .any(|m| !m.released && running(self, &m.chat_id))
            {
                continue;
            }
            let due = match when {
                StandsDown::AfterCrew => true,
                StandsDown::WhenDone => {
                    let since = o.crew_since.unwrap_or(o.created_at);
                    let worked = crew.iter().any(|m| m.joined_at >= since);
                    let open_cards = self.orchestration().scan(|s| {
                        s.items
                            .iter()
                            .filter(|i| i.orchestrator_id.as_deref() == Some(o.id.as_str()))
                            .any(|i| open(i, s.cards.iter().find(|c| c.id == i.id)))
                    });
                    worked && !open_cards && chat_status(self, &o.id) == SessionStatus::Idle
                }
                StandsDown::Other => false,
            };
            if !due {
                continue;
            }
            match self.take_crew(&o.id, now) {
                Ok(()) => {
                    let why = if when == StandsDown::AfterCrew {
                        "its threads finished"
                    } else {
                        "its work is done"
                    };
                    self.orchestration().comms().say(
                        CommKind::Message,
                        &o.id,
                        YOU,
                        &format!("Stood down: {why}"),
                    );
                    done.push(o.id.clone());
                }
                Err(error) => tracing::warn!(orchestrator = %o.id, %error, "it didn't stand down"),
            }
        }
        done
    }

    /// A proposal raised by `role`'s agent in `chat`, checked: one to
    /// orchestrate from a chat that doesn't (a plain chat, a bot without a
    /// crew), one for a bot from any chat but a crew thread.
    pub(crate) fn check_proposal(
        &self,
        chat: &str,
        role: &ChatRole,
        proposal: &Proposal,
    ) -> Result<(), RpcError> {
        let bad = |why: &str| Err(RpcError::BadParams(why.to_owned()));
        match proposal {
            Proposal::Orchestrate { threads, crew, .. } => {
                if threads.iter().all(|t| t.trim().is_empty()) {
                    return bad("Name the threads it would start");
                }
                if crew.max_running == Some(0) {
                    return bad("A crew runs at least one thread at a time");
                }
                let free = match role {
                    ChatRole::Plain => true,
                    ChatRole::Orchestrator { id } => self
                        .orchestration()
                        .orchestrator(id)
                        .is_some_and(|o| o.bot && !o.has_crew()),
                    _ => false,
                };
                let top = self
                    .workspace_host()
                    .chat(chat)
                    .ok()
                    .flatten()
                    .is_some_and(|c| c.parent_chat_id.is_none());
                if !free || !top {
                    return Err(failed(
                        "Only a top-level chat that isn't orchestrating proposes to",
                    ));
                }
            }
            Proposal::Bot {
                name,
                purpose,
                routines,
                ..
            } => {
                if name.trim().is_empty() || purpose.trim().is_empty() {
                    return bad("A bot proposal needs a name and a purpose");
                }
                if matches!(role, ChatRole::Crew { .. }) {
                    return Err(failed("A crew thread asks its orchestrator, not for a bot"));
                }
                for routine in routines {
                    super::wake::checked(routine_trigger("proposed", routine.clone(), Utc::now()))
                        .map_err(RpcError::BadParams)?;
                }
            }
            Proposal::Other => return bad("Unknown proposal"),
        }
        Ok(())
    }

    /// The person's answer to proposal `id`, when the engine takes it: its
    /// first option does it, its second leaves it open for the app. `None`:
    /// not a proposal, or an answer that goes to its agent as any does.
    pub(crate) fn answer_proposal(
        &self,
        id: &str,
        option: Option<usize>,
        now: DateTime<Utc>,
    ) -> Result<Option<Value>, RpcError> {
        let Some(ask) = self
            .orchestration()
            .workspace()
            .read_orchestration_with(|doc| doc.ask(id))
        else {
            return Ok(None);
        };
        let Some(proposal) = ask.proposal.clone().filter(|_| ask.state == AskState::Open) else {
            return Ok(None);
        };
        match option {
            Some(Proposal::ADJUST) => Ok(Some(json!({ "id": id, "open": true }))),
            Some(Proposal::ACCEPT) => match proposal {
                Proposal::Orchestrate {
                    crew,
                    ask_before,
                    until_done,
                    ..
                } => {
                    let start = Start {
                        chat_id: ask.from_chat.clone(),
                        crew: Some(crew),
                        until_done: Some(until_done),
                        ask_before: Some(ask_before),
                        ..Default::default()
                    };
                    self.orchestrate_chat(start, Some(id), now)?;
                    Ok(Some(json!({ "id": id })))
                }
                Proposal::Bot { .. } => {
                    let bot = self.create_proposed_bot(&ask, now)?;
                    Ok(Some(json!({ "id": id, "botId": bot })))
                }
                Proposal::Other => Ok(None),
            },
            _ => Ok(None),
        }
    }

    /// The bot a proposal describes, with its routines: where the proposal
    /// says, else where its chat runs. Its id; the proposal closed.
    fn create_proposed_bot(&self, ask: &Ask, now: DateTime<Utc>) -> Result<String, RpcError> {
        let Some(Proposal::Bot {
            name,
            purpose,
            routines,
            space_id,
            device_id,
            ..
        }) = ask.proposal.clone()
        else {
            return Err(failed("Not a bot proposal"));
        };
        let chat = self.workspace_host().chat(&ask.from_chat).ok().flatten();
        let (space_id, device_id) = match (space_id, device_id) {
            (None, None) => (
                chat.as_ref().and_then(|c| c.space_id.clone()),
                chat.map(|c| c.device_id),
            ),
            given => given,
        };
        let id = self.create_orchestrator_chat(NewOrchestrator {
            name,
            goal: purpose,
            rules: String::new(),
            crew_rules: String::new(),
            space_id,
            device_id,
            harness: None,
            model: None,
            access: AccessMode::Supervised,
            crew: None,
        })?;
        for routine in routines {
            self.put_trigger(routine_trigger(&id, routine, now), now)?;
        }
        self.accept_proposal(&ask.id, &format!("created, id {id}"), now)?;
        Ok(id)
    }

    /// Proposal `id`, open, of kind `want` (and of `chat`, when given), or
    /// why not: what an op answering it checks before it acts.
    pub(crate) fn open_proposal(
        &self,
        id: &str,
        want: Proposed,
        chat: Option<&str>,
    ) -> Result<Ask, RpcError> {
        let ask = self
            .orchestration()
            .workspace()
            .read_orchestration_with(|doc| doc.ask(id))
            .ok_or_else(|| failed(format!("No ask {id}")))?;
        if ask.proposal.as_ref().and_then(Proposed::of) != Some(want)
            || chat.is_some_and(|c| c != ask.from_chat)
        {
            return Err(failed("That ask isn't this proposal"));
        }
        if ask.state != AskState::Open {
            return Err(failed("That proposal was already answered or dismissed"));
        }
        Ok(ask)
    }

    /// Proposal `id` accepted by the person (its first option, `detail`
    /// added): closed, and its agent told as any answer is.
    pub(crate) fn accept_proposal(
        &self,
        id: &str,
        detail: &str,
        now: DateTime<Utc>,
    ) -> Result<(), RpcError> {
        use zeron_proto::orchestration::prompt_text::{answer_delivery, picked_answer};
        let ask = self.orchestration().workspace().write_orchestration(|doc| {
            let mut ask = doc.ask(id).filter(|a| a.state == AskState::Open)?;
            let label = ask
                .proposal
                .as_ref()
                .map(|p| p.options()[Proposal::ACCEPT].label.clone())
                .unwrap_or_default();
            ask.state = AskState::Answered;
            ask.answer = Some(picked_answer(Proposal::ACCEPT, &label, detail));
            ask.answered_at = Some(now);
            ask.answered_via = Some(AnswerVia::Person);
            doc.upsert_ask(&ask);
            Some(ask)
        });
        let Some(ask) = ask else { return Ok(()) };
        let answer = ask.answer.clone().unwrap_or_default();
        let said =
            zeron_doc::Injected::answer(&ask.id, &ask.from_chat, ask.turn_id.as_deref(), false);
        deliver(
            self,
            &ask.from_chat,
            &answer_delivery(&ask.question, &answer),
            None,
            When::Now,
            Some(said),
        )?;
        self.orchestration()
            .comms()
            .say(CommKind::Answer, YOU, &ask.from_chat, &answer);
        self.derive_asked(&ask, Mover::You, now);
        Ok(())
    }
}

/// A new orchestrating chat's row (not a bot), named `title`.
fn new_row(chat_id: &str, title: Option<&str>, now: DateTime<Utc>) -> Orchestrator {
    Orchestrator {
        id: chat_id.to_owned(),
        kind: OrchestratorKind::Standard,
        name: title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or("Orchestrating chat")
            .to_owned(),
        goal: String::new(),
        rules: String::new(),
        crew_rules: String::new(),
        notes: String::new(),
        hue: seed_hue(chat_id),
        face: None,
        crew: Some(CrewPolicy::default()),
        wake: None,
        grants: Default::default(),
        limits: Default::default(),
        paused: false,
        archived: false,
        created_at: now,
        updated_at: now,
        workflow: None,
        flow_run: None,
        bot: false,
        crew_since: Some(now),
        stands_down: None,
        ask_before: Vec::new(),
    }
}

/// A proposed routine as bot `bot`'s trigger: it wakes the bot with its
/// prompt.
fn routine_trigger(
    bot: &str,
    routine: zeron_proto::orchestration::Routine,
    now: DateTime<Utc>,
) -> Trigger {
    Trigger {
        id: String::new(),
        bot_id: bot.to_owned(),
        enabled: true,
        source: routine.source,
        gate: None,
        then: TriggerThen::Wake {
            prompt: routine.prompt,
        },
        archived: false,
        created_at: now,
        updated_at: now,
    }
}
