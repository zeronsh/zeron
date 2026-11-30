//! `parse(target, ctx)` (plan §5.2): a link target plus its render context →
//! `LinkRef`. Pure, no I/O. Covers the file schemes (`zeron-file:`, `file://`,
//! `sandbox:`) and plain absolute/relative paths; chat targets get
//! `LinkKind::Chat` (via `chat.rs`), validated web/mail targets `LinkKind::Web`,
//! `vscode|cursor|windsurf://file/<abs>` go through the file pipeline as
//! `LinkKind::EditorFile` (§7b), and other scheme-like targets `LinkKind::Unknown`
//! — except a URL that fails `web::validate`, which is not a link at all.
//!
//! Ported from `apps/zgx/ui/screens/chat/file_links.luau` `resolve`, with the
//! plan's changes: `sandbox:`, `~/` home inference, `./`/`../` against
//! `base_dir`, directory targets (`dir`), and ASCII-only trimming.

use super::{chat, detect, position, web, LinkKind, LinkRef};
use detect::{position_shape, scheme_name, NON_FILE_SCHEMES};

/// Which document the link was written in (plan §5.1): joining rules for
/// bare relative paths differ (rule 4 — a preview's Markdown links join
/// `base_dir`, chat and inline code join `root`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doc {
    Chat,
    Preview,
}

/// Where the target came from — the `source` of a `links.resolve` candidate
/// (plan §16.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A Markdown link's target — always a link, resolved fully.
    Href,
    /// Inline code — detected as a path candidate first.
    Code,
    /// A tool row's path — exact: never looked up.
    Tool,
}

/// Render context, built once per transcript / lane / preview (plan §5.1),
/// plus the candidate's source.
#[derive(Debug, Clone, Copy)]
pub struct ParseContext<'a> {
    /// Absolute cwd of the owning chat — the panel's boundary.
    pub root: Option<&'a str>,
    /// Folder containing the document; equal to `root` for chat.
    pub base_dir: Option<&'a str>,
    pub doc: Doc,
    pub source: Source,
}

