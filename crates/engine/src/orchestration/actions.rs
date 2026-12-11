//! What a bot may use, enforced where its runs call connectors, and the
//! held actions: a call whose level is Asks you isn't made, it is kept for
//! the person.
//!
//! - **The gate** ([`Gate`], the engine's `ActionGate`): every connector
//!   call of a run whose chat is a bot's (the bot's own, or its crew's) is
//!   looked at with the bot's effective grants (`Grants::effective`: the
//!   account's defaults and its own, the stricter winning; a tool's
//!   read-only hint makes it a read; a turn carrying an outside event asks
//!   before any Allowed write). Off: refused. Allowed: made. Asks you: held.
//! - **Held**: the call is kept in the doc of the chat whose run made it
//!   (`held`, written by its host), an Approval ask shows what will be sent
//!   (its action head), and the run is told it waits, so the turn goes on.
//! - **Resolved** (`resolveAction`, the person's only, never from a Cloud
//!   session): their answer is written beside the call, from any device;
//!   the chat's host applies it once ([`apply_resolutions`]), checking again
//!   that it is still held and unexpired, the call unchanged, the grant
//!   still Asks you or Allowed, the connector unchanged and the bot not
//!   paused. Approve runs it with the host's own connectors; the result (or
//!   what the person said) goes back to the run's chat; the audit line (who,
//!   from which device, edited or not, what came of it) stays with the call.

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use zeron_proto::orchestration::{
    ActionHead, ActionState, ActionVerdict, Ask, AskKind, AskOrigin, AskState, CommKind, Grants, HeldAction, Level,
    Orchestrator, OrchestratorKind, Report, ReportState, Resolution, flow::FlowResult, grants::digest,
    prompt_text::one_line,
};
use zeron_rpc::{Caller, RpcError};

use super::Orchestration;
use super::comms::YOU;
use super::ops::{When, deliver};
use crate::rpc::EngineRpc;

/// How long a held action waits for the person.
const HELD_FOR: Duration = Duration::days(7);
/// The longest an argument's text is shown before it is cut.
const PREVIEW_MAX: usize = 400;

fn failed(message: impl Into<String>) -> RpcError {
    RpcError::Failed(message.into())
}

/// The engine's say on a run's connector calls.
pub(crate) struct Gate {
    orchestration: Orchestration,
}

impl Gate {
    pub(crate) fn new(orchestration: Orchestration) -> Self {
        Self { orchestration }
    }
}

impl zeron_mcp::ActionGate for Gate {
    fn gate(
        &self,
        chat_id: &str,
        server: &str,
        tool: &str,
        arguments: &Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = zeron_mcp::Gate> + Send>> {
        let (orchestration, chat, server, tool, args) =
            (self.orchestration.clone(), chat_id.to_owned(), server.to_owned(), tool.to_owned(), arguments.clone());
        Box::pin(async move { decide(&orchestration, &chat, &server, &tool, &args, None).await })
    }

    fn governs(&self, chat_id: &str) -> bool {
        governed(&self.orchestration, chat_id)
    }

    fn withholds(&self, chat_id: &str, server_id: &str) -> bool {
        match self.orchestration.rpc() {
            Some(rpc) => withholds(&rpc, chat_id, server_id),
            None => governed(&self.orchestration, chat_id),
        }
    }

    fn off(&self, chat_id: &str, server_id: &str, tool: &str, read_only: Option<bool>) -> bool {
        self.offs(chat_id, &[(server_id.to_owned(), tool.to_owned(), read_only)]).first().copied().unwrap_or(true)
    }

    fn offs(&self, chat_id: &str, tools: &[(String, String, Option<bool>)]) -> Vec<bool> {
        match self.orchestration.rpc() {
            Some(rpc) => offs(&rpc, chat_id, tools),
            None => vec![governed(&self.orchestration, chat_id); tools.len()],
        }
    }

    fn tier(&self, chat_id: &str) -> u8 {
        tier(&self.orchestration, chat_id)
    }

    fn ceiling(&self, chat_id: &str, also: &[String]) -> Option<(zeron_proto::SandboxLevel, zeron_proto::AccessMode)> {
        ceiling(&self.orchestration, chat_id, also)
    }
}

/// How far a turn is trusted, the weakest first: the strongest one met on
/// the way to a call is the call's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Taint {
    Person,
    Agent,
    External,
}

impl Taint {
    pub(crate) fn of(word: Option<&str>) -> Taint {
        match word {
            Some(zeron_doc::injected::EXTERNAL) => Taint::External,
            Some(zeron_doc::injected::AGENT) => Taint::Agent,
            _ => Taint::Person,
        }
    }

    pub(crate) fn word(self) -> &'static str {
        match self {
            Taint::Person => zeron_doc::injected::PERSON,
            Taint::Agent => zeron_doc::injected::AGENT,
            Taint::External => zeron_doc::injected::EXTERNAL,
        }
    }
}

/// What a turn's calls answer to: the bots whose grants judge them (the
/// chat's own first, the strictest of all of them winning), and the
/// strongest taint met on the way.
pub(crate) struct Governor {
    pub bots: Vec<Orchestrator>,
    pub taint: Taint,
}

impl Governor {
    /// The bot a held call is kept for: the chat's own, else the first that
    /// sent its turn.
    pub(crate) fn bot(&self) -> &Orchestrator {
        &self.bots[0]
    }

    /// The grants the turn is judged by: the account's defaults and every
    /// one of its bots', the stricter winning each time.
    pub(crate) fn grants(&self, defaults: &Grants) -> Grants {
        self.bots.iter().fold(Grants::effective(defaults, &Grants::default()), |acc, b| Grants::effective(&acc, &b.grants))
    }

    /// The ids of its bots, as a send of the turn carries them.
    pub(crate) fn ids(&self) -> Vec<String> {
        self.bots.iter().map(|b| b.id.clone()).collect()
    }

    /// Whether `bot` is one of its own.
    pub(crate) fn has(&self, bot: &str) -> bool {
        self.bots.iter().any(|b| b.id == bot)
    }
}

/// What can't be judged (a chain too long, a cycle, a bot that is gone) is
/// refused: why.
pub(crate) type Judged<T> = Result<T, String>;

/// The most chats walked to find a chat's bot.
const CHAIN_MAX: usize = 16;

/// The engine's stamps on `chat`'s current turn: as its run recorded them
/// when it started or was steered; a chat with no run since Zeron started,
/// those on the messages after its last answer (what its next turn starts
/// with).
pub(crate) fn stamps_of(rpc: &EngineRpc, chat: &str) -> Vec<zeron_doc::Injected> {
    if let Some(stamps) = rpc.sessions_ref().turn_stamps(chat) {
        return stamps;
    }
    let Ok(handle) = rpc.doc_host_ref().open(chat) else { return Vec::new() };
    let Ok(entries) = handle.doc().read_entries_shared() else { return Vec::new() };
    entries
        .iter()
        .rev()
        .take_while(|e| e.role == zeron_doc::MessageRole::User)
        .flat_map(|e| e.parts.iter())
        .filter_map(|p| match p {
            zeron_doc::MessagePart::Injected { injected, .. } => Some(injected.clone()),
            _ => None,
        })
        .collect()
}

