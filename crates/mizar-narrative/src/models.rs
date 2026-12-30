//! Narrative wire values from iOS `NarrativeModels.swift`.
//!
//! Integer fields stay `i64`. JSON decoding accepts only digit integers, never
//! floats, so an OpenCode `anchorSeq` is not rounded through `f64`.

use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Where a narrative segment is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NarrativePhase {
    Starting,
    Running,
    WaitingApproval,
    WaitingUser,
    Completed,
    Interrupted,
    Stalled,
}

impl NarrativePhase {
    pub(crate) fn from_wire(raw: &str) -> Self {
        match raw {
            "starting" => Self::Starting,
            "running" => Self::Running,
            "waiting_approval" => Self::WaitingApproval,
            "waiting_user" => Self::WaitingUser,
            "completed" => Self::Completed,
            "interrupted" => Self::Interrupted,
            "stalled" => Self::Stalled,
            _ => Self::Running,
        }
    }

    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::WaitingApproval => "waiting_approval",
            Self::WaitingUser => "waiting_user",
            Self::Completed => "completed",
            Self::Interrupted => "interrupted",
            Self::Stalled => "stalled",
        }
    }

    /// Disk decode. The enum is what the state machine reads. A label is kept
    /// only when the file text is not that canonical word.
    pub fn preserving(raw: &str) -> (Self, Option<String>) {
        let mapped = Self::from_wire(raw);
        if mapped.as_wire() == raw {
            (mapped, None)
        } else {
            (mapped, Some(raw.to_string()))
        }
    }

    pub(crate) fn is_live(self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Running | Self::WaitingApproval | Self::WaitingUser
        )
    }
}

/// What one micro-action is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NarrativeActionKind {
    Read,
    Write,
    Edit,
    Search,
    Command,
    Browser,
    Remote,
    Subagent,
    Tool,
    Group,
}

impl NarrativeActionKind {
    pub(crate) fn from_wire(raw: &str) -> Self {
        match raw {
            "read" => Self::Read,
            "write" => Self::Write,
            "edit" => Self::Edit,
            "search" => Self::Search,
            "command" => Self::Command,
            "browser" => Self::Browser,
            "remote" => Self::Remote,
            "subagent" => Self::Subagent,
            "tool" => Self::Tool,
            "group" => Self::Group,
            _ => Self::Tool,
        }
    }

    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Edit => "edit",
            Self::Search => "search",
            Self::Command => "command",
            Self::Browser => "browser",
            Self::Remote => "remote",
            Self::Subagent => "subagent",
            Self::Tool => "tool",
            Self::Group => "group",
        }
    }

    /// Disk decode. Unknown text maps to `Tool` and is returned as the label.
    pub fn preserving(raw: &str) -> (Self, Option<String>) {
        let mapped = Self::from_wire(raw);
        if mapped.as_wire() == raw {
            (mapped, None)
        } else {
            (mapped, Some(raw.to_string()))
        }
    }
}

/// Whether a micro-action is still going, and how it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NarrativeActionStatus {
    Running,
    Done,
    Failed,
    Rejected,
    Interrupted,
}

impl NarrativeActionStatus {
    pub(crate) fn from_wire(raw: &str) -> Self {
        match raw {
            "running" => Self::Running,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "rejected" => Self::Rejected,
            "interrupted" => Self::Interrupted,
            _ => Self::Done,
        }
    }

    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Rejected => "rejected",
            Self::Interrupted => "interrupted",
        }
    }

    /// Disk decode. Unknown text maps to `Done` and is returned as the label.
    pub fn preserving(raw: &str) -> (Self, Option<String>) {
        let mapped = Self::from_wire(raw);
        if mapped.as_wire() == raw {
            (mapped, None)
        } else {
            (mapped, Some(raw.to_string()))
        }
    }
}

/// A quiet thinking gap at the bottom of the action list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeThinking {
    pub active: bool,
    pub started_at: Option<i64>,
    pub elapsed_ms: Option<i64>,
}

/// Where an AGI Mizar Remote delegation went, as seen from the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationTarget {
    pub delegation_id: String,
    pub route: String,
    /// Absent when the delegation stays on this phone.
    pub target_host_id: Option<String>,
    pub target_host_name: String,
    pub target_engine: String,
    pub target_session_id: String,
    pub archived: bool,
}

/// Where a delegated sub-agent session came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationProvenance {
    pub delegation_id: String,
    pub route: String,
    pub caller_host_id: String,
    pub caller_host_name: String,
    pub caller_engine: String,
    pub caller_session_id: String,
    pub caller_title: Option<String>,
    pub prompt_preview: Option<String>,
}

