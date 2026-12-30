pub mod mend;
pub mod parser;

pub use parser::{
    Block, BlockTree, IncrementalParser, InlineRun, InlineStyle, TopBlock, parse_full,
    parse_message,
};
