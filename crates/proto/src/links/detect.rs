//! Inline-code path candidate detection (plan §4): `code_path_candidate`
//! decides whether inline code *reads as* a file path — pure, no I/O; the
//! resolver later checks existence. Ported from t3code
//! `inlineCodeFilePathCandidate` (`7fe33cc483`) with the plan's changes:
//! bare names pass with a known code extension (zgx `CODE_PATH_EXT`), a
//! position, a known dotfile, or an extensionless name; `<`/`>`, elided
//! segments, hostnames, versions and framework names stay plain code.
//!
//! `bare_paths` (paths written bare in prose, plan §4 S4) is P3 and returns
//! empty for now.
//!
//! The shared lists (`CODE_PATH_EXT`, `EXTENSIONLESS`, the hostname TLDs)
//! live here so `parse.rs`/`web.rs` can use them.

use super::position::{self, Split};

/// Extensions files have (zgx `ds/markdown.luau` `CODE_PATH_EXT`) — what
/// makes a *bare* name (`Cargo.toml`) a candidate while `self.state` and
/// `os.path` stay code.
pub const CODE_PATH_EXT: &[&str] = &[
    "rs", "luau", "lua", "ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts", "json", "jsonc",
    "toml", "yaml", "yml", "md", "mdx", "txt", "py", "rb", "go", "java", "kt", "kts", "swift",
    "m", "mm", "c", "cc", "cpp", "cxx", "h", "hh", "hpp", "cs", "fs", "php", "sh", "bash",
    "zsh", "fish", "ps1", "sql", "html", "htm", "css", "scss", "sass", "less", "vue", "svelte",
    "astro", "xml", "plist", "gradle", "proto", "graphql", "gql", "lock", "env", "ini", "cfg",
    "conf", "csv", "tsv", "ipynb", "dart", "ex", "exs", "erl", "hs", "ml", "scala", "clj",
    "zig", "nim", "sol", "tf", "hcl", "nix", "dockerfile", "makefile", "cmake", "bzl", "wgsl",
    "glsl", "hlsl", "metal", "svg", "png", "jpg", "jpeg", "gif", "webp", "pdf",
];

/// Well-known files without an extension (t3code `EXTENSIONLESS_FILE_NAMES`).
pub const EXTENSIONLESS: &[&str] = &[
    "Makefile", "makefile", "GNUmakefile", "Dockerfile", "Containerfile", "Justfile", "justfile",
    "Rakefile", "Gemfile", "Procfile", "Brewfile", "Caddyfile", "Vagrantfile", "Jenkinsfile",
    "Podfile", "Fastfile", "BUILD", "WORKSPACE", "LICENSE", "LICENCE", "COPYING", "NOTICE",
    "AUTHORS", "CONTRIBUTORS", "CHANGELOG", "README", "CODEOWNERS",
];

/// Generic TLDs: a first segment ending in one reads as a hostname
/// (`example.com/x`), position or not (t3code `GENERIC_HOSTNAME_TLDS`).
pub const GENERIC_HOSTNAME_TLDS: &[&str] = &[
    "com", "net", "org", "io", "dev", "app", "ai", "co", "edu", "gov", "mil", "info", "biz",
    "xyz", "me", "tv", "gg", "chat", "cloud", "site", "online", "tech", "store", "link",
];

/// Country TLDs count as hostnames only without a position, because C++
/// sources end in `.cc` and `alloc.cc:217` names a file, not a host and port
/// (t3code `COUNTRY_HOSTNAME_TLDS`).
pub const COUNTRY_HOSTNAME_TLDS: &[&str] = &[
    "uk", "de", "fr", "nl", "se", "no", "fi", "dk", "pl", "ch", "at", "be", "es", "it", "pt",
    "eu", "us", "ca", "au", "nz", "jp", "kr", "cn", "br", "ru", "mx", "ie", "cz", "tr", "sg",
    "hk", "cc",
];

