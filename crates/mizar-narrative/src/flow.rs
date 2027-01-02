//! Dance-B partitioning, same-target grouping, and turn layout.
//!
//! Ported from iOS `NarrativeFlow`. Timestamps passed in here are already
//! `i64` milliseconds; this module does not convert them through `f64`.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use crate::models::{
    NarrativeAction, NarrativeActionKind, NarrativeActionStatus, NarrativeState,
    TurnNarrativeSegment,
};

/// Completed rows above, still-running rows pinned at the bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeFlowPartition {
    pub completed_flow: Vec<NarrativeAction>,
    pub active_cluster: Vec<NarrativeAction>,
}

impl NarrativeFlowPartition {
    pub fn all(&self) -> Vec<NarrativeAction> {
        self.completed_flow
            .iter()
            .chain(self.active_cluster.iter())
            .cloned()
            .collect()
    }
}

/// One item the turn layout can place without knowing how it is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeTurnLayoutItem {
    pub id: String,
    pub seq: Option<i64>,
    pub role: NarrativeTurnRole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NarrativeTurnRole {
    User,
    Assistant,
    Other,
}

/// Reading order of one turn: user bubbles, the process row under each, then the answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeTurnLayout {
    pub rows: Vec<NarrativeTurnRow>,
    pub owned_segment_ids: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NarrativeTurnRow {
    Item {
        id: String,
    },
    Narrative {
        id: String,
        segment_ids: Vec<String>,
    },
}

/// Arguments to [`NarrativeFlow::layout_turn`].
#[derive(Debug, Clone, Copy)]
pub struct TurnLayoutInput<'a> {
    pub turn_number: Option<i64>,
    pub order_seq: Option<i64>,
    pub items: &'a [NarrativeTurnLayoutItem],
    pub segments: &'a [TurnNarrativeSegment],
    pub next_anchor_seq: Option<i64>,
    pub claims_unanchored_tail: bool,
    pub turn_started_at_ms: Option<i64>,
    pub is_notice_only: bool,
}

/// One rendered entry used to decide which persisted and streamed answer to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssistantContentEntry {
    User,
    Message {
        id: String,
        seq: Option<i64>,
        text: String,
    },
    Segment {
        segment: TurnNarrativeSegment,
        answer_text: Option<String>,
    },
}

/// Exact per-entry suppression decisions for a turn's assistant content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistantContentVisibility {
    pub hidden_message_ids: BTreeSet<String>,
    pub hidden_answer_segment_ids: BTreeSet<String>,
}

/// Fields [`NarrativeFlow::is_session_live`] reads off a conversation turn.
///
/// The full `ConversationTurn` model is not in this crate. `order_seq` is
/// `first_seq`, or the minimum of `item_seqs` when `first_seq` is absent.
/// `ended_at_ms` is Swift's rounded `timeIntervalSince1970 * 1000`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationTurn {
    pub turn: Option<i64>,
    pub ended_at_ms: Option<i64>,
    pub end_inferred: Option<bool>,
    pub first_seq: Option<i64>,
    pub end_seq: Option<i64>,
    pub item_seqs: Vec<i64>,
}

impl ConversationTurn {
    pub fn is_running(&self) -> bool {
        self.turn.is_some() && self.ended_at_ms.is_none()
    }

    pub fn is_end_inferred(&self) -> bool {
        self.end_inferred == Some(true)
    }

    pub fn order_seq(&self) -> Option<i64> {
        self.first_seq
            .or_else(|| self.item_seqs.iter().copied().min())
    }
}

const TRIVIAL: [NarrativeActionKind; 7] = [
    NarrativeActionKind::Read,
    NarrativeActionKind::Write,
    NarrativeActionKind::Edit,
    NarrativeActionKind::Search,
    NarrativeActionKind::Command,
    NarrativeActionKind::Browser,
    NarrativeActionKind::Tool,
];

/// 120 seconds before the turn, in milliseconds.
const UNANCHORED_GRACE_MS: i64 = 120_000;

const LOCAL_PENDING_PREFIX: &str = "local-pending-";

/// Dance B and the lightweight same-target merge.
pub struct NarrativeFlow;

impl NarrativeFlow {
    /// Short actions that finish inside this window keep their original order.
    pub const BATCH_WINDOW_MS: i64 = 150;

