//!   zeron://settings/<page>         a page of Settings (`providers`,
//!                                   `general`…), as a reply may link it
//!
//! The scripts' calls (plan docs/plans/2026-11-29-transcript-file-links.md
//! §16.1, §16.3):
//!   links.resolve { ctx, candidates }
//!       what each link or inline code of a reply is and where it goes
//!       (§5.3): `{ [id] = Resolution }` — see `resolve`.
//!   links.open_chat { url }
//!       a chat's link opened, in this workspace only:
//!       "opened" | "other_workspace" | "unknown" | "not_ready".
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::future::Future;

use zeron_proto::links::{
    self as proto, cd, chat as chat_link, detect, web, Doc, LinkKind, LinkRef, ParseContext, Source,
};
use zgx_script::{ScriptHost, Shared, Value};

use crate::files::HostMeta;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Chat(String),
    /// A page of Settings by its id; empty for Settings as it was left.
    Settings(String),
}

/// The Settings page `zeron://settings/<page>[/…][?…][#…]` names: its first
/// segment, if that is an id (`providers`, `general`; letters, digits, `-`,
/// `_`), else empty. A page the app doesn't have shows Settings' first one.
fn settings_page(rest: &str) -> String {
    let page = rest.split(['/', '?', '#']).next().unwrap_or("");
    if !page.is_empty() && page.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
        page.to_ascii_lowercase()
    } else {
        String::new()
    }
}

pub fn parse(url: &str) -> Option<(Target, Option<String>)> {
    if let Some(target) = zeron_notify::link_target(url) {
        return Some(if target == zeron_notify::AGENT_UPDATES_TARGET {
            (Target::Settings("providers".into()), None)
        } else {
            (Target::Chat(target.to_owned()), None)
        });
    }
    if let Some(rest) = url.strip_prefix("zeron://settings/") {
        return Some((Target::Settings(settings_page(rest)), None));
    }
    let link = zeron_notify::links::parse_conversation_link(url).ok()?;
    Some((Target::Chat(link.chat_id), Some(link.workspace)))
}

thread_local! {
    static WINDOWS: RefCell<Vec<Shared>> = const { RefCell::new(Vec::new()) };
    static SEQ: Cell<u64> = const { Cell::new(0) };
    static LAST: RefCell<Value> = RefCell::new(Value::record([("seq", Value::from(0.0))]));
}

pub fn install(host: &ScriptHost) {
    install_calls(host);
    let last = LAST.with(|l| l.borrow().clone());
    WINDOWS.with(|w| w.borrow_mut().push(host.shared("app.link", last)));
}

pub fn open(url: &str) {
    let Some((target, workspace)) = parse(url) else {
        eprintln!("zeron-zgx: links: not a Zeron link: {url}");
        return;
    };
    let Some(workspace) = workspace else {
        tell(target);
        return;
    };
    crate::engine::get().spawn(async move {
        match go(target, Some(workspace)).await {
            Opened::Opened | Opened::Unknown => {}
            Opened::OtherWorkspace => eprintln!("zeron-zgx: links: this conversation link belongs to another workspace"),
            Opened::NotReady => eprintln!("zeron-zgx: links: the workspace isn't known yet; the link wasn't opened"),
        }
    });
}

/// What `links.open_chat` says happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opened {
    Opened,
    OtherWorkspace,
    /// Not a chat link (or one with no usable id).
    Unknown,
    /// The engine hasn't said which workspace is open yet.
    NotReady,
}

impl Opened {
    fn word(self) -> &'static str {
        match self {
            Opened::Opened => "opened",
            Opened::OtherWorkspace => "other_workspace",
            Opened::Unknown => "unknown",
            Opened::NotReady => "not_ready",
        }
    }
}

/// Whether a link naming `workspace` opens given the open workspace
/// (`current`, None while not known): a link with none goes where it is.
fn outcome(workspace: Option<&str>, current: Option<&str>) -> Opened {
    match (workspace, current) {
        (None, _) => Opened::Opened,
        (Some(workspace), Some(current)) if workspace == current => Opened::Opened,
        (Some(_), Some(_)) => Opened::OtherWorkspace,
        (Some(_), None) => Opened::NotReady,
    }
}

/// `target` told to the shell if `workspace` (when the link names one) is the
/// open one.
async fn go(target: Target, workspace: Option<String>) -> Opened {
    let current = match workspace {
        Some(_) => crate::sessions::current_locator().await,
        None => None,
    };
    let opened = outcome(workspace.as_deref(), current.as_deref());
    if opened == Opened::Opened {
        tell(target);
    }
    opened
}

/// The chat a link written in a reply names: `zeron-chat:<id>` and
/// `zeron://open/chat/<id>[?workspace=…]` (the id decoded, and no workspace
/// meaning this one), or else a banner's own link. Never settings.
fn chat_target(url: &str) -> Option<(Target, Option<String>)> {
    if let Some((id, workspace)) = chat_link::chat_id_of(url.trim()) {
        return Some((Target::Chat(id), workspace));
    }
    parse(url).filter(|(target, _)| matches!(target, Target::Chat(_)))
}

/// `links.open_chat`: the chat `url` names opened here, or why it wasn't.
async fn open_chat(url: &str) -> Opened {
    match chat_target(url) {
        Some((target, workspace)) => go(target, workspace).await,
        None => Opened::Unknown,
    }
}

/// Where `open_url` sends a URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UrlRoute {
    /// A web page or `mailto:`: the system's opener.
    Browser,
    /// `zeron://settings/…`, `zeron://notification/…`: inside the app.
    App,
    /// Not a link (credentials, whitespace, `\`, a broken `%`, `https:`,
    /// another scheme): never reaches the system's opener (plan §7b).
    Refused,
}

pub(crate) fn url_route(url: &str) -> UrlRoute {
    if !web::validate(url) {
        return UrlRoute::Refused;
    }
    match web::classify(url) {
        web::WebClass::Web | web::WebClass::Mail => UrlRoute::Browser,
        web::WebClass::ZeronRoute => UrlRoute::App,
        // Editor links go through the file pipeline, never to the OS.
        web::WebClass::EditorFile | web::WebClass::Unknown => UrlRoute::Refused,
    }
}

pub fn take_banner_clicks() {
    zeron_notify::on_click(|target| {
        activate();
        clicked(&target);
    });
}

fn clicked(target: &str) {
    open(&zeron_notify::link(target));
}