/// The strongest taint of `stamps`.
fn taint_of(stamps: &[zeron_doc::Injected]) -> Taint {
    stamps.iter().map(|s| Taint::of(s.taint.as_deref())).max().unwrap_or(Taint::Person)
}

/// The taint of the flow run whose step `chat` works (a crew thread's card).
fn run_taint(orchestration: &Orchestration, chat: &str) -> Taint {
    let Some(card) = orchestration.crew_of(chat).and_then(|m| m.item_id).and_then(|i| orchestration.item(&i)) else {
        return Taint::Person;
    };
    let Some(step) = card.flow else { return Taint::Person };
    let run = orchestration.workspace().read_orchestration_with(|doc| doc.flow_run(&step.run));
    Taint::of(run.and_then(|r| r.taint).as_deref())
}

/// What `chat`'s current turn answers to: the bot it belongs to by what it
/// is ([`owner`]), and the bots its turn's messages were sent for (stamped
/// on them, or, on an older build's stamp, the bot of the chat that sent
/// it). With the strongest taint of its turn (a crew thread's: its bot's
/// turn's, and its flow run's too). `Ok(None)`: no bot's.
pub(crate) fn governor(rpc: &EngineRpc, chat: &str) -> Judged<Option<Governor>> {
    let orchestration = rpc.orchestration();
    let stamps = stamps_of(rpc, chat);
    let mut taint = taint_of(&stamps).max(run_taint(orchestration, chat));
    let mut ids: Vec<String> = Vec::new();
    if let Some(bot) = owner(rpc, chat)? {
        if let super::ChatRole::Crew { orchestrator_id, .. } = orchestration.role_of(chat) {
            taint = taint.max(taint_of(&stamps_of(rpc, &orchestrator_id)));
        }
        ids.push(bot.id);
    }
    for stamp in &stamps {
        if !stamp.bots.is_empty() {
            ids.extend(stamp.bots.iter().cloned());
        } else if matches!(stamp.kind.as_str(), zeron_doc::injected::BOT_MESSAGE | zeron_doc::injected::TRIGGER)
            && let Some(by) = stamp.by.as_deref().filter(|by| *by != YOU && *by != chat)
            && let Some(bot) = owner(rpc, by)?
        {
            ids.push(bot.id);
        }
    }
    let mut bots: Vec<Orchestrator> = Vec::new();
    for id in ids {
        if bots.iter().any(|b| b.id == id) {
            continue;
        }
        match orchestration.orchestrator(&id).filter(|o| o.kind == OrchestratorKind::Standard) {
            Some(bot) => bots.push(bot),
            None => return Err(format!("the bot this turn answers to ({id}) is gone")),
        }
    }
    Ok((!bots.is_empty()).then_some(Governor { bots, taint }))
}

/// The connectors the flow step a call is made for may use (`None`: all its
/// bot may): an action step's (`card`), a crew thread's card's, or the card
/// a bot's current turn was given (a bot step).
fn step_connectors(rpc: &EngineRpc, chat: &str, card: Option<&str>) -> Option<Vec<String>> {
    let orchestration = rpc.orchestration();
    let card = card
        .map(str::to_owned)
        .or_else(|| orchestration.crew_of(chat).and_then(|m| m.item_id))
        .or_else(|| turn_card(rpc, chat))?;
    let step = orchestration.item(&card)?.flow?;
    let run = orchestration.workspace().read_orchestration_with(|doc| doc.flow_run(&step.run))?;
    let node = run.flow.nodes.into_iter().find(|n| n.id == step.node)?;
    node.uses.map(|u| u.connectors)
}

/// The card `chat`'s current turn was given to work on (its engine stamp).
fn turn_card(rpc: &EngineRpc, chat: &str) -> Option<String> {
    stamps_of(rpc, chat).into_iter().rev().find(|s| s.kind == zeron_doc::injected::ON_CARD).and_then(|s| s.item_id)
}

/// The bot `chat` belongs to by what it is: its own row, its crew's
/// orchestrator, else its parent's (whatever its turn carries). A chain
/// longer than [`CHAIN_MAX`], or one that loops, can't be judged.
pub(crate) fn owner(rpc: &EngineRpc, chat: &str) -> Judged<Option<Orchestrator>> {
    let orchestration = rpc.orchestration();
    let mut at = chat.to_owned();
    let mut seen = std::collections::HashSet::new();
    loop {
        if !seen.insert(at.clone()) {
            return Err("its chats' parents loop".into());
        }
        if seen.len() > CHAIN_MAX {
            return Err(format!("it is more than {CHAIN_MAX} chats below the one it started from"));
        }
        if let Some(id) = orchestration.role_of(&at).orchestrator_id() {
            return Ok(orchestration.orchestrator(id).filter(|o| o.kind == OrchestratorKind::Standard));
        }
        match rpc.workspace_host().chat(&at).ok().flatten().and_then(|c| c.parent_chat_id) {
            Some(parent) => at = parent,
            None => return Ok(None),
        }
    }
}

/// Whether `chat` is a bot's (its calls are judged): without the engine's
/// services, by its own row only. What can't be judged is.
pub(crate) fn governed(orchestration: &Orchestration, chat: &str) -> bool {
    match orchestration.rpc() {
        Some(rpc) => !matches!(governor(&rpc, chat), Ok(None)),
        None => orchestration.role_of(chat).orchestrator_id().is_some(),
    }
}

/// How strictly `chat`'s turn is judged: 0 not at all, 1 by a bot's
/// grants, 2 with an outside event in it (or what can't be judged: a bot's
/// own chat, without the engine's services to read its turn, too).
pub(crate) fn tier(orchestration: &Orchestration, chat: &str) -> u8 {
    match orchestration.rpc().map(|rpc| governor(&rpc, chat)) {
        None => 2 * u8::from(governed(orchestration, chat)),
        Some(Ok(None)) => 0,
        Some(Ok(Some(g))) if g.taint < Taint::External => 1,
        Some(_) => 2,
    }
}

