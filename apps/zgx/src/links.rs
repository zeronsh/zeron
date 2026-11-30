//!   zeron://settings/<page>         a page of Settings (`providers`,
//!                                   `general`…), as a reply may link it
//!
//! The scripts' calls (plan docs/plans/2026-11-29-transcript-file-links.md
//! §16.1, §16.3):
//!   links.resolve { ctx, candidates }
//!       what each link or inline code of a reply is and where it goes
//!       (§5.3): `{ [id] = Resolution }` — see `resolve`. A name no earlier
//!       step finds is searched for in the root (L5): at most eight searches
//!       a call, a name wanted twice searched once.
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

use crate::files::{HostMeta, NameHit, Searched};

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
/// The most searches one call makes (§5.4, §8.5), a name wanted by several
/// candidates counted once. A candidate past them is searched for no more
/// than an old engine's: nothing found.
const MAX_SEARCHES: usize = 8;
/// The most places a search offers for one link (§5.3 L5).
const MAX_SEARCH_PLACES: usize = 25;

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
    Ambiguous,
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
            Kind::Ambiguous => "ambiguous",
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
    Search,
}

impl How {
    fn word(self) -> &'static str {
        match self {
            How::Literal => "literal",
            How::Stripped => "stripped",
            How::AgentDir => "agent_dir",
            How::Search => "search",
        }
    }
}

/// One link's answer (§16.1 `Resolution`).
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
    /// `ambiguous`: each place it might be, in step order.
    candidates: Option<Vec<Place>>,
    /// The root's index was still being built when a search was needed: not
    /// all of it was searched, so a `missing` is no verdict (§13).
    pending: bool,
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
            candidates: None,
            pending: false,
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
        if let Some(candidates) = &self.candidates {
            let items = candidates
                .iter()
                .map(|place| {
                    let mut fields = vec![("path", Value::from(place.path.as_str())), ("outside", Value::Bool(place.outside))];
                    if place.dir {
                        fields.push(("dir", Value::Bool(true)));
                    }
                    Value::record(fields)
                })
                .collect::<Vec<_>>();
            fields.push(("candidates", Value::List(items.into())));
        }
        if self.pending {
            fields.push(("pending", Value::Bool(true)));
        }
        Value::record(fields)
    }
}

/// One of an `ambiguous` answer's places.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    path: String,
    /// Outside the root (`path` is then whole).
    outside: bool,
    /// A folder.
    dir: bool,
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
/// the rest. (L5, the search, goes after `tries` find nothing: `resolve`.)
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

/// The last name of `written` (what the index is searched by).
fn basename(written: &str) -> &str {
    written.rsplit('/').next().unwrap_or(written)
}

/// Whether `path` (from the root) ends with `written` as a whole run of
/// names, or is it.
fn ends_with_path(path: &str, written: &str, ignoring_case: bool) -> bool {
    let (path, written) = if ignoring_case { (path.to_lowercase(), written.to_lowercase()) } else { (path.to_string(), written.to_string()) };
    path == written || path.strip_suffix(written.as_str()).is_some_and(|head| head.ends_with('/'))
}

/// L5: the places among a search's `hits` that end with what was written
/// (`/<written>`; a bare name is a name exactly): those that match as
/// written, else those that match ignoring case; a folder only for a link to
/// one. At most `MAX_SEARCH_PLACES`, in the order the engine ranked them.
fn search_places(link: &LinkRef, hits: &[NameHit]) -> Vec<Resolution> {
    let fits = |hit: &&NameHit| !link.dir || hit.kind == "dir";
    let pick = |ignoring_case: bool| -> Vec<&NameHit> {
        hits.iter().filter(fits).filter(|hit| ends_with_path(&hit.path, &link.written, ignoring_case)).collect()
    };
    let mut matched = pick(false);
    if matched.is_empty() {
        matched = pick(true);
    }
    matched
        .into_iter()
        .take(MAX_SEARCH_PLACES)
        .map(|hit| {
            let mut place = Resolution::of(if hit.kind == "dir" { Kind::WorkspaceDir } else { Kind::WorkspaceFile });
            place.path = Some(hit.path.clone());
            place.how = Some(How::Search);
            if place.kind == Kind::WorkspaceFile { place.at(link) } else { place }
        })
        .collect()
}