#[cfg(target_os = "macos")]
fn activate() {
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let app: *mut objc::runtime::Object = msg_send![class!(NSApplication), sharedApplication];
        if !app.is_null() {
            let _: () = msg_send![app, activateIgnoringOtherApps: true];
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn activate() {}

fn tell(target: Target) {
    let seq = SEQ.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    let mut fields = vec![("seq", Value::from(seq as f64))];
    match target {
        Target::Chat(id) => fields.push(("chat", Value::from(id.as_str()))),
        Target::Settings(page) => fields.push(("settings", Value::from(page.as_str()))),
    }
    let value = Value::record(fields);
    LAST.with(|l| *l.borrow_mut() = value.clone());
    WINDOWS.with(|w| {
        for shared in w.borrow().iter() {
            shared.set(value.clone());
        }
    });
}

// -- links.resolve (plan §5.3, §16.1) ------------------------------------------

/// The most candidates one call takes (§16.1).
const MAX_CANDIDATES: usize = 64;
/// The agent's directories tried for a bare path (§5.3 L4), newest first.
const MAX_AGENT_DIRS: usize = 4;

/// What a reply's links are resolved against (§5.1), as `links.resolve` gets
/// it.
#[derive(Debug, Clone)]
struct Ctx {
    root: Option<String>,
    base_dir: Option<String>,
    doc: Doc,
    /// Exec commands above the reply, oldest first.
    agent_cmds: Vec<String>,
    /// The owner's chat is on another device than this Mac.
    remote: bool,
}

#[derive(Debug, Clone)]
struct Candidate {
    id: String,
    text: String,
    source: Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    WorkspaceFile,
    WorkspaceDir,
    OutsideFile,
    RemoteOutside,
    Chat,
    Web,
    Missing,
    NotLink,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::WorkspaceFile => "workspace_file",
            Kind::WorkspaceDir => "workspace_dir",
            Kind::OutsideFile => "outside_file",
            Kind::RemoteOutside => "remote_outside",
            Kind::Chat => "chat",
            Kind::Web => "web",
            Kind::Missing => "missing",
            Kind::NotLink => "not_link",
        }
    }
}

/// How a target was found (§5.3's `how`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Literal,
    Stripped,
    AgentDir,
}

impl How {
    fn word(self) -> &'static str {
        match self {
            How::Literal => "literal",
            How::Stripped => "stripped",
            How::AgentDir => "agent_dir",
        }
    }
}

/// One link's answer (§16.1 `Resolution`; `ambiguous`/`pending` come with
/// the search step).
#[derive(Debug, Clone, PartialEq)]
struct Resolution {
    kind: Kind,
    /// `workspace_*`: from the root; `outside_*`: whole.
    path: Option<String>,
    line: Option<u32>,
    column: Option<u32>,
    end_line: Option<u32>,
    how: Option<How>,
    /// `chat`: the id and the workspace the link names.
    chat: Option<(String, Option<String>)>,
    /// `web`: the validated URL.
    url: Option<String>,
    loopback_port: Option<u16>,
}

impl Resolution {
    fn of(kind: Kind) -> Resolution {
        Resolution {
            kind,
            path: None,
            line: None,
            column: None,
            end_line: None,
            how: None,
            chat: None,
            url: None,
            loopback_port: None,
        }
    }

    fn not_link() -> Resolution {
        Resolution::of(Kind::NotLink)
    }

    fn at(mut self, link: &LinkRef) -> Resolution {
        self.line = link.line;
        self.column = link.column;
        self.end_line = link.end_line;
        self
    }

    fn to_value(&self) -> Value {
        let mut fields = vec![("kind", Value::from(self.kind.word()))];
        if let Some(path) = &self.path {
            fields.push(("path", Value::from(path.as_str())));
        }
        for (key, n) in [("line", self.line), ("column", self.column), ("end_line", self.end_line)] {
            if let Some(n) = n {
                fields.push((key, Value::Num(f64::from(n))));
            }
        }
        if let Some(how) = self.how {
            fields.push(("how", Value::from(how.word())));
        }
        if let Some((id, workspace)) = &self.chat {
            let mut chat = vec![("id", Value::from(id.as_str()))];
            if let Some(workspace) = workspace {
                chat.push(("workspace", Value::from(workspace.as_str())));
            }
            fields.push(("chat", Value::record(chat)));
        }
        if let Some(url) = &self.url {
            fields.push(("url", Value::from(url.as_str())));
        }
        if let Some(port) = self.loopback_port {
            fields.push(("loopback_port", Value::Num(f64::from(port))));
        }
        Value::record(fields)
    }
}

/// Where a place to look is, for the answer it gives.
#[derive(Debug, Clone, PartialEq)]
enum Spot {
    /// In the root, as this path from it ("" the root itself).
    Root(String),
    /// Outside it, by this whole path (an agent's directory elsewhere).
    Outside(String),
}

/// One place a link might be (an L1, L3 or L4 step).
#[derive(Debug, Clone)]
struct Try {
    /// None for a whole path written outside the root (L2): no step found it.
    how: Option<How>,
    spot: Spot,
    /// The whole path the metadata is asked for.
    whole: String,
}

/// A link waiting for the filesystem: its places to look, in order.
#[derive(Debug, Clone)]
struct Lookup {
    link: LinkRef,
    tries: Vec<Try>,
}

enum Plan {
    Done(Resolution),
    Lookup(Lookup),
}

/// `rest` joined onto `root` as a whole path ("" is the root).
fn join(root: &str, rest: &str) -> String {
    let root = root.trim_end_matches('/');
    if rest.is_empty() { root.to_string() } else { format!("{root}/{rest}") }
}

/// L3: `written` without the head that repeats the root's tail
/// (`apps/zgx/src/x.rs` in `/w/apps/zgx` is `src/x.rs`); the longest such
/// overlap, and only when something is left.
fn strip_root_tail(root: &str, written: &str) -> Option<String> {
    let root: Vec<&str> = root.split('/').filter(|s| !s.is_empty()).collect();
    let words: Vec<&str> = written.split('/').collect();
    (1..=root.len().min(words.len().saturating_sub(1)))
        .rev()
        .find(|k| root[root.len() - k..] == words[..*k])
        .map(|k| words[k..].join("/"))
}

/// A candidate's text and what its source allows: `code` is detected as a
/// path first (a chat link written as code still counts, §4); nothing to
/// resolve ⇒ `None`.
fn text_of(candidate: &Candidate) -> Option<&str> {
    if candidate.source != Source::Code {
        return Some(candidate.text.as_str());
    }
    detect::code_path_candidate(&candidate.text).or_else(|| {
        let text = candidate.text.trim();
        chat_link::chat_id_of(text).map(|_| text)
    })
}