    /// Split settled rows from the ones still running.
    pub fn partition(items: Vec<NarrativeAction>) -> NarrativeFlowPartition {
        let mut settled = Vec::new();
        let mut active = Vec::new();
        for (index, action) in items.into_iter().enumerate() {
            let indexed = Indexed { index, action };
            if indexed.action.status == NarrativeActionStatus::Running {
                active.push(indexed);
            } else {
                settled.push(indexed);
            }
        }
        active.sort_by(|left, right| {
            let left_started = left.action.started_at.unwrap_or(i64::MAX);
            let right_started = right.action.started_at.unwrap_or(i64::MAX);
            left_started
                .cmp(&right_started)
                .then(left.index.cmp(&right.index))
        });
        NarrativeFlowPartition {
            completed_flow: into_actions(stable_settle(settled)),
            active_cluster: into_actions(active),
        }
    }

    /// Fold repeated trivial work on one target into a single group.
    ///
    /// Server-built groups, remote rows, and sub-agent rows are left alone.
    pub fn coalesce(items: Vec<NarrativeAction>) -> Vec<NarrativeAction> {
        let mut buckets: Vec<(String, Vec<usize>)> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let Some(target) = groupable_target(item) else {
                continue;
            };
            if let Some((_, indices)) = buckets.iter_mut().find(|(key, _)| key == target) {
                indices.push(index);
            } else {
                buckets.push((target.to_string(), vec![index]));
            }
        }
        let mut consumed = vec![false; items.len()];
        let mut groups = Vec::new();
        for (target, indices) in buckets {
            if indices.len() < 2 {
                continue;
            }
            let children = indices
                .iter()
                .map(|&index| items[index].clone())
                .collect::<Vec<_>>();
            groups.push((indices[0], make_group(&target, children)));
            for index in indices {
                consumed[index] = true;
            }
        }
        let mut result = Vec::with_capacity(items.len());
        for (index, item) in items.into_iter().enumerate() {
            if let Some(position) = groups.iter().position(|(at, _)| *at == index) {
                result.push(groups.swap_remove(position).1);
            } else if !consumed[index] {
                result.push(item);
            }
        }
        result
    }

    /// Group, then partition. The order the drawer draws.
    pub fn present(items: Vec<NarrativeAction>) -> NarrativeFlowPartition {
        Self::partition(Self::coalesce(items))
    }

    /// Place each process row under the user bubble it belongs to.
    pub fn layout_turn(input: &TurnLayoutInput<'_>) -> NarrativeTurnLayout {
        let items = input.items;
        let user_indexes = user_indexes(items);
        let owned: Vec<TurnNarrativeSegment> = input
            .segments
            .iter()
            .filter(|segment| owns(segment, input, &user_indexes))
            .cloned()
            .collect();
        let mut placed = BTreeSet::new();
        let mut rows = Vec::new();
        if user_indexes.is_empty() {
            if !input.is_notice_only {
                push_segments(&owned, "narrative-leading", &mut placed, &mut rows);
            }
            rows.extend(items.iter().map(|item| NarrativeTurnRow::Item {
                id: item.id.clone(),
            }));
            return NarrativeTurnLayout {
                rows,
                owned_segment_ids: owned_ids(&owned),
            };
        }
        let first_user = user_indexes[0];
        rows.extend(
            items[..first_user]
                .iter()
                .map(|item| NarrativeTurnRow::Item {
                    id: item.id.clone(),
                }),
        );
        for (user_position, user_index) in user_indexes.iter().copied().enumerate() {
            rows.extend(layout_user(
                input,
                &user_indexes,
                user_position,
                user_index,
                &owned,
                &mut placed,
            ));
        }
        NarrativeTurnLayout {
            rows,
            owned_segment_ids: owned_ids(&owned),
        }
    }

    /// Suppress only the history item replaced by a segment answer.
    pub fn assistant_content_visibility(
        entries: &[AssistantContentEntry],
        defended_truncated_segment_ids: &[&str],
    ) -> AssistantContentVisibility {
        let mut hidden_message_ids = BTreeSet::new();
        let mut hidden_answer_segment_ids = BTreeSet::new();
        for (index, entry) in entries.iter().enumerate() {
            let AssistantContentEntry::Segment {
                segment,
                answer_text: Some(answer_text),
            } = entry
            else {
                continue;
            };
            let answer_trimmed = trim_ws(answer_text);
            if answer_trimmed.is_empty() {
                continue;
            }
            if preceding_duplicate(entries, index, segment.anchor_seq, answer_trimmed) {
                hidden_answer_segment_ids.insert(segment.segment_id.clone());
                continue;
            }
            let following = following_messages(entries, index);
            if following.is_empty() {
                continue;
            }
            let defended = defended_truncated_segment_ids
                .iter()
                .any(|id| *id == segment.segment_id);
            if following.len() == 1 {
                hide_paired(
                    defended,
                    is_truncated_prefix(answer_text, following[0].text),
                    following[0].id,
                    &segment.segment_id,
                    &mut hidden_message_ids,
                    &mut hidden_answer_segment_ids,
                );
                continue;
            }
            hide_many(
                &following,
                answer_text,
                answer_trimmed,
                &segment.segment_id,
                defended,
                &mut hidden_message_ids,
                &mut hidden_answer_segment_ids,
            );
        }
        AssistantContentVisibility {
            hidden_message_ids,
            hidden_answer_segment_ids,
        }
    }

    /// Segments that belong between this prompt and the next one.
    pub fn segments(
        anchor_seq: Option<i64>,
        next_anchor_seq: Option<i64>,
        all: &[TurnNarrativeSegment],
    ) -> Vec<TurnNarrativeSegment> {
        let Some(anchor_seq) = anchor_seq else {
            return Vec::new();
        };
        let mut matched: Vec<TurnNarrativeSegment> = all
            .iter()
            .filter(|segment| in_anchor_window(segment, anchor_seq, next_anchor_seq))
            .cloned()
            .collect();
        matched.sort_by(TurnNarrativeSegment::reading_order);
        matched
    }

    /// Merge two narrative lists. A segment id in `fresh` replaces the cached copy.
    ///
    /// `None` on both sides stays `None`.
    pub fn union(
        cached: Option<&[TurnNarrativeSegment]>,
        fresh: Option<&[TurnNarrativeSegment]>,
    ) -> Option<Vec<TurnNarrativeSegment>> {
        if cached.is_none() && fresh.is_none() {
            return None;
        }
        let mut by_id = std::collections::BTreeMap::new();
        let mut order = Vec::new();
        for segment in cached
            .into_iter()
            .flatten()
            .chain(fresh.into_iter().flatten())
        {
            if !by_id.contains_key(&segment.segment_id) {
                order.push(segment.segment_id.clone());
            }
            by_id.insert(segment.segment_id.clone(), segment.clone());
        }
        Some(
            order
                .into_iter()
                .filter_map(|id| by_id.remove(&id))
                .collect(),
        )
    }

    /// Whether `narrative_text` is a truncated mid-stream prefix of `history_text`.
    pub fn is_truncated_prefix(narrative_text: &str, history_text: &str) -> bool {
        is_truncated_prefix(narrative_text, history_text)
    }

    /// Whether an unanchored segment legitimately belongs to the tail turn.
    pub fn claims_unanchored(
        segment: &TurnNarrativeSegment,
        turn_number: Option<i64>,
        turn_started_at_ms: Option<i64>,
    ) -> bool {
        if segment.anchor_seq.is_some() {
            return false;
        }
        if let (Some(segment_turn), Some(turn_number)) = (segment.turn, turn_number) {
            if segment_turn != turn_number {
                return false;
            }
        }
        if segment.is_live() {
            return true;
        }
        if let Some(turn_started_at_ms) = turn_started_at_ms {
            if segment.started_at > 0 {
                let earliest = turn_started_at_ms - UNANCHORED_GRACE_MS;
                if segment.started_at < earliest {
                    return false;
                }
            }
        }
        true
    }

    /// Whether the narrative state is live in-flight work for the session.
    pub fn is_session_live(
        state: &NarrativeState,
        latest_turn: Option<&ConversationTurn>,
        session_running: Option<bool>,
    ) -> bool {
        let ordered = state.ordered_segments();
        let live: Vec<&TurnNarrativeSegment> =
            ordered.iter().filter(|segment| segment.is_live()).collect();
        if live.is_empty() {
            return false;
        }
        if session_running == Some(true) {
            return true;
        }
        if let Some(latest) = latest_turn {
            if latest.end_seq.is_some() && !latest.is_running() && !latest.is_end_inferred() {
                return live
                    .into_iter()
                    .any(|segment| !is_superseded(segment, &ordered, latest));
            }
        }
        true
    }
}

