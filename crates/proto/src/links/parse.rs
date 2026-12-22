
use super::{chat, detect, position, web, LinkKind, LinkRef};
use detect::{position_shape, scheme_name, NON_FILE_SCHEMES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doc {
    Chat,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Href,
    Code,
    Tool,
}

#[derive(Debug, Clone, Copy)]
pub struct ParseContext<'a> {
    pub root: Option<&'a str>,
    pub base_dir: Option<&'a str>,
    pub doc: Doc,
    pub source: Source,
}

pub fn parse(target: &str, ctx: &ParseContext) -> Option<LinkRef> {
    let raw = trim_ascii(target);
    if raw.is_empty() {
        return None;
    }

    if let Some(mention) = raw.strip_prefix("zeron-file:") {
        return mention_ref(raw, mention);
    }
    if let Some((id, workspace)) = chat::chat_id_of(raw) {
        return Some(non_path(raw, LinkKind::Chat { id: id.clone(), workspace }, id));
    }

    let mut editor_file = false;
    let mut body = raw;
    if let Some(rest) = editor_file_rest(raw) {
        if !rest.starts_with('/') {
            return Some(non_path(raw, LinkKind::Unknown, raw.to_string()));
        }
        editor_file = true;
        body = rest;
    } else if scheme_is(raw, "mailto") || scheme_is(raw, "http") || scheme_is(raw, "https") {
        return if web::validate(raw) {
            Some(non_path(raw, LinkKind::Web, raw.to_string()))
        } else {
            None
        };
    } else if web::is_zeron_route(raw) {
        return Some(non_path(raw, LinkKind::ZeronRoute, raw.to_string()));
    } else if let Some(rest) = raw.strip_prefix("sandbox:") {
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
        needs_lookup = ctx.source != Source::Tool;
        if ctx.doc == Doc::Preview && ctx.source == Source::Href {
            let base = ctx.base_dir.or(ctx.root)?;
            absolute = Some(join_normalize(base, path));
            relative = None;
        } else {
            absolute = None;
            relative = Some(path.to_string());
        }
    }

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

fn scheme_is(raw: &str, want: &str) -> bool {
    let b = raw.as_bytes();
    let w = want.as_bytes();
    b.len() > w.len() && b[w.len()] == b':' && b[..w.len()].eq_ignore_ascii_case(w)
}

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

fn trim_ascii(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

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

pub fn is_home(root: &str) -> bool {
    let root = root.trim_end_matches('/');
    root == "~" || infer_home(root).is_some_and(|home| home == root)
}

fn infer_home(root: &str) -> Option<&str> {
    let mut parts = root.split('/').filter(|s| !s.is_empty());
    let first = parts.next()?;
    if first != "Users" && first != "home" {
        return None;
    }
    parts.next()?;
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
        let r = parse("a.md", &preview()).unwrap();
        assert_eq!(r.absolute.as_deref(), Some("/Users/me/repo/docs/a.md"));
        assert_eq!(r.relative.as_deref(), Some("docs/a.md"));
        assert!(r.needs_lookup);
        let code = ParseContext { source: Source::Code, ..preview() };
        let r = parse("src/a.rs", &code).unwrap();
        assert_eq!(r.absolute, None);
        assert_eq!(r.relative.as_deref(), Some("src/a.rs"));
        assert!(r.needs_lookup);
        let tool = ParseContext { source: Source::Tool, ..chat() };
        assert!(!parse("src/a.rs", &tool).unwrap().needs_lookup);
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
        let r = parse("/Users/me/repo/src/a.rs", &chat()).unwrap();
        assert_eq!(r.relative.as_deref(), Some("src/a.rs"));
        let ctx = ParseContext { root: Some("/tmp"), base_dir: Some("/tmp"), doc: Doc::Chat, source: Source::Href };
        let r = parse("/private/tmp/x.log", &ctx).unwrap();
        assert_eq!(r.relative.as_deref(), Some("x.log"));
        assert_eq!(parse("/", &chat()), None);
        assert_eq!(parse("//host/share", &chat()), None);
    }

    #[test]
    fn home_expansion() {
        let r = parse("~/notes.md", &chat()).unwrap();
        assert_eq!(r.absolute.as_deref(), Some("/Users/me/notes.md"));
        assert_eq!(r.relative, None);
        let ctx = ParseContext { root: Some("/home/me/repo"), base_dir: None, doc: Doc::Chat, source: Source::Href };
        assert_eq!(parse("~/n.md", &ctx).unwrap().absolute.as_deref(), Some("/home/me/n.md"));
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
        let ctx = ParseContext { root: Some(ROOT), base_dir: Some(ROOT), doc: Doc::Chat, source: Source::Href };
        let r = parse("../elsewhere/b.rs", &ctx).unwrap();
        assert_eq!(r.absolute.as_deref(), Some("/Users/me/elsewhere/b.rs"));
        assert_eq!(r.relative, None);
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
        assert_eq!(
            parse("zeron-chat:12345", &chat()).unwrap().kind,
            LinkKind::Chat { id: "12345".to_string(), workspace: None }
        );
        assert_eq!(parse("zeron:12", &chat()).unwrap().kind, LinkKind::Unknown);
        for t in ["tel:123", "localhost:3000", "data:4"] {
            assert_eq!(parse(t, &chat()).unwrap().kind, LinkKind::Unknown, "{t}");
        }
        let r = parse("mod.rs:12", &chat()).unwrap();
        assert_eq!(r.written, "mod.rs");
        assert_eq!(r.line, Some(12));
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
        let r = parse("zeron-file:src/", &chat()).unwrap();
        assert!(r.dir);
        assert_eq!(r.written, "src");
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
            "ZERON://settings/x",
            "zeron://open/chat/abc?workspace=%zz",
            "zeron://open/chat/abc?workspace=",
            "zeron://open/chat/a b",
        ] {
            assert_eq!(parse(t, &chat()).unwrap().kind, LinkKind::Unknown, "{t}");
        }
        assert_eq!(parse("https://user:pass@example.com", &chat()), None);
        assert_eq!(parse("https://ex ample.com", &chat()), None);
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
        let r = parse("vscode://file/Users/me/a%20b.rs", &chat()).unwrap();
        assert_eq!(r.written, "/Users/me/a b.rs");
        assert_eq!(parse("vscode://file", &chat()).unwrap().kind, LinkKind::Unknown);
    }

    #[test]
    fn paths_fail_clean() {
        assert_eq!(parse("src/a\nb.rs", &chat()), None);
        assert_eq!(parse("src/a?.rs", &chat()), None);
        assert_eq!(parse("src/a\\b.rs", &chat()), None);
        assert_eq!(parse("a/../b.rs", &chat()), None);
        let r = parse("src/a%20b.rs", &chat()).unwrap();
        assert_eq!(r.written, "src/a b.rs");
    }
}