/// The most a run of `chat`'s turn may do: the strictest sandbox and access
/// of the chats of the bots it answers to (and of `also`), so a bot's turn
/// in another chat never runs with more than the bot itself has. What can't
/// be judged runs read-only, asking. `None`: no bot's.
pub(crate) fn ceiling(
    orchestration: &Orchestration,
    chat: &str,
    also: &[String],
) -> Option<(zeron_proto::SandboxLevel, zeron_proto::AccessMode)> {
    use zeron_proto::{AccessMode, SandboxLevel};
    let rpc = orchestration.rpc()?;
    let mut ids = match governor(&rpc, chat) {
        Ok(governor) => governor.map(|g| g.ids()).unwrap_or_default(),
        Err(_) => return Some((SandboxLevel::ReadOnly, AccessMode::Supervised)),
    };
    ids.extend(also.iter().cloned());
    ids.into_iter().fold(None, |most, id| {
        // (A bot whose chat isn't known here: every command asked.)
        let its = rpc.workspace_host().chat_config(&id).map_or((SandboxLevel::WorkspaceWrite, AccessMode::Supervised), |c| (c.sandbox, c.access));
        Some(match most {
            None => its,
            Some(most) => {
                let (sandbox, access, _) = zeron_proto::cap_access(most, its);
                (sandbox, access)
            }
        })
    })
}

/// A connector, by the id or name a run gave it, resolved as the pool
/// resolves it: its id, and its tool's read-only hint. `Err`: no such
/// connector here.
async fn connector(rpc: &EngineRpc, chat: &str, server: &str, tool: &str) -> Result<(String, Option<bool>), String> {
    let servers = rpc.mcp_servers().ok_or("this machine has no connectors")?;
    let pool = servers.pool();
    let id = pool.resolve_id(server)?;
    let scope = zeron_mcp::pool::SessionScope { chat_id: Some(chat.to_owned()), cwd: None, revocation: None };
    let read_only = zeron_mcp::ExternalMcpPool::list_tools(&*pool, &scope, Some(format!("id:{id}")), None, false)
        .await
        .ok()
        .and_then(|tools| tools.into_iter().find(|t| t.name == tool))
        .and_then(|t| t.read_only);
    Ok((id, read_only))
}

/// The level `governor`'s bots have for `tool` on connector `id`.
fn level_of(rpc: &EngineRpc, governor: &Governor, id: &str, tool: &str, read_only: Option<bool>, taint: Taint) -> Level {
    let defaults = rpc.orchestration().workspace().read_orchestration_with(|doc| doc.default_grants());
    governor.grants(&defaults).level(id, tool, read_only, taint == Taint::External)
}

/// The gate's say on `chat`'s call of `tool` on `server` (`card`: a flow's
/// action step's card, whose result the call ends). Grants apply whether
/// Orchestrators is on or off; whatever can't be judged is refused.
pub(crate) async fn decide(
    orchestration: &Orchestration,
    chat: &str,
    server: &str,
    tool: &str,
    args: &Value,
    card: Option<&str>,
) -> zeron_mcp::Gate {
    match orchestration.rpc() {
        Some(rpc) => decide_on(&rpc, chat, server, tool, args, card, Taint::Person).await,
        None if governed(orchestration, chat) => zeron_mcp::Gate::Refuse("Zeron is stopping: a bot's calls wait for it".into()),
        None => zeron_mcp::Gate::Go,
    }
}

/// [`decide`], on `rpc`; `taint`: the run's, when the call is a flow's.
pub(crate) async fn decide_on(
    rpc: &EngineRpc,
    chat: &str,
    server: &str,
    tool: &str,
    args: &Value,
    card: Option<&str>,
    taint: Taint,
) -> zeron_mcp::Gate {
    let governor = match governor(rpc, chat) {
        Ok(Some(governor)) => governor,
        Ok(None) => return zeron_mcp::Gate::Go,
        Err(why) => return zeron_mcp::Gate::Refuse(format!("{tool}: refused, {why}")),
    };
    let (id, read_only) = match connector(rpc, chat, server, tool).await {
        Ok(found) => found,
        Err(why) => return zeron_mcp::Gate::Refuse(format!("{tool}: {why}")),
    };
    // A flow step that lists the connectors it may use uses only those.
    if let Some(uses) = step_connectors(rpc, chat, card)
        && !uses.iter().any(|c| *c == id)
    {
        return zeron_mcp::Gate::Refuse(format!("{tool}: this step may use only {}", uses.join(", ")));
    }
    match level_of(rpc, &governor, &id, tool, read_only, governor.taint.max(taint)) {
        Level::Allowed => zeron_mcp::Gate::Go,
        Level::Ask => match hold(rpc, chat, &governor, &id, tool, args, card, Utc::now()) {
            Ok(said) => zeron_mcp::Gate::Held(said),
            Err(error) => zeron_mcp::Gate::Refuse(format!("{tool} asks the person first, and couldn't be held: {error}")),
        },
        Level::Off | Level::Other => zeron_mcp::Gate::Refuse(format!("{tool} on {server} is off for {}", governor.bot().name)),
    }
}

/// How a plugin's own MCP server is named to the gate (`plugin:<id>`): a
/// name no connector's id can take.
pub(crate) const PLUGIN_PREFIX: &str = "plugin:";

/// Whether `chat` (a bot's) mustn't be handed connector `server_id` to call
/// directly: some level of it asks or is off, which only a gated route
/// keeps. A plugin's server (`plugin:<id>`) is handed only when the bot's
/// plugin grant for it is Allowed.
pub(crate) fn withholds(rpc: &EngineRpc, chat: &str, server_id: &str) -> bool {
    let governor = match governor(rpc, chat) {
        Ok(Some(governor)) => governor,
        Ok(None) => return false,
        Err(_) => return true,
    };
    let defaults = rpc.orchestration().workspace().read_orchestration_with(|doc| doc.default_grants());
    let grants = governor.grants(&defaults);
    if governor.taint == Taint::External {
        return true;
    }
    match server_id.strip_prefix(PLUGIN_PREFIX) {
        Some(plugin) => grants.plugins.get(plugin).copied() != Some(Level::Allowed),
        None => grants.restricts(server_id),
    }
}

/// Which of `tools` (connector id, tool, read-only hint) are off for
/// `chat` (a bot's): they aren't offered. One look at its turn for all.
pub(crate) fn offs(rpc: &EngineRpc, chat: &str, tools: &[(String, String, Option<bool>)]) -> Vec<bool> {
    let governor = match governor(rpc, chat) {
        Ok(Some(governor)) => governor,
        Ok(None) => return vec![false; tools.len()],
        Err(_) => return vec![true; tools.len()],
    };
    let defaults = rpc.orchestration().workspace().read_orchestration_with(|doc| doc.default_grants());
    let grants = governor.grants(&defaults);
    tools
        .iter()
        .map(|(id, tool, read_only)| {
            matches!(grants.level(id, tool, *read_only, governor.taint == Taint::External), Level::Off | Level::Other)
        })
        .collect()
}