struct Indexed {
    index: usize,
    action: NarrativeAction,
}

fn into_actions(items: Vec<Indexed>) -> Vec<NarrativeAction> {
    items.into_iter().map(|item| item.action).collect()
}

fn completion_ms(action: &NarrativeAction) -> i64 {
    action.ended_at.or(action.started_at).unwrap_or(0)
}

fn stable_settle(mut items: Vec<Indexed>) -> Vec<Indexed> {
    items.sort_by(|left, right| {
        completion_ms(&left.action)
            .cmp(&completion_ms(&right.action))
            .then(left.index.cmp(&right.index))
    });
    let mut batches: Vec<Vec<Indexed>> = Vec::new();
    for item in items {
        let joins = batches.last().is_some_and(|batch| belongs(&item, batch));
        if joins {
            if let Some(batch) = batches.last_mut() {
                batch.push(item);
            }
        } else {
            batches.push(vec![item]);
        }
    }
    let mut settled = Vec::new();
    for mut batch in batches {
        batch.sort_by_key(|item| item.index);
        settled.extend(batch);
    }
    settled
}

fn belongs(item: &Indexed, batch: &[Indexed]) -> bool {
    if item.action.long_running || batch.iter().any(|indexed| indexed.action.long_running) {
        return false;
    }
    let Some(end) = item.action.ended_at else {
        return false;
    };
    let mut ends = batch.iter().filter_map(|indexed| indexed.action.ended_at);
    let Some(first) = ends.next() else {
        return false;
    };
    let mut earliest = first;
    let mut latest = first;
    for ended_at in ends {
        earliest = earliest.min(ended_at);
        latest = latest.max(ended_at);
    }
    if end < earliest
        || end - earliest > NarrativeFlow::BATCH_WINDOW_MS
        || end - latest > NarrativeFlow::BATCH_WINDOW_MS
    {
        return false;
    }
    let start = item.action.started_at.unwrap_or(end);
    start <= latest
}

