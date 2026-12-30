//! Text kernels shared by every phone shell.
//!
//! Slice S2 ports the iOS 1.0.4 Markdown block parser, source highlighter, and
//! unified-diff parser. The crate does no I/O and has no UI types.

mod diff;
mod highlight;
mod markdown;

pub use diff::{UnifiedDiffKind, UnifiedDiffLine, UnifiedDiffParser};
pub use highlight::{
    CodeSyntaxHighlighter, CodeSyntaxLanguage, CodeTokenKind, CodeTokenSpan,
    DEFAULT_HIGHLIGHT_BYTE_LIMIT,
};
pub use markdown::{
    ImageReference, MarkdownBlock, MarkdownBlocks, MarkdownListItem, MarkdownTable,
    MarkdownTableAlignment,
};