/// Parse `target` into a `LinkRef`. Non-file schemes yield their `LinkKind`
/// (`Chat`/`Web`/`EditorFile`/`ZeronRoute`/`Unknown`); `None` only when the
/// target is unusable outright: a web URL failing `web::validate`, bad
/// percent-encoding, line 0, a backwards range, control characters, or
/// `.`/`..` segments that climb.
pub fn parse(target: &str, ctx: &ParseContext) -> Option<LinkRef> {
    let raw = trim_ascii(target);
    if raw.is_empty() {
        return None;
    }

    if let Some(mention) = raw.strip_prefix("zeron-file:") {
        return mention_ref(raw, mention);
    }
    // Chat links (plan §4): the id is percent-decoded before validation.
    if let Some((id, workspace)) = chat::chat_id_of(raw) {
        return Some(non_path(raw, LinkKind::Chat { id: id.clone(), workspace }, id));
    }

    let mut editor_file = false;
    let mut body = raw;
    if let Some(rest) = editor_file_rest(raw) {
        // `vscode|cursor|windsurf://file/<abs>`: the file pipeline with an
        // editor preference (plan §7b). No `/…` after `file` ⇒ just unknown.
        if !rest.starts_with('/') {
            return Some(non_path(raw, LinkKind::Unknown, raw.to_string()));
        }
        editor_file = true;
        body = rest;
    } else if scheme_is(raw, "mailto") || scheme_is(raw, "http") || scheme_is(raw, "https") {
        // A URL that fails validation is not a link at all (plan §7b).
        return if web::validate(raw) {
            Some(non_path(raw, LinkKind::Web, raw.to_string()))
        } else {
            None
        };
    } else if web::is_zeron_route(raw) {
        // `zeron://settings/…`, `zeron://notification/…`: routed inside the
        // app (`zeron://open/chat/…` was already classified `Chat` above;
        // one rejected there is `Unknown`, never routed).
        return Some(non_path(raw, LinkKind::ZeronRoute, raw.to_string()));
    } else if let Some(rest) = raw.strip_prefix("sandbox:") {
        // An absolute path on the chat's machine; openable outside root.
        if !rest.starts_with('/') || rest.starts_with("//") {
            return None;
        }
        if rest.bytes().any(|b| b == 0 || b == b'\t' || b == b'\n')
            || rest.contains('…')
            || rest.split('/').any(|seg| seg == "...")
        {
            return None;
        }
        body = rest;
    } else if let Some(rest) = raw.strip_prefix("file://") {
        if !rest.starts_with('/') || rest.contains('?') {
            return None;
        }
        body = rest;
    } else if raw.contains("://") {
        return Some(non_path(raw, LinkKind::Unknown, raw.to_string()));
    }

    // A non-file scheme (`zeron-chat:`, `tel:`, `localhost:`-like) must be
    // rejected before the position split, or `:12345` reads as a line number.
    // But when what follows the `:` is exactly a position (`Makefile:12`,
    // `LICENSE:5`), the target is a path with a line — unless the name is a
    // known non-file scheme.
    if let Some(name) = scheme_name(body) {
        let rest = &body[name.len() + 1..];
        let position_like = position_shape(rest);
        if !position_like || NON_FILE_SCHEMES.iter().any(|s| name.eq_ignore_ascii_case(s)) {
            return Some(non_path(raw, LinkKind::Unknown, raw.to_string()));
        }
    }

    let (path, pos) = match position::split(body) {
        position::Split::Invalid => return None,
        position::Split::Plain(p) => (p, None),
        position::Split::At(p, pos) => (p, Some(pos)),
    };
    let path = if path.contains('%') { decode(&path).unwrap_or(path) } else { path };
    let dir = path.len() > 1 && path.ends_with('/');
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        return None;
    }

    let mut needs_lookup = false;
    let absolute: Option<String>;
    let mut relative: Option<String> = None;

    if path.starts_with('/') {
        if path.starts_with("//") || path == "/" || !clean(path) {
            return None;
        }
        absolute = Some(path.to_string());
    } else if path.starts_with('~') {
        let rest = path.strip_prefix("~/")?;
        let home = ctx.root.and_then(infer_home)?;
        let abs = format!("{home}/{rest}");
        if !clean(&abs) {
            return None;
        }
        absolute = Some(abs);
    } else if path.starts_with("./") || path.starts_with("../") || path == "." || path == ".." {
        // `./x`, `../x`: the writer named the root — join `base_dir`,
        // normalize, never look up (plan §5.2 rule 3).
        let base = ctx.base_dir.or(ctx.root)?;
        let abs = join_normalize(base, path);
        if !clean(&abs) {
            return None;
        }
        absolute = Some(abs);
    } else {
        if !clean(path) {
            return None;
        }
        // A bare relative path (plan §5.2 rule 4): rooted at `root` in chat
        // and for inline code; a Markdown link in a preview is rooted at the
        // document's folder (`base_dir`), normalized to an absolute path —
        // rule 5 below then turns it relative to `root`. Tool rows are exact
        // paths: never looked up.
        needs_lookup = ctx.source != Source::Tool;
        if ctx.doc == Doc::Preview && ctx.source == Source::Href {
            let base = ctx.base_dir.or(ctx.root)?;
            absolute = Some(join_normalize(base, path));
            // Only rule 5 below sets `relative`: a `base_dir` outside root
            // means no in-root relative form exists.
            relative = None;
        } else {
            absolute = None;
            relative = Some(path.to_string());
        }
    }

    // Rule 5: an absolute path inside root also gets its relative form
    // (comparing with any `/private` prefix and extra `/` removed).
    if let (Some(abs), Some(root)) = (&absolute, ctx.root) {
        if let Some(rel) = inside(abs, root) {
            relative = Some(rel);
        }
    }

    let (line, column, end_line) = match pos {
        Some(p) => (Some(p.line), p.column, p.end_line),
        None => (None, None, None),
    };
    Some(LinkRef {
        raw: raw.to_string(),
        kind: if editor_file { LinkKind::EditorFile } else { LinkKind::Path },
        written: path.to_string(),
        absolute,
        relative,
        needs_lookup,
        dir,
        line,
        column,
        end_line,
    })
}