fn groupable_target(item: &NarrativeAction) -> Option<&str> {
    if item.kind == NarrativeActionKind::Group || item.delegation.is_some() {
        return None;
    }
    if item.kind == NarrativeActionKind::Remote || item.kind == NarrativeActionKind::Subagent {
        return None;
    }
    if !TRIVIAL.contains(&item.kind) {
        return None;
    }
    let target = trim_ws(item.target.as_deref()?);
    if target.is_empty() {
        None
    } else {
        Some(target)
    }
}

fn make_group(target: &str, children: Vec<NarrativeAction>) -> NarrativeAction {
    let chinese = children
        .iter()
        .any(|child| contains_han(&child.present_text) || contains_han(&child.past_text));
    let kind = dominant_kind(&children);
    let count = children.len();
    let (present_text, past_text) = verb(kind, chinese, count, target);
    let status = group_status(&children);
    let running = children
        .iter()
        .any(|child| child.status == NarrativeActionStatus::Running);
    let added: i64 = children.iter().filter_map(|child| child.added_lines).sum();
    let deleted: i64 = children
        .iter()
        .filter_map(|child| child.deleted_lines)
        .sum();
    NarrativeAction {
        id: group_id(&children),
        kind: NarrativeActionKind::Group,
        kind_label: None,
        status,
        status_label: None,
        present_text,
        past_text,
        target: Some(target.to_string()),
        file_path: None,
        file_ext: children.iter().find_map(|child| child.file_ext.clone()),
        line_range: None,
        added_lines: (added > 0).then_some(added),
        deleted_lines: (deleted > 0).then_some(deleted),
        started_at: children.iter().filter_map(|child| child.started_at).min(),
        ended_at: if running {
            None
        } else {
            children.iter().filter_map(|child| child.ended_at).max()
        },
        long_running: children.iter().any(|child| child.long_running),
        delegation: None,
        children,
    }
}

fn group_id(children: &[NarrativeAction]) -> String {
    let mut id = String::from("group:");
    for (index, child) in children.iter().enumerate() {
        if index > 0 {
            id.push('+');
        }
        id.push_str(&child.id);
    }
    id
}

fn group_status(children: &[NarrativeAction]) -> NarrativeActionStatus {
    if children
        .iter()
        .any(|child| child.status == NarrativeActionStatus::Running)
    {
        return NarrativeActionStatus::Running;
    }
    if children
        .iter()
        .any(|child| child.status == NarrativeActionStatus::Failed)
    {
        return NarrativeActionStatus::Failed;
    }
    if children
        .iter()
        .any(|child| child.status == NarrativeActionStatus::Rejected)
    {
        return NarrativeActionStatus::Rejected;
    }
    if children
        .iter()
        .any(|child| child.status == NarrativeActionStatus::Interrupted)
    {
        return NarrativeActionStatus::Interrupted;
    }
    NarrativeActionStatus::Done
}

fn dominant_kind(children: &[NarrativeAction]) -> NarrativeActionKind {
    let mut counts: Vec<(NarrativeActionKind, usize)> = Vec::new();
    for child in children {
        if let Some(slot) = counts.iter_mut().find(|(kind, _)| *kind == child.kind) {
            slot.1 += 1;
        } else {
            counts.push((child.kind, 1));
        }
    }
    counts
        .into_iter()
        .max_by(|left, right| {
            left.1
                .cmp(&right.1)
                .then_with(|| right.0.as_wire().cmp(left.0.as_wire()))
        })
        .map(|(kind, _)| kind)
        .unwrap_or(NarrativeActionKind::Tool)
}