/// One micro-action, or a deterministic group of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeAction {
    pub id: String,
    pub kind: NarrativeActionKind,
    /// Original kind text when it is not [`NarrativeActionKind::as_wire`].
    /// Live updates leave this empty so a later encode writes the mapped word.
    pub kind_label: Option<String>,
    pub status: NarrativeActionStatus,
    /// Original status text when it is not [`NarrativeActionStatus::as_wire`].
    pub status_label: Option<String>,
    pub present_text: String,
    pub past_text: String,
    pub target: Option<String>,
    pub file_path: Option<String>,
    pub file_ext: Option<String>,
    pub line_range: Option<String>,
    pub added_lines: Option<i64>,
    pub deleted_lines: Option<i64>,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub long_running: bool,
    pub delegation: Option<DelegationTarget>,
    pub children: Vec<NarrativeAction>,
}

impl NarrativeAction {
    pub fn is_settled(&self) -> bool {
        self.status != NarrativeActionStatus::Running
    }

    /// Word written back to a conversation file.
    pub fn wire_kind(&self) -> &str {
        self.kind_label
            .as_deref()
            .unwrap_or_else(|| self.kind.as_wire())
    }

    /// Word written back to a conversation file.
    pub fn wire_status(&self) -> &str {
        self.status_label
            .as_deref()
            .unwrap_or_else(|| self.status.as_wire())
    }
}

/// One process row and the actions that belong under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnNarrativeSegment {
    pub segment_id: String,
    pub turn: Option<i64>,
    pub anchor_seq: Option<i64>,
    pub phase: NarrativePhase,
    /// Original phase text when it is not [`NarrativePhase::as_wire`].
    pub phase_label: Option<String>,
    pub focus: String,
    pub summary: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub thinking: Option<NarrativeThinking>,
    pub items: Vec<NarrativeAction>,
}

impl TurnNarrativeSegment {
    pub fn is_live(&self) -> bool {
        self.phase.is_live()
    }

    /// Word written back to a conversation file.
    pub fn wire_phase(&self) -> &str {
        self.phase_label
            .as_deref()
            .unwrap_or_else(|| self.phase.as_wire())
    }

    /// Known anchor first, an unanchored segment after every anchored one, then id.
    pub fn reading_order(left: &Self, right: &Self) -> Ordering {
        match (left.anchor_seq, right.anchor_seq) {
            (Some(left_anchor), Some(right_anchor)) if left_anchor != right_anchor => {
                left_anchor.cmp(&right_anchor)
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            _ => left.segment_id.cmp(&right.segment_id),
        }
    }
}

/// The formal answer growing under one segment.
///
/// `full` means `delta` replaces the answer. A host that still sends the whole
/// text in a string `full`, or desktop's `text` field, is decoded in `codec`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeAnswerEvent {
    pub session_id: String,
    pub segment_id: String,
    pub turn: Option<i64>,
    pub delta: String,
    pub full: bool,
    pub r#final: bool,
}

/// A live `"narrative.update"` push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeUpdateEvent {
    pub session_id: String,
    pub revision: i64,
    pub segment: TurnNarrativeSegment,
    pub provenance: Option<DelegationProvenance>,
}

/// The `"session.narrative"` snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionNarrativeSnapshot {
    pub session_id: String,
    pub revision: i64,
    pub segments: Vec<TurnNarrativeSegment>,
    pub active_answer: Option<NarrativeAnswerEvent>,
    pub provenance: Option<DelegationProvenance>,
}

/// The answer text accumulated for one segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeAnswerState {
    pub segment_id: String,
    pub turn: Option<i64>,
    pub text: String,
    pub r#final: bool,
}

/// Everything known about one session's narrative.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeState {
    pub session_id: String,
    pub revision: i64,
    pub segments: Vec<TurnNarrativeSegment>,
    pub answers: BTreeMap<String, NarrativeAnswerState>,
    pub provenance: Option<DelegationProvenance>,
}

impl NarrativeState {
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            revision: 0,
            segments: Vec::new(),
            answers: BTreeMap::new(),
            provenance: None,
        }
    }

    /// Segments ordered for a stable reading. The stored list is left as-is.
    pub fn ordered_segments(&self) -> Vec<TurnNarrativeSegment> {
        let mut segments = self.segments.clone();
        segments.sort_by(TurnNarrativeSegment::reading_order);
        segments
    }
}

/// One inbound narrative fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NarrativeEvent {
    Update(NarrativeUpdateEvent),
    Answer(NarrativeAnswerEvent),
    Snapshot(SessionNarrativeSnapshot),
}