/// Steps L0–L2 for one candidate, and the places L1/L3/L4 would look for
/// the rest. (L5, the search, goes after `tries` fail, before L6: the
/// `Done(missing)` in `conclude`.)
fn plan(ctx: &Ctx, agent_dirs: &[String], candidate: &Candidate) -> Plan {
    let Some(text) = text_of(candidate) else {
        return Plan::Done(Resolution::not_link());
    };
    let parse_ctx = ParseContext {
        root: ctx.root.as_deref(),
        base_dir: ctx.base_dir.as_deref(),
        doc: ctx.doc,
        source: candidate.source,
    };
    let Some(link) = proto::parse(text, &parse_ctx) else {
        return Plan::Done(Resolution::not_link());
    };
    match &link.kind {
        // L0.
        LinkKind::Chat { id, workspace } => {
            let mut done = Resolution::of(Kind::Chat);
            done.chat = Some((id.clone(), workspace.clone()));
            Plan::Done(done)
        }
        // An app route is `open_url`'s to run: only if it passes what
        // `open_url` asks (`parse` has not validated these).
        LinkKind::ZeronRoute if !web::validate(&link.raw) => Plan::Done(Resolution::not_link()),
        LinkKind::Web | LinkKind::ZeronRoute => {
            let mut done = Resolution::of(Kind::Web);
            done.loopback_port = web::loopback_port(&link.raw);
            done.url = Some(link.raw.clone());
            Plan::Done(done)
        }
        LinkKind::Unknown => Plan::Done(Resolution::not_link()),
        LinkKind::Path | LinkKind::EditorFile => plan_path(ctx, agent_dirs, link, candidate.source),
    }
}

fn plan_path(ctx: &Ctx, agent_dirs: &[String], link: LinkRef, source: Source) -> Plan {
    // L2: whole and outside the root (or there is no root): where it is, no
    // lookup — except inline code, which is a link only if it is found
    // (§5.4): asked with the rest, `missing` when it isn't there.
    if let (Some(absolute), None) = (&link.absolute, &link.relative) {
        if source == Source::Code {
            let whole = absolute.clone();
            let attempt = Try { how: None, spot: Spot::Outside(whole.clone()), whole };
            return Plan::Lookup(Lookup { link, tries: vec![attempt] });
        }
        let kind = if ctx.remote { Kind::RemoteOutside } else { Kind::OutsideFile };
        let mut done = Resolution::of(kind).at(&link);
        done.path = Some(absolute.clone());
        return Plan::Done(done);
    }
    let Some(root) = ctx.root.as_deref().filter(|r| !r.is_empty()) else {
        // A path from a root nobody told us.
        return Plan::Done(Resolution::of(Kind::Missing));
    };
    let mut tries: Vec<Try> = Vec::new();
    let mut add = |how: Option<How>, spot: Spot| {
        let whole = match &spot {
            Spot::Root(rest) => join(root, rest),
            Spot::Outside(whole) => whole.clone(),
        };
        if !tries.iter().any(|t| t.whole == whole) {
            tries.push(Try { how, spot, whole });
        }
    };
    // L1: as written, from the root.
    if let Some(relative) = &link.relative {
        add(Some(How::Literal), Spot::Root(relative.clone()));
    }
    if link.needs_lookup {
        // L3: a head that repeats the root's tail.
        if link.written.contains('/')
            && let Some(rest) = strip_root_tail(root, &link.written)
        {
            add(Some(How::Stripped), Spot::Root(rest));
        }
        // L4: the directories the agent `cd`'d into.
        for dir in agent_dirs {
            let whole = join(dir, &link.written);
            match proto::inside(&whole, root) {
                Some(rest) => add(Some(How::AgentDir), Spot::Root(rest)),
                None => add(Some(How::AgentDir), Spot::Outside(whole)),
            }
        }
    }
    Plan::Lookup(Lookup { link, tries })
}

/// What the try found, if a file or folder is there (anything else — a
/// socket, nothing — isn't a place to open).
fn hit<'a>(found: &HashMap<&str, &'a HostMeta>, attempt: &Try) -> Option<&'a HostMeta> {
    found.get(attempt.whole.as_str()).copied().filter(|m| m.kind == "file" || m.kind == "dir")
}

/// L1–L4's answers for one link, from the metadata: every try that found
/// something, in step order.
fn found_places(ctx: &Ctx, lookup: &Lookup, found: &HashMap<&str, &HostMeta>) -> Vec<Resolution> {
    let mut places = Vec::new();
    for attempt in &lookup.tries {
        let Some(meta) = hit(found, attempt) else { continue };
        let mut place = match &attempt.spot {
            Spot::Root(rest) => {
                let mut r = Resolution::of(if meta.kind == "dir" { Kind::WorkspaceDir } else { Kind::WorkspaceFile });
                r.path = Some(rest.clone());
                r
            }
            // (No outside folders: there's no such kind.)
            Spot::Outside(_) if meta.kind == "dir" => continue,
            Spot::Outside(whole) => {
                let mut r = Resolution::of(if ctx.remote { Kind::RemoteOutside } else { Kind::OutsideFile });
                r.path = Some(whole.clone());
                r
            }
        };
        place.how = attempt.how;
        if place.kind != Kind::WorkspaceDir {
            place = place.at(&lookup.link);
        }
        places.push(place);
    }
    places
}

/// L6: one place ⇒ it; none ⇒ `missing`. (More than one is `ambiguous`
/// once the search step exists: for now the first, the newest directory the
/// agent was in, wins.)
fn conclude(mut places: Vec<Resolution>) -> Resolution {
    if places.is_empty() { Resolution::of(Kind::Missing) } else { places.swap_remove(0) }
}

/// Resolve `candidates` (§5.3): parse and plan each, ask `metadata` once for
/// every path any of them needs, then settle each in step order. `metadata`
/// is the filesystem (`files::paths_metadata`), one entry per path asked, in
/// order; its failure, as `"offline"`, fails the whole call.
async fn resolve<F, Fut>(ctx: &Ctx, candidates: &[Candidate], metadata: F) -> Result<Vec<(String, Resolution)>, String>
where
    F: FnOnce(Vec<String>) -> Fut,
    Fut: Future<Output = Result<Vec<Option<HostMeta>>, String>>,
{
    if candidates.len() > MAX_CANDIDATES {
        return Err(format!("at most {MAX_CANDIDATES} candidates"));
    }
    let agent_dirs: Vec<String> = match ctx.root.as_deref().filter(|r| !r.is_empty()) {
        Some(root) if !ctx.agent_cmds.is_empty() => {
            cd::agent_dirs(&ctx.agent_cmds, root).into_iter().filter(|d| proto::inside(d, root).as_deref() != Some("")).take(MAX_AGENT_DIRS).collect()
        }
        _ => Vec::new(),
    };
    let plans: Vec<(&Candidate, Plan)> = candidates.iter().map(|c| (c, plan(ctx, &agent_dirs, c))).collect();

    // One ask for all of it, a path wanted twice asked once.
    let mut asked: Vec<String> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for (_, plan) in &plans {
        if let Plan::Lookup(lookup) = plan {
            for attempt in &lookup.tries {
                if seen.insert(attempt.whole.as_str()) {
                    asked.push(attempt.whole.clone());
                }
            }
        }
    }
    let metas = if asked.is_empty() { Vec::new() } else { metadata(asked.clone()).await? };
    let found: HashMap<&str, &HostMeta> =
        asked.iter().zip(&metas).filter_map(|(path, meta)| meta.as_ref().map(|m| (path.as_str(), m))).collect();

    // (L5 would go here: the lookups still without a place, searched.)
    Ok(plans
        .into_iter()
        .map(|(candidate, plan)| {
            let resolution = match plan {
                Plan::Done(done) => done,
                Plan::Lookup(lookup) => conclude(found_places(ctx, &lookup, &found)),
            };
            (candidate.id.clone(), resolution)
        })
        .collect())
}

