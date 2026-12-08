use std::fmt;
use std::ops::Range;

use crate::comments::{Language, Script};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Rule {
    NoComments,
    NoProse,
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Rule::NoComments => "ZERON001",
            Rule::NoProse => "ZERON002",
        })
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Finding {
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub rule: Rule,
    pub message: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:{}:{}: {} {}", self.path, self.line, self.column, self.rule, self.message)
    }
}

const LEGAL_NOTICES: &[&str] = &["SPDX-License-Identifier: ", "SPDX-FileCopyrightText: "];
const SAFETY: &str = "SAFETY: ";
const WORK_MARKERS: &[&str] = &["TODO", "FIXME", "XXX", "HACK"];
const SCRIPT_DIRECTIVES: &[&str] = &[
    "// @ts-expect-error",
    "/* @vite-ignore */",
    "/*#__PURE__*/",
    "/* #__PURE__ */",
    "/*@__PURE__*/",
    "/* @__PURE__ */",
];
const DOCKERFILE_DIRECTIVES: &[&str] = &["syntax=", "escape=", "check="];

fn body(language: Language, text: &str) -> &str {
    let inner = match language {
        Language::Html => text.strip_prefix("<!--").and_then(|rest| rest.strip_suffix("-->")),
        Language::Shell | Language::Toml | Language::Yaml | Language::Dockerfile | Language::Ignore => text.strip_prefix('#'),
        _ => text.strip_prefix("//").or_else(|| text.strip_prefix("/*").and_then(|rest| rest.strip_suffix("*/"))),
    };
    inner.unwrap_or(text).trim_start_matches(['/', '!', '*']).trim()
}

fn is_dockerfile_directive(line: &str) -> bool {
    line.strip_prefix('#')
        .map(str::trim_start)
        .is_some_and(|directive| DOCKERFILE_DIRECTIVES.iter().any(|name| directive.starts_with(name)))
}

fn is_directive(language: Language, source: &str, range: &Range<usize>) -> bool {
    let text = &source[range.clone()];
    match language {
        Language::Script(Script::TypeScript | Script::Tsx | Script::JavaScript | Script::Jsx) => {
            SCRIPT_DIRECTIVES.contains(&text) || (text.starts_with("/// <reference ") && text.ends_with("/>"))
        }
        Language::Shell => range.start == 0 && text.starts_with("#!"),
        Language::Dockerfile => is_dockerfile_directive(text) && source[..range.start].lines().all(is_dockerfile_directive),
        _ => false,
    }
}

pub fn allowed(language: Language, source: &str, range: &Range<usize>) -> bool {
    let said = body(language, &source[range.clone()]);
    is_directive(language, source, range) || LEGAL_NOTICES.iter().any(|notice| said.starts_with(notice)) || said.starts_with(SAFETY)
}

pub fn position(source: &str, offset: usize) -> (usize, usize) {
    let before = &source[..offset];
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    (before.matches('\n').count() + 1, before[line_start..].chars().count() + 1)
}

fn excerpt(text: &str) -> String {
    let first = text.lines().next().unwrap_or_default();
    match first.char_indices().nth(71) {
        Some((cut, _)) => format!("{}…", &first[..cut]),
        None => first.to_owned(),
    }
}

fn advice(said: &str) -> &'static str {
    if WORK_MARKERS.iter().any(|marker| said.to_ascii_uppercase().starts_with(marker)) {
        "track the work as an issue, not in the code"
    } else if !said.chars().any(char::is_alphanumeric) {
        "decoration: let the structure of the code separate it"
    } else {
        "say it with a name, a type, the structure or an assertion, then delete it"
    }
}

pub fn comment(path: &str, language: Language, source: &str, range: &Range<usize>) -> Finding {
    let (line, column) = position(source, range.start);
    let text = &source[range.clone()];
    Finding {
        path: path.to_owned(),
        line,
        column,
        rule: Rule::NoComments,
        message: format!("comment: {}  {}", advice(body(language, text)), excerpt(text)),
    }
}

pub fn untokenizable(path: &str, error: &str) -> Finding {
    Finding {
        path: path.to_owned(),
        line: 1,
        column: 1,
        rule: Rule::NoComments,
        message: format!("cannot tokenize, so its comments cannot be checked: {error}"),
    }
}

pub fn prose(path: &str) -> Finding {
    Finding {
        path: path.to_owned(),
        line: 1,
        column: 1,
        rule: Rule::NoProse,
        message: "prose documentation: put rules in ./x lint and meaning in names and types; only a root README.md and license files are prose".to_owned(),
    }
}

pub fn unknown(path: &str) -> Finding {
    Finding {
        path: path.to_owned(),
        line: 1,
        column: 1,
        rule: Rule::NoProse,
        message: "no tokenizer for this kind of file, so lint cannot see what it says: give it one in tools/src/kinds.rs".to_owned(),
    }
}