/// Schemes that are never a file even with a numeric tail — the single copy
/// `parse` and `detect` share, so `localhost:3000` & friends are not paths
/// anywhere.
pub const NON_FILE_SCHEMES: &[&str] =
    &["zeron-chat", "zeron", "tel", "sms", "localhost", "mailto", "data", "javascript", "http", "https", "ftp"];

/// Bare `X.js` names that are frameworks, not files (`Node.js`, `Next.js`,
/// `Vue.js`) — a small blocklist (plan §4).
const FRAMEWORK_NAMES: &[&str] = &["node.js", "next.js", "nuxt.js", "vue.js"];

/// Dotfiles that are files even though their "extension" is the whole name.
const DOTFILES: &[&str] = &[
    ".env", ".env.local", ".env.example", ".gitignore", ".editorconfig", ".gitattributes",
    ".gitmodules", ".npmrc", ".nvmrc", ".eslintrc", ".prettierrc", ".dockerignore", ".envrc",
    ".zshrc", ".zshenv", ".zprofile", ".bashrc", ".bash_profile", ".profile", ".vimrc",
];

/// Whether inline code reads as a file path (plan §4). Returns the text
/// trimmed of ASCII whitespace only — a trailing NBSP is a legitimate part
/// of a macOS file name (t3code `trimAscii`).
///
/// A path when it has no whitespace (except an absolute path under a user
/// root where every word is a plain name) and one of:
///
/// - a clear prefix: `/`, `./`, `../`, `~/`, `file://` (folder links like
///   `./patches/` included);
/// - a folder (`a/b.ext`) whose last segment has a file extension or is
///   `EXTENSIONLESS` (a position alone is not enough: `I/W217:220`);
/// - a bare name with an extension in `CODE_PATH_EXT`, or a position
///   (`Cargo.toml:12`), or a known dotfile (`.env`), or `EXTENSIONLESS`.
///
/// Never a path: a hostname first segment (`example.com/x`,
/// `localhost:3000`), a version (`v1.2.3`, `1.2/3.4`), a framework name
/// (`Node.js`), an elided `…`/`...` segment, `://` (but `file://`), a
/// backtick, `<`/`>` (`Vec<a.rs>`), a bare folder (`src/`), a non-file
/// scheme with a numeric tail (as `parse`), line 0 or a backwards range.
pub fn code_path_candidate(text: &str) -> Option<&str> {
    let trimmed = trim_ascii(text);
    if trimmed.len() < 3 || trimmed.len() > 400 {
        return None;
    }
    if trimmed.contains('`') || trimmed.contains('<') || trimmed.contains('>') {
        return None;
    }
    if trimmed.contains("://") && !trimmed.starts_with("file://") {
        return None;
    }

    // Schemes that make the path shape explicit; both must carry an
    // absolute path (as `parse`).
    let mut rest = trimmed;
    if let Some(r) = rest.strip_prefix("file://") {
        if !r.starts_with('/') {
            return None;
        }
        rest = r;
    } else if let Some(r) = rest.strip_prefix("sandbox:") {
        if !r.starts_with('/') {
            return None;
        }
        rest = r;
    }

    // A non-file scheme with a numeric tail (`localhost:3000`, `tel:123`)
    // must be rejected before the position split reads `:3000` as a line —
    // the same rule as `parse`. `Makefile:12` is a path (real schemes have
    // no `.`, and extensionless names are not schemes).
    if let Some(name) = scheme_name(rest) {
        let after = &rest[name.len() + 1..];
        if !position_shape(after) || NON_FILE_SCHEMES.iter().any(|s| name.eq_ignore_ascii_case(s)) {
            return None;
        }
    }

    let (path, has_position) = match position::split(rest) {
        Split::Invalid => return None,
        Split::Plain(p) => (p, false),
        Split::At(p, _) => (p, true),
    };

    // Spaces: only an absolute path whose words are all plain names
    // (`/Users/me/Mobile Documents/a - b.md`) — not a command line.
    // ASCII whitespace only: NBSP is a legitimate file-name character.
    if path.bytes().any(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')) && !is_spaced_absolute(&path) {
        return None;
    }

    // Agents shorten long paths with a `...` or `…` segment; no file chip
    // can open those.
    if path.split('/').any(|seg| seg == "…" || (seg.len() >= 3 && seg.bytes().all(|b| b == b'.'))) {
        return None;
    }

    let explicit = path.starts_with('/')
        || path.starts_with("~/")
        || path.starts_with("./")
        || path.starts_with("../");
    if explicit {
        // The writer named the root; a trailing `/` is a folder link.
        return Some(trimmed);
    }

    // Markdown destinations accept `patches/`; inline code needs a
    // file-shaped final segment, so a bare folder stays plain code.
    if path.ends_with('/') {
        return None;
    }
    let first = path.split('/').next().unwrap_or(&path);
    if looks_like_hostname(first, has_position) {
        return None;
    }
    let basename = path.rsplit('/').next().unwrap_or(&path);
    if version_shaped(basename) {
        return None;
    }

    if path.contains('/') {
        // `a/b.ext`: a file extension or an extensionless name. A `:line`
        // suffix alone does not make `I/W217:220` a file reference (t3code)
        // — but a *bare* name with a position (`timeout:30`) is a path (§4).
        if file_ext(basename).is_some() || EXTENSIONLESS.contains(&basename) {
            return Some(trimmed);
        }
        return None;
    }

    // A bare name: framework blocklist first — only a capitalized `X.js`
    // (`Node.js`) is a framework; lowercase `node.js` is a file.
    let lower = basename.to_lowercase();
    if basename.chars().next().is_some_and(char::is_uppercase)
        && FRAMEWORK_NAMES.contains(&lower.as_str())
    {
        return None;
    }
    // Only a name before the dot counts: `.rs` alone is not a file —
    // dotfiles are the DOTFILES list's business. (Inside a folder the
    // extension shape is enough: `src/.env` is a path.)
    if let Some(ext) = file_ext(basename)
        && basename.rfind('.').is_some_and(|dot| dot > 0)
        && CODE_PATH_EXT.contains(&ext.to_lowercase().as_str())
    {
        return Some(trimmed);
    }
    if DOTFILES.contains(&basename) || EXTENSIONLESS.contains(&basename) || has_position {
        return Some(trimmed);
    }
    None
}

