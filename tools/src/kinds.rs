use std::path::Path;

use crate::comments::{Language, Script};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Code(Language),
    Patch,
    Binary,
    Generated,
    PublicProse,
    Prose,
    Unknown,
}

const GENERATED: &[&str] = &["bun.lock", "odin.lock", "Cargo.lock"];

const PUBLIC_PROSE: &[&str] = &["README.md", "LICENSE", "LICENSE.md", "LICENSE.txt", "COPYING", "NOTICE"];

const PROSE_EXTENSIONS: &[&str] = &[
    "md", "mdx", "markdown", "mdown", "mkd", "txt", "text", "rst", "adoc", "asciidoc", "asc", "org", "textile", "rtf", "tex",
    "wiki", "mediawiki", "pod", "rdoc", "creole", "doc", "docx", "odt", "pdf", "pages", "nfo",
];

const BINARY_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "avif", "ico", "woff", "woff2", "ttf", "otf", "wasm"];

fn by_name(name: &str) -> Option<Language> {
    match name {
        "Dockerfile" => Some(Language::Dockerfile),
        ".gitignore" | ".dockerignore" => Some(Language::Ignore),
        _ => None,
    }
}

fn by_extension(extension: &str) -> Option<Language> {
    match extension {
        "ts" | "mts" | "cts" => Some(Language::Script(Script::TypeScript)),
        "tsx" => Some(Language::Script(Script::Tsx)),
        "js" | "mjs" | "cjs" => Some(Language::Script(Script::JavaScript)),
        "jsx" => Some(Language::Script(Script::Jsx)),
        "json" => Some(Language::Json),
        "odin" => Some(Language::Odin),
        "rs" => Some(Language::Rust),
        "css" => Some(Language::Css),
        "html" => Some(Language::Html),
        "sh" | "bash" => Some(Language::Shell),
        "toml" => Some(Language::Toml),
        "yml" | "yaml" => Some(Language::Yaml),
        "Dockerfile" => Some(Language::Dockerfile),
        "dockerignore" => Some(Language::Ignore),
        _ => None,
    }
}

fn interpreter(bytes: &[u8]) -> Option<String> {
    let first = bytes.split(|byte| *byte == b'\n').next()?;
    let line = std::str::from_utf8(first.strip_prefix(b"#!")?).ok()?;
    let mut words = line.split_whitespace();
    let program = words.next()?;
    let program = if base(program) == "env" { words.find(|word| !word.starts_with('-'))? } else { program };
    Some(base(program).to_owned())
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(8000)].contains(&0)
}

pub fn classify(path: &str, bytes: &[u8]) -> Kind {
    if PUBLIC_PROSE.contains(&path) {
        return Kind::PublicProse;
    }
    if GENERATED.contains(&base(path)) {
        return Kind::Generated;
    }
    let name = base(path);
    let extension = Path::new(name).extension().and_then(|extension| extension.to_str());
    let lower = extension.map(str::to_ascii_lowercase);
    if lower.as_deref().is_some_and(|extension| BINARY_EXTENSIONS.contains(&extension)) {
        return if is_binary(bytes) { Kind::Binary } else { Kind::Unknown };
    }
    if is_binary(bytes) {
        return Kind::Unknown;
    }
    if lower.as_deref().is_some_and(|extension| PROSE_EXTENSIONS.contains(&extension)) {
        return Kind::Prose;
    }
    if extension == Some("patch") && path.starts_with("patches/") {
        return Kind::Patch;
    }
    let language = by_name(name).or_else(|| match extension {
        Some(extension) => by_extension(extension),
        None => match interpreter(bytes).as_deref() {
            Some("sh" | "bash") => Some(Language::Shell),
            _ => None,
        },
    });
    language.map_or(Kind::Unknown, Kind::Code)
}