/// Whether `bot`'s "Asks you" is enforced on this machine (its host), and
/// why not in plain words: a run of it (its own chat's, or a crew
/// thread's) may run a command that reaches the network without the person
/// approving it, so a program it runs could send past the gate (by its
/// access mode and harness: what the harness asks before running); or a
/// connector its grants restrict is a program on this machine, which a
/// shell could start directly.
pub(crate) fn enforcement(rpc: &EngineRpc, bot: &Orchestrator) -> (bool, Vec<String>) {
    let orchestration = rpc.orchestration();
    let mut reasons = Vec::new();
    let mut chats = vec![bot.id.clone()];
    chats.extend(
        orchestration.scan(|s| s.crew.iter().filter(|m| m.orchestrator_id == bot.id).map(|m| m.chat_id.clone()).collect::<Vec<_>>()),
    );
    for chat in &chats {
        if let Some(why) = rpc.workspace_host().chat_config(chat).and_then(|c| unasked_commands(c.harness, c.access))
            && !reasons.contains(&why)
        {
            reasons.push(why);
        }
    }
    let defaults = orchestration.workspace().read_orchestration_with(|doc| doc.default_grants());
    let grants = Grants::effective(&defaults, &bot.grants);
    if let Some(servers) = rpc.mcp_servers() {
        for view in servers.snapshot().servers {
            if !view.enforced && grants.restricts(&view.id) {
                reasons.push(format!("{} is a program on its machine: a shell could start it directly", view.name));
            }
        }
    }
    (reasons.is_empty(), reasons)
}

/// Why a run of `harness` in `access` may run a networked command without
/// the person approving it (`None`: every such command is asked first).
fn unasked_commands(harness: zeron_proto::HarnessId, access: zeron_proto::AccessMode) -> Option<String> {
    use zeron_proto::{AccessMode, HarnessId};
    let mode = match access {
        AccessMode::Supervised => return None,
        // (Claude asks before every shell command short of Auto.)
        AccessMode::AutoAcceptEdits if harness == HarnessId::ClaudeCode => return None,
        AccessMode::FullAccess => {
            return Some("In Full access its runs can run any command without asking you, one that reaches the network too".into());
        }
        AccessMode::Auto => "Auto",
        AccessMode::AutoAcceptEdits => "Accept edits",
    };
    Some(match harness {
        HarnessId::ClaudeCode => format!("With Claude in {mode}, its runs can run a networked command without asking you"),
        HarnessId::Codex => format!("With Codex in {mode}, its runs can run a networked command without asking you"),
        _ => format!("In {mode}, its runs may run a networked command without asking you"),
    })
}

/// Publish, for each bot hosted here, whether its approvals are enforced
/// (`botStates`): written when it changed.
pub(crate) fn publish_enforcement(rpc: &EngineRpc, now: DateTime<Utc>) {
    let orchestration = rpc.orchestration();
    let here = orchestration.device_id().to_owned();
    let bots: Vec<Orchestrator> =
        orchestration.scan(|s| s.orchestrators.iter().filter(|o| o.kind == OrchestratorKind::Standard && !o.archived).cloned().collect());
    for bot in bots.into_iter().filter(|b| hosted_here(rpc, &b.id)) {
        let (enforced, reasons) = enforcement(rpc, &bot);
        orchestration.workspace().write_orchestration(|doc| {
            let was = doc.bot_state(&bot.id);
            if was.as_ref().is_some_and(|w| w.enforced == enforced && w.reasons == reasons && w.device_id == here) {
                return;
            }
            doc.upsert_bot_state(&zeron_proto::orchestration::BotState {
                bot_id: bot.id.clone(),
                enforced,
                reasons,
                device_id: here.clone(),
                updated_at: now,
            });
        });
    }
}

/// `args` as the person is shown them: long texts cut.
fn preview(args: &Value) -> Value {
    match args {
        Value::String(s) if s.chars().count() > PREVIEW_MAX => Value::String(format!("{}…", s.chars().take(PREVIEW_MAX).collect::<String>())),
        Value::Array(items) => Value::Array(items.iter().map(preview).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), preview(v))).collect()),
        other => other.clone(),
    }
}

/// Keep `chat`'s call for the person: in its doc, and an Approval ask that
/// shows it. What the run is told.
#[allow(clippy::too_many_arguments)]
fn hold(
    rpc: &EngineRpc,
    chat: &str,
    governor: &Governor,
    server: &str,
    tool: &str,
    args: &Value,
    card: Option<&str>,
    now: DateTime<Utc>,
) -> Result<String, String> {
    let bot = governor.bot();
    let id = uuid::Uuid::new_v4().simple().to_string();
    let label = format!("{tool} on {server}");
    let held = HeldAction {
        id: id.clone(),
        ask_id: format!("held-{id}"),
        bot_id: bot.id.clone(),
        bots: governor.bots[1..].iter().map(|b| b.id.clone()).collect(),
        taint: (governor.taint != Taint::Person).then(|| governor.taint.word().to_owned()),
        hops: Some(super::wake::hops_of(rpc, chat)).filter(|h| *h > 0),
        card_id: card.map(str::to_owned),
        server: server.to_owned(),
        tool: tool.to_owned(),
        args: args.clone(),
        digest: digest(server, tool, args),
        connector: connector_mark(rpc, server),
        state: ActionState::Held,
        held_at: now,
        expires_at: now + HELD_FOR,
        resolution: None,
        outcome: None,
    };
    let handle = rpc.doc_host_ref().open(chat).map_err(|e| e.to_string())?;
    keep_digest(rpc, &id, Some(&held.digest))?;
    handle.doc().put_held_action(&held).map_err(|e| e.to_string())?;
    let ask = Ask {
        id: held.ask_id.clone(),
        from_chat: chat.to_owned(),
        orchestrator_id: Some(bot.id.clone()),
        item_id: card.map(str::to_owned),
        kind: AskKind::Approval,
        question: format!("Approve {label}?"),
        options: Vec::new(),
        urgent: false,
        state: AskState::Open,
        answer: None,
        created_at: now,
        answered_at: None,
        dump_id: None,
        route_id: None,
        quiet: false,
        origin: AskOrigin::Tool,
        turn_id: None,
        updated_at: None,
        escalated_at: None,
        answered_via: None,
        images: Vec::new(),
        recommendation: None,
        links: Vec::new(),
        context: None,
        deferred_until: None,
        action: Some(ActionHead {
            id: id.clone(),
            label: label.clone(),
            server: server.to_owned(),
            tool: tool.to_owned(),
            args_preview: preview(args),
            truncated: preview(args) != *args,
            exec_on: rpc.orchestration().device_id().to_owned(),
            expires_at: held.expires_at,
            digest: held.digest.clone(),
            state: ActionState::Held,
            outcome: None,
        }),
        proposal: None,
    };
    let orchestration = rpc.orchestration();
    orchestration.workspace().write_orchestration(|doc| doc.upsert_ask(&ask));
    orchestration.comms().say(CommKind::Ask, chat, YOU, &ask.question);
    Ok(format!(
        "Held for the person's approval: {label} (action {id}). It isn't sent until they approve it, and its result comes back to you then. Carry on with what doesn't depend on it, or end your turn."
    ))
}

