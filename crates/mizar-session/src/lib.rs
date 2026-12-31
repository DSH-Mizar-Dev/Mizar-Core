//! Session decisions that do not draw UI and do not touch the disk.
//!
//! Ported from iOS 1.0.4 (`563ff19`): file aggregation, the preview-history cap,
//! and the history-sync watermark. The cache codec belongs to `mizar-store`.

mod directory;
mod files;
mod history;
mod outbox;
mod path;
mod preview;
mod prompt_queue;

pub use directory::{
    applying_catalog, applying_legacy_list, archiving, decode_catalog, decode_index, decode_rows,
    decode_string_set, decode_workspaces, encode_index, encode_rows, encode_workspaces,
    merge_legacy_workspace_membership, merging_legacy, scope_sessions, scope_workspaces,
    SessionCatalogResult, SessionIndex, SessionRow, WorkspaceRow,
};
pub use files::{
    aggregate_files, match_git_path, DeliveredFile, GitFileEntry, PreviewKind,
    SessionFilesSnapshot, SessionOutputFile, SessionPreviewRecord, SessionTurn,
};
pub use history::{
    history_is_current, needs_seq_precision_repair, CachedHistory, MessagesCursor,
    SEQ_PRECISION_LIMIT,
};
pub use outbox::{apply_json, restore_json};
pub use path::normalize_path;
pub use preview::{PreviewHistory, PreviewHistoryItem, PreviewTarget, PREVIEW_HISTORY_LIMIT};
pub use prompt_queue::{
    PromptMode, PromptQueueCore, HELD_DELIVERY_ATTEMPTS, HELD_DELIVERY_RETRY_DELAYS_MS,
};