/// A target that is not a file path: `raw` kept, no position, no lookup.
fn non_path(raw: &str, kind: LinkKind, written: String) -> LinkRef {
    LinkRef {
        raw: raw.to_string(),
        kind,
        written,
        absolute: None,
        relative: None,
        needs_lookup: false,
        dir: false,
        line: None,
        column: None,
        end_line: None,
    }
}

/// The `/…` after `vscode|cursor|windsurf://file` (scheme case-insensitive),
/// or `None` when the target is not an editor-file URL.
fn editor_file_rest(raw: &str) -> Option<&str> {
    const MARK: &[u8] = b"://file";
    for scheme in ["vscode", "cursor", "windsurf"] {
        let prefix = scheme.len() + MARK.len();
        let b = raw.as_bytes();
        if b.len() >= prefix
            && b[..scheme.len()].eq_ignore_ascii_case(scheme.as_bytes())
            && b[scheme.len()..prefix].eq_ignore_ascii_case(MARK)
        {
            return Some(&raw[prefix..]);
        }
    }
    None
}

/// `raw` starts with scheme `want` followed by `:` (case-insensitive).
fn scheme_is(raw: &str, want: &str) -> bool {
    let b = raw.as_bytes();
    let w = want.as_bytes();
    b.len() > w.len() && b[w.len()] == b':' && b[..w.len()].eq_ignore_ascii_case(w)
}

/// A `zeron-file:` mention: strict percent-decoding that must re-encode
/// exactly, no scheme-like `:`, no leading `/`; a trailing `/` means a folder.
fn mention_ref(raw: &str, mention: &str) -> Option<LinkRef> {
    let path = decode(mention)?;
    if encode(&path) != mention || path.contains(':') || path.starts_with('/') {
        return None;
    }
    let dir = path.len() > 1 && path.ends_with('/');
    let stripped = path.trim_end_matches('/');
    if stripped.is_empty() || !clean(stripped) {
        return None;
    }
    Some(LinkRef {
        raw: raw.to_string(),
        kind: LinkKind::Path,
        written: stripped.to_string(),
        absolute: None,
        relative: Some(stripped.to_string()),
        needs_lookup: false,
        dir,
        line: None,
        column: None,
        end_line: None,
    })
}