/// L6, over what the steps found (in step order): the first step that found
/// anything decides. One place ⇒ it. More than one ⇒ `ambiguous`, for the
/// person to choose — the newest directory the agent was in is not taken
/// over the others (§11: only a single one is chosen for them). None ⇒
/// `missing`.
fn conclude(link: &LinkRef, places: Vec<Resolution>) -> Resolution {
    let Some(step) = places.first().map(|p| p.how) else { return Resolution::of(Kind::Missing) };
    let mut places: Vec<Resolution> = places.into_iter().filter(|p| p.how == step).collect();
    // The same place reached twice (a directory spelled two ways, one of them
    // `/private/…`, inside the root or out of it).
    let mut seen: Vec<(Kind, String)> = Vec::new();
    places.retain(|p| {
        let path = p.path.as_deref().unwrap_or_default();
        let key = (p.kind, path.strip_prefix("/private").filter(|rest| rest.starts_with('/')).unwrap_or(path).to_string());
        let new = !seen.contains(&key);
        seen.push(key);
        new
    });
    if places.len() == 1 {
        return places.swap_remove(0);
    }
    let mut ambiguous = Resolution::of(Kind::Ambiguous).at(link);
    ambiguous.candidates = Some(
        places
            .into_iter()
            .map(|p| Place {
                outside: matches!(p.kind, Kind::OutsideFile | Kind::RemoteOutside),
                dir: p.kind == Kind::WorkspaceDir,
                path: p.path.unwrap_or_default(),
            })
            .collect(),
    );
    ambiguous
}

/// A link once the metadata has answered.
enum Settled {
    Done(Resolution),
    /// Found by L1–L4, so not searched for.
    Found(Lookup, Vec<Resolution>),
    /// Found by none of them, and the kind of link a search may find.
    Search(Lookup),
}

