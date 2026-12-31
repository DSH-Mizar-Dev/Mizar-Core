//! Narrative reducer, dance-B flow, and the legacy host turn stream from iOS 1.0.4.
//!
//! `NarrativeFlow` partitions, coalesces, and lays out process rows.
//! `NarrativeReducer` applies `narrative.update`, `narrative.answer`, and
//! session snapshots. Desktop `text` answers and a string `full` field are the
//! legacy host shapes decoded with the models.
//! `TurnStream` folds state frames into display blocks when a host does not
//! speak `narrative.v1`.

mod codec;
mod flow;
mod models;
mod narrative_store;
mod reducer;
mod turn_stream;

pub use codec::DecodeError;
pub use flow::{
    AssistantContentEntry, AssistantContentVisibility, ConversationTurn, NarrativeFlow,
    NarrativeFlowPartition, NarrativeTurnLayout, NarrativeTurnLayoutItem, NarrativeTurnRole,
    NarrativeTurnRow, TurnLayoutInput,
};
pub use mizar_protocol::{parse_json, Flags, JsonValue, SessionState, StateFrame};
pub use models::{
    DelegationProvenance, DelegationTarget, NarrativeAction, NarrativeActionKind,
    NarrativeActionStatus, NarrativeAnswerEvent, NarrativeAnswerState, NarrativeEvent,
    NarrativePhase, NarrativeState, NarrativeThinking, NarrativeUpdateEvent,
    SessionNarrativeSnapshot, TurnNarrativeSegment,
};
pub use narrative_store::{
    dropping_oldest_local_pending, is_local_pending, restoring_uncovered_locals,
    NarrativeAbsorbResult, NarrativeStore, LOCAL_PENDING_COVER_SLACK_MS, LOCAL_PENDING_PREFIX,
    OPTIMISTIC_FOCUS,
};
pub use reducer::{NarrativeReducer, NarrativeStore as SessionNarrativeStore};
pub use turn_stream::{StreamBlock, StreamBlockKind, StreamReplay, StreamReplayEntry, TurnStream};