/// What a connector is now (its configuration's revision): a call held
/// under another isn't run.
fn connector_mark(rpc: &EngineRpc, server: &str) -> String {
    rpc.mcp_servers().and_then(|m| m.config_revision(server)).map(|r| r.to_string()).unwrap_or_default()
}

/// Whether `chat` is hosted here: its row names this device. A chat with no
/// row (gone, or not yet synced) is hosted nowhere.
pub(crate) fn hosted_here(rpc: &EngineRpc, chat: &str) -> bool {
    let here = rpc.orchestration().device_id();
    rpc.workspace_host().chat(chat).ok().flatten().is_some_and(|row| row.device_id == here)
}

/// The device that hosts `chat`, by its row.
fn host_of(rpc: &EngineRpc, chat: &str) -> Option<String> {
    rpc.workspace_host().chat(chat).ok().flatten().map(|row| row.device_id)
}

/// Who is asking, when it is the person: this machine's own window, or one
/// of their devices over the engine's authenticated link to it (never an
/// agent, never a Cloud machine). The device.
fn person_caller(rpc: &EngineRpc, what: &str) -> Result<String, RpcError> {
    let device = match zeron_rpc::caller() {
        Caller::Local => rpc.orchestration().device_id().to_owned(),
        Caller::Peer { device: Some(device) } => device,
        _ => return Err(failed(format!("Only the person {what}"))),
    };
    if !person_device(rpc, &device) {
        return Err(failed(format!("Only the person {what}, and never from a Cloud machine")));
    }
    Ok(device)
}

impl EngineRpc {
    /// `resolveAction`: the person's answer to a held action, made by its
    /// chat's host. Asked anywhere else, this device passes it to the host
    /// over the engine's authenticated link (which says which device asks);
    /// what merely arrives in the synced doc is never an answer. Never an
    /// agent's, never from a Cloud machine.
    pub(crate) async fn resolve_action(
        &self,
        ask_id: &str,
        action_id: &str,
        seen: &str,
        verdict: ActionVerdict,
        args: Option<Value>,
        now: DateTime<Utc>,
    ) -> Result<Value, RpcError> {
        let device = person_caller(self, "approves a held action")?;
        let orchestration = self.orchestration();
        if !orchestration.is_on() {
            return Err(failed("Orchestrators is off: turn it on to answer a bot's held action"));
        }
        let ask = orchestration
            .workspace()
            .read_orchestration_with(|doc| doc.ask(ask_id))
            .ok_or_else(|| failed(format!("No ask {ask_id}")))?;
        let head = ask.action.as_ref().filter(|a| a.id == action_id).ok_or_else(|| failed("No such held action"))?;
        if head.state != ActionState::Held || ask.state != AskState::Open {
            return Err(failed("It isn't held any more"));
        }
        if head.digest != seen {
            return Err(failed("It changed since you saw it: look again"));
        }
        if head.expires_at <= now {
            return Err(failed("It expired"));
        }
        if let (ActionVerdict::Approve, Some(edited)) = (&verdict, &args)
            && !edited.is_object()
        {
            return Err(RpcError::BadParams("Edited arguments are an object".into()));
        }
        if !hosted_here(self, &ask.from_chat) {
            let host = host_of(self, &ask.from_chat).ok_or_else(|| failed("Its chat is gone"))?;
            // (Passed on for this device's own window only: what a peer
            // asked of this one is answered by the host, asked there.)
            if !matches!(zeron_rpc::caller(), Caller::Local) {
                return Err(failed("Approve it from your own device: this one doesn't host its bot"));
            }
            let op =
                json!({ "op": "resolveAction", "askId": ask_id, "actionId": action_id, "digest": seen, "verdict": verdict, "args": args });
            return self.on_host(&host, op).await;
        }
        let resolution = Resolution { ask_id: ask_id.to_owned(), seen: seen.to_owned(), verdict, args, by_device: device, at: now };
        let chat = ask.from_chat.clone();
        match claim(self, &chat, action_id, now, Some(resolution)) {
            Claimed::Nothing(why) => Err(failed(why)),
            claimed => {
                // (Carried out to its end even if Orchestrators goes off
                // meanwhile: a call half made isn't cut.)
                let Some(rpc) = orchestration.rpc() else {
                    unclaim(self, &chat, action_id);
                    return Err(failed("Zeron is stopping: answer it again in a moment"));
                };
                let (task_chat, task_rpc) = (chat.clone(), rpc.clone());
                if !orchestration.spawn_cleanup(async move { carry_out(&task_rpc, &task_chat, claimed).await }) {
                    unclaim(self, &chat, action_id);
                    return Err(failed("Zeron is stopping: answer it again in a moment"));
                }
                Ok(json!({ "id": action_id }))
            }
        }
    }

    /// `askAgain`: an expired held action held again, as it was, for the
    /// person to answer anew. Made by its chat's host, as an answer is.
    pub(crate) async fn ask_action_again(&self, ask_id: &str, action_id: &str, now: DateTime<Utc>) -> Result<Value, RpcError> {
        person_caller(self, "asks for a held action again")?;
        let orchestration = self.orchestration();
        let ask = orchestration
            .workspace()
            .read_orchestration_with(|doc| doc.ask(ask_id))
            .filter(|a| a.action.as_ref().is_some_and(|h| h.id == action_id))
            .ok_or_else(|| failed("No such held action"))?;
        if !hosted_here(self, &ask.from_chat) {
            let host = host_of(self, &ask.from_chat).ok_or_else(|| failed("Its chat is gone"))?;
            if !matches!(zeron_rpc::caller(), Caller::Local) {
                return Err(failed("Ask it again from your own device"));
            }
            return self.on_host(&host, json!({ "op": "askAgain", "askId": ask_id, "actionId": action_id })).await;
        }
        let handle = self.doc_host_ref().open(&ask.from_chat).map_err(|e| failed(e.to_string()))?;
        let action = handle.doc().held_action(action_id).ok_or_else(|| failed("Its call isn't on this device"))?;
        if action.state != ActionState::Expired {
            return Err(failed("Only an expired action is asked again"));
        }
        if handle.doc().held_actions().iter().any(|a| a.state == ActionState::Held && a.digest == action.digest) {
            return Err(failed("It is asked again already: answer that one"));
        }
        let governor = bots_of(self, &action).map_err(failed)?;
        let said = hold(self, &ask.from_chat, &governor, &action.server, &action.tool, &action.args, action.card_id.as_deref(), now)
            .map_err(failed)?;
        let id = said.split("(action ").nth(1).and_then(|s| s.split(')').next()).unwrap_or_default().to_owned();
        Ok(json!({ "id": id, "askId": format!("held-{id}") }))
    }