fn field_text(value: &Value, key: &str) -> Option<String> {
    value.field(key).map(crate::auth::text).filter(|t| !t.is_empty())
}

/// `links.resolve`'s request, read: the context, the target for the
/// metadata call and the candidates.
fn read_request(arg: &Value) -> Result<(Ctx, Option<String>, Value, Vec<Candidate>), String> {
    let ctx = arg.field("ctx").ok_or("no ctx")?;
    let owner = field_text(ctx, "owner").ok_or("no owner")?;
    let device = field_text(ctx, "device");
    let root = field_text(ctx, "root");
    let doc = match field_text(ctx, "doc").as_deref() {
        Some("preview") => Doc::Preview,
        Some("chat") | None => Doc::Chat,
        Some(other) => return Err(format!("unknown doc {other}")),
    };
    let agent_cmds = match ctx.field("agent_cmds") {
        Some(Value::List(items)) => items.iter().map(crate::auth::text).collect(),
        _ => Vec::new(),
    };
    let mut target = vec![("chat", Value::from(owner.as_str()))];
    if let Some(device) = &device {
        target.push(("device", Value::from(device.as_str())));
    }
    if let Some(root) = &root {
        target.push(("root", Value::from(root.as_str())));
    }
    let candidates = match arg.field("candidates") {
        Some(Value::List(items)) => items
            .iter()
            .map(|c| {
                let source = match field_text(c, "source").as_deref() {
                    Some("href") => Source::Href,
                    Some("code") => Source::Code,
                    Some("tool") => Source::Tool,
                    other => return Err(format!("unknown source {}", other.unwrap_or(""))),
                };
                Ok(Candidate { id: field_text(c, "id").ok_or("a candidate has no id")?, text: field_text(c, "text").unwrap_or_default(), source })
            })
            .collect::<Result<Vec<_>, String>>()?,
        _ => return Err("no candidates".into()),
    };
    let ctx = Ctx { root, base_dir: field_text(ctx, "base_dir"), doc, agent_cmds, remote: false };
    Ok((ctx, device, Value::record(target), candidates))
}

async fn resolve_action(arg: Value) -> Result<Value, String> {
    let (mut ctx, device, target, candidates) = read_request(&arg)?;
    ctx.remote = crate::files::route_to(device).await.is_some();
    let target_ref = &target;
    let answers = resolve(&ctx, &candidates, |paths| async move { crate::files::paths_metadata(target_ref, &paths).await }).await?;
    Ok(Value::record(answers.into_iter().map(|(id, resolution)| (id, resolution.to_value()))))
}