/// Bare absolute paths written in prose (plan §4 S4, `/tmp/a.log。` →
/// `/tmp/a.log`). P3 — not implemented yet, always empty.
pub fn bare_paths(_text: &str) -> Vec<&str> {
    Vec::new()
}

/// Trim ASCII whitespace only (space, tab, CR, LF); NBSP stays.
fn trim_ascii(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

/// `name` ends with `.[A-Za-z0-9_-]+`; the extension, lowercase or not.
fn file_ext(name: &str) -> Option<&str> {
    let dot = name.rfind('.')?;
    let ext = &name[dot + 1..];
    if ext.is_empty() || !ext.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
        return None;
    }
    Some(ext)
}

/// `\d\.\d[^.]*$`: a version tail (`v1.2.3`, `glm-5.3`, `3.4`), not a file.
fn version_shaped(basename: &str) -> bool {
    let b = basename.as_bytes();
    let Some(dot) = basename.rfind('.') else {
        return false;
    };
    dot >= 1 && b[dot - 1].is_ascii_digit() && dot + 1 < b.len() && b[dot + 1].is_ascii_digit()
}

/// `^\d+(\.\d+)+$` — `192.168.1.1` is a host.
fn numeric_dotted(segment: &str) -> bool {
    let mut n = 0;
    for p in segment.split('.') {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        n += 1;
    }
    n >= 2
}

