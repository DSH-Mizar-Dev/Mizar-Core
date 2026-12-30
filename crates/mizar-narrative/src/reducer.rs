//! Pure narrative event rules from iOS `NarrativeReducer`.

use mizar_protocol::JsonValue;

use crate::models::{
    NarrativeAnswerEvent, NarrativeAnswerState, NarrativeEvent, NarrativePhase, NarrativeState,
    NarrativeUpdateEvent, SessionNarrativeSnapshot, TurnNarrativeSegment,
};

/// Applies narrative events onto one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeStore {
    state: NarrativeState,
}

impl NarrativeStore {
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            state: NarrativeState::new(session_id),
        }
    }

    pub fn state(&self) -> &NarrativeState {
        &self.state
    }

    pub fn apply(&mut self, event: NarrativeEvent) {
        NarrativeReducer::reduce_in_place(&mut self.state, event);
    }

    /// A dropped link keeps the list and says the row is interrupted.
    pub fn mark_link_interrupted(&mut self, focus: &str) {
        NarrativeReducer::mark_link_in_place(&mut self.state, focus);
    }
}

/// The pure event rules.
pub struct NarrativeReducer;

impl NarrativeReducer {
    pub fn reduce(mut state: NarrativeState, event: NarrativeEvent) -> NarrativeState {
        Self::reduce_in_place(&mut state, event);
        state
    }

    pub(crate) fn reduce_in_place(state: &mut NarrativeState, event: NarrativeEvent) {
        match event {
            NarrativeEvent::Update(update) => apply_update(state, update),
            NarrativeEvent::Answer(answer) => apply_answer(state, answer),
            NarrativeEvent::Snapshot(snapshot) => apply_snapshot(state, snapshot),
        }
    }

    /// Decode one server event, or `None` when the name is not a narrative event
    /// or the payload does not match.
    pub fn decode(name: &str, data: &JsonValue) -> Option<NarrativeEvent> {
        match name {
            "narrative.update" => NarrativeUpdateEvent::from_value(data)
                .ok()
                .map(NarrativeEvent::Update),
            "narrative.answer" => NarrativeAnswerEvent::from_value(data)
                .ok()
                .map(NarrativeEvent::Answer),
            _ => None,
        }
    }

    pub fn mark_link_interrupted(mut state: NarrativeState, focus: &str) -> NarrativeState {
        Self::mark_link_in_place(&mut state, focus);
        state
    }

    pub(crate) fn mark_link_in_place(state: &mut NarrativeState, focus: &str) {
        for segment in &mut state.segments {
            if !segment.is_live() {
                continue;
            }
            segment.phase = NarrativePhase::Interrupted;
            segment.phase_label = None;
            if !focus.is_empty() {
                segment.focus = focus.to_string();
            }
        }
    }
}

fn apply_update(state: &mut NarrativeState, update: NarrativeUpdateEvent) {
    if update.session_id != state.session_id || update.revision < state.revision {
        return;
    }
    state.revision = update.revision;
    if let Some(index) = state
        .segments
        .iter()
        .position(|segment| segment.segment_id == update.segment.segment_id)
    {
        state.segments[index] = update.segment;
    } else {
        state.segments.push(update.segment);
    }
    state.segments.sort_by(TurnNarrativeSegment::reading_order);
    if let Some(provenance) = update.provenance {
        state.provenance = Some(provenance);
    }
}

fn apply_answer(state: &mut NarrativeState, answer: NarrativeAnswerEvent) {
    if answer.session_id != state.session_id {
        return;
    }
    let mut current = state
        .answers
        .remove(&answer.segment_id)
        .unwrap_or(NarrativeAnswerState {
            segment_id: answer.segment_id.clone(),
            turn: answer.turn,
            text: String::new(),
            r#final: false,
        });
    if answer.full {
        current.text = answer.delta;
    } else {
        current.text.push_str(&answer.delta);
    }
    current.r#final = current.r#final || answer.r#final;
    current.turn = answer.turn.or(current.turn);
    state.answers.insert(answer.segment_id, current);
}

fn apply_snapshot(state: &mut NarrativeState, snapshot: SessionNarrativeSnapshot) {
    if snapshot.session_id != state.session_id || snapshot.revision < state.revision {
        return;
    }
    state.revision = snapshot.revision;
    state.segments = snapshot.segments;
    state.segments.sort_by(TurnNarrativeSegment::reading_order);
    if let Some(provenance) = snapshot.provenance {
        state.provenance = Some(provenance);
    }
    if let Some(active) = snapshot.active_answer {
        apply_answer(state, active);
    }
}
