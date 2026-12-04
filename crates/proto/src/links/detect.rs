
use super::position::{self, Split};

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

pub const EXTENSIONLESS: &[&str] = &[
    "Makefile", "makefile", "GNUmakefile", "Dockerfile", "Containerfile", "Justfile", "justfile",
    "Rakefile", "Gemfile", "Procfile", "Brewfile", "Caddyfile", "Vagrantfile", "Jenkinsfile",
    "Podfile", "Fastfile", "BUILD", "WORKSPACE", "LICENSE", "LICENCE", "COPYING", "NOTICE",
    "AUTHORS", "CONTRIBUTORS", "CHANGELOG", "README", "CODEOWNERS",
];

pub const GENERIC_HOSTNAME_TLDS: &[&str] = &[
    "com", "net", "org", "io", "dev", "app", "ai", "co", "edu", "gov", "mil", "info", "biz",
    "xyz", "me", "tv", "gg", "chat", "cloud", "site", "online", "tech", "store", "link",
];

pub const COUNTRY_HOSTNAME_TLDS: &[&str] = &[
    "uk", "de", "fr", "nl", "se", "no", "fi", "dk", "pl", "ch", "at", "be", "es", "it", "pt",
    "eu", "us", "ca", "au", "nz", "jp", "kr", "cn", "br", "ru", "mx", "ie", "cz", "tr", "sg",
    "hk", "cc",
];

pub const NON_FILE_SCHEMES: &[&str] =
    &["zeron-chat", "zeron", "tel", "sms", "localhost", "mailto", "data", "javascript", "http", "https", "ftp"];

const FRAMEWORK_NAMES: &[&str] = &["node.js", "next.js", "nuxt.js", "vue.js"];

const DOTFILES: &[&str] = &[
    ".env", ".env.local", ".env.example", ".gitignore", ".editorconfig", ".gitattributes",
    ".gitmodules", ".npmrc", ".nvmrc", ".eslintrc", ".prettierrc", ".dockerignore", ".envrc",
    ".zshrc", ".zshenv", ".zprofile", ".bashrc", ".bash_profile", ".profile", ".vimrc",
];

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

    if path.bytes().any(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')) && !is_spaced_absolute(&path) {
        return None;
    }

    if path.split('/').any(|seg| seg == "…" || (seg.len() >= 3 && seg.bytes().all(|b| b == b'.'))) {
        return None;
    }

    let explicit = path.starts_with('/')
        || path.starts_with("~/")
        || path.starts_with("./")
        || path.starts_with("../");
    if explicit {
        return Some(trimmed);
    }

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
        if file_ext(basename).is_some() || EXTENSIONLESS.contains(&basename) {
            return Some(trimmed);
        }
        return None;
    }

    let lower = basename.to_lowercase();
    if basename.chars().next().is_some_and(char::is_uppercase)
        && FRAMEWORK_NAMES.contains(&lower.as_str())
    {
        return None;
    }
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

pub fn bare_paths(_text: &str) -> Vec<&str> {
    Vec::new()
}

fn trim_ascii(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

fn file_ext(name: &str) -> Option<&str> {
    let dot = name.rfind('.')?;
    let ext = &name[dot + 1..];
    if ext.is_empty() || !ext.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
        return None;
    }
    Some(ext)
}

fn version_shaped(basename: &str) -> bool {
    let b = basename.as_bytes();
    let Some(dot) = basename.rfind('.') else {
        return false;
    };
    dot >= 1 && b[dot - 1].is_ascii_digit() && dot + 1 < b.len() && b[dot + 1].is_ascii_digit()
}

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
            if i > 0 && word.starts_with('-') && word.chars().nth(1).is_some_and(char::is_alphabetic)
            {
                return false;
            }
        }
    }
    true
}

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
            "src/a.rs:12",
            "src/a.rs",
            "a/b.ts:12:5",
            "src/http.ts:42-64",
            "share/man/ls.1",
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
            "/tmp/x.log",
            "/Users/me/repo/src/a.rs#L12",
            "~/notes.md",
            "./a.rs",
            "../b/c.rs",
            "./patches/",
            "src/.env",
            "config/.env:3",
            ".github/.editorconfig",
            "/Users/me/My Docs/.env",
            "node.js",
            ".env.local",
            ".zshrc",
            "timeout:30",
            "file:///Users/me/x/a.rs:3",
            "sandbox:/Users/me/x/a.rs#L3",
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
            "self.state",
            "os.path",
            "Node.js",
            "Next.js",
            "Vue.js",
            ".rs",
            ".ts",
            ".tsx",
            ".json",
            ".md",
            ".lock",
            ".cc",
            "./",
            "I/W217:220",
            "origin/main:12",
            "example.com/a",
            "example.com",
            "localhost:3000",
            "localhost",
            "192.168.1.1/x",
            "foo.io/readme",
            "v1.2.3",
            "1.2/3.4",
            "z-ai/glm-5.3",
            "a/…/b.rs",
            "a/.../b.rs",
            "Vec<a.rs>",
            "a<b.rs",
            "src/",
            "origin/main",
            "https://example.com/a",
            "tel:123",
            "zeron-chat:12345",
            "data:4",
            "a`b.rs",
            "src/a b.rs",
            "x",
            "",
            "src/a.rs:0",
            "src/a.rs:20-12",
            "file://etc/x",
        ] {
            no(t);
        }
    }

    #[test]
    fn trims_ascii_and_keeps_nbsp() {
        assert_eq!(code_path_candidate("  src/a.rs\n"), Some("src/a.rs"));
        assert_eq!(
            code_path_candidate("/Users/me/x\u{00A0}b.md"),
            Some("/Users/me/x\u{00A0}b.md")
        );
        assert_eq!(code_path_candidate("src/a.rs\u{a0}"), None);
    }

    #[test]
    fn spaced_absolute_paths() {
        yes("/Users/me/Mobile Documents/a - b.md");
        yes("~/My Documents/notes.md");
        no("/usr/bin/python3 -m venv .venv");
        no("/usr/local/bin/node server.js");
        no("/opt/my file.md");
    }

    #[test]
    fn bare_paths_is_p3() {
        assert!(bare_paths("xem /tmp/a.log:10").is_empty());
    }
}
