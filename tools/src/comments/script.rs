use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;

use super::{Comments, Script};

pub fn comments(script: Script, text: &str) -> Comments {
    let source_type = match script {
        Script::TypeScript => SourceType::ts(),
        Script::Tsx => SourceType::tsx(),
        Script::JavaScript => SourceType::mjs(),
        Script::Jsx => SourceType::jsx(),
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, source_type).parse();
    if parsed.fatal_error || parsed.diagnostics.has_errors() {
        return Err(format!("does not parse as {script:?}"));
    }
    Ok(parsed
        .program
        .comments
        .iter()
        .map(|comment| comment.span.start as usize..comment.span.end as usize)
        .collect())
}