    /// `op` made by `host` (an Orchestrate op), over the engine's
    /// authenticated link to it.
    async fn on_host(&self, host: &str, op: Value) -> Result<Value, RpcError> {
        let reply = self.forward(host, zeron_rpc::methods::ORCHESTRATE, op).await.map_err(|error| {
            let said = error.to_string();
            if said.contains("unknown variant") || said.contains("Unknown method") || said.contains("unknown op") {
                failed("The machine that runs this bot has an older Zeron: update it to answer there")
            } else {
                failed(format!("The machine that runs this bot can't be reached now ({said}): try again when it is on"))
            }
        })?;
        match reply {
            zeron_rpc::RpcReply::Value(value) => Ok(value),
            _ => Err(failed("The machine that runs this bot answered oddly")),
        }
    }

    /// `heldArgs`: a held action's whole arguments, for the person to read
    /// before approving what its preview cut, with the digest a
    /// `resolveAction` of it carries (the same as its ask head's).
    pub(crate) fn held_args(&self, ask_id: &str, action_id: &str) -> Result<Value, RpcError> {
        let ask = self
            .orchestration()
            .workspace()
            .read_orchestration_with(|doc| doc.ask(ask_id))
            .filter(|a| a.action.as_ref().is_some_and(|h| h.id == action_id))
            .ok_or_else(|| failed("No such held action"))?;
        let handle = self.doc_host_ref().open(&ask.from_chat).map_err(|e| failed(e.to_string()))?;
        let held = handle
            .doc()
            .held_action(action_id)
            .filter(|h| h.ask_id == ask_id)
            .ok_or_else(|| failed("Its call hasn't reached this device yet: try again in a moment"))?;
        Ok(json!({ "args": held.args, "digest": held.digest }))
    }

    /// `setGrants`: a bot's grants, or the account's defaults.
    pub(crate) fn set_grants(&self, bot: Option<&str>, grants: Grants, now: DateTime<Utc>) -> Result<Value, RpcError> {
        self.orchestration().workspace().write_orchestration(|doc| -> Result<(), RpcError> {
            match bot {
                None => doc.set_default_grants(&grants),
                Some(id) => {
                    let mut row = doc
                        .orchestrator(id)
                        .filter(|o| o.kind == OrchestratorKind::Standard)
                        .ok_or_else(|| failed(format!("No bot {id}")))?;
                    row.grants = grants;
                    row.updated_at = now;
                    doc.upsert_orchestrator(&row);
                }
            }
            Ok(())
        })?;
        Ok(json!({}))
    }
}

/// Whether `device` is one of the person's own: this one, or a device row
/// that isn't a Cloud machine (by its id, platform or capabilities, as the
/// engine tells Cloud devices everywhere). An unknown device isn't.
pub(crate) fn person_device(rpc: &EngineRpc, device: &str) -> bool {
    let here = rpc.orchestration().device_id();
    let rows = rpc.workspace_host().read_devices().unwrap_or_default();
    let row = rows.iter().find(|d| d.id == device);
    let cloud = |d: &zeron_proto::Device| {
        zeron_proto::is_cloud_device(&d.id, &d.platform)
            || d.capabilities.iter().any(|c| c == zeron_proto::CLOUD_SESSION_CAPABILITY || c == zeron_proto::CLOUD_ACCOUNT_CAPABILITY)
    };
    if zeron_proto::is_cloud_device(device, "") || row.is_some_and(cloud) {
        return false;
    }
    // (This machine: the person's, unless it is a Cloud machine itself.)
    if device == here {
        return !zeron_proto::is_cloud_device(here, "") && !rows.iter().any(|d| d.id == here && cloud(d));
    }
    row.is_some()
}

/// The bots `action` was held for, as they are now: what judges it again.
fn bots_of(rpc: &EngineRpc, action: &HeldAction) -> Result<Governor, String> {
    let orchestration = rpc.orchestration();
    let mut bots = Vec::new();
    for id in std::iter::once(&action.bot_id).chain(&action.bots) {
        match orchestration.orchestrator(id).filter(|o| o.kind == OrchestratorKind::Standard && !o.archived) {
            Some(bot) => bots.push(bot),
            None => return Err("Its bot is gone".into()),
        }
    }
    Ok(Governor { bots, taint: Taint::of(action.taint.as_deref()) })
}

/// Held actions are claimed one at a time: a claim reads and writes the
/// held call with nothing awaited between.
static CLAIMS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The held actions this process is running now (a Running one that isn't
/// was cut off).
fn running() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static RUNNING: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

/// The digests of the calls held here, as this host made them when it held
/// them: kept by the host itself (never in the synced doc), what an approval
/// is checked against. `None` removes one.
fn keep_digest(rpc: &EngineRpc, id: &str, digest: Option<&str>) -> Result<(), String> {
    static KEPT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = rpc.data_dir().join(KEPT_FILE);
    let mut kept = kept_digests(rpc);
    match digest {
        Some(digest) => kept.insert(id.to_owned(), digest.to_owned()),
        None => kept.remove(id),
    };
    let text = serde_json::to_vec(&kept).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &path)).map_err(|e| format!("Its digest couldn't be kept: {e}"))
}

/// Where the host keeps the digests of the calls it holds.
const KEPT_FILE: &str = "held-digests.json";

