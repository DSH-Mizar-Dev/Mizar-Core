//! Narrative reducer and dance-B flow from iOS 1.0.4.
//!
//! `NarrativeFlow` partitions, coalesces, and lays out process rows.
//! `NarrativeReducer` applies `narrative.update`, `narrative.answer`, and
//! session snapshots. Desktop `text` answers and a string `full` field are the
//! legacy host shapes decoded with the models.

mod codec;
mod flow;
mod models;
mod reducer;

pub use codec::DecodeError;
pub use flow::{
    AssistantContentEntry, AssistantContentVisibility, ConversationTurn, NarrativeFlow,
    NarrativeFlowPartition, NarrativeTurnLayout, NarrativeTurnLayoutItem, NarrativeTurnRole,
    NarrativeTurnRow, TurnLayoutInput,
};
pub use mizar_protocol::{parse_json, JsonValue};
pub use models::{
    DelegationProvenance, DelegationTarget, NarrativeAction, NarrativeActionKind,
    NarrativeActionStatus, NarrativeAnswerEvent, NarrativeAnswerState, NarrativeEvent,
    NarrativePhase, NarrativeState, NarrativeThinking, NarrativeUpdateEvent,
    SessionNarrativeSnapshot, TurnNarrativeSegment,
};
pub use reducer::{NarrativeReducer, NarrativeStore};