fn verb(kind: NarrativeActionKind, chinese: bool, count: usize, target: &str) -> (String, String) {
    if chinese {
        let (present_verb, past_verb) = match kind {
            NarrativeActionKind::Read | NarrativeActionKind::Search => ("查阅", "查阅"),
            NarrativeActionKind::Write | NarrativeActionKind::Edit => ("修改", "修改"),
            NarrativeActionKind::Command => ("运行", "运行"),
            NarrativeActionKind::Browser => ("查看", "查看"),
            _ => ("处理", "处理"),
        };
        (
            format!("正在多处{present_verb} {target}（{count} 处）"),
            format!("已{past_verb} {target}（{count} 处）"),
        )
    } else {
        let (present_verb, past_verb) = match kind {
            NarrativeActionKind::Read | NarrativeActionKind::Search => ("Reading", "Read"),
            NarrativeActionKind::Write | NarrativeActionKind::Edit => ("Editing", "Edited"),
            NarrativeActionKind::Command => ("Running", "Ran"),
            NarrativeActionKind::Browser => ("Opening", "Opened"),
            _ => ("Working through", "Worked through"),
        };
        (
            format!("{present_verb} {target} ({count})"),
            format!("{past_verb} {target} ({count})"),
        )
    }
}

fn contains_han(text: &str) -> bool {
    text.chars()
        .any(|scalar| ('\u{4E00}'..='\u{9FFF}').contains(&scalar))
}

fn trim_ws(text: &str) -> &str {
    text.trim_matches(char::is_whitespace)
}

fn is_truncated_prefix(narrative_text: &str, history_text: &str) -> bool {
    let narrative = trim_ws(narrative_text);
    let history = trim_ws(history_text);
    if narrative.is_empty() || history.is_empty() {
        return false;
    }
    history.chars().count() > narrative.chars().count() && history.starts_with(narrative)
}

struct FollowingMessage<'a> {
    id: &'a str,
    text: &'a str,
}

fn preceding_duplicate(
    entries: &[AssistantContentEntry],
    index: usize,
    anchor_seq: Option<i64>,
    answer_trimmed: &str,
) -> bool {
    let Some(anchor_seq) = anchor_seq else {
        return false;
    };
    entries[..index].iter().any(|preceding| match preceding {
        AssistantContentEntry::Message {
            seq: Some(seq),
            text,
            ..
        } => *seq < anchor_seq && trim_ws(text) == answer_trimmed,
        _ => false,
    })
}

fn following_messages(
    entries: &[AssistantContentEntry],
    index: usize,
) -> Vec<FollowingMessage<'_>> {
    let mut found = Vec::new();
    for following in entries.iter().skip(index + 1) {
        if let AssistantContentEntry::Message { id, text, .. } = following {
            found.push(FollowingMessage { id, text });
        }
        if is_boundary(following) {
            break;
        }
    }
    found
}

fn is_boundary(entry: &AssistantContentEntry) -> bool {
    matches!(
        entry,
        AssistantContentEntry::User | AssistantContentEntry::Segment { .. }
    )
}

fn hide_paired(
    defended: bool,
    truncated: bool,
    message_id: &str,
    segment_id: &str,
    messages: &mut BTreeSet<String>,
    answers: &mut BTreeSet<String>,
) {
    if defended && truncated {
        answers.insert(segment_id.to_string());
    } else {
        messages.insert(message_id.to_string());
    }
}