/// The first path segment reads as a hostname: `localhost`, a numeric IP,
/// or labels ending in a known TLD (country TLDs only without a position —
/// `alloc.cc:217` is a file).
fn looks_like_hostname(segment: &str, has_position: bool) -> bool {
    if segment.starts_with('.') {
        return false;
    }
    let lower = segment.to_lowercase();
    if lower == "localhost" || numeric_dotted(segment) {
        return true;
    }
    let mut labels = lower.split('.');
    let last = labels.next_back().unwrap_or(lower.as_str());
    if lower.split('.').count() < 2 {
        return false;
    }
    if GENERIC_HOSTNAME_TLDS.contains(&last) {
        return true;
    }
    !has_position && COUNTRY_HOSTNAME_TLDS.contains(&last)
}

/// An absolute path (`/` or `~/`) may contain spaces when every word is a
/// plain name: `/Users/me/Mobile Documents/a - b.md` is a file,
/// `/usr/bin/python3 -m venv .venv` (a flag) is not. A space only in the
/// last segment reads as a command, so it must sit under a user root, and
/// nothing after a `bin` folder counts (t3code `isSpacedAbsoluteFilePath`,
/// POSIX only).
fn is_spaced_absolute(path: &str) -> bool {
    let (root_is_slash, body) = if let Some(b) = path.strip_prefix("~/") {
        (false, b)
    } else if let Some(b) = path.strip_prefix('/') {
        (true, b)
    } else {
        return false;
    };
    if !spaced_body(body) {
        return false;
    }
    let Some(first_space) = body.find(' ') else {
        return false;
    };
    let folders: Vec<&str> = body[..first_space].split('/').collect();
    if folders[..folders.len() - 1].iter().any(|f| *f == "bin" || *f == "sbin") {
        return false;
    }
    let space_in_folder = body[first_space..].contains('/');
    if !space_in_folder
        && root_is_slash
        && !(body.starts_with("Users/") || body.starts_with("home/"))
    {
        return false;
    }
    if body.ends_with('/') {
        return true;
    }
    let basename = body.rsplit('/').next().unwrap_or(body);
    file_ext(basename).is_some() || EXTENSIONLESS.contains(&basename)
}

/// Segments of plain-name words (letters/numbers/`._$+@()[]-`) joined by
/// single spaces — a space never starts a flag (`-x`) — joined by `/`.
fn spaced_body(body: &str) -> bool {
    fn word_char(c: char) -> bool {
        c.is_alphanumeric() || matches!(c, '.' | '_' | '$' | '+' | '@' | '(' | ')' | '[' | ']' | '-')
    }
    for segment in body.split('/') {
        if segment.is_empty() {
            return false;
        }
        for (i, word) in segment.split(' ').enumerate() {
            if word.is_empty() || !word.chars().all(word_char) {
                return false;
            }
            // A word after a space must not look like a flag (`-m venv`).
            if i > 0 && word.starts_with('-') && word.chars().nth(1).is_some_and(char::is_alphabetic)
            {
                return false;
            }
        }
    }
    true
}

/// The `xxx` of a leading `xxx:`, when `xxx` is scheme-like (alpha then
/// alnum/`+`/`-`). Real schemes don't use `.`, so `mod.rs:12` never matches.
pub(crate) fn scheme_name(path: &str) -> Option<&str> {
    let mut chars = path.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    for (i, c) in chars {
        if c == ':' {
            return Some(&path[..i]);
        }
        if !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-')) {
            return None;
        }
    }
    None
}

