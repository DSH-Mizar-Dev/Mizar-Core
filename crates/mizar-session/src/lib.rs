//! Session decisions that do not draw UI and do not touch the disk.
//!
//! Ported from iOS 1.0.4 (`563ff19`): file aggregation, the preview-history cap,
//! and the history-sync watermark. The cache codec belongs to `mizar-store`.

mod files;
mod history;
mod path;
mod preview;

pub use files::{
    aggregate_files, match_git_path, ActionKind, DeliveredFile, GitFileEntry, NarrativeAction,
    NarrativeFold, NarrativeSegment, PreviewKind, SessionFilesSnapshot, SessionOutputFile,
    SessionPreviewRecord, SessionTurn,
};
pub use history::{
    history_is_current, needs_seq_precision_repair, CachedHistory, MessagesCursor,
    SEQ_PRECISION_LIMIT,
};
pub use path::normalize_path;
pub use preview::{PreviewHistory, PreviewHistoryItem, PreviewTarget, PREVIEW_HISTORY_LIMIT};