fn hide_many(
    following: &[FollowingMessage<'_>],
    answer_text: &str,
    answer_trimmed: &str,
    segment_id: &str,
    defended: bool,
    messages: &mut BTreeSet<String>,
    answers: &mut BTreeSet<String>,
) {
    let joined = following
        .iter()
        .map(|message| message.text)
        .collect::<Vec<_>>()
        .join("\n");
    let joined_trimmed = trim_ws(&joined);
    if answer_trimmed == joined_trimmed {
        if defended && is_truncated_prefix(answer_text, &joined) {
            answers.insert(segment_id.to_string());
        } else {
            messages.extend(following.iter().map(|message| message.id.to_string()));
        }
        return;
    }
    let exact = following
        .iter()
        .find(|message| trim_ws(message.text) == answer_trimmed);
    let prefix = following
        .iter()
        .find(|message| is_truncated_prefix(answer_text, message.text));
    let Some(matched) = exact.or(prefix) else {
        return;
    };
    hide_paired(
        defended,
        is_truncated_prefix(answer_text, matched.text),
        matched.id,
        segment_id,
        messages,
        answers,
    );
}

fn in_anchor_window(
    segment: &TurnNarrativeSegment,
    anchor_seq: i64,
    next_anchor_seq: Option<i64>,
) -> bool {
    if let Some(segment_anchor) = segment.anchor_seq {
        if segment_anchor < anchor_seq {
            return false;
        }
        if let Some(next_anchor_seq) = next_anchor_seq {
            if segment_anchor >= next_anchor_seq {
                return false;
            }
        }
        return true;
    }
    next_anchor_seq.is_none()
}

fn is_superseded(
    segment: &TurnNarrativeSegment,
    ordered: &[TurnNarrativeSegment],
    latest: &ConversationTurn,
) -> bool {
    if let (Some(segment_turn), Some(turn)) = (segment.turn, latest.turn) {
        if segment_turn < turn {
            return true;
        }
    }
    if let (Some(anchor), Some(order_seq)) = (segment.anchor_seq, latest.order_seq()) {
        if anchor < order_seq {
            return true;
        }
    }
    if is_fresh_local_pending(segment, latest.ended_at_ms) {
        return false;
    }
    let Some(index) = ordered
        .iter()
        .position(|item| item.segment_id == segment.segment_id)
    else {
        return false;
    };
    ordered
        .iter()
        .skip(index + 1)
        .any(|later| later_covers(later, latest))
}

fn later_covers(later: &TurnNarrativeSegment, latest: &ConversationTurn) -> bool {
    if later.is_live() {
        return false;
    }
    let turn_covers = match (later.turn, latest.turn) {
        (Some(later_turn), Some(latest_turn)) => later_turn >= latest_turn,
        _ => false,
    };
    let anchor_covers = match (later.anchor_seq, latest.order_seq()) {
        (Some(later_anchor), Some(order_seq)) => later_anchor >= order_seq,
        _ => false,
    };
    turn_covers || anchor_covers
}

fn is_fresh_local_pending(segment: &TurnNarrativeSegment, ended_at_ms: Option<i64>) -> bool {
    let Some(ended_ms) = ended_at_ms else {
        return false;
    };
    segment.segment_id.starts_with(LOCAL_PENDING_PREFIX) && segment.started_at > ended_ms
}

fn user_indexes(items: &[NarrativeTurnLayoutItem]) -> Vec<usize> {
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.role == NarrativeTurnRole::User)
        .map(|(index, _)| index)
        .collect()
}

fn owned_ids(owned: &[TurnNarrativeSegment]) -> BTreeSet<String> {
    owned
        .iter()
        .map(|segment| segment.segment_id.clone())
        .collect()
}

fn turn_mismatch(segment: &TurnNarrativeSegment, turn_number: Option<i64>) -> bool {
    match (segment.turn, turn_number) {
        (Some(segment_turn), Some(turn_number)) => segment_turn != turn_number,
        _ => false,
    }
}

fn same_turn(segment: &TurnNarrativeSegment, turn_number: Option<i64>) -> bool {
    match (segment.turn, turn_number) {
        (Some(segment_turn), Some(turn_number)) => segment_turn == turn_number,
        _ => false,
    }
}

fn min_i64(left: Option<i64>, right: Option<i64>) -> Option<i64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (Some(left), None) => Some(left),
        (None, Some(right)) => Some(right),
        (None, None) => None,
    }
}

fn owns(
    segment: &TurnNarrativeSegment,
    input: &TurnLayoutInput<'_>,
    user_indexes: &[usize],
) -> bool {
    if turn_mismatch(segment, input.turn_number) {
        return false;
    }
    let Some(anchor) = segment.anchor_seq else {
        if !input.claims_unanchored_tail {
            return false;
        }
        return NarrativeFlow::claims_unanchored(
            segment,
            input.turn_number,
            input.turn_started_at_ms,
        );
    };
    if same_turn(segment, input.turn_number) {
        return true;
    }
    let lower = match user_indexes.first().copied() {
        Some(first) => min_i64(input.order_seq, input.items[first].seq),
        None => input.order_seq,
    };
    if let Some(lower) = lower {
        if anchor < lower {
            return false;
        }
    }
    if let Some(next_anchor_seq) = input.next_anchor_seq {
        if anchor >= next_anchor_seq {
            return false;
        }
    }
    lower.is_some()
}

