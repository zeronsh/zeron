//! The resolver behind a reply's links (plan §5.3, §5.5, §13, §16.1): what
//! each link or inline code of a reply is and where it goes, as far as the
//! filesystem says. Pure but for the two asks it is handed — the metadata
//! of paths and a search of the root by name — so desktop (`apps/zgx`, asking
//! the engine for the scripts) and mobile (`crates/mobile`, asking a host)
//! make one decision of the same rules: `is_home` is never searched, at most
//! eight searches a call, at most twenty-five places offered, the first step
//! that finds anything decides, and a place reached by two spellings
//! (`/private/…`) is one.

use std::collections::{HashMap, HashSet};
use std::future::Future;

use super::{self as proto, cd, chat as chat_link, detect, web, Doc, LinkKind, LinkRef, ParseContext, Source};

/// What a path is on its device: `kind` as the scripts say it ("dir", where
/// the engine says "directory").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostMeta {
    /// `"file"`, `"dir"` or `"other"`.
    pub kind: &'static str,
    pub size: Option<u64>,
    pub mime: Option<String>,
}

/// One file or folder a name search found: `path` from the root, `kind` as
/// `HostMeta`'s ("file" | "dir"; a symlink or anything else isn't offered).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameHit {
    pub path: String,
    pub kind: &'static str,
}

/// What searching the root for some names found (L5, §5.3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Searched {
    /// The root's index hadn't finished its first scan when asked: nothing
    /// was searched (a search would wait out the engine's two seconds for
    /// it), and "found nothing" is no answer (§13).
    pub building: bool,
    /// Per name asked, in order: what the engine found (at most its 200). A
    /// name whose search failed has none, like an engine with no search.
    pub hits: Vec<Vec<NameHit>>,
}

/// The most candidates one call takes (§16.1).
pub const MAX_CANDIDATES: usize = 64;
/// The agent's directories tried for a bare path (§5.3 L4), newest first.
pub const MAX_AGENT_DIRS: usize = 4;
/// The most searches one call makes (§5.4, §8.5), a name wanted by several
/// candidates counted once. A candidate past them is searched for no more
/// than an old engine's: nothing found.
pub const MAX_SEARCHES: usize = 8;
/// The most places a search offers for one link (§5.3 L5).
pub const MAX_SEARCH_PLACES: usize = 25;

