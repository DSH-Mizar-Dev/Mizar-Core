//! On-disk caches compatible with the iOS 1.0.4 JSON files.
//!
//! Dates are seconds since 2001-01-01 00:00:00 UTC, which is `JSONEncoder`'s
//! default `Date` strategy. Log positions are `i64` and stay decimal digits,
//! including OpenCode `seq` values above `2^53`. Readers do not delete or
//! rewrite unrelated files.

mod content_revision;
mod conversation;
mod conversation_merge;
mod date;
mod error;
mod io;
mod jsonext;
mod narrative;
mod paths;
mod preview;
mod sent_media;
mod sha256;
mod stash;
mod stats;

pub use content_revision::{
    literal_revision, page_verdict, source_revisions_match, verified_content_revision,
    ContentRevisionCompletion, ContentRevisionSyncCore, ContentRevisionSyncKey,
    PageRevisionVerdict, SessionDirectoryIdentity, CONTENT_REVISION_SYNC_CONCURRENCY,
};
pub use conversation::{
    conversation_file_path, load_conversation, store_conversation, CachedConversation,
    ConversationItem, ConversationTurn, DeliveredFile, MessageRole, TurnTokenUsage,
    CONVERSATION_DIRECTORY, SEQ_PRECISION_LIMIT,
};
pub use conversation_merge::{
    collapse_continuations_json, conversation_items_json, conversation_turns_json,
    merge_conversations_json, merge_turns_json, merge_unknown_echo_json,
    reclaim_stranded_prompts_json, repairing_overfolded_chains_json, settling_confirmed_runs_json,
    settling_stale_runs_json, stale_running_turn_json,
};
pub use date::SwiftDate;
pub use error::StoreError;
pub use narrative::{
    DelegationProvenance, DelegationTarget, NarrativeAction, NarrativeActionKind,
    NarrativeActionStatus, NarrativePhase, NarrativeThinking, TurnNarrativeSegment,
};
pub use preview::{
    load_preview_entry, preview_file_path, preview_meta_path, store_preview_entry,
    PreviewCacheEntry, PreviewCacheKey, PREVIEW_BYTE_LIMIT, PREVIEW_DIRECTORY,
};
pub use sent_media::{
    bundle_matching, bundles_matching, decode_sent_media_bundle, decode_sent_media_index,
    encode_sent_media_bundle, encode_sent_media_index, is_media_only_placeholder,
    load_sent_media_index, oldest_bundle_index, prompt_key, sent_media_component_name,
    sent_media_file_name, sent_media_file_path, sent_media_index_path,
    sent_media_session_directory, store_sent_media_index, SentMediaBundle, SentMediaItem,
    SENT_MEDIA_DIRECTORY, SENT_MEDIA_INDEX, SENT_MEDIA_MAX_BYTES,
};
pub use stash::{
    decode_stash, encode_stash, load_stash, stash_path, store_stash, unexpired_stash,
    StashedReplay, StreamReplay, StreamReplayEntry, STASH_DIRECTORY, STASH_LIFETIME_SECS,
};
pub use stats::{
    CacheHit, ContextBreakdown, ContextPressure, ModelSelection, ModelSelectionPair,
    SessionStatsFrame, Throughput, TokenUsage,
};