struct UserMatch {
    user_seq: Option<i64>,
    is_first: bool,
    is_last: bool,
    next_boundary: Option<i64>,
    turn_number: Option<i64>,
    order_seq: Option<i64>,
    claims_unanchored_tail: bool,
    turn_started_at_ms: Option<i64>,
}

fn matches_user(segment: &TurnNarrativeSegment, ctx: &UserMatch) -> bool {
    if turn_mismatch(segment, ctx.turn_number) {
        return false;
    }
    let Some(anchor) = segment.anchor_seq else {
        if !(ctx.is_last && ctx.claims_unanchored_tail) {
            return false;
        }
        return NarrativeFlow::claims_unanchored(segment, ctx.turn_number, ctx.turn_started_at_ms);
    };
    if same_turn(segment, ctx.turn_number) && ctx.is_first {
        if ctx.next_boundary.is_some_and(|next| anchor >= next) {
            return false;
        }
        return true;
    }
    let lower = if ctx.is_first {
        min_i64(ctx.order_seq, ctx.user_seq)
    } else {
        ctx.user_seq.or(ctx.order_seq)
    };
    if let Some(lower) = lower {
        if anchor < lower {
            return false;
        }
    }
    if let Some(next) = ctx.next_boundary {
        if anchor >= next {
            return false;
        }
    }
    lower.is_some()
}

fn next_user_boundary(
    after: usize,
    items: &[NarrativeTurnLayoutItem],
    next_anchor_seq: Option<i64>,
) -> Option<i64> {
    if let Some(item) = items
        .iter()
        .skip(after + 1)
        .find(|item| item.role == NarrativeTurnRole::User)
    {
        item.seq.or(next_anchor_seq)
    } else {
        next_anchor_seq
    }
}

fn push_segments(
    matched: &[TurnNarrativeSegment],
    id: &str,
    placed: &mut BTreeSet<String>,
    rows: &mut Vec<NarrativeTurnRow>,
) {
    let mut fresh = Vec::new();
    for segment in matched {
        if placed.insert(segment.segment_id.clone()) {
            fresh.push(segment.clone());
        }
    }
    fresh.sort_by(TurnNarrativeSegment::reading_order);
    if fresh.is_empty() {
        return;
    }
    rows.push(NarrativeTurnRow::Narrative {
        id: id.to_string(),
        segment_ids: fresh
            .into_iter()
            .map(|segment| segment.segment_id)
            .collect(),
    });
}

fn flush_segments(
    pending: &mut Vec<TurnNarrativeSegment>,
    placed: &mut BTreeSet<String>,
    rows: &mut Vec<NarrativeTurnRow>,
    user_id: &str,
    narrative_group_count: &mut usize,
) {
    let pending_now = std::mem::take(pending);
    let mut fresh = Vec::new();
    for segment in pending_now {
        if placed.insert(segment.segment_id.clone()) {
            fresh.push(segment);
        }
    }
    fresh.sort_by(TurnNarrativeSegment::reading_order);
    let Some(first) = fresh.first() else {
        return;
    };
    let id = if *narrative_group_count == 0 {
        format!("narrative-{user_id}")
    } else {
        format!("narrative-{user_id}-{}", first.segment_id)
    };
    rows.push(NarrativeTurnRow::Narrative {
        id,
        segment_ids: fresh
            .iter()
            .map(|segment| segment.segment_id.clone())
            .collect(),
    });
    *narrative_group_count += 1;
}

enum TimelineContent {
    Item(String),
    Segment(TurnNarrativeSegment),
}

struct TimelineEntry {
    seq: Option<i64>,
    order: i64,
    content: TimelineContent,
}

fn precedes(left: &TimelineEntry, right: &TimelineEntry) -> Ordering {
    match (left.seq, right.seq) {
        (Some(left_seq), Some(right_seq)) if left_seq != right_seq => {
            return left_seq.cmp(&right_seq);
        }
        (Some(_), None) => return Ordering::Less,
        (None, Some(_)) => return Ordering::Greater,
        _ => {}
    }
    match (&left.content, &right.content) {
        (TimelineContent::Segment(_), TimelineContent::Item(_)) => Ordering::Less,
        (TimelineContent::Item(_), TimelineContent::Segment(_)) => Ordering::Greater,
        (TimelineContent::Segment(left_segment), TimelineContent::Segment(right_segment)) => {
            TurnNarrativeSegment::reading_order(left_segment, right_segment)
        }
        (TimelineContent::Item(_), TimelineContent::Item(_)) => left.order.cmp(&right.order),
    }
}