/// Trim ASCII whitespace only; a trailing NBSP is a legitimate part of a
/// macOS file name (t3code `trimAscii`).
fn trim_ascii(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

/// No `\`, `?` or control characters; no empty (but the leading one of an
/// absolute path), `.` or `..` segment.
fn clean(path: &str) -> bool {
    if path.contains('\\') || path.contains('?') || path.chars().any(char::is_control) {
        return false;
    }
    for (i, part) in path.split('/').enumerate() {
        if (part.is_empty() && i != 0) || part == "." || part == ".." {
            return false;
        }
    }
    true
}

/// `path` inside `root`: its relative rest — empty string when the target is
/// the root itself, so the resolver doesn't take it for an outside path.
/// Compared with any `/private` prefix removed (macOS `/tmp` ↔ `/private/tmp`).
pub fn inside(path: &str, root: &str) -> Option<String> {
    fn deprivate(p: &str) -> &str {
        p.strip_prefix("/private").unwrap_or(p)
    }
    let root = deprivate(root).trim_end_matches('/');
    let path = deprivate(path);
    if path == root {
        return Some(String::new());
    }
    path.strip_prefix(format!("{root}/").as_str()).map(str::to_string)
}

/// Whether `root` is a home folder itself: `~`, or `/Users/<u>` /
/// `/home/<u>` (the rule `parse` infers home by), a trailing `/` allowed. A
/// chat with no folder of its own works there, and nothing should walk it
/// for a name (its Desktop, Documents, Downloads ask the person's leave).
pub fn is_home(root: &str) -> bool {
    let root = root.trim_end_matches('/');
    root == "~" || infer_home(root).is_some_and(|home| home == root)
}

/// Home inferred from a root like `/Users/<u>/…` or `/home/<u>/…` (t3code
/// `inferHomeFromCwd`).
fn infer_home(root: &str) -> Option<&str> {
    let mut parts = root.split('/').filter(|s| !s.is_empty());
    let first = parts.next()?;
    if first != "Users" && first != "home" {
        return None;
    }
    parts.next()?;
    // Rebuild `/Users/<u>` / `/home/<u>` without scanning twice.
    let mut len = 0;
    let mut seen = 0;
    for (i, seg) in root.split('/').enumerate() {
        if seg.is_empty() && i == 0 {
            continue;
        }
        len += seg.len() + 1;
        seen += 1;
        if seen == 2 {
            break;
        }
    }
    Some(&root[..len])
}

/// Join `base` and a `./`/`../` path, normalizing `.`/`..` segments (POSIX,
/// no symlink resolution; `..` above `/` clamps).
fn join_normalize(base: &str, rel: &str) -> String {
    let mut stack: Vec<&str> = Vec::new();
    for part in base.split('/').chain(rel.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            p => stack.push(p),
        }
    }
    format!("/{}", stack.join("/"))
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Strict percent-decoding: every `%` needs two hex digits, the result valid
/// UTF-8.
pub(crate) fn decode(raw: &str) -> Option<String> {
    let b = raw.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if i + 3 > b.len() {
                return None;
            }
            out.push(hex(b[i + 1])? << 4 | hex(b[i + 2])?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// As `zeron-file:` encodes: everything but `[A-Za-z0-9-._~/]` percent-encoded.
fn encode(path: &str) -> String {
    let mut out = String::new();
    for &b in path.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(b as char)
            }
            _ => out.push_str(format!("%{b:02X}").as_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "/Users/me/repo";

    #[test]
    fn a_home_folder_is_a_home() {
        for home in ["~", "/Users/me", "/Users/me/", "/home/dev", "~/"] {
            assert!(is_home(home), "{home}");
        }
        for not in ["/Users/me/repo", "/home/dev/proj", "/Users", "/home", "/", "", "/work/Users/me", "/tmp", "/Users/me/~"] {
            assert!(!is_home(not), "{not}");
        }
    }

    fn chat() -> ParseContext<'static> {
        ParseContext { root: Some(ROOT), base_dir: Some(ROOT), doc: Doc::Chat, source: Source::Href }
    }

    fn preview() -> ParseContext<'static> {
        ParseContext { root: Some(ROOT), base_dir: Some("/Users/me/repo/docs"), doc: Doc::Preview, source: Source::Href }
    }

    #[test]
    fn bare_relative_needs_lookup() {
        let r = parse("src/a.rs:12", &chat()).unwrap();
        assert_eq!(r.written, "src/a.rs");
        assert_eq!(r.relative.as_deref(), Some("src/a.rs"));
        assert_eq!(r.absolute, None);
        assert!(r.needs_lookup);
        assert_eq!(r.line, Some(12));
        assert!(!r.dir);
        // In a preview, a Markdown link joins the document's folder; inline
        // code joins the root (plan §5.2 rule 4).
        let r = parse("a.md", &preview()).unwrap();
        assert_eq!(r.absolute.as_deref(), Some("/Users/me/repo/docs/a.md"));
        assert_eq!(r.relative.as_deref(), Some("docs/a.md"));
        assert!(r.needs_lookup);
        let code = ParseContext { source: Source::Code, ..preview() };
        let r = parse("src/a.rs", &code).unwrap();
        assert_eq!(r.absolute, None);
        assert_eq!(r.relative.as_deref(), Some("src/a.rs"));
        assert!(r.needs_lookup);
        // Tool rows are exact paths: no lookup.
        let tool = ParseContext { source: Source::Tool, ..chat() };
        assert!(!parse("src/a.rs", &tool).unwrap().needs_lookup);
        // A folder.
        let r = parse("src/", &chat()).unwrap();
        assert!(r.dir);
        assert_eq!(r.written, "src");
    }

    #[test]
    fn absolute_paths() {
        let r = parse("/tmp/x.log", &chat()).unwrap();
        assert_eq!(r.absolute.as_deref(), Some("/tmp/x.log"));
        assert_eq!(r.relative, None, "outside root");
        assert!(!r.needs_lookup);
        // Inside root → relative too.
        let r = parse("/Users/me/repo/src/a.rs", &chat()).unwrap();
        assert_eq!(r.relative.as_deref(), Some("src/a.rs"));
        // `/private` prefix compares equal.
        let ctx = ParseContext { root: Some("/tmp"), base_dir: Some("/tmp"), doc: Doc::Chat, source: Source::Href };
        let r = parse("/private/tmp/x.log", &ctx).unwrap();
        assert_eq!(r.relative.as_deref(), Some("x.log"));
        // Not links.
        assert_eq!(parse("/", &chat()), None);
        assert_eq!(parse("//host/share", &chat()), None);
    }

    #[test]
    fn home_expansion() {
        let r = parse("~/notes.md", &chat()).unwrap();
        assert_eq!(r.absolute.as_deref(), Some("/Users/me/notes.md"));
        assert_eq!(r.relative, None);
        // Linux-style home.
        let ctx = ParseContext { root: Some("/home/me/repo"), base_dir: None, doc: Doc::Chat, source: Source::Href };
        assert_eq!(parse("~/n.md", &ctx).unwrap().absolute.as_deref(), Some("/home/me/n.md"));
        // No inferable home → not a link.
        let ctx = ParseContext { root: Some("/opt/repo"), base_dir: None, doc: Doc::Chat, source: Source::Href };
        assert_eq!(parse("~/n.md", &ctx), None);
        assert_eq!(parse("~other/n.md", &chat()), None);
    }

    #[test]
    fn dot_paths_join_base_dir() {
        let r = parse("./a.rs", &preview()).unwrap();
        assert_eq!(r.absolute.as_deref(), Some("/Users/me/repo/docs/a.rs"));
        assert_eq!(r.relative.as_deref(), Some("docs/a.rs"));
        assert!(!r.needs_lookup);
        assert_eq!(r.written, "./a.rs");
        let r = parse("../src/a.rs#L12", &preview()).unwrap();
        assert_eq!(r.absolute.as_deref(), Some("/Users/me/repo/src/a.rs"));
        assert_eq!(r.relative.as_deref(), Some("src/a.rs"));
        assert_eq!(r.line, Some(12));
        // Climbing out of root stays absolute.
        let ctx = ParseContext { root: Some(ROOT), base_dir: Some(ROOT), doc: Doc::Chat, source: Source::Href };
        let r = parse("../elsewhere/b.rs", &ctx).unwrap();
        assert_eq!(r.absolute.as_deref(), Some("/Users/me/elsewhere/b.rs"));
        assert_eq!(r.relative, None);
        // No base at all → not a link.
        let ctx = ParseContext { root: None, base_dir: None, doc: Doc::Chat, source: Source::Href };
        assert_eq!(parse("./a.rs", &ctx), None);
    }

    #[test]
    fn the_root_itself_is_an_empty_relative() {
        for target in ["./", "/Users/me/repo/", "/Users/me/repo"] {
            let r = parse(target, &chat()).unwrap();
            assert_eq!(r.relative.as_deref(), Some(""), "{target}");
        }
        assert!(parse("./", &chat()).unwrap().dir);
    }

    #[test]
    fn schemes_rejected_before_positions() {
        // `:12345` must not read as a line number on a scheme-like target.
        // A numeric tail is a valid chat id, so `zeron-chat:12345` is a chat.
        assert_eq!(
            parse("zeron-chat:12345", &chat()).unwrap().kind,
            LinkKind::Chat { id: "12345".to_string(), workspace: None }
        );
        assert_eq!(parse("zeron:12", &chat()).unwrap().kind, LinkKind::Unknown);
        for t in ["tel:123", "localhost:3000", "data:4"] {
            assert_eq!(parse(t, &chat()).unwrap().kind, LinkKind::Unknown, "{t}");
        }
        // Real schemes have no `.`: `mod.rs:12` stays a file with a line.
        let r = parse("mod.rs:12", &chat()).unwrap();
        assert_eq!(r.written, "mod.rs");
        assert_eq!(r.line, Some(12));
        // Extensionless names with a line are paths too (plan §4).
        for t in ["Makefile:12", "Dockerfile:3", "LICENSE:5"] {
            let r = parse(t, &chat()).unwrap();
            assert_eq!(r.written, t.split(':').next().unwrap(), "{t}");
            assert!(r.line.is_some(), "{t}");
        }
    }

    #[test]
    fn preview_base_dir_outside_root_has_no_relative() {
        let ctx = ParseContext {
            root: Some(ROOT),
            base_dir: Some("/Users/me/other/docs"),
            doc: Doc::Preview,
            source: Source::Href,
        };
        let r = parse("a.md", &ctx).unwrap();
        assert_eq!(r.absolute.as_deref(), Some("/Users/me/other/docs/a.md"));
        assert_eq!(r.relative, None);
        assert!(r.needs_lookup);
    }

    #[test]
    fn file_url() {
        let r = parse("file:///Users/me/repo/src/a.rs:3", &chat()).unwrap();
        assert_eq!(r.absolute.as_deref(), Some("/Users/me/repo/src/a.rs"));
        assert_eq!(r.relative.as_deref(), Some("src/a.rs"));
        assert_eq!(r.line, Some(3));
        assert_eq!(parse("file://etc/x", &chat()), None);
        assert_eq!(parse("file:///x?y=1", &chat()), None);
    }

    #[test]
    fn sandbox_absolute_openable_outside_root() {
        let r = parse("sandbox:/Users/me/x/a.rs#L3", &chat()).unwrap();
        assert_eq!(r.absolute.as_deref(), Some("/Users/me/x/a.rs"));
        assert_eq!(r.relative, None, "outside root — still openable");
        assert!(!r.needs_lookup);
        assert_eq!(r.line, Some(3));
        assert_eq!(parse("sandbox://host/x", &chat()), None);
        assert_eq!(parse("sandbox:relative/x", &chat()), None);
        assert_eq!(parse("sandbox:/a/…/b.rs", &chat()), None);
        assert_eq!(parse("sandbox:/a/.../b.rs", &chat()), None);
        assert_eq!(parse("sandbox:/a\tb.rs", &chat()), None);
    }

    #[test]
    fn zeron_file_mentions() {
        let r = parse("zeron-file:src/config.rs", &chat()).unwrap();
        assert_eq!(r.relative.as_deref(), Some("src/config.rs"));
        assert!(!r.needs_lookup);
        let r = parse("zeron-file:src/a%20b.rs", &chat()).unwrap();
        assert_eq!(r.written, "src/a b.rs");
        // A folder mention keeps its `/` as `dir`.
        let r = parse("zeron-file:src/", &chat()).unwrap();
        assert!(r.dir);
        assert_eq!(r.written, "src");
        // Bad encoding / escaping / absolute / schemish are not links.
        assert_eq!(parse("zeron-file:src/a%zz.rs", &chat()), None);
        assert_eq!(parse("zeron-file:src/a%2fb.rs", &chat()), None, "must re-encode exactly");
        assert_eq!(parse("zeron-file:/abs.rs", &chat()), None);
        assert_eq!(parse("zeron-file:../x.rs", &chat()), None);
        assert_eq!(parse("zeron-file:a.rs:12", &chat()), None);
    }

    #[test]
    fn positions_gate_the_whole_target() {
        assert_eq!(parse("src/a.rs:0", &chat()), None);
        assert_eq!(parse("src/a.rs:20-12", &chat()), None);
        assert_eq!(parse("src/a.rs#L0", &chat()), None);
        let r = parse("src/a.rs:12:5", &chat()).unwrap();
        assert_eq!((r.line, r.column), (Some(12), Some(5)));
        let r = parse("src/a.rs:12-20", &chat()).unwrap();
        assert_eq!((r.line, r.end_line), (Some(12), Some(20)));
    }

    #[test]
    fn ascii_trim_keeps_nbsp() {
        let r = parse("  \tsrc/a.rs\n", &chat()).unwrap();
        assert_eq!(r.written, "src/a.rs");
        let r = parse("src/a.rs\u{00A0}", &chat()).unwrap();
        assert_eq!(r.written, "src/a.rs\u{00A0}", "NBSP is part of the name");
        assert_eq!(parse("   ", &chat()), None);
    }

    #[test]
    fn non_file_targets_have_their_kind() {
        assert_eq!(parse("https://example.com/a", &chat()).unwrap().kind, LinkKind::Web);
        assert_eq!(parse("mailto:a@b.c", &chat()).unwrap().kind, LinkKind::Web);
        assert_eq!(
            parse("zeron-chat:abc", &chat()).unwrap().kind,
            LinkKind::Chat { id: "abc".to_string(), workspace: None }
        );
        assert_eq!(
            parse("zeron://open/chat/abc?workspace=w1", &chat()).unwrap().kind,
            LinkKind::Chat { id: "abc".to_string(), workspace: Some("w1".to_string()) }
        );
        for t in ["zeron://settings/x", "zeron://notification/x"] {
            assert_eq!(parse(t, &chat()).unwrap().kind, LinkKind::ZeronRoute, "{t}");
        }
        for t in [
            "slack://x",
            "vscode://other/x",
            "zeron://other",
            "zeron:",
            "ZERON://settings/x", // the prefix is case-sensitive
            "zeron://open/chat/abc?workspace=%zz",
            "zeron://open/chat/abc?workspace=",
            "zeron://open/chat/a b",
        ] {
            assert_eq!(parse(t, &chat()).unwrap().kind, LinkKind::Unknown, "{t}");
        }
        // A URL that fails validation is not a link at all.
        assert_eq!(parse("https://user:pass@example.com", &chat()), None);
        assert_eq!(parse("https://ex ample.com", &chat()), None);
        // A chat-shaped target with a bad id is not a chat.
        assert_eq!(parse("zeron-chat:a b", &chat()).unwrap().kind, LinkKind::Unknown);
    }

    #[test]
    fn editor_file_urls_join_the_file_pipeline() {
        let r = parse("vscode://file/Users/me/x/a.rs:12", &chat()).unwrap();
        assert_eq!(r.kind, LinkKind::EditorFile);
        assert_eq!(r.absolute.as_deref(), Some("/Users/me/x/a.rs"));
        assert_eq!(r.line, Some(12));
        let r = parse("cursor://file/Users/me/repo/src/a.rs#L3", &chat()).unwrap();
        assert_eq!(r.kind, LinkKind::EditorFile);
        assert_eq!(r.relative.as_deref(), Some("src/a.rs"));
        assert_eq!(r.line, Some(3));
        assert_eq!(parse("windsurf://file/x", &chat()).unwrap().kind, LinkKind::EditorFile);
        // Percent-decoding applies.
        let r = parse("vscode://file/Users/me/a%20b.rs", &chat()).unwrap();
        assert_eq!(r.written, "/Users/me/a b.rs");
        // No path after `file` ⇒ unknown, not a crash into the pipeline.
        assert_eq!(parse("vscode://file", &chat()).unwrap().kind, LinkKind::Unknown);
    }

    #[test]
    fn paths_fail_clean() {
        // Control characters, `?`, `\` and climbing segments fail `clean`.
        assert_eq!(parse("src/a\nb.rs", &chat()), None);
        assert_eq!(parse("src/a?.rs", &chat()), None);
        assert_eq!(parse("src/a\\b.rs", &chat()), None);
        assert_eq!(parse("a/../b.rs", &chat()), None);
        // Percent-decoding in plain paths.
        let r = parse("src/a%20b.rs", &chat()).unwrap();
        assert_eq!(r.written, "src/a b.rs");
    }
}
