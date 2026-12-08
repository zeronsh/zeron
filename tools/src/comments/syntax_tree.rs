use std::ops::Range;

use tree_sitter::{Language as Grammar, Node, Parser, Tree};

use super::{Comments, Language, Script};

fn parse(grammar: &Grammar, text: &str) -> Result<Tree, String> {
    let mut parser = Parser::new();
    parser.set_language(grammar).map_err(|error| error.to_string())?;
    let tree = parser.parse(text, None).ok_or("the parser gave no tree")?;
    match first_error(tree.root_node()) {
        Some(error) => Err(format!("does not parse at line {}", error.start_position().row + 1)),
        None => Ok(tree),
    }
}

fn first_error(node: Node) -> Option<Node> {
    if !node.has_error() {
        return None;
    }
    if node.is_error() || node.is_missing() {
        return Some(node);
    }
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find_map(first_error);
    found.or(Some(node))
}

fn each(node: Node, visit: &mut impl FnMut(Node)) {
    visit(node);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        each(child, visit);
    }
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "comment" | "js_comment")
}

pub fn comments(grammar: Grammar, text: &str) -> Comments {
    let tree = parse(&grammar, text)?;
    let mut comments = Vec::new();
    each(tree.root_node(), &mut |node| {
        if is_comment(node) {
            comments.push(node.byte_range());
        }
    });
    Ok(comments)
}

pub struct HtmlPart {
    pub range: Range<usize>,
    pub embedded: Option<Language>,
}

fn embedded_in(element: Node, text: &str) -> Option<Language> {
    match element.kind() {
        "style_element" => Some(Language::Css),
        "script_element" => {
            let start_tag = element.child(0)?;
            let mut cursor = start_tag.walk();
            let mut kind = None;
            for attribute in start_tag.children(&mut cursor).filter(|child| child.kind() == "attribute") {
                let mut parts = attribute.walk();
                let children: Vec<Node> = attribute.children(&mut parts).collect();
                let name = children.iter().find(|child| child.kind() == "attribute_name").map(|name| &text[name.byte_range()]);
                if name == Some("type") {
                    kind = children
                        .iter()
                        .find(|child| child.kind() == "quoted_attribute_value" || child.kind() == "attribute_value")
                        .map(|value| text[value.byte_range()].trim_matches(|c| c == '"' || c == '\''));
                }
            }
            Some(match kind {
                Some(kind) if kind == "importmap" || kind.ends_with("json") => Language::Json,
                _ => Language::Script(Script::JavaScript),
            })
        }
        _ => None,
    }
}

pub fn html(text: &str) -> Result<Vec<HtmlPart>, String> {
    let tree = parse(&tree_sitter_html::LANGUAGE.into(), text)?;
    let mut parts = Vec::new();
    each(tree.root_node(), &mut |node| {
        if is_comment(node) {
            parts.push(HtmlPart { range: node.byte_range(), embedded: None });
        } else if node.kind() == "raw_text" {
            let embedded = node.parent().and_then(|element| embedded_in(element, text));
            parts.push(HtmlPart { range: node.byte_range(), embedded });
        }
    });
    Ok(parts.into_iter().filter(|part| part.embedded.is_some() || part.range.start != part.range.end).collect())
}