/// Exactly a position: `12`, `12:5` or `12-20`.
pub(crate) fn position_shape(rest: &str) -> bool {
    fn digits(s: &str) -> bool {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
    }
    if digits(rest) {
        return true;
    }
    match rest.split_once(':').or_else(|| rest.split_once('-')) {
        Some((a, b)) => digits(a) && digits(b),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yes(text: &str) {
        assert_eq!(code_path_candidate(text), Some(trim_ascii(text)), "{text}");
    }

    fn no(text: &str) {
        assert_eq!(code_path_candidate(text), None, "{text}");
    }

    #[test]
    fn positive_cases() {
        for t in [
            // Folder + file extension, with and without a position.
            "src/a.rs:12",
            "src/a.rs",
            "a/b.ts:12:5",
            "src/http.ts:42-64",
            "share/man/ls.1",
            // Bare names: known code extension, position, dotfile,
            // extensionless.
            "Cargo.toml",
            "Makefile",
            "Dockerfile",
            "LICENSE",
            ".env",
            ".gitignore",
            "Cargo.toml:12",
            "Makefile:12",
            "alloc.cc:217",
            "mod.rs:12",
            // Explicit prefixes, folders included.
            "/tmp/x.log",
            "/Users/me/repo/src/a.rs#L12",
            "~/notes.md",
            "./a.rs",
            "../b/c.rs",
            "./patches/",
            // Dotfiles in folders keep the extension shape.
            "src/.env",
            "config/.env:3",
            ".github/.editorconfig",
            "/Users/me/My Docs/.env",
            // Lowercase `node.js` is a file; only capitalized `X.js` is a
            // framework.
            "node.js",
            ".env.local",
            ".zshrc",
            "timeout:30",
            "file:///Users/me/x/a.rs:3",
            "sandbox:/Users/me/x/a.rs#L3",
            // Positions of every shape.
            "src/a.rs#L12",
            "src/a.rs#L12C5",
            "src/a.rs#L12-L20",
        ] {
            yes(t);
        }
    }

    #[test]
    fn negative_cases() {
        for t in [
            // Not file-shaped bare names.
            "self.state",
            "os.path",
            "Node.js",
            "Next.js",
            "Vue.js",
            // An extension alone is not a name (the dot is the name).
            ".rs",
            ".ts",
            ".tsx",
            ".json",
            ".md",
            ".lock",
            ".cc",
            "./",
            // Folder + position still needs a file-shaped final segment.
            "I/W217:220",
            "origin/main:12",
            // Hostnames and hosts with ports.
            "example.com/a",
            "example.com",
            "localhost:3000",
            "localhost",
            "192.168.1.1/x",
            "foo.io/readme",
            // Versions and numbers.
            "v1.2.3",
            "1.2/3.4",
            "z-ai/glm-5.3",
            // Elided segments.
            "a/…/b.rs",
            "a/.../b.rs",
            // Generics / HTML.
            "Vec<a.rs>",
            "a<b.rs",
            // A bare folder.
            "src/",
            "origin/main",
            // Schemes, backticks, whitespace, control.
            "https://example.com/a",
            "tel:123",
            "zeron-chat:12345",
            "data:4",
            "a`b.rs",
            "src/a b.rs",
            "x",
            "",
            // Line 0 / backwards range is not a link at all.
            "src/a.rs:0",
            "src/a.rs:20-12",
            // file:// must carry an absolute path.
            "file://etc/x",
        ] {
            no(t);
        }
    }

    #[test]
    fn trims_ascii_and_keeps_nbsp() {
        assert_eq!(code_path_candidate("  src/a.rs\n"), Some("src/a.rs"));
        // NBSP is part of the name, not whitespace: an explicit absolute
        // path keeps it (macOS has such file names).
        assert_eq!(
            code_path_candidate("/Users/me/x\u{00A0}b.md"),
            Some("/Users/me/x\u{00A0}b.md")
        );
        // But a trailing NBSP breaks the extension shape of a bare/relative
        // name — stays plain code (as t3code).
        assert_eq!(code_path_candidate("src/a.rs\u{a0}"), None);
    }

    #[test]
    fn spaced_absolute_paths() {
        yes("/Users/me/Mobile Documents/a - b.md");
        yes("~/My Documents/notes.md");
        // A flag or a command is not a path.
        no("/usr/bin/python3 -m venv .venv");
        no("/usr/local/bin/node server.js");
        // A space in the last segment only counts under a user root.
        no("/opt/my file.md");
    }

    #[test]
    fn bare_paths_is_p3() {
        assert!(bare_paths("xem /tmp/a.log:10").is_empty());
    }
}
