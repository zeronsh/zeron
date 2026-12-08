mod odin;
mod rust;
mod script;
mod syntax_tree;

use std::ops::Range;

pub use odin::Odin;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Script {
    TypeScript,
    Tsx,
    JavaScript,
    Jsx,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    Script(Script),
    Json,
    Odin,
    Rust,
    Css,
    Html,
    Shell,
    Toml,
    Yaml,
    Dockerfile,
    Ignore,
}

pub type Comments = Result<Vec<Range<usize>>, String>;

pub struct Tokenizers {
    odin: Odin,
}

impl Tokenizers {
    pub fn new() -> Self {
        Self { odin: Odin::new() }
    }

    pub fn comments(&self, language: Language, text: &str) -> Comments {
        match language {
            Language::Script(script) => script::comments(script, text),
            Language::Json => syntax_tree::comments(tree_sitter_json::LANGUAGE.into(), text),
            Language::Odin => self.odin.comments(text),
            Language::Rust => rust::comments(text),
            Language::Css => syntax_tree::comments(tree_sitter_css::LANGUAGE.into(), text),
            Language::Html => self.html(text),
            Language::Shell => syntax_tree::comments(tree_sitter_bash::LANGUAGE.into(), text),
            Language::Toml => syntax_tree::comments(tree_sitter_toml_ng::LANGUAGE.into(), text),
            Language::Yaml => syntax_tree::comments(tree_sitter_yaml::LANGUAGE.into(), text),
            Language::Dockerfile => syntax_tree::comments(tree_sitter_dockerfile_updated::language(), text),
            Language::Ignore => Ok(ignore_file(text)),
        }
    }

    fn html(&self, text: &str) -> Comments {
        let mut comments = Vec::new();
        for part in syntax_tree::html(text)? {
            match part.embedded {
                None => comments.push(part.range),
                Some(language) => {
                    let inner = self.comments(language, &text[part.range.clone()])?;
                    comments.extend(inner.into_iter().map(|range| range.start + part.range.start..range.end + part.range.start));
                }
            }
        }
        Ok(comments)
    }
}

fn ignore_file(text: &str) -> Vec<Range<usize>> {
    let mut start = 0;
    let mut comments = Vec::new();
    for line in text.split_inclusive('\n') {
        let content = line.trim_end_matches('\n');
        if content.starts_with('#') {
            comments.push(start..start + content.len());
        }
        start += line.len();
    }
    comments
}