/// The digests this host kept (see [`keep_digest`]).
fn kept_digests(rpc: &EngineRpc) -> std::collections::HashMap<String, String> {
    std::fs::read(rpc.data_dir().join(KEPT_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// A claim given back (what it claimed wasn't carried out): held again.
fn unclaim(rpc: &EngineRpc, chat: &str, id: &str) {
    let _one = CLAIMS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Ok(handle) = rpc.doc_host_ref().open(chat)
        && let Some(mut action) = handle.doc().held_action(id)
    {
        action.state = ActionState::Held;
        action.resolution = None;
        let _ = handle.doc().put_held_action(&action);
    }
    running().lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(id);
}

/// What a claim found to do.
enum Claimed {
    /// Nothing (yet): why.
    Nothing(String),
    /// Run it: claimed Running, the person's answer with it.
    Run(HeldAction, Resolution),
    /// Close it as it is (expired, refused, sent back, dismissed).
    Close(HeldAction, ActionState, String, Option<Resolution>),
}

/// Claim held action `id` of `chat` (its host's) with the person's answer
/// (`None`: the host's own look, which only expires it): every check that
/// needs nothing awaited, and Held → Running for an approval, in one step,
/// so it is applied once whoever gets here first; a close is written in the
/// same step, so nothing answers it after. The answer is the one given to
/// the host, never one read from the doc, and an approval runs only the call
/// whose digest the host kept when it held it.
fn claim(rpc: &EngineRpc, chat: &str, id: &str, now: DateTime<Utc>, answer: Option<Resolution>) -> Claimed {
    let _one = CLAIMS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let nothing = |why: &str| Claimed::Nothing(why.to_owned());
    let Ok(handle) = rpc.doc_host_ref().open(chat) else { return nothing("Its chat isn't open here") };
    let Some(mut action) = handle.doc().held_action(id) else {
        return nothing("Its call hasn't reached this device yet: try again in a moment");
    };
    if action.state != ActionState::Held {
        return nothing("It was answered already");
    }
    let close = |mut action: HeldAction, state, why: &str, r: Option<Resolution>| {
        action.state = state;
        action.resolution = r.clone();
        match handle.doc().put_held_action(&action) {
            Ok(()) => Claimed::Close(action, state, why.to_owned(), r),
            Err(error) => Claimed::Nothing(error.to_string()),
        }
    };
    let Some(resolution) = answer else {
        return if action.expires_at <= now {
            close(action, ActionState::Expired, "It expired before it was approved", None)
        } else {
            nothing("It waits for the person")
        };
    };
    let bots = bots_of(rpc, &action);
    let why = if action.expires_at <= now {
        Some((ActionState::Expired, "It expired before it was approved"))
    } else if resolution.ask_id != action.ask_id || resolution.seen != digest(&action.server, &action.tool, &action.args) {
        return nothing("It changed since you saw it: look again");
    } else if resolution.verdict == ActionVerdict::Approve && !kept_digests(rpc).contains_key(&action.id) {
        return nothing("It can't be checked on this device: dismiss it and let the bot ask again");
    } else if resolution.verdict == ActionVerdict::Approve && kept_digests(rpc).get(&action.id) != Some(&resolution.seen) {
        Some((ActionState::Refused, "It isn't the call that was held: it was changed after"))
    } else if !person_device(rpc, &resolution.by_device) {
        Some((ActionState::Refused, "It wasn't approved from one of the person's own devices"))
    } else if !bots.as_ref().is_ok_and(|g| g.bots.iter().all(|b| !b.paused)) {
        Some((ActionState::Refused, "Its bot is paused"))
    } else if connector_mark(rpc, &action.server) != action.connector {
        Some((ActionState::Refused, "Its connector changed since it was held"))
    } else {
        None
    };
    if let Some((state, why)) = why {
        return close(action, state, why, Some(resolution));
    }
    match &resolution.verdict {
        ActionVerdict::Approve => {
            action.state = ActionState::Running;
            action.resolution = Some(resolution.clone());
            if let Err(error) = handle.doc().put_held_action(&action) {
                return nothing(&error.to_string());
            }
            running().lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(action.id.clone());
            Claimed::Run(action, resolution)
        }
        ActionVerdict::SendBack { words } => close(action, ActionState::Refused, &format!("Sent back: {}", words.trim()), Some(resolution)),
        ActionVerdict::Dismiss => close(action, ActionState::Refused, "Dismissed: don't send it", Some(resolution)),
    }
}

/// The host's look at the held actions of chats hosted here (by their asks
/// that aren't closed for good): what expired is closed; what an older
/// build's answer closed the ask of is refused; what Zeron stopped in the
/// middle of is said as such; an ask left behind its call is brought up to
/// it. Run by the host's timer, and as it starts.
pub(crate) async fn apply_resolutions(orchestration: &Orchestration, rpc: &EngineRpc, now: DateTime<Utc>) {
    let heads: Vec<(String, String, AskState)> = orchestration.scan(|s| {
        s.asks
            .iter()
            .filter_map(|a| {
                let head = a.action.as_ref().filter(|h| matches!(h.state, ActionState::Held | ActionState::Running))?;
                Some((a.from_chat.clone(), head.id.clone(), a.state))
            })
            .collect()
    });
    for (chat, id, ask_state) in heads {
        if !hosted_here(rpc, &chat) {
            continue;
        }
        let Some(action) = rpc.doc_host_ref().open(&chat).ok().and_then(|h| h.doc().held_action(&id)) else { continue };
        match action.state {
            ActionState::Held if ask_state != AskState::Open => {
                // (An older build closed its ask with a plain answer: it
                // isn't run, and its chat is told.)
                let refused = {
                    let _one = CLAIMS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    rpc.doc_host_ref().open(&chat).ok().and_then(|handle| {
                        let mut action = handle.doc().held_action(&id).filter(|a| a.state == ActionState::Held)?;
                        action.state = ActionState::Refused;
                        handle.doc().put_held_action(&action).ok()?;
                        Some(action)
                    })
                };
                if let Some(mut action) = refused {
                    let why = "Its ask was closed without approving it";
                    finish(rpc, &chat, &mut action, ActionState::Refused, why, None, Some("Not approved")).await;
                }
            }
            ActionState::Held => {
                if let claimed @ Claimed::Close(..) = claim(rpc, &chat, &id, now, None) {
                    carry_out(rpc, &chat, claimed).await;
                }
            }
            ActionState::Running => {
                // (Looked at under the claims' lock: a call just claimed, or
                // just ended, isn't one Zeron stopped in.)
                let lost = {
                    let _one = CLAIMS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    let gone = !running().lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(&id);
                    rpc.doc_host_ref().open(&chat).ok().and_then(|h| h.doc().held_action(&id)).filter(|a| gone && a.state == ActionState::Running)
                };
                let Some(mut action) = lost else { continue };
                let resolution = action.resolution.clone();
                let why = "Zeron stopped while it ran: it may or may not have gone through. Check before approving it again";
                finish(rpc, &chat, &mut action, ActionState::Failed, why, resolution.as_ref(), Some("Approved, outcome unknown")).await;
            }
            // (Its call ended; its ask didn't hear.)
            _ => set_head(orchestration, &action, Some((&answer_for(&action, None), action.resolution.is_some())), now),
        }
    }
}

/// Carry out what a claim found: run the approved call (its grants checked
/// again, by its own bots), or close it.
async fn carry_out(rpc: &EngineRpc, chat: &str, claimed: Claimed) {
    let (mut action, resolution) = match claimed {
        Claimed::Nothing(_) => return,
        Claimed::Close(mut action, state, why, resolution) => {
            finish(rpc, chat, &mut action, state, &why, resolution.as_ref(), None).await;
            return;
        }
        Claimed::Run(action, resolution) => (action, resolution),
    };
    set_head(rpc.orchestration(), &action, None, Utc::now());
    if let Err(why) = judged_again(rpc, chat, &action).await {
        finish(rpc, chat, &mut action, ActionState::Refused, why, Some(&resolution), None).await;
        return;
    }
    let Some(servers) = rpc.mcp_servers() else {
        finish(rpc, chat, &mut action, ActionState::Failed, "This machine has no connectors", Some(&resolution), None).await;
        return;
    };
    let args = resolution.args.clone().unwrap_or_else(|| action.args.clone());
    let scope = zeron_mcp::pool::SessionScope { chat_id: Some(chat.to_owned()), cwd: None, revocation: None };
    let called = zeron_mcp::ExternalMcpPool::call_tool(&*servers.pool(), &scope, format!("id:{}", action.server), action.tool.clone(), args).await;
    let (state, said) = match called {
        Ok(result) => {
            let text: Vec<&str> = result.content.iter().filter_map(|c| c["text"].as_str()).collect();
            let text = if text.is_empty() { "Done".to_owned() } else { text.join("\n") };
            if result.is_error { (ActionState::Failed, text) } else { (ActionState::Done, text) }
        }
        Err(error) => (ActionState::Failed, error),
    };
    finish(rpc, chat, &mut action, state, &said, Some(&resolution), None).await;
}

/// Whether `action` may still run: by the grants of the bots it was held
/// for (not whoever governs its chat now), and, for a flow step, within
/// the connectors its step may use. `Err`: why not.
async fn judged_again(rpc: &EngineRpc, chat: &str, action: &HeldAction) -> Result<(), &'static str> {
    let governor = bots_of(rpc, action).map_err(|_| "Its bot is gone")?;
    let (id, read_only) =
        connector(rpc, chat, &format!("id:{}", action.server), &action.tool).await.map_err(|_| "Its connector is gone")?;
    let card = action.card_id.clone().or_else(|| rpc.orchestration().crew_of(chat).and_then(|m| m.item_id));
    if card.is_some()
        && let Some(uses) = step_connectors(rpc, chat, card.as_deref())
        && !uses.contains(&id)
    {
        return Err("Its step may not use this connector any more");
    }
    match level_of(rpc, &governor, &id, &action.tool, read_only, Taint::Person) {
        Level::Ask | Level::Allowed => Ok(()),
        _ => Err("It isn't allowed any more"),
    }
}

/// `action`'s ask head as it now stands.
fn set_head(orchestration: &Orchestration, action: &HeldAction, closed: Option<(&str, bool)>, now: DateTime<Utc>) {
    orchestration.workspace().write_orchestration(|doc| {
        let Some(mut ask) = doc.ask(&action.ask_id) else { return };
        if let Some(head) = ask.action.as_mut() {
            head.state = action.state;
            head.outcome = action.outcome.clone();
        }
        if let Some((answer, by_person)) = closed {
            ask.state = AskState::Answered;
            ask.answer = Some(answer.to_owned());
            ask.answered_at = Some(now);
            ask.answered_via = Some(if by_person {
                zeron_proto::orchestration::AnswerVia::Person
            } else {
                zeron_proto::orchestration::AnswerVia::Resolved
            });
        }
        doc.upsert_ask(&ask);
    });
}

/// How the answer to `action` reads, as it ended.
fn answer_for(action: &HeldAction, resolution: Option<&Resolution>) -> String {
    let resolution = resolution.or(action.resolution.as_ref());
    let edited = resolution.is_some_and(|r| r.args.is_some());
    match (resolution.map(|r| &r.verdict), action.state) {
        (Some(ActionVerdict::Approve), ActionState::Done) => {
            if edited {
                "Approved, edited"
            } else {
                "Approved"
            }
        }
        (Some(ActionVerdict::Approve), _) => "Approved, didn't go through",
        (Some(ActionVerdict::SendBack { .. }), _) => "Sent back",
        (Some(ActionVerdict::Dismiss), _) => "Dismissed",
        (None, ActionState::Expired) => "Expired",
        (None, _) => "Not approved",
    }
    .to_owned()
}

/// `action` ended `state`, with `said`: kept in its doc (the audit line),
/// its ask closed (`answer`: how it reads, when not as it ended), and the
/// run's chat told (a flow's step ended instead).
#[allow(clippy::too_many_arguments)]
async fn finish(
    rpc: &EngineRpc,
    chat: &str,
    action: &mut HeldAction,
    state: ActionState,
    said: &str,
    resolution: Option<&Resolution>,
    answer: Option<&str>,
) {
    let orchestration = rpc.orchestration();
    let now = Utc::now();
    action.state = state;
    action.outcome = Some(one_line(said, 400));
    if action.resolution.is_none() {
        action.resolution = resolution.cloned();
    }
    if let Ok(handle) = rpc.doc_host_ref().open(chat) {
        let _ = handle.doc().put_held_action(action);
        // (What ended a while ago is let go of: the chat keeps its newest.)
        let _ = handle.doc().prune_held(now, zeron_doc::PRUNE_AFTER_DAYS);
    }
    running().lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&action.id);
    if let Err(error) = keep_digest(rpc, &action.id, None) {
        tracing::warn!(%chat, %error, "held action: its kept digest wasn't let go of");
    }
    let answer = answer.map_or_else(|| answer_for(action, resolution), str::to_owned);
    set_head(orchestration, action, Some((&answer, resolution.is_some())), now);
    let label = format!("{} on {}", action.tool, action.server);
    orchestration.comms().say(CommKind::Answer, YOU, chat, &format!("{answer}: {label}"));
    // A flow's action step: its result ends the step.
    if let Some(card) = &action.card_id {
        let done = state == ActionState::Done;
        let report = Report {
            id: uuid::Uuid::new_v4().simple().to_string(),
            orchestrator_id: action.bot_id.clone(),
            from_chat: action.bot_id.clone(),
            item_id: Some(card.clone()),
            state: if done { ReportState::Done } else { ReportState::Failed },
            summary: one_line(said, 140),
            detail: said.to_owned(),
            links: Vec::new(),
            progress: None,
            at: now,
            result: done.then_some(FlowResult::Pass),
        };
        rpc.flow_on_report(&report);
        return;
    }
    let told = format!("[{answer}: {label} (action {})] {}", action.id, one_line(said, 2000));
    // (The turn it starts answers to the bots, and carries the taint and
    // hops, of the turn that held it.)
    let mut said = zeron_doc::Injected::approval(&action.ask_id, chat, &action.id);
    said.bots = std::iter::once(&action.bot_id).chain(&action.bots).cloned().collect();
    said.taint = action.taint.clone();
    said.hops = action.hops;
    if let Err(error) = deliver(rpc, chat, &told, None, When::Next, Some(said)) {
        tracing::warn!(%chat, %error, "held action: its result wasn't sent back");
    }
}
