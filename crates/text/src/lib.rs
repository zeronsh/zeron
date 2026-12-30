mod analysis;
mod cache;
mod chars;
mod font;
mod layout;
mod prepare;

pub use cache::{CacheStats, WidthCache};
pub use font::{
    FaceId, FallbackMeasurer, FontBook, FontError, FontMetrics, Style, StyleId, StyleOptions,
};
pub use layout::{Cursor, Fragment, LINE_FIT_EPSILON, Line, LineRange, LineStats};
pub use prepare::{
    InlineBox, OverflowWrap, PrepareOptions, Prepared, SegmentBreak, Span, WhiteSpace, line_growth,
    prepare,
};

#[cfg(test)]
mod tests;