/// The calls above, for a window's scripts.
pub fn install_calls(host: &ScriptHost) {
    host.async_action("links.resolve", |arg| async move { resolve_action(arg).await });
    host.async_action("links.open_chat", |arg| async move {
        let url = field_text(&arg, "url").unwrap_or_else(|| crate::auth::text(&arg));
        Ok(Value::from(open_chat(&url).await.word()))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn last() -> (Option<String>, Option<String>) {
        LAST.with(|l| {
            let l = l.borrow();
            let text = |k: &str| match l.field(k) {
                Some(Value::Str(s)) => Some(s.to_string()),
                Some(Value::Text(s)) => Some(s.to_string()),
                _ => None,
            };
            (text("chat"), text("settings"))
        })
    }

    #[test]
    fn a_clicked_banner_opens_its_chat() {
        clicked("chat-42");
        assert_eq!(last(), (Some("chat-42".into()), None));
        clicked(zeron_notify::AGENT_UPDATES_TARGET);
        assert_eq!(last(), (None, Some("providers".into())));
    }

    /// A reply's `zeron://settings/<page>` link (it reaches `open` by
    /// `open_url`) opens that page of Settings.
    #[test]
    fn a_settings_link_opens_its_page() {
        for (url, page) in [
            ("zeron://settings/providers", "providers"),
            ("zeron://settings/Providers/anthropic?x=1#y", "providers"),
            ("zeron://settings/general/", "general"),
            ("zeron://settings/dev-tools_2#top", "dev-tools_2"),
            // No page, or one that isn't an id: Settings as it was left.
            ("zeron://settings/", ""),
            ("zeron://settings//x", ""),
            ("zeron://settings/a%20b", ""),
            ("zeron://settings/a.b", ""),
        ] {
            assert_eq!(parse(url), Some((Target::Settings(page.into()), None)), "{url}");
        }
        assert_eq!(parse("zeron://settings"), None, "not a route without its slash");
        assert_eq!(parse("zeron://settings-x/a"), None);
        // Never taken for a chat's link.
        assert_eq!(chat_target("zeron://settings/providers"), None);
        open("zeron://settings/providers");
        assert_eq!(last(), (None, Some("providers".into())));
        open("zeron://settings/");
        assert_eq!(last(), (None, Some(String::new())));
        open(&zeron_notify::link("chat-9"));
        assert_eq!(last(), (Some("chat-9".into()), None));
    }

    #[test]
    fn banners_and_chat_links_open_where_zeron_s_do() {
        assert_eq!(parse(&zeron_notify::link("chat-1")), Some((Target::Chat("chat-1".into()), None)));
        assert_eq!(
            parse(&zeron_notify::link(zeron_notify::AGENT_UPDATES_TARGET)),
            Some((Target::Settings("providers".into()), None))
        );
        let link = zeron_notify::links::conversation_link("c 1", "abc");
        assert_eq!(parse(&link), Some((Target::Chat("c 1".into()), Some("abc".into()))));
        assert_eq!(parse("https://example.com"), None);
        assert_eq!(parse("zeron://open/chat/id"), None);
    }

    // -- links.resolve ---------------------------------------------------------

    use std::cell::RefCell;
    use std::rc::Rc;

    fn block_on<F: Future>(future: F) -> F::Output {
        use std::task::{Context, Poll, Waker};
        let mut cx = Context::from_waker(Waker::noop());
        let mut pinned = Box::pin(future);
        loop {
            if let Poll::Ready(out) = pinned.as_mut().poll(&mut cx) {
                return out;
            }
            std::thread::yield_now();
        }
    }

    /// A filesystem: each whole path it has, and what is there. Records every
    /// ask of the metadata call.
    struct Disk {
        has: Vec<(&'static str, &'static str)>,
        asks: Rc<RefCell<Vec<Vec<String>>>>,
    }

    impl Disk {
        fn new(has: &[(&'static str, &'static str)]) -> Disk {
            Disk { has: has.to_vec(), asks: Rc::default() }
        }

        fn meta(&self, path: &str) -> Option<HostMeta> {
            self.has
                .iter()
                .find(|(p, _)| *p == path)
                .map(|(_, kind)| HostMeta { kind, size: None, mime: None })
        }

        fn run(&self, ctx: &Ctx, candidates: &[(&str, &str, Source)]) -> Result<HashMap<String, Resolution>, String> {
            let candidates: Vec<Candidate> = candidates
                .iter()
                .map(|(id, text, source)| Candidate { id: id.to_string(), text: text.to_string(), source: *source })
                .collect();
            let asks = self.asks.clone();
            let answer = block_on(resolve(ctx, &candidates, |paths| {
                let out = paths.iter().map(|p| self.meta(p)).collect();
                asks.borrow_mut().push(paths);
                std::future::ready(Ok(out))
            }))?;
            Ok(answer.into_iter().collect())
        }

        fn asked(&self) -> Vec<Vec<String>> {
            self.asks.borrow().clone()
        }
    }

    fn ctx(root: &str) -> Ctx {
        Ctx { root: Some(root.into()), base_dir: None, doc: Doc::Chat, agent_cmds: vec![], remote: false }
    }

    /// One candidate through a disk, as `source`.
    fn one(disk: &Disk, ctx: &Ctx, text: &str, source: Source) -> Resolution {
        disk.run(ctx, &[("x", text, source)]).unwrap().remove("x").unwrap()
    }

    fn file(path: &str, how: How) -> Resolution {
        let mut r = Resolution::of(Kind::WorkspaceFile);
        r.path = Some(path.into());
        r.how = Some(how);
        r
    }

    fn outside(path: &str) -> Resolution {
        let mut r = Resolution::of(Kind::OutsideFile);
        r.path = Some(path.into());
        r
    }

    #[test]
    fn a_path_in_the_root_is_found_as_written() {
        let disk = Disk::new(&[("/work/proj/src/a.rs", "file")]);
        for source in [Source::Href, Source::Code, Source::Tool] {
            assert_eq!(one(&disk, &ctx("/work/proj"), "src/a.rs", source), file("src/a.rs", How::Literal), "{source:?}");
        }
        // Written whole, but inside the root: the same file.
        assert_eq!(
            one(&disk, &ctx("/work/proj"), "/work/proj/src/a.rs", Source::Href),
            file("src/a.rs", How::Literal)
        );
    }

    #[test]
    fn a_head_that_repeats_the_root_is_stripped() {
        let disk = Disk::new(&[("/w/apps/zgx/src/x.rs", "file")]);
        assert_eq!(
            one(&disk, &ctx("/w/apps/zgx"), "apps/zgx/src/x.rs", Source::Href),
            file("src/x.rs", How::Stripped)
        );
        // Found as written wins over stripping.
        let both = Disk::new(&[("/w/apps/zgx/src/x.rs", "file"), ("/w/apps/zgx/apps/zgx/src/x.rs", "file")]);
        assert_eq!(
            one(&both, &ctx("/w/apps/zgx"), "apps/zgx/src/x.rs", Source::Href),
            file("apps/zgx/src/x.rs", How::Literal)
        );
        assert_eq!(strip_root_tail("/w/apps/zgx", "zgx/src/x.rs").as_deref(), Some("src/x.rs"));
        assert_eq!(strip_root_tail("/w/apps/zgx", "apps/zgx"), None, "nothing would be left");
        assert_eq!(strip_root_tail("/w/apps/zgx", "src/x.rs"), None);
    }

    /// `./` and `../` are where the writer says — from the document's folder —
    /// and are never looked for anywhere else.
    #[test]
    fn dot_paths_go_from_the_documents_folder() {
        let disk = Disk::new(&[
            ("/w/proj/docs/a.rs", "file"),
            ("/w/proj/b/c.rs", "file"),
            ("/w/proj/c.rs", "file"),
        ]);
        let mut preview = ctx("/w/proj");
        preview.doc = Doc::Preview;
        preview.base_dir = Some("/w/proj/docs".into());
        assert_eq!(one(&disk, &preview, "./a.rs", Source::Href), file("docs/a.rs", How::Literal));
        assert_eq!(one(&disk, &preview, "../b/c.rs", Source::Href), file("b/c.rs", How::Literal));
        // Not at `docs/c.rs`, and `./` doesn't go looking at the root's.
        assert_eq!(one(&disk, &preview, "./c.rs", Source::Href), Resolution::of(Kind::Missing));
        // A bare name in a preview's link is the document's folder's.
        assert_eq!(one(&disk, &preview, "a.rs", Source::Href), file("docs/a.rs", How::Literal));
    }

    #[test]
    fn outside_the_root_it_is_where_it_is_with_no_lookup() {
        let disk = Disk::new(&[]);
        for source in [Source::Href, Source::Tool] {
            assert_eq!(one(&disk, &ctx("/Users/me/proj"), "/tmp/x.log", source), outside("/tmp/x.log"));
            assert_eq!(one(&disk, &ctx("/Users/me/proj"), "~/notes.md", source), outside("/Users/me/notes.md"));
        }
        assert!(disk.asked().is_empty(), "L2 asks the disk nothing for a link or a tool row");
        // The chat on another machine: the same, said so.
        let mut remote = ctx("/home/dev/proj");
        remote.remote = true;
        let mut expected = Resolution::of(Kind::RemoteOutside);
        expected.path = Some("/tmp/x.log".into());
        assert_eq!(one(&disk, &remote, "/tmp/x.log", Source::Href), expected);
        // No root at all: nothing is inside it.
        let mut rootless = ctx("");
        rootless.root = None;
        assert_eq!(one(&disk, &rootless, "/tmp/x.log", Source::Href), outside("/tmp/x.log"));
        assert_eq!(one(&disk, &rootless, "src/a.rs", Source::Href), Resolution::of(Kind::Missing));
        assert!(disk.asked().is_empty());
    }

    /// Inline code is a link only if found (§5.4), outside the root too: asked
    /// with the rest, `missing` when not there.
    #[test]
    fn code_outside_the_root_is_a_link_only_if_it_is_there() {
        let disk = Disk::new(&[
            ("/tmp/x.log", "file"),
            ("/Users/me/notes.md", "file"),
            ("/Users/me/x/a.rs", "file"),
            ("/tmp/dir", "dir"),
        ]);
        let c = ctx("/Users/me/proj");
        assert_eq!(one(&disk, &c, "/tmp/x.log", Source::Code), outside("/tmp/x.log"));
        assert_eq!(one(&disk, &c, "~/notes.md", Source::Code), outside("/Users/me/notes.md"));
        let mut line3 = outside("/Users/me/x/a.rs");
        line3.line = Some(3);
        assert_eq!(one(&disk, &c, "sandbox:/Users/me/x/a.rs#L3", Source::Code), line3);
        assert_eq!(one(&disk, &c, "/tmp/nope.log", Source::Code), Resolution::of(Kind::Missing));
        // A folder outside the root has no kind to be: missing.
        assert_eq!(one(&disk, &c, "/tmp/dir", Source::Code), Resolution::of(Kind::Missing));
        // Another machine's.
        let mut remote = c.clone();
        remote.remote = true;
        let mut expected = Resolution::of(Kind::RemoteOutside);
        expected.path = Some("/tmp/x.log".into());
        assert_eq!(one(&disk, &remote, "/tmp/x.log", Source::Code), expected);
        assert_eq!(one(&disk, &remote, "/tmp/nope.log", Source::Code), Resolution::of(Kind::Missing));
        // No root: still asked, not assumed.
        let mut rootless = c.clone();
        rootless.root = None;
        assert_eq!(one(&disk, &rootless, "/tmp/x.log", Source::Code), outside("/tmp/x.log"));
        assert_eq!(one(&disk, &rootless, "/tmp/nope.log", Source::Code), Resolution::of(Kind::Missing));
        // Still one ask for a reply, with the in-root and the outside paths.
        let reply = Disk::new(&[("/tmp/x.log", "file"), ("/Users/me/proj/a.rs", "file")]);
        let answers = reply
            .run(
                &c,
                &[("1", "a.rs", Source::Code), ("2", "/tmp/x.log", Source::Code), ("3", "/tmp/x.log", Source::Href), ("4", "/tmp/y", Source::Code)],
            )
            .unwrap();
        assert_eq!(reply.asked().len(), 1);
        assert_eq!(answers["1"].kind, Kind::WorkspaceFile);
        assert_eq!(answers["2"], outside("/tmp/x.log"));
        assert_eq!(answers["3"], outside("/tmp/x.log"));
        assert_eq!(answers["4"].kind, Kind::Missing);
        let asked = &reply.asked()[0];
        assert_eq!(asked.iter().filter(|p| *p == "/tmp/x.log").count(), 1, "{asked:?}");
    }

    #[test]
    fn what_is_not_there_is_missing() {
        let disk = Disk::new(&[("/w/proj/src/a.rs", "file")]);
        assert_eq!(one(&disk, &ctx("/w/proj"), "src/nope.rs", Source::Href), Resolution::of(Kind::Missing));
        // Not a file or folder (a socket): nothing to open.
        let odd = Disk::new(&[("/w/proj/s", "other")]);
        assert_eq!(one(&odd, &ctx("/w/proj"), "s", Source::Href), Resolution::of(Kind::Missing));
    }

    #[test]
    fn a_sandbox_path_outside_the_root_opens_at_its_line() {
        let disk = Disk::new(&[]);
        let mut expected = outside("/Users/me/x/a.rs");
        expected.line = Some(3);
        assert_eq!(one(&disk, &ctx("/w/proj"), "sandbox:/Users/me/x/a.rs#L3", Source::Href), expected);
        // An editor's link is the same path pipeline.
        let mut editor = outside("/Users/me/x/a.rs");
        editor.line = Some(12);
        assert_eq!(one(&disk, &ctx("/w/proj"), "vscode://file/Users/me/x/a.rs:12", Source::Href), editor);
    }

    #[test]
    fn a_link_and_a_position_say_the_line() {
        let disk = Disk::new(&[("/w/proj/src/a.rs", "file")]);
        let mut expected = file("src/a.rs", How::Literal);
        expected.line = Some(12);
        assert_eq!(one(&disk, &ctx("/w/proj"), "src/a.rs#L12", Source::Href), expected);
        expected.line = Some(42);
        expected.column = Some(5);
        assert_eq!(one(&disk, &ctx("/w/proj"), "src/a.rs:42:5", Source::Code), expected);
        expected.line = Some(3);
        expected.column = None;
        expected.end_line = Some(9);
        assert_eq!(one(&disk, &ctx("/w/proj"), "src/a.rs:3-9", Source::Tool), expected);
    }

    #[test]
    fn a_folder_is_a_workspace_dir() {
        let disk = Disk::new(&[("/w/proj/src", "dir"), ("/w/proj", "dir")]);
        let mut dir = Resolution::of(Kind::WorkspaceDir);
        dir.path = Some("src".into());
        dir.how = Some(How::Literal);
        assert_eq!(one(&disk, &ctx("/w/proj"), "src/", Source::Href), dir);
        // The root itself: its path is empty, not "outside".
        dir.path = Some(String::new());
        assert_eq!(one(&disk, &ctx("/w/proj"), "/w/proj", Source::Href), dir);
    }

    #[test]
    fn code_that_is_not_a_path_is_not_a_link_and_costs_no_lookup() {
        let disk = Disk::new(&[("/w/proj/a.rs", "file")]);
        let not = Resolution::not_link();
        for text in ["Vec<a.rs>", "self.state", "Node.js", "v1.2.3", "example.com/a", "localhost:3000", "src/", "a/…/b.rs"] {
            assert_eq!(one(&disk, &ctx("/w/proj"), text, Source::Code), not, "{text}");
        }
        assert!(disk.asked().is_empty());
        // An href is a link whatever it looks like: it only waits for the disk.
        assert_eq!(one(&disk, &ctx("/w/proj"), "self.state", Source::Href), Resolution::of(Kind::Missing));
    }

    /// A chat link written in code is a chat link (plan §4).
    #[test]
    fn chat_links_are_chats() {
        let disk = Disk::new(&[]);
        let mut expected = Resolution::of(Kind::Chat);
        expected.chat = Some(("abc-1".into(), Some("ws9".into())));
        for source in [Source::Href, Source::Code] {
            assert_eq!(one(&disk, &ctx("/w"), "zeron://open/chat/abc-1?workspace=ws9", source), expected);
        }
        expected.chat = Some(("c1".into(), None));
        assert_eq!(one(&disk, &ctx("/w"), "zeron-chat:c%31", Source::Href), expected);
        assert_eq!(one(&disk, &ctx("/w"), "zeron-chat:../x", Source::Href), Resolution::not_link());
        assert!(disk.asked().is_empty());
    }

    #[test]
    fn web_links_carry_their_url_and_port() {
        let disk = Disk::new(&[]);
        let web_of = |text: &str| one(&disk, &ctx("/w"), text, Source::Href);
        let mut expected = Resolution::of(Kind::Web);
        expected.url = Some("https://example.com/a".into());
        assert_eq!(web_of("https://example.com/a"), expected);
        expected.url = Some("http://localhost:3000/x?y=1".into());
        expected.loopback_port = Some(3000);
        assert_eq!(web_of("http://localhost:3000/x?y=1"), expected);
        // A route inside the app goes by `open_url` as a URL.
        let mut route = Resolution::of(Kind::Web);
        route.url = Some("zeron://settings/providers".into());
        assert_eq!(web_of("zeron://settings/providers"), route);
        for bad in [
            "https://user:pw@example.com/",
            "https://exa mple.com",
            "slack://open",
            "tel:123",
            "https://a.com/%zz",
            "zeron://settings/a%zz",
            "zeron://settings/a b",
            "zeron://notification/a\\b",
        ] {
            assert_eq!(web_of(bad), Resolution::not_link(), "{bad}");
        }
        assert!(disk.asked().is_empty());
    }

    /// The directories the agent `cd`'d into, newest first; one outside the
    /// root is an outside file.
    #[test]
    fn a_path_is_looked_for_where_the_agent_went() {
        let disk = Disk::new(&[("/w/apps/zgx/src/chat.rs", "file"), ("/other/lib/q.rs", "file")]);
        let mut with_cd = ctx("/w");
        with_cd.agent_cmds = vec!["cd apps/zgx && cargo test".into()];
        assert_eq!(one(&disk, &with_cd, "src/chat.rs", Source::Code), file("apps/zgx/src/chat.rs", How::AgentDir));
        // A bare name has no folder to strip, but the directory still serves.
        let bare = Disk::new(&[("/w/apps/zgx/Cargo.toml", "file")]);
        assert_eq!(one(&bare, &with_cd, "Cargo.toml", Source::Href), file("apps/zgx/Cargo.toml", How::AgentDir));
        // Elsewhere than the root.
        with_cd.agent_cmds = vec!["cd /other/lib".into()];
        let mut expected = outside("/other/lib/q.rs");
        expected.how = Some(How::AgentDir);
        assert_eq!(one(&disk, &with_cd, "q.rs", Source::Href), expected);
        // The root's own path first, then the stripped one, then the agent's.
        with_cd.agent_cmds = vec!["cd apps/zgx".into()];
        let asked = Disk::new(&[]);
        one(&asked, &with_cd, "apps/zgx/src/a.rs", Source::Href);
        assert_eq!(
            asked.asked(),
            vec![vec![
                "/w/apps/zgx/src/a.rs".to_string(),
                "/w/apps/zgx/apps/zgx/src/a.rs".to_string()
            ]]
        );
    }

    /// macOS `/var` is `/private/var`: the agent's directory spelled that way
    /// is still inside the root.
    #[test]
    fn an_agent_directory_inside_the_root_under_its_private_name() {
        let disk = Disk::new(&[("/var/x/proj/sub/a.rs", "file")]);
        let mut c = ctx("/var/x/proj");
        c.agent_cmds = vec!["cd /private/var/x/proj/sub".into()];
        assert_eq!(one(&disk, &c, "a.rs", Source::Href), file("sub/a.rs", How::AgentDir));
        // The root itself under that name adds no second path to ask.
        c.agent_cmds = vec!["cd /private/var/x/proj".into()];
        let asked = Disk::new(&[]);
        one(&asked, &c, "a.rs", Source::Href);
        assert_eq!(asked.asked(), vec![vec!["/var/x/proj/a.rs".to_string()]]);
        // The other way round: the root as `/private/…`.
        let disk = Disk::new(&[("/private/var/x/proj/sub/a.rs", "file")]);
        let mut c = ctx("/private/var/x/proj");
        c.agent_cmds = vec!["cd /var/x/proj/sub".into()];
        assert_eq!(one(&disk, &c, "a.rs", Source::Href), file("sub/a.rs", How::AgentDir));
    }

    /// Only the four newest directories are tried; the newest that has it wins.
    #[test]
    fn the_agent_s_directories_are_four_newest_first() {
        let disk = Disk::new(&[("/w/d1/a.rs", "file"), ("/w/d5/a.rs", "file")]);
        let mut c = ctx("/w");
        c.agent_cmds = (1..=5).map(|n| format!("cd /w/d{n}")).collect();
        assert_eq!(one(&disk, &c, "a.rs", Source::Href), file("d5/a.rs", How::AgentDir));
        assert_eq!(
            disk.asked()[0],
            vec!["/w/a.rs", "/w/d5/a.rs", "/w/d4/a.rs", "/w/d3/a.rs", "/w/d2/a.rs"]
        );
    }

    /// A tool row's path is exact: not detected, not stripped, not looked for
    /// where the agent went.
    #[test]
    fn a_tool_path_is_exact() {
        let disk = Disk::new(&[("/w/apps/zgx/lexer.rs", "file")]);
        let mut c = ctx("/w");
        c.agent_cmds = vec!["cd apps/zgx".into()];
        assert_eq!(one(&disk, &c, "lexer.rs", Source::Tool), Resolution::of(Kind::Missing));
        assert_eq!(disk.asked(), vec![vec!["/w/lexer.rs".to_string()]]);
        let there = Disk::new(&[("/w/Makefile", "file")]);
        assert_eq!(one(&there, &c, "Makefile", Source::Tool), file("Makefile", How::Literal));
        // (`Vec<a.rs>` as a tool path is a path, if a strange one.)
        assert_ne!(one(&there, &c, "x y.rs", Source::Tool).kind, Kind::NotLink);
    }

    /// A reply's links go to the filesystem in one ask, a path twice asked
    /// once, each answer to its own id.
    #[test]
    fn a_reply_asks_the_disk_once() {
        let disk = Disk::new(&[("/w/src/a.rs", "file"), ("/w/b.rs", "file"), ("/w/src", "dir")]);
        let mut c = ctx("/w");
        c.agent_cmds = vec!["cd /w/src".into()];
        let answers = disk
            .run(
                &c,
                &[
                    ("1", "src/a.rs", Source::Code),
                    ("2", "src/a.rs:7", Source::Href),
                    ("3", "b.rs", Source::Code),
                    ("4", "gone.rs", Source::Code),
                    ("5", "self.state", Source::Code),
                    ("6", "/tmp/x", Source::Href),
                    ("7", "src/", Source::Href),
                    ("8", "a.rs", Source::Tool),
                ],
            )
            .unwrap();
        assert_eq!(disk.asked().len(), 1, "one ask: {:?}", disk.asked());
        let asked = &disk.asked()[0];
        let mut unique = asked.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), asked.len(), "a path asked twice: {asked:?}");
        assert!(asked.contains(&"/w/src/a.rs".to_string()) && asked.contains(&"/w/b.rs".to_string()));
        assert_eq!(answers["1"], file("src/a.rs", How::Literal));
        assert_eq!(answers["2"].line, Some(7));
        assert_eq!(answers["3"], file("b.rs", How::Literal));
        assert_eq!(answers["4"], Resolution::of(Kind::Missing));
        assert_eq!(answers["5"], Resolution::not_link());
        assert_eq!(answers["6"], outside("/tmp/x"));
        assert_eq!(answers["7"].kind, Kind::WorkspaceDir);
        assert_eq!(answers["8"], Resolution::of(Kind::Missing));
        // Nothing to look up: no ask at all.
        let none = Disk::new(&[]);
        none.run(&ctx("/w"), &[("a", "self.state", Source::Code), ("b", "/tmp/x", Source::Href)]).unwrap();
        assert!(none.asked().is_empty());
    }

    #[test]
    fn offline_fails_the_whole_call() {
        let candidates = [Candidate { id: "a".into(), text: "src/a.rs".into(), source: Source::Code }];
        let answer = block_on(resolve(&ctx("/w"), &candidates, |_| std::future::ready(Err("offline".to_string()))));
        assert_eq!(answer.err().as_deref(), Some("offline"));
    }

    #[test]
    fn sixty_five_candidates_are_too_many() {
        let candidates: Vec<Candidate> =
            (0..65).map(|n| Candidate { id: n.to_string(), text: "a.rs".into(), source: Source::Href }).collect();
        let answer = block_on(resolve(&ctx("/w"), &candidates, |_| std::future::ready(Ok(vec![]))));
        assert!(answer.is_err());
        let answer = block_on(resolve(&ctx("/w"), &candidates[..64], |p| std::future::ready(Ok(vec![None; p.len()]))));
        assert_eq!(answer.unwrap().len(), 64);
    }

    #[test]
    fn the_request_is_read_as_the_scripts_say_it() {
        let arg = Value::record([
            (
                "ctx",
                Value::record([
                    ("owner", Value::from("c1")),
                    ("device", Value::from("d2")),
                    ("root", Value::from("/w")),
                    ("base_dir", Value::from("/w/docs")),
                    ("doc", Value::from("preview")),
                    ("agent_cmds", Value::List(vec![Value::from("cd a")].into())),
                ]),
            ),
            (
                "candidates",
                Value::List(
                    vec![Value::record([("id", Value::from("k")), ("text", Value::from("a.rs")), ("source", Value::from("code"))])].into(),
                ),
            ),
        ]);
        let (c, device, target, candidates) = read_request(&arg).unwrap();
        assert_eq!((c.root.as_deref(), c.base_dir.as_deref(), c.doc), (Some("/w"), Some("/w/docs"), Doc::Preview));
        assert_eq!(c.agent_cmds, vec!["cd a".to_string()]);
        assert_eq!(device.as_deref(), Some("d2"));
        assert_eq!(field_text(&target, "chat").as_deref(), Some("c1"));
        assert_eq!(field_text(&target, "device").as_deref(), Some("d2"));
        assert_eq!(field_text(&target, "root").as_deref(), Some("/w"));
        assert_eq!((candidates[0].id.as_str(), candidates[0].source), ("k", Source::Code));
        assert!(read_request(&Value::record([("candidates", Value::List(vec![].into()))])).is_err());
        let bad = Value::record([
            ("ctx", Value::record([("owner", Value::from("c1"))])),
            ("candidates", Value::List(vec![Value::record([("id", Value::from("k")), ("source", Value::from("x"))])].into())),
        ]);
        assert!(read_request(&bad).is_err());
    }

    #[test]
    fn a_resolution_goes_to_the_scripts_without_what_it_lacks() {
        let mut r = file("src/a.rs", How::AgentDir);
        r.line = Some(3);
        let v = r.to_value();
        assert_eq!(field_text(&v, "kind").as_deref(), Some("workspace_file"));
        assert_eq!(field_text(&v, "how").as_deref(), Some("agent_dir"));
        assert!(matches!(v.field("line"), Some(Value::Num(n)) if *n == 3.0));
        assert!(v.field("column").is_none() && v.field("chat").is_none() && v.field("url").is_none());
        let mut chat = Resolution::of(Kind::Chat);
        chat.chat = Some(("c".into(), None));
        let chat = chat.to_value();
        assert_eq!(field_text(chat.field("chat").unwrap(), "id").as_deref(), Some("c"));
        assert!(chat.field("chat").unwrap().field("workspace").is_none());
    }

    // -- links.open_chat -------------------------------------------------------

    #[test]
    fn a_chat_link_opens_only_in_its_workspace() {
        assert_eq!(outcome(None, None), Opened::Opened);
        assert_eq!(outcome(None, Some("w1")), Opened::Opened);
        assert_eq!(outcome(Some("w1"), Some("w1")), Opened::Opened);
        assert_eq!(outcome(Some("w2"), Some("w1")), Opened::OtherWorkspace);
        assert_eq!(outcome(Some("w1"), None), Opened::NotReady);
        assert_eq!(
            [Opened::Opened, Opened::OtherWorkspace, Opened::Unknown, Opened::NotReady].map(Opened::word),
            ["opened", "other_workspace", "unknown", "not_ready"]
        );
    }

    #[test]
    fn open_chat_reads_the_links_a_reply_writes() {
        assert_eq!(chat_target("zeron-chat:c-1"), Some((Target::Chat("c-1".into()), None)));
        // The id decoded; the workspace kept for the check.
        assert_eq!(
            chat_target("zeron://open/chat/c%2D1?workspace=w%201"),
            Some((Target::Chat("c-1".into()), Some("w 1".into())))
        );
        // A banner's link too; settings and anything else is no chat.
        assert_eq!(chat_target(&zeron_notify::link("chat-1")), Some((Target::Chat("chat-1".into()), None)));
        assert_eq!(chat_target(&zeron_notify::link(zeron_notify::AGENT_UPDATES_TARGET)), None);
        assert_eq!(chat_target("https://example.com"), None);
        assert_eq!(chat_target("zeron://open/chat/a%2Fb"), None);
        assert_eq!(block_on(open_chat("src/a.rs")), Opened::Unknown);
    }

    // -- open_url ---------------------------------------------------------------

    #[test]
    fn open_url_refuses_what_is_not_a_sound_url() {
        for ok in ["https://example.com/a?b=1#c", "http://localhost:3000", "mailto:me@example.com", "HTTPS://Example.com"] {
            assert_eq!(url_route(ok), UrlRoute::Browser, "{ok}");
        }
        for bad in [
            "https://user:pass@example.com/",
            "https://example.com/a b",
            "https://example.com/a\\b",
            "https://example.com/%zz",
            "https://example.com/%4",
            "https:",
            "http:12",
            "https://",
            "https:example.com",
            "https://example.com/\n",
            "https://example.com/\u{202e}x",
            "",
            "mailto:",
            "file:///etc/passwd",
            "vscode://file/Users/me/a.rs",
            "slack://open",
        ] {
            assert_eq!(url_route(bad), UrlRoute::Refused, "{bad:?}");
        }
        // The app's own routes still run.
        assert_eq!(url_route("zeron://settings/providers"), UrlRoute::App);
        assert_eq!(url_route("zeron://notification/chat-1"), UrlRoute::App);
        assert_eq!(url_route("zeron://open/chat/c1?workspace=w"), UrlRoute::Refused);
    }
}