fn offset_as_i64(offset: usize) -> i64 {
    i64::try_from(offset).unwrap_or(i64::MAX)
}

fn build_timeline(
    interval_items: &[NarrativeTurnLayoutItem],
    interval_segments: &[TurnNarrativeSegment],
) -> Vec<TimelineEntry> {
    let has_earlier_message = !interval_items.is_empty();
    let mut unanchored_at_start: Vec<TurnNarrativeSegment> = interval_segments
        .iter()
        .filter(|segment| {
            segment.anchor_seq.is_none() && !(segment.is_live() && has_earlier_message)
        })
        .cloned()
        .collect();
    unanchored_at_start.sort_by(TurnNarrativeSegment::reading_order);
    let mut unanchored_at_end: Vec<TurnNarrativeSegment> = interval_segments
        .iter()
        .filter(|segment| segment.anchor_seq.is_none() && segment.is_live() && has_earlier_message)
        .cloned()
        .collect();
    unanchored_at_end.sort_by(TurnNarrativeSegment::reading_order);

    let mut ordered = Vec::new();
    for segment in unanchored_at_start {
        ordered.push(TimelineEntry {
            seq: None,
            order: 0,
            content: TimelineContent::Segment(segment),
        });
    }
    for (offset, item) in interval_items.iter().enumerate() {
        if item.seq.is_none() {
            ordered.push(TimelineEntry {
                seq: None,
                order: offset_as_i64(offset + 1),
                content: TimelineContent::Item(item.id.clone()),
            });
        }
    }
    let mut sequenced = Vec::new();
    for (offset, item) in interval_items.iter().enumerate() {
        if let Some(seq) = item.seq {
            sequenced.push(TimelineEntry {
                seq: Some(seq),
                order: offset_as_i64(offset),
                content: TimelineContent::Item(item.id.clone()),
            });
        }
    }
    for segment in interval_segments {
        if let Some(anchor) = segment.anchor_seq {
            sequenced.push(TimelineEntry {
                seq: Some(anchor),
                order: 0,
                content: TimelineContent::Segment(segment.clone()),
            });
        }
    }
    sequenced.sort_by(precedes);
    ordered.extend(sequenced);
    for segment in unanchored_at_end {
        ordered.push(TimelineEntry {
            seq: None,
            order: i64::MAX,
            content: TimelineContent::Segment(segment),
        });
    }
    ordered
}

fn layout_user(
    input: &TurnLayoutInput<'_>,
    user_indexes: &[usize],
    user_position: usize,
    user_index: usize,
    owned: &[TurnNarrativeSegment],
    placed: &mut BTreeSet<String>,
) -> Vec<NarrativeTurnRow> {
    let items = input.items;
    let user = &items[user_index];
    let interval_end = user_indexes
        .get(user_position + 1)
        .copied()
        .unwrap_or(items.len());
    let is_first = user_position == 0;
    let is_last = user_position + 1 == user_indexes.len();
    let ctx = UserMatch {
        user_seq: user.seq,
        is_first,
        is_last,
        next_boundary: next_user_boundary(user_index, items, input.next_anchor_seq),
        turn_number: input.turn_number,
        order_seq: input.order_seq,
        claims_unanchored_tail: input.claims_unanchored_tail,
        turn_started_at_ms: input.turn_started_at_ms,
    };
    let mut interval_segments: Vec<TurnNarrativeSegment> = input
        .segments
        .iter()
        .filter(|segment| matches_user(segment, &ctx))
        .cloned()
        .collect();
    // The last bubble also receives owned segments that matched an earlier
    // bubble. `placed` drops the ones already emitted.
    if is_last {
        for segment in owned {
            if !interval_segments
                .iter()
                .any(|existing| existing.segment_id == segment.segment_id)
            {
                interval_segments.push(segment.clone());
            }
        }
    }
    let interval_items = &items[user_index + 1..interval_end];
    let ordered = build_timeline(interval_items, &interval_segments);
    let mut rows = vec![NarrativeTurnRow::Item {
        id: user.id.clone(),
    }];
    let mut pending = Vec::new();
    let mut narrative_group_count = 0usize;
    for entry in ordered {
        match entry.content {
            TimelineContent::Segment(segment) => pending.push(segment),
            TimelineContent::Item(id) => {
                flush_segments(
                    &mut pending,
                    placed,
                    &mut rows,
                    &user.id,
                    &mut narrative_group_count,
                );
                rows.push(NarrativeTurnRow::Item { id });
            }
        }
    }
    flush_segments(
        &mut pending,
        placed,
        &mut rows,
        &user.id,
        &mut narrative_group_count,
    );
    rows
}