/// What a reply's links are resolved against (§5.1), as `links.resolve` gets
/// it.
#[derive(Debug, Clone)]
pub struct Ctx {
    pub root: Option<String>,
    pub base_dir: Option<String>,
    pub doc: Doc,
    /// Exec commands above the reply, oldest first.
    pub agent_cmds: Vec<String>,
    /// The owner's chat is on another device than the one asking.
    pub remote: bool,
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: String,
    pub text: String,
    pub source: Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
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
    pub fn word(self) -> &'static str {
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
pub enum How {
    Literal,
    Stripped,
    AgentDir,
    Search,
}

impl How {
    pub fn word(self) -> &'static str {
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
pub struct Resolution {
    pub kind: Kind,
    /// `workspace_*`: from the root; `outside_*`: whole.
    pub path: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub end_line: Option<u32>,
    pub how: Option<How>,
    /// `chat`: the id and the workspace the link names.
    pub chat: Option<(String, Option<String>)>,
    /// `web`: the validated URL.
    pub url: Option<String>,
    pub loopback_port: Option<u16>,
    /// `ambiguous`: each place it might be, in step order.
    pub candidates: Option<Vec<Place>>,
    /// The root's index was still being built when a search was needed: not
    /// all of it was searched, so a `missing` is no verdict (§13).
    pub pending: bool,
}

impl Resolution {
    pub fn of(kind: Kind) -> Resolution {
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

    pub fn not_link() -> Resolution {
        Resolution::of(Kind::NotLink)
    }

    pub fn at(mut self, link: &LinkRef) -> Resolution {
        self.line = link.line;
        self.column = link.column;
        self.end_line = link.end_line;
        self
    }
}

/// One of an `ambiguous` answer's places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub path: String,
    /// Outside the root (`path` is then whole).
    pub outside: bool,
    /// A folder.
    pub dir: bool,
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
#[doc(hidden)]
pub fn strip_root_tail(root: &str, written: &str) -> Option<String> {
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
#[doc(hidden)]
pub fn basename(written: &str) -> &str {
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
pub async fn resolve<F, Fut, S, SFut>(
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
#[cfg(test)]
mod tests {
    use super::*;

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

    /// A disk (whole paths and their kinds) whose root index holds the same,
    /// searched by name as the engine does; the searches it was asked.
    struct Host {
        disk: Vec<(&'static str, &'static str)>,
        root: &'static str,
        building: bool,
        searched: std::cell::RefCell<Vec<Vec<String>>>,
    }

    impl Host {
        fn new(root: &'static str, disk: &[(&'static str, &'static str)]) -> Host {
            Host { disk: disk.to_vec(), root, building: false, searched: Default::default() }
        }

        fn run(&self, agent_cmds: &[&str], candidates: &[(&str, Source)]) -> Vec<Resolution> {
            let ctx = Ctx {
                root: Some(self.root.into()),
                base_dir: None,
                doc: Doc::Chat,
                agent_cmds: agent_cmds.iter().map(|c| c.to_string()).collect(),
                remote: false,
            };
            let candidates: Vec<Candidate> = candidates
                .iter()
                .enumerate()
                .map(|(i, (text, source))| Candidate { id: i.to_string(), text: text.to_string(), source: *source })
                .collect();
            block_on(resolve(
                &ctx,
                &candidates,
                |paths| {
                    let out = paths
                        .iter()
                        .map(|p| {
                            self.disk.iter().find(|(d, _)| d == p).map(|(_, kind)| HostMeta { kind, size: None, mime: None })
                        })
                        .collect();
                    std::future::ready(Ok(out))
                },
                |names| {
                    let prefix = format!("{}/", self.root);
                    let hits = names
                        .iter()
                        .map(|n| {
                            if self.building {
                                return Vec::new();
                            }
                            self.disk
                                .iter()
                                .filter_map(|(path, kind)| Some((path.strip_prefix(prefix.as_str())?, *kind)))
                                .filter(|(path, _)| basename(path).to_lowercase().contains(&n.to_lowercase()))
                                .map(|(path, kind)| NameHit { path: path.to_string(), kind })
                                .collect()
                        })
                        .collect();
                    self.searched.borrow_mut().push(names);
                    std::future::ready(Searched { building: self.building, hits })
                },
            ))
            .unwrap()
            .into_iter()
            .map(|(_, r)| r)
            .collect()
        }
    }

    #[test]
    fn the_steps_decide_in_order() {
        let host = Host::new(
            "/w/proj",
            &[
                ("/w/proj/src/a.rs", "file"),
                ("/w/proj/crates/x/src/lib.rs", "file"),
                ("/w/proj/crates/y/src/lib.rs", "file"),
                ("/w/proj/crates/x/src/only.rs", "file"),
            ],
        );
        let r = host.run(&["cd crates/x"], &[("src/a.rs", Source::Href), ("src/lib.rs", Source::Href), ("src/only.rs", Source::Code)]);
        // L1: as written.
        assert_eq!((r[0].kind, r[0].how, r[0].path.as_deref()), (Kind::WorkspaceFile, Some(How::Literal), Some("src/a.rs")));
        // L4 before L5: the agent's folder, though a search would find two.
        assert_eq!((r[1].how, r[1].path.as_deref()), (Some(How::AgentDir), Some("crates/x/src/lib.rs")));
        assert_eq!((r[2].how, r[2].path.as_deref()), (Some(How::AgentDir), Some("crates/x/src/only.rs")));
        assert_eq!(host.searched.borrow().len(), 0, "nothing needed a search");
        // Without the `cd`, two places ⇒ ambiguous, in index order.
        let r = host.run(&[], &[("src/lib.rs", Source::Href), ("only.rs", Source::Href)]);
        assert_eq!(r[0].kind, Kind::Ambiguous);
        let paths: Vec<&str> = r[0].candidates.as_ref().unwrap().iter().map(|p| p.path.as_str()).collect();
        assert_eq!(paths, ["crates/x/src/lib.rs", "crates/y/src/lib.rs"]);
        assert_eq!((r[1].kind, r[1].how), (Kind::WorkspaceFile, Some(How::Search)));
    }

    #[test]
    fn a_building_index_is_no_verdict_and_a_home_is_not_searched() {
        let mut host = Host::new("/w/proj", &[("/w/proj/src/a.rs", "file")]);
        host.building = true;
        let r = host.run(&[], &[("a.rs", Source::Href)]);
        assert_eq!((r[0].kind, r[0].pending), (Kind::Missing, true));
        // A home folder: asked nothing, so nothing is pending either.
        let home = Host::new("/Users/me", &[("/Users/me/notes/a.rs", "file")]);
        let r = home.run(&[], &[("a.rs", Source::Href)]);
        assert_eq!((r[0].kind, r[0].pending), (Kind::Missing, false));
        assert!(home.searched.borrow().is_empty());
    }

    #[test]
    fn a_call_searches_eight_names_at_most_and_each_once() {
        let host = Host::new("/w/p", &[]);
        let texts: Vec<String> = (0..10).map(|i| format!("n{i}.rs")).collect();
        let mut candidates: Vec<(&str, Source)> = texts.iter().map(|t| (t.as_str(), Source::Href)).collect();
        candidates.push(("n0.rs", Source::Code));
        host.run(&[], &candidates);
        let searched = host.searched.borrow();
        assert_eq!(searched.len(), 1);
        assert_eq!(searched[0].len(), MAX_SEARCHES);
        assert_eq!(searched[0][0], "n0.rs");
    }

    #[test]
    fn the_same_place_by_two_spellings_is_one() {
        let host = Host::new("/w/p", &[("/w/p/a/x.rs", "file"), ("/private/w/p/a/x.rs", "file")]);
        let r = host.run(&["cd /private/w/p/a", "cd /w/p/a"], &[("x.rs", Source::Href)]);
        // Both are the agent's folders, and one is the other under its
        // `/private` name: one place, so one answer, not an ambiguous two.
        assert_eq!((r[0].kind, r[0].path.as_deref(), r[0].how), (Kind::WorkspaceFile, Some("a/x.rs"), Some(How::AgentDir)));
    }

    #[test]
    fn at_most_sixty_four_candidates() {
        let ctx = Ctx { root: None, base_dir: None, doc: Doc::Chat, agent_cmds: vec![], remote: false };
        let many: Vec<Candidate> =
            (0..65).map(|i| Candidate { id: i.to_string(), text: "a".into(), source: Source::Href }).collect();
        let out = block_on(resolve(
            &ctx,
            &many,
            |_| std::future::ready(Ok(Vec::new())),
            |names| std::future::ready(Searched { building: false, hits: vec![Vec::new(); names.len()] }),
        ));
        assert!(out.is_err());
    }

    #[test]
    fn a_search_offers_twenty_five_places_at_most() {
        let disk: Vec<(&'static str, &'static str)> =
            (0..30).map(|i| (&*Box::leak(format!("/w/p/d{i}/x.rs").into_boxed_str()), "file")).collect();
        let host = Host::new("/w/p", &disk);
        let r = host.run(&[], &[("x.rs", Source::Href)]);
        assert_eq!(r[0].kind, Kind::Ambiguous);
        let places = r[0].candidates.as_ref().unwrap();
        assert_eq!(places.len(), MAX_SEARCH_PLACES);
        // The first ones the index gave, in its order.
        assert_eq!(places[0].path, "d0/x.rs");
        assert_eq!(places[24].path, "d24/x.rs");
    }
}