/// Resolve `candidates` (§5.3): parse and plan each, ask `metadata` once for
/// every path any of them needs, then settle each in step order; those no
/// step found are searched for (`search`, once, with at most `MAX_SEARCHES`
/// names), as inline code or a link may be (a tool row's path is exact).
/// `metadata` is the filesystem (`files::paths_metadata`), one entry per path
/// asked, in order; its failure, as `"offline"`, fails the whole call. A
/// search never fails the call (`files::search_names`).
async fn resolve<F, Fut, S, SFut>(
    ctx: &Ctx,
    candidates: &[Candidate],
    metadata: F,
    search: S,
) -> Result<Vec<(String, Resolution)>, String>
where
    F: FnOnce(Vec<String>) -> Fut,
    Fut: Future<Output = Result<Vec<Option<HostMeta>>, String>>,
    S: FnOnce(Vec<String>) -> SFut,
    SFut: Future<Output = Searched>,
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

    let settled: Vec<(&Candidate, Settled)> = plans
        .into_iter()
        .map(|(candidate, plan)| {
            let settled = match plan {
                Plan::Done(done) => Settled::Done(done),
                Plan::Lookup(lookup) => {
                    let places = found_places(ctx, &lookup, &found);
                    // L5: a link to a place no step found, which wasn't
                    // written whole (a bare or partial name may be anywhere
                    // in the root), and isn't a tool row's exact path. Not
                    // in a home folder (a chat with no folder of its own):
                    // walking that for a name reaches the Desktop, Documents,
                    // Downloads, which macOS asks the person's leave for,
                    // and merely for reading a reply. As if nothing were
                    // found, like an engine with no search.
                    if places.is_empty()
                        && lookup.link.needs_lookup
                        && candidate.source != Source::Tool
                        && !basename(&lookup.link.written).is_empty()
                        && !ctx.root.as_deref().is_some_and(proto::is_home)
                    {
                        Settled::Search(lookup)
                    } else {
                        Settled::Found(lookup, places)
                    }
                }
            };
            (candidate, settled)
        })
        .collect();

    // The names to search for: each once, the first MAX_SEARCHES in the
    // order the candidates came.
    let mut names: Vec<String> = Vec::new();
    for (_, settled) in &settled {
        if let Settled::Search(lookup) = settled {
            let name = basename(&lookup.link.written);
            if names.len() < MAX_SEARCHES && !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
    }
    let searched = if names.is_empty() { Searched::default() } else { search(names.clone()).await };

    Ok(settled
        .into_iter()
        .map(|(candidate, settled)| {
            let resolution = match settled {
                Settled::Done(done) => done,
                Settled::Found(lookup, places) => conclude(&lookup.link, places),
                Settled::Search(lookup) => {
                    let hits = names
                        .iter()
                        .position(|n| n == basename(&lookup.link.written))
                        .and_then(|i| searched.hits.get(i));
                    let mut resolution = conclude(&lookup.link, hits.map(|h| search_places(&lookup.link, h)).unwrap_or_default());
                    // An index still being built has told only some of what
                    // it will: not final, whatever was found (§13).
                    resolution.pending = hits.is_some() && searched.building;
                    resolution
                }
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
    let answers = resolve(
        &ctx,
        &candidates,
        |paths| async move { crate::files::paths_metadata(target_ref, &paths).await },
        |names| async move { crate::files::search_names(target_ref, &names).await },
    )
    .await?;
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
        /// What the root's index has (path from the root, kind), searched by
        /// name as fff does, a name anywhere in a file's: "a.rs" finds
        /// "ba.rs" too, any case.
        index: Vec<(&'static str, &'static str)>,
        building: bool,
        /// A search that fails: nothing found, no word of the index.
        broken: bool,
        searches: Rc<RefCell<Vec<Vec<String>>>>,
    }

    impl Disk {
        fn new(has: &[(&'static str, &'static str)]) -> Disk {
            Disk { has: has.to_vec(), asks: Rc::default(), index: vec![], building: false, broken: false, searches: Rc::default() }
        }

        /// A disk whose files are also in the index (as `file`s).
        fn indexed(files: &[&'static str]) -> Disk {
            let mut disk = Disk::new(&[]);
            disk.index = files.iter().map(|p| (*p, "file")).collect();
            disk
        }

        fn building(mut self) -> Disk {
            self.building = true;
            self
        }

        fn searched(&self) -> Vec<Vec<String>> {
            self.searches.borrow().clone()
        }

        fn find(&self, name: &str) -> Vec<NameHit> {
            let name = name.to_lowercase();
            self.index
                .iter()
                .filter(|(path, _)| basename(path).to_lowercase().contains(&name))
                .map(|(path, kind)| NameHit { path: path.to_string(), kind })
                .collect()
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
            let answer = block_on(resolve(
                ctx,
                &candidates,
                |paths| {
                    let out = paths.iter().map(|p| self.meta(p)).collect();
                    asks.borrow_mut().push(paths);
                    std::future::ready(Ok(out))
                },
                |names| {
                    // A building index is answered at once, with nothing.
                    let hits = names.iter().map(|n| if self.broken || self.building { Vec::new() } else { self.find(n) }).collect();
                    self.searches.borrow_mut().push(names);
                    std::future::ready(Searched { building: self.building && !self.broken, hits })
                },
            ))?;
            Ok(answer.into_iter().collect())
        }

        fn asked(&self) -> Vec<Vec<String>> {
            self.asks.borrow().clone()
        }
    }

    /// A search that finds nothing, the index ready.
    fn no_search(names: Vec<String>) -> std::future::Ready<Searched> {
        std::future::ready(Searched { building: false, hits: vec![Vec::new(); names.len()] })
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

    // -- L5, L6: search, ambiguous, pending (§5.3, §13) ---------------------------

    fn found_by_search(path: &str) -> Resolution {
        file(path, How::Search)
    }

    fn ambiguous(places: &[(&str, bool)]) -> Resolution {
        let mut r = Resolution::of(Kind::Ambiguous);
        r.candidates = Some(places.iter().map(|(p, outside)| Place { path: p.to_string(), outside: *outside, dir: false }).collect());
        r
    }

    /// §9: `parse.rs` is only one file, found by its name wherever it is.
    #[test]
    fn a_name_only_one_file_has_is_found_by_search() {
        let disk = Disk::indexed(&["crates/proto/src/links/parse.rs", "crates/proto/src/links/reparse.rs", "crates/x/parse.rs.bak"]);
        for source in [Source::Href, Source::Code] {
            assert_eq!(
                one(&disk, &ctx("/w"), "parse.rs", source),
                found_by_search("crates/proto/src/links/parse.rs"),
                "{source:?}"
            );
        }
        // A position goes along.
        let mut at = found_by_search("crates/proto/src/links/parse.rs");
        at.line = Some(42);
        at.column = Some(7);
        assert_eq!(one(&disk, &ctx("/w"), "parse.rs:42:7", Source::Code), at);
        // The folder it was written with has to match, whole names from its end.
        assert_eq!(
            one(&disk, &ctx("/w"), "links/parse.rs", Source::Code),
            found_by_search("crates/proto/src/links/parse.rs")
        );
        assert_eq!(one(&disk, &ctx("/w"), "inks/parse.rs", Source::Href), Resolution::of(Kind::Missing));
        assert_eq!(one(&disk, &ctx("/w"), "proto/parse.rs", Source::Href), Resolution::of(Kind::Missing));
        // The metadata is asked first, the search only for what it didn't find.
        let there = Disk::new(&[("/w/parse.rs", "file")]);
        assert_eq!(one(&there, &ctx("/w"), "parse.rs", Source::Code), file("parse.rs", How::Literal));
        assert!(there.searched().is_empty());
    }

    /// §9: `lane_tab.luau` is two files (the app's, the template's): the
    /// person chooses.
    #[test]
    fn a_name_in_two_places_is_ambiguous() {
        let disk = Disk::indexed(&[
            "apps/zgx/ui/screens/chat/lane_tab.luau",
            "apps/zgx/templates/zeron-v2/screens/chat/lane_tab.luau",
            "apps/zgx/ui/screens/chat/lane_tab_test.luau",
        ]);
        let expected = ambiguous(&[
            ("apps/zgx/ui/screens/chat/lane_tab.luau", false),
            ("apps/zgx/templates/zeron-v2/screens/chat/lane_tab.luau", false),
        ]);
        assert_eq!(one(&disk, &ctx("/w"), "lane_tab.luau", Source::Code), expected);
        // The position is the link's, for whichever is chosen.
        let mut at = expected.clone();
        at.line = Some(9);
        assert_eq!(one(&disk, &ctx("/w"), "lane_tab.luau:9", Source::Href), at);
        // The folder narrows it to one.
        assert_eq!(
            one(&disk, &ctx("/w"), "templates/zeron-v2/screens/chat/lane_tab.luau", Source::Href),
            found_by_search("apps/zgx/templates/zeron-v2/screens/chat/lane_tab.luau")
        );
        // A name searched once serves two links to it.
        let answers = disk.run(&ctx("/w"), &[("1", "lane_tab.luau", Source::Code), ("2", "chat/lane_tab.luau", Source::Code)]).unwrap();
        assert_eq!(answers["1"].kind, Kind::Ambiguous);
        assert_eq!(answers["2"].kind, Kind::Ambiguous);
        assert_eq!(disk.searched().last().unwrap(), &vec!["lane_tab.luau".to_string()]);
        // Not one of the answers is a `missing`, and the scripts are told so.
        assert!(!expected.pending);
    }

    /// Exact names first; only when none matches, ignoring the case.
    #[test]
    fn the_name_as_written_wins_over_the_name_in_another_case() {
        let disk = Disk::indexed(&["docs/readme.md", "README.md", "sub/Readme.MD"]);
        assert_eq!(one(&disk, &ctx("/w"), "README.md", Source::Href), found_by_search("README.md"));
        let only_other_case = Disk::indexed(&["docs/readme.md"]);
        assert_eq!(one(&only_other_case, &ctx("/w"), "README.md", Source::Href), found_by_search("docs/readme.md"));
        let two = Disk::indexed(&["docs/readme.md", "sub/Readme.md"]);
        assert_eq!(
            one(&two, &ctx("/w"), "README.md", Source::Href),
            ambiguous(&[("docs/readme.md", false), ("sub/Readme.md", false)])
        );
    }

    /// A link to a folder is only offered folders.
    #[test]
    fn a_folder_link_is_searched_among_folders() {
        let mut disk = Disk::indexed(&["a/lib.rs"]);
        disk.index.push(("crates/lib", "dir"));
        let mut dir = Resolution::of(Kind::WorkspaceDir);
        dir.path = Some("crates/lib".into());
        dir.how = Some(How::Search);
        assert_eq!(one(&disk, &ctx("/w"), "lib/", Source::Href), dir);
        // Without the slash a name may be either; a file's name has a file.
        assert_eq!(one(&disk, &ctx("/w"), "lib.rs", Source::Href), found_by_search("a/lib.rs"));
    }

    /// §9: where the agent `cd`'d comes before the search, and a search is
    /// then not made at all.
    #[test]
    fn the_agent_s_directory_comes_before_a_search() {
        let mut disk = Disk::new(&[("/w/apps/zgx/src/chat.rs", "file")]);
        disk.index = vec![("apps/zgx/src/chat.rs", "file"), ("crates/ui/src/chat.rs", "file")];
        let mut c = ctx("/w");
        c.agent_cmds = vec!["cd apps/zgx && cargo test".into()];
        assert_eq!(one(&disk, &c, "src/chat.rs", Source::Code), file("apps/zgx/src/chat.rs", How::AgentDir));
        assert!(disk.searched().is_empty());
        // Without the `cd`, the search finds both: it can't tell.
        assert_eq!(
            one(&disk, &ctx("/w"), "src/chat.rs", Source::Code),
            ambiguous(&[("apps/zgx/src/chat.rs", false), ("crates/ui/src/chat.rs", false)])
        );
        // A `cd` that doesn't have it leaves it to the search.
        c.agent_cmds = vec!["cd crates".into()];
        let elsewhere = Disk::indexed(&["crates/ui/src/chat.rs"]);
        assert_eq!(one(&elsewhere, &c, "ui/src/chat.rs", Source::Code), file("crates/ui/src/chat.rs", How::Search));
    }

    /// Two of the agent's directories having the name is two places, not
    /// the newest of them; one spelled two ways is one.
    #[test]
    fn two_agent_directories_with_it_are_ambiguous() {
        let disk = Disk::new(&[("/w/a/x.rs", "file"), ("/w/b/x.rs", "file")]);
        let mut c = ctx("/w");
        c.agent_cmds = vec!["cd /w/a".into(), "cd /w/b".into()];
        // Newest first.
        assert_eq!(one(&disk, &c, "x.rs", Source::Href), ambiguous(&[("b/x.rs", false), ("a/x.rs", false)]));
        // Outside the root: said so.
        let away = Disk::new(&[("/o1/x.rs", "file"), ("/o2/x.rs", "file")]);
        c.agent_cmds = vec!["cd /o1".into(), "cd /o2".into()];
        assert_eq!(one(&away, &c, "x.rs", Source::Href), ambiguous(&[("/o2/x.rs", true), ("/o1/x.rs", true)]));
        // The same directory as `/private/…` is the same place.
        let private = Disk::new(&[("/var/p/sub/x.rs", "file"), ("/private/var/p/sub/x.rs", "file")]);
        let mut c = ctx("/var/p");
        c.agent_cmds = vec!["cd /var/p/sub".into(), "cd /private/var/p/sub".into()];
        assert_eq!(one(&private, &c, "x.rs", Source::Href), file("sub/x.rs", How::AgentDir));
        // Outside the root, the same: one directory as `/tmp` and as
        // `/private/tmp`, in either order, is one place.
        let tmp = Disk::new(&[("/tmp/q/x.rs", "file"), ("/private/tmp/q/x.rs", "file")]);
        let mut c = ctx("/w");
        c.agent_cmds = vec!["cd /tmp/q".into(), "cd /private/tmp/q".into()];
        let mut expected = outside("/private/tmp/q/x.rs");
        expected.how = Some(How::AgentDir);
        assert_eq!(one(&tmp, &c, "x.rs", Source::Href), expected, "the newest spelling");
        // …but `/private` as a name of its own isn't one to strip.
        let own = Disk::new(&[("/privateer/x.rs", "file"), ("/er/x.rs", "file")]);
        c.agent_cmds = vec!["cd /privateer".into(), "cd /er".into()];
        assert_eq!(one(&own, &c, "x.rs", Source::Href), ambiguous(&[("/er/x.rs", true), ("/privateer/x.rs", true)]));
        // A file in the literal place wins over a second in an agent's.
        let both = Disk::new(&[("/w/x.rs", "file"), ("/w/a/x.rs", "file")]);
        let mut c = ctx("/w");
        c.agent_cmds = vec!["cd /w/a".into()];
        assert_eq!(one(&both, &c, "x.rs", Source::Href), file("x.rs", How::Literal));
    }

    /// §13: an index still being built has told only some of what it will:
    /// it is not searched, and nothing found is not `missing` but `pending`,
    /// whatever the index has (the scripts ask again).
    #[test]
    fn a_building_index_is_pending_not_missing() {
        let building = Disk::indexed(&["src/other.rs", "deep/parse.rs"]).building();
        let mut pending = Resolution::of(Kind::Missing);
        pending.pending = true;
        assert_eq!(one(&building, &ctx("/w"), "nope.rs", Source::Code), pending);
        assert_eq!(one(&building, &ctx("/w"), "parse.rs", Source::Code), pending);
        // Once it is ready, the same names have their answers.
        let ready = Disk::indexed(&["src/other.rs", "deep/parse.rs"]);
        assert_eq!(one(&ready, &ctx("/w"), "nope.rs", Source::Code), Resolution::of(Kind::Missing));
        assert_eq!(one(&ready, &ctx("/w"), "parse.rs", Source::Code), found_by_search("deep/parse.rs"));
        // What no search was needed for is no one's pending.
        let there = Disk::new(&[("/w/a.rs", "file")]).building();
        assert_eq!(one(&there, &ctx("/w"), "a.rs", Source::Code), file("a.rs", How::Literal));
        assert_eq!(one(&there, &ctx("/w"), "/tmp/x", Source::Href), outside("/tmp/x"));
        assert!(there.searched().is_empty());
        // The metadata's finds stand while it builds.
        let mixed = Disk::new(&[("/w/a.rs", "file")]).building();
        let answers = mixed.run(&ctx("/w"), &[("1", "a.rs", Source::Code), ("2", "b.rs", Source::Code)]).unwrap();
        assert_eq!(answers["1"], file("a.rs", How::Literal));
        assert_eq!(answers["2"], pending);
        // Said to the scripts as `pending = true`, and only then.
        assert!(matches!(pending.to_value().field("pending"), Some(Value::Bool(true))));
        assert!(Resolution::of(Kind::Missing).to_value().field("pending").is_none());
    }

    /// A chat with no folder of its own works in the home folder: walking
    /// it for a name would reach the Desktop, Documents and Downloads, which
    /// macOS asks leave for. Nothing is searched there; as found nothing.
    #[test]
    fn a_home_folder_is_never_searched() {
        for home in ["/Users/me", "/Users/me/", "/home/dev", "~"] {
            let disk = Disk::indexed(&["Documents/parse.rs"]);
            assert_eq!(one(&disk, &ctx(home), "parse.rs", Source::Code), Resolution::of(Kind::Missing), "{home}");
            assert_eq!(one(&disk, &ctx(home), "Documents/parse.rs", Source::Href), Resolution::of(Kind::Missing), "{home}");
            assert!(disk.searched().is_empty(), "{home}");
        }
        // What the metadata finds there is found, as ever.
        let there = Disk::new(&[("/Users/me/a.rs", "file")]);
        assert_eq!(one(&there, &ctx("/Users/me"), "a.rs", Source::Code), file("a.rs", How::Literal));
        // A folder inside home is a root like any.
        let disk = Disk::indexed(&["sub/parse.rs"]);
        assert_eq!(one(&disk, &ctx("/Users/me/proj"), "parse.rs", Source::Code), found_by_search("sub/parse.rs"));
        // One home's candidates don't spend the call's searches on the rest.
        let both = Disk::indexed(&["x/b.rs"]);
        let answers = both.run(&ctx("/Users/me"), &[("1", "a.rs", Source::Code), ("2", "b.rs", Source::Code)]).unwrap();
        assert_eq!(answers["2"], Resolution::of(Kind::Missing));
        assert!(both.searched().is_empty());
    }

    /// An engine with no search, or one that fails: nothing found, the
    /// links that were found already stay found.
    #[test]
    fn a_search_that_fails_finds_nothing() {
        let mut disk = Disk::indexed(&["deep/parse.rs"]);
        disk.broken = true;
        disk.has = vec![("/w/a.rs", "file")];
        let answers = disk
            .run(&ctx("/w"), &[("1", "a.rs", Source::Code), ("2", "parse.rs", Source::Code), ("3", "parse.rs", Source::Href)])
            .unwrap();
        assert_eq!(answers["1"], file("a.rs", How::Literal));
        assert_eq!(answers["2"], Resolution::of(Kind::Missing));
        assert_eq!(answers["3"], Resolution::of(Kind::Missing));
        // A search that answers for none of the names (nothing at all).
        let candidates = [Candidate { id: "a".into(), text: "parse.rs".into(), source: Source::Code }];
        let answer = block_on(resolve(
            &ctx("/w"),
            &candidates,
            |p| std::future::ready(Ok(vec![None; p.len()])),
            |_| std::future::ready(Searched::default()),
        ))
        .unwrap();
        assert_eq!(answer[0].1, Resolution::of(Kind::Missing));
    }

    /// §5.4, §8.5: eight searches to a call, a name once; a path a tool row
    /// names, a `./` path, and a path found by the metadata cost none.
    #[test]
    fn a_call_makes_at_most_eight_searches_for_distinct_names() {
        let mut disk = Disk::indexed(&["n0.rs", "d/n1.rs", "d/n8.rs", "d/n9.rs"]);
        disk.has = vec![("/w/here.rs", "file")];
        let mut candidates: Vec<(String, String, Source)> = (0..10).map(|n| (format!("c{n}"), format!("n{n}.rs"), Source::Code)).collect();
        candidates.push(("twice".into(), "d/n1.rs".into(), Source::Href));
        candidates.push(("again".into(), "n0.rs:3".into(), Source::Code));
        candidates.push(("tool".into(), "n2.rs".into(), Source::Tool));
        candidates.push(("dot".into(), "./n3.rs".into(), Source::Href));
        candidates.push(("here".into(), "here.rs".into(), Source::Code));
        let refs: Vec<(&str, &str, Source)> = candidates.iter().map(|(a, b, c)| (a.as_str(), b.as_str(), *c)).collect();
        let answers = disk.run(&ctx("/w"), &refs).unwrap();
        // One ask for the lot, with the eight first names, each once.
        assert_eq!(disk.searched().len(), 1);
        assert_eq!(disk.searched()[0], (0..8).map(|n| format!("n{n}.rs")).collect::<Vec<_>>());
        assert_eq!(answers["c0"], found_by_search("n0.rs"));
        assert_eq!(answers["c1"], found_by_search("d/n1.rs"));
        assert_eq!(answers["twice"], found_by_search("d/n1.rs"));
        let mut at = found_by_search("n0.rs");
        at.line = Some(3);
        assert_eq!(answers["again"], at);
        // Past the eighth name: not searched, so not found — and not
        // pending either (the index isn't what stopped it).
        assert_eq!(answers["c8"], Resolution::of(Kind::Missing));
        assert_eq!(answers["c9"], Resolution::of(Kind::Missing));
        assert_eq!(answers["tool"], Resolution::of(Kind::Missing));
        assert_eq!(answers["dot"], Resolution::of(Kind::Missing));
        assert_eq!(answers["here"], file("here.rs", How::Literal));
        // Only candidates that need none: no search.
        let quiet = Disk::indexed(&["a.rs"]);
        quiet.run(&ctx("/w"), &[("a", "a.rs", Source::Tool), ("b", "./a.rs", Source::Href), ("c", "/tmp/a.rs", Source::Href), ("d", "self.state", Source::Code)]).unwrap();
        assert!(quiet.searched().is_empty());
        // No root, nowhere to search.
        let mut rootless = ctx("");
        rootless.root = None;
        assert_eq!(one(&quiet, &rootless, "a.rs", Source::Href), Resolution::of(Kind::Missing));
        assert!(quiet.searched().is_empty());
    }

    /// A name with many places offers the first twenty-five of them.
    #[test]
    fn a_search_offers_twenty_five_places_at_most() {
        let paths: Vec<&'static str> = (0..40).map(|n| &*Box::leak(format!("d{n}/mod.rs").into_boxed_str())).collect();
        let disk = Disk::indexed(&paths);
        let answer = one(&disk, &ctx("/w"), "mod.rs", Source::Href);
        assert_eq!(answer.kind, Kind::Ambiguous);
        let places = answer.candidates.unwrap();
        assert_eq!(places.len(), 25);
        assert_eq!(places[0].path, "d0/mod.rs");
        assert_eq!(places[24].path, "d24/mod.rs");
    }

    /// Folders among the places say so, for a menu that opens a folder
    /// and a file differently.
    #[test]
    fn a_folder_among_the_places_says_so() {
        let mut disk = Disk::indexed(&[]);
        disk.index = vec![("crates/lib", "dir"), ("apps/lib", "dir"), ("lib", "file")];
        let answer = one(&disk, &ctx("/w"), "lib", Source::Href);
        assert_eq!(answer.kind, Kind::Ambiguous);
        let places = answer.candidates.clone().unwrap();
        assert_eq!(
            places,
            vec![
                Place { path: "crates/lib".into(), outside: false, dir: true },
                Place { path: "apps/lib".into(), outside: false, dir: true },
                Place { path: "lib".into(), outside: false, dir: false },
            ]
        );
        let v = answer.to_value();
        let Some(Value::List(items)) = v.field("candidates") else { panic!("no candidates") };
        assert!(matches!(items[0].field("dir"), Some(Value::Bool(true))));
        assert!(items[2].field("dir").is_none(), "only said when it is one");
    }

    #[test]
    fn an_ambiguous_answer_goes_to_the_scripts_with_its_places() {
        let mut r = ambiguous(&[("a/x.rs", false), ("/o/x.rs", true)]);
        r.line = Some(4);
        let v = r.to_value();
        assert_eq!(field_text(&v, "kind").as_deref(), Some("ambiguous"));
        assert!(matches!(v.field("line"), Some(Value::Num(n)) if *n == 4.0));
        assert!(v.field("path").is_none() && v.field("pending").is_none());
        let Some(Value::List(places)) = v.field("candidates") else { panic!("no candidates") };
        assert_eq!(places.len(), 2);
        assert_eq!(field_text(&places[0], "path").as_deref(), Some("a/x.rs"));
        assert!(matches!(places[0].field("outside"), Some(Value::Bool(false))));
        assert!(matches!(places[1].field("outside"), Some(Value::Bool(true))));
        assert_eq!(field_text(&found_by_search("a.rs").to_value(), "how").as_deref(), Some("search"));
    }

    #[test]
    fn offline_fails_the_whole_call() {
        let candidates = [Candidate { id: "a".into(), text: "src/a.rs".into(), source: Source::Code }];
        let answer = block_on(resolve(&ctx("/w"), &candidates, |_| std::future::ready(Err("offline".to_string())), no_search));
        assert_eq!(answer.err().as_deref(), Some("offline"));
    }

    #[test]
    fn sixty_five_candidates_are_too_many() {
        let candidates: Vec<Candidate> =
            (0..65).map(|n| Candidate { id: n.to_string(), text: "a.rs".into(), source: Source::Href }).collect();
        let answer = block_on(resolve(&ctx("/w"), &candidates, |_| std::future::ready(Ok(vec![])), no_search));
        assert!(answer.is_err());
        let answer = block_on(resolve(&ctx("/w"), &candidates[..64], |p| std::future::ready(Ok(vec![None; p.len()])), no_search));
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
