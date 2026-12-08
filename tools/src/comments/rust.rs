use ra_ap_rustc_lexer::{FrontmatterAllowed, TokenKind, strip_shebang, tokenize};

use super::Comments;

pub fn comments(text: &str) -> Comments {
    let mut at = strip_shebang(text).unwrap_or(0);
    let mut comments = Vec::new();
    for token in tokenize(&text[at..], FrontmatterAllowed::No) {
        let end = at + token.len as usize;
        match token.kind {
            TokenKind::LineComment { .. } | TokenKind::BlockComment { terminated: true, .. } => comments.push(at..end),
            TokenKind::BlockComment { terminated: false, .. } => return Err("a block comment is never closed".to_owned()),
            _ => {}
        }
        at = end;
    }
    Ok(comments)
}
